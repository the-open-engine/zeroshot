use super::*;
use openengine_cluster_protocol::{RunSuspension, RunVectorContent, RunWait, UnixTimestampMillis};

impl NativeV2Supervisor {
    /// Platform steering uses this fence when suspension publishes a separate host record.
    pub(crate) async fn steer(
        &self,
        params: openengine_cluster_protocol::RunSteerParams,
    ) -> Result<openengine_cluster_protocol::RunSteerResult, RunLedgerError> {
        let closed = self.steering_closed.lock().await;
        if *closed {
            return Err(RunLedgerError::InvalidEvent(SUSPENSION_STEER_RETRY));
        }
        crate::v2_run_ledger::steering::record(self.ledger.as_ref(), params).await
    }

    pub(super) async fn suspend_at(
        &self,
        suspension: RunSuspension,
    ) -> Result<(), NativeV2SupervisorError> {
        let snapshot = self.snapshot().await?;
        if self.force_requested.load(Ordering::Acquire) || snapshot.force_stop_requested {
            return Ok(());
        }
        // Recovery can reach this path before the drive loop has published its restored frontier.
        // Teardown requires an acknowledged cut; a ready result returns to ordinary reduction.
        if self.sync_inbox_frontier(&snapshot, false).await? {
            return Ok(());
        }
        self.runner.close_run(&self.run_id).await;
        let mut events = vec![
            crate::v2_run_ledger::vector_event(
                &self.run_id,
                RunVectorContent::Suspension {
                    reason: if matches!(suspension, RunSuspension::Inbox { .. }) {
                        openengine_cluster_protocol::VectorSuspensionReason::Inbox
                    } else if matches!(suspension, RunSuspension::Request { .. }) {
                        openengine_cluster_protocol::VectorSuspensionReason::Request
                    } else if suspension.due_at().is_some() {
                        openengine_cluster_protocol::VectorSuspensionReason::Wait
                    } else {
                        openengine_cluster_protocol::VectorSuspensionReason::Command
                    },
                    node: suspension.node().clone(),
                },
            )?,
            RunEvent::SafeLog {
                execution: None,
                timestamp: (self.wall_clock)(),
                stream: SafeLogStream::System,
                line: SafeLogLine::new(format!("run suspended at {}", suspension.node().as_str()))?,
                diagnostic: None,
            },
            RunEvent::Suspended {
                suspension: suspension.clone(),
            },
        ];
        if !self
            .snapshot()
            .await?
            .branches
            .values()
            .any(|branch| branch.suspension.as_ref() == Some(&suspension))
            && let Some(event) = super::publication::request_vector(&self.run_id, &suspension)
        {
            events.insert(0, event);
        }
        // Drain admitted platform steers before reading the record, then refuse new ones without
        // holding their admission turn across host I/O or cleanup. Retained-ledger hosts steer
        // directly into their durable ledger and do not use this fence.
        *self.steering_closed.lock().await = true;
        // Keep suspend-request admission live during host I/O; republish if it changed.
        loop {
            let snapshot = self.snapshot().await?;
            let mut vectors = Vec::new();
            let mut after = None;
            loop {
                let page = crate::v2_run_ledger::vectors::list_full(
                    self.ledger.as_ref(),
                    openengine_cluster_protocol::RunVectorsParams {
                        part_id: None,
                        run_id: self.run_id.clone(),
                        after,
                        limit: Some(100),
                    },
                )
                .await?;
                vectors.extend(page.vectors);
                after = page.next_after;
                if after.is_none() {
                    break;
                }
            }
            vectors.extend(events.iter().filter_map(|event| match event {
                RunEvent::Vector { vector } => Some(vector.clone()),
                _ => None,
            }));
            self.checkpoints
                .as_ref()
                .ok_or(NativeV2SupervisorError::InvalidState)?
                .suspend(&continuation_history(&snapshot)?, &vectors)
                .await?;
            // Fence new requests through disposal and the durable end of the attempt, so the
            // acknowledged host record remains complete. Force-stop stays independent.
            let _turn = self.suspend_turn.lock().await;
            let current = self.snapshot().await?;
            if current.force_stop_requested
                || current.inbox_frontier_cut != snapshot.inbox_frontier_cut
            {
                return Ok(());
            }
            if current.suspend_requested != snapshot.suspend_requested {
                continue;
            }
            self.cleanup_runtime(RunRuntimeExit::Suspended).await?;
            self.suspending.store(true, Ordering::Release);
            return match self.ledger.append(&self.run_id, events).await {
                Ok(_) => Err(NativeV2SupervisorError::Suspended),
                Err(_) if self.force_requested.load(Ordering::Acquire) => Ok(()),
                Err(error) => Err(error.into()),
            };
        }
    }

    /// Persist the occurrence before waiting for the authenticated gateway. Its
    /// timestamp is independent of the operator's clock and survives a lost reply.
    pub(super) async fn entry_time(
        &self,
        entry: &str,
    ) -> Result<Option<UnixTimestampMillis>, NativeV2SupervisorError> {
        if !self.registered {
            return Ok(Some((self.wall_clock)()));
        }
        let mut stop = self.resolution_stop.subscribe();
        self.ledger
            .append(
                &self.run_id,
                vec![RunEvent::RegisteredEntry {
                    entry: entry.to_owned(),
                    entered_at: None,
                }],
            )
            .await?;
        loop {
            if *stop.borrow() {
                return Ok(None);
            }
            if let Some((id, Some(time))) = self.snapshot().await?.registered_entry
                && id == entry
            {
                *self.registered_clock.lock().expect("registered clock") =
                    Some((time.get(), std::time::Instant::now()));
                return Ok(Some(time));
            }
            tokio::select! {
                _=tokio::time::sleep(Duration::from_millis(150))=>{},
                _=stop.changed()=>return Ok(None),
            }
        }
    }

    /// While siblings run, advance timers relative to the last committed stamp.
    /// A resumed branch group takes a fresh sample before testing its timers.
    pub(super) async fn timer_time(
        &self,
    ) -> Result<Option<UnixTimestampMillis>, NativeV2SupervisorError> {
        if !self.registered {
            return Ok(Some((self.wall_clock)()));
        }
        if let Some((time, instant)) = *self.registered_clock.lock().expect("registered clock") {
            let now = time.saturating_add(instant.elapsed().as_millis() as u64);
            return UnixTimestampMillis::new(now)
                .map(Some)
                .map_err(|_| NativeV2SupervisorError::InvalidState);
        }
        self.entry_time(&uuid::Uuid::now_v7().to_string()).await
    }

    pub(super) async fn execute_wait(
        &self,
        dispatch: &Dispatch,
        boundary: Option<&crate::full_v1_reducer::ExecutionBoundary>,
    ) -> Result<(), NativeV2SupervisorError> {
        if !self
            .record_dispatches(std::slice::from_ref(dispatch))
            .await?
        {
            return Ok(());
        }
        let Some(now) = self.entry_time(&uuid::Uuid::now_v7().to_string()).await? else {
            return Ok(());
        };
        let due_at = match crate::native_v2_wait::deadline(&dispatch.input, now) {
            Ok(due) => due,
            Err(reason) => {
                self.ledger
                    .append(
                        &self.run_id,
                        vec![
                            RunEvent::SafeLog {
                                execution: Some(dispatch.reference.execution),
                                timestamp: now,
                                stream: SafeLogStream::Error,
                                line: SafeLogLine::new(format!(
                                    "wait {} refused: {reason}",
                                    dispatch.reference.node.as_str()
                                ))?,
                                diagnostic: None,
                            },
                            RunEvent::NodeCompleted {
                                completion: NodeCompletion {
                                    reference: dispatch.reference.clone(),
                                    outcome: WorkerOutcome::declared_failure(
                                        WorkerErrorCode::Refusal,
                                    ),
                                },
                            },
                        ],
                    )
                    .await?;
                return Ok(());
            }
        };
        // Persistence must not turn an eligible interval into a shorter resident wait.
        let threshold_reached = self.wait_threshold.is_some_and(|threshold| {
            Duration::from_millis(due_at.get().saturating_sub(now.get())) >= threshold
        });
        self.ledger
            .append(
                &self.run_id,
                vec![
                    crate::v2_run_ledger::vector_event(
                        &self.run_id,
                        RunVectorContent::Wait {
                            node: dispatch.reference.node.clone(),
                            due_at,
                        },
                    )?,
                    RunEvent::SafeLog {
                        execution: Some(dispatch.reference.execution),
                        timestamp: now,
                        stream: SafeLogStream::System,
                        line: SafeLogLine::new(format!(
                            "wait {} due at {}",
                            dispatch.reference.node.as_str(),
                            due_at.get()
                        ))?,
                        diagnostic: None,
                    },
                ],
            )
            .await?;
        let hold = RunSuspension::Wait {
            node: dispatch.reference.node.clone(),
            created_at: now,
            wait: RunWait { due_at },
        };
        if let Some(boundary) = boundary {
            return self
                .park_branch(dispatch.reference.execution, boundary.clone(), hold)
                .await;
        }
        let mut suspend = self.suspend_signal.subscribe();
        let mut stop = self.resolution_stop.subscribe();
        loop {
            if *stop.borrow() {
                return Ok(());
            }
            let Some(clock) = self.timer_time().await? else {
                return Ok(());
            };
            let remaining = due_at.get().saturating_sub(clock.get());
            if remaining == 0 {
                return self.complete_wait(&dispatch.reference).await;
            }
            if threshold_reached
                || *suspend.borrow()
                || self.snapshot().await?.suspend_requested
                || self.release_when_idle().await
            {
                self.ledger
                    .append(
                        &self.run_id,
                        vec![RunEvent::WaitDeferred {
                            reference: dispatch.reference.clone(),
                        }],
                    )
                    .await?;
                self.suspend_at(RunSuspension::Wait {
                    node: dispatch.reference.node.clone(),
                    created_at: if self.registered {
                        now
                    } else {
                        (self.wall_clock)()
                    },
                    wait: RunWait { due_at },
                })
                .await?;
                return Ok(());
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(remaining.min(60_000))) => {},
                _ = suspend.changed() => {},
                _ = stop.changed() => {},
            }
        }
    }

    pub(super) async fn complete_wait(
        &self,
        reference: &ExecutionRef,
    ) -> Result<(), NativeV2SupervisorError> {
        self.ledger
            .append(
                &self.run_id,
                vec![RunEvent::NodeCompleted {
                    completion: NodeCompletion {
                        reference: reference.clone(),
                        outcome: crate::native_v2_wait::elapsed()
                            .map_err(|_| NativeV2SupervisorError::InvalidState)?,
                    },
                }],
            )
            .await?;
        Ok(())
    }
}

impl NativeV2Supervisor {
    pub(super) async fn execute_request(
        &self,
        program: &RunProgram,
        dispatch: &Dispatch,
        artifacts: (
            BTreeMap<openengine_cluster_protocol::FieldName, String>,
            Option<&crate::full_v1_reducer::ExecutionBoundary>,
        ),
    ) -> Result<(), NativeV2SupervisorError> {
        if !self
            .record_dispatches(std::slice::from_ref(dispatch))
            .await?
        {
            return Ok(());
        }
        let node =
            crate::native_v2_request::find(&program.admitted.graph.root, &dispatch.reference.node)
                .ok_or(NativeV2SupervisorError::InvalidState)?;
        let entry = uuid::Uuid::now_v7().to_string();
        let Some(created_at) = self.entry_time(&entry).await? else {
            return Ok(());
        };
        let expires_at = crate::native_v2_request::deadline(
            created_at,
            node.timeout_ms.map(|timeout| timeout.get()),
        )
        .map_err(|_| NativeV2SupervisorError::InvalidState)?;
        let text = dispatch
            .input
            .get("text")
            .and_then(Value::as_str)
            .ok_or(NativeV2SupervisorError::InvalidState)?
            .to_owned();
        let request = openengine_cluster_protocol::RunRequest {
            artifacts: Default::default(),
            id: openengine_cluster_protocol::VectorId::new(entry)
                .map_err(|_| NativeV2SupervisorError::InvalidState)?,
            text,
            values: dispatch
                .input
                .as_object()
                .ok_or(NativeV2SupervisorError::InvalidState)?
                .iter()
                .filter(|(name, _)| name.as_str() != "text")
                .map(|(name, value)| {
                    openengine_cluster_protocol::FieldName::new(name)
                        .map(|name| (name, value.clone()))
                        .map_err(|_| NativeV2SupervisorError::InvalidState)
                })
                .collect::<Result<_, _>>()?,
            signals: node.signals.clone(),
            output: node.output.clone(),
            expires_at,
        };
        let pending = crate::v2_run_ledger::PendingRequest {
            branch: artifacts
                .1
                .map(|boundary| (dispatch.reference.execution, boundary.clone())),
            suspension: RunSuspension::Request {
                node: node.name.clone(),
                created_at,
                request: Box::new(request),
            },
            paths: artifacts.0,
        };
        self.ledger
            .append(
                &self.run_id,
                vec![
                    RunEvent::RequestDeferred {
                        reference: dispatch.reference.clone(),
                    },
                    RunEvent::RequestPrepared {
                        pending: pending.clone(),
                    },
                ],
            )
            .await?;
        self.publish_pending_request(pending).await
    }

    pub(super) async fn publish_pending_request(
        &self,
        mut pending: crate::v2_run_ledger::PendingRequest,
    ) -> Result<(), NativeV2SupervisorError> {
        let preflight = super::publication::request_preflight(
            &self.run_id,
            &pending.suspension,
            pending.branch.clone(),
        );
        let RunSuspension::Request { request, .. } = &mut pending.suspension else {
            return Err(NativeV2SupervisorError::InvalidState);
        };
        request.artifacts = self
            .publish_files(
                crate::native_v2_files::FilePublicationOwner::Request {
                    run_id: self.run_id.clone(),
                    request: openengine_cluster_protocol::IdempotencyKey::new(request.id.as_str())
                        .map_err(|_| NativeV2SupervisorError::InvalidState)?,
                },
                pending.paths,
                preflight,
            )
            .await?;
        if let Some((execution, boundary)) = pending.branch {
            return self
                .park_branch(execution, boundary, pending.suspension)
                .await;
        }
        self.suspend_at(pending.suspension).await
    }
}
