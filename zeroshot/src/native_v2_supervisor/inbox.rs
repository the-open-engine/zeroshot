use super::*;
use crate::native_v2_request::inbox::{
    self as requests, InboxWaitOutcome, InboxWaitSync, InboxWaitSyncError,
};
use openengine_cluster_protocol::{IdempotencyKey, RunInboxWait, RunSuspension, UnixTimestampMillis};

impl NativeV2Supervisor {
    #[must_use]
    pub fn with_request_inbox(
        mut self,
        storage: Option<Arc<dyn crate::native_v2_hosting::HostedWorkspaceStorage>>,
    ) -> Self {
        self.request_inbox = storage;
        self
    }

    pub(super) async fn execute_inbox(
        &self,
        program: &RunProgram,
        dispatch: &Dispatch,
        boundary: Option<&crate::full_v1_reducer::ExecutionBoundary>,
    ) -> Result<(), NativeV2SupervisorError> {
        let entry = uuid::Uuid::now_v7().to_string();
        let Some(now) = self.entry_time(&entry).await? else {
            return Ok(());
        };
        let mut events = vec![RunEvent::NodeStarted {
            reference: dispatch.reference.clone(),
            occurrence: dispatch.occurrence.clone(),
            attempt: dispatch.attempt,
            input: dispatch.input.clone(),
        }];
        let timeout = program
            .timeouts
            .get(&dispatch.reference.node)
            .copied()
            .flatten()
            .unwrap_or(Duration::from_millis(requests::DEFAULT_TIMEOUT_MILLIS));
        let hold = (|| {
            // The reducer represents an empty inputBindings list as null, including for
            // records containing only optional fields. Its inbox meaning is the empty record.
            let empty = serde_json::json!({});
            let input = if dispatch.input.is_null() {
                &empty
            } else {
                &dispatch.input
            };
            let from_run_id =
                requests::filter(input).map_err(|_| NativeV2SupervisorError::InvalidState)?;
            let due_at = now
                .get()
                .checked_add(
                    u64::try_from(timeout.as_millis())
                        .map_err(|_| NativeV2SupervisorError::InvalidState)?,
                )
                .and_then(|value| UnixTimestampMillis::new(value).ok())
                .ok_or(NativeV2SupervisorError::InvalidState)?;
            let warm = self.wait_threshold.unwrap_or(requests::DEFAULT_IN_PLACE);
            let warm_until = now
                .get()
                .checked_add(
                    u64::try_from(warm.as_millis())
                        .map_err(|_| NativeV2SupervisorError::InvalidState)?,
                )
                .and_then(|value| UnixTimestampMillis::new(value.min(due_at.get())).ok())
                .ok_or(NativeV2SupervisorError::InvalidState)?;
            Ok::<_, NativeV2SupervisorError>(RunSuspension::Inbox {
                node: dispatch.reference.node.clone(),
                created_at: now,
                inbox: Box::new(RunInboxWait {
                    occurrence_id: IdempotencyKey::new(entry)
                        .map_err(|_| NativeV2SupervisorError::InvalidState)?,
                    from_run_id,
                    warm_until,
                    due_at,
                }),
            })
        })();
        match hold {
            Ok(hold) => events.push(RunEvent::BranchParked {
                execution: dispatch.reference.execution,
                checkpoint: Box::new(crate::full_v1_reducer::BranchCheckpoint {
                    voided_wait: None,
                    received_files: false,
                    boundary: boundary
                        .ok_or(NativeV2SupervisorError::InvalidState)?
                        .clone(),
                    suspension: Some(hold),
                }),
            }),
            Err(_) => {
                events.push(RunEvent::NodeCompleted {
                    completion: NodeCompletion {
                        reference: dispatch.reference.clone(),
                        outcome: WorkerOutcome::declared_failure(WorkerErrorCode::Refusal),
                    },
                });
            }
        }
        // Entry and the original occurrence/times become durable in the same append.
        self.append_dispatch_events(events).await.map(|_| ())
    }

    pub(super) async fn retire_inbox_frontier(&self) -> Result<(), NativeV2SupervisorError> {
        let snapshot = self.snapshot().await?;
        if snapshot.inbox_frontier_cut.is_some()
            && !snapshot.inbox_retired
            && snapshot.terminal.is_none()
        {
            self.ledger
                .append(&self.run_id, vec![RunEvent::InboxFrontierRetired])
                .await?;
        }
        loop {
            match self.publish_inbox_frontier().await {
                // A fenced predecessor can no longer publish a new cut.
                Err(NativeV2SupervisorError::InboxSync(InboxWaitSyncError::ObsoleteWriter)) => {
                    return Ok(());
                }
                result => result?,
            };
            let snapshot = self.snapshot().await?;
            if snapshot.inbox_frontier_cut == snapshot.inbox_acknowledged_cut {
                return Ok(());
            }
        }
    }

    pub(super) async fn publish_inbox_frontier(&self) -> Result<bool, NativeV2SupervisorError> {
        self.sync_inbox_frontier(&self.snapshot().await?, false)
            .await
    }

    /// Use the resolution turn's snapshot. Reload only after contacting the host,
    /// since a stop can retire the frontier during that call.
    pub(super) async fn sync_inbox_frontier(
        &self,
        snapshot: &RunSnapshot,
        poll: bool,
    ) -> Result<bool, NativeV2SupervisorError> {
        let Some(cut) = snapshot.inbox_frontier_cut else {
            return Ok(false);
        };
        let acknowledged = snapshot.inbox_acknowledged_cut == Some(cut);
        if self.registered {
            // The physical ledger is the registered gateway's durable outbox. No
            // matching takes place here. A decision must name the same occurrence.
            if !acknowledged {
                self.ledger
                    .append(
                        &self.run_id,
                        vec![RunEvent::InboxFrontierAcknowledged { ledger_cut: cut }],
                    )
                    .await?;
            }
            return Ok(false);
        }
        if acknowledged && !poll {
            return Ok(false);
        }
        let active_holds = requests::active_holds(snapshot);
        if acknowledged && active_holds.is_empty() {
            return Ok(false);
        }
        let frontier = InboxWaitSync {
            ledger_cut: cut,
            active_holds,
        };
        // Ordinary workers need no space in their supervisor future for the host
        // round trip and the second ledger snapshot.
        Box::pin(self.apply_inbox_frontier(frontier)).await
    }

    async fn apply_inbox_frontier(
        &self,
        frontier: InboxWaitSync,
    ) -> Result<bool, NativeV2SupervisorError> {
        let cut = frontier.ledger_cut;
        let reply = self.sync_inbox_waits(&frontier).await;
        // A concurrent stop can retire the whole frontier during host I/O. Never apply its reply
        // to another occurrence, even when the host committed a match before the retirement.
        let current = self.snapshot().await?;
        if current.inbox_frontier_cut != Some(cut)
            || requests::active_holds(&current) != frontier.active_holds
        {
            return Ok(true);
        }
        let reply = match reply {
            Err(InboxWaitSyncError::Stale) => {
                if cursor_sequence(&current.cursor)? <= cut {
                    return Err(InboxWaitSyncError::ObsoleteWriter.into());
                }
                self.ledger
                    .append(&self.run_id, vec![RunEvent::InboxFrontierRefresh])
                    .await?;
                return Ok(true);
            }
            Err(InboxWaitSyncError::AuthorityRevoked) if !frontier.active_holds.is_empty() => {
                let mut events = vec![logging::error_log(
                    None,
                    "inbox_authority_revoked".to_owned(),
                    None,
                )?];
                for node in current
                    .executions
                    .values()
                    .filter(|node| matches!(node.state, NodeState::SuspendedInbox { .. }))
                {
                    events.push(RunEvent::NodeCompleted {
                        completion: NodeCompletion {
                            reference: node.reference.clone(),
                            outcome: WorkerOutcome::declared_failure(WorkerErrorCode::Refusal),
                        },
                    });
                }
                self.append_inbox_resolution(events).await?;
                return Ok(true);
            }
            other => other?,
        };
        if reply.accepted_cut > cursor_sequence(&current.cursor)? {
            return Err(InboxWaitSyncError::ObsoleteWriter.into());
        }
        if reply.accepted_cut != cut {
            // IDs in a stale response are never inspected or projected into graph state.
            if cursor_sequence(&current.cursor)? <= cut {
                return Err(InboxWaitSyncError::InvalidResponse.into());
            }
            self.ledger
                .append(&self.run_id, vec![RunEvent::InboxFrontierRefresh])
                .await?;
            return Ok(true);
        }
        let (events, changed) = inbox_events(&current, &frontier, &reply)?;
        if !events.is_empty() {
            self.append_inbox_resolution(events).await?;
        }
        Ok(changed)
    }

    async fn sync_inbox_waits(
        &self,
        frontier: &InboxWaitSync,
    ) -> Result<requests::InboxWaitSyncResult, InboxWaitSyncError> {
        let storage = self
            .request_inbox
            .as_ref()
            .ok_or(InboxWaitSyncError::Unsupported)?;
        let mut attempts = 0;
        loop {
            let result = tokio::time::timeout(
                Duration::from_secs(30),
                storage.sync_inbox_waits(&self.run_id, frontier),
            )
            .await
            .unwrap_or(Err(InboxWaitSyncError::Unavailable));
            match result {
                Err(InboxWaitSyncError::Unavailable) if attempts < 2 => {
                    attempts += 1;
                    tokio::time::sleep(Duration::from_millis(100 * attempts)).await;
                }
                other => return other,
            }
        }
    }

    async fn append_inbox_resolution(
        &self,
        events: Vec<RunEvent>,
    ) -> Result<(), NativeV2SupervisorError> {
        if let Err(error) = self.ledger.append(&self.run_id, events.clone()).await {
            // A lost append acknowledgment must not cause duplicate verifier completion.
            let snapshot = self.snapshot().await?;
            if !events.iter().all(|event| match event {
                RunEvent::NodeCompleted { completion } => snapshot.executions.get(&completion.reference.execution)
                    .is_some_and(|node| matches!(&node.state, NodeState::Completed { outcome, .. } if outcome == &completion.outcome)),
                RunEvent::InboxFrontierAcknowledged { ledger_cut } => snapshot.inbox_acknowledged_cut == Some(*ledger_cut),
                RunEvent::SafeLog { .. } => true,
                _ => false,
            }) { return Err(error.into()); }
        }
        Ok(())
    }
}

fn inbox_events(
    current: &RunSnapshot,
    frontier: &InboxWaitSync,
    reply: &requests::InboxWaitSyncResult,
) -> Result<(Vec<RunEvent>, bool), NativeV2SupervisorError> {
    let cut = frontier.ledger_cut;
    let mut events = Vec::new();
    if current.inbox_acknowledged_cut != Some(cut) {
        events.push(RunEvent::InboxFrontierAcknowledged { ledger_cut: cut });
    }
    let completions = inbox_completions(current, &frontier.active_holds, reply, true)?;
    let changed = !completions.is_empty();
    events.extend(completions);
    Ok((events, changed))
}

/// An ordered registered decision belongs to durable occurrence IDs. A sibling
/// can open another wait after selection and before delivery. Its occurrence
/// has no result in this batch, and this batch cannot acknowledge its cut.
pub(crate) fn registered_inbox_events(
    current: &RunSnapshot,
    reply: &requests::InboxWaitSyncResult,
) -> Result<Vec<RunEvent>, NativeV2SupervisorError> {
    if reply
        .outcomes
        .iter()
        .all(|item| matches!(item.outcome, InboxWaitOutcome::Pending))
    {
        return Err(InboxWaitSyncError::InvalidResponse.into());
    }
    inbox_completions(current, &requests::active_holds(current), reply, false)
}

fn inbox_completions(
    current: &RunSnapshot,
    holds: &[requests::InboxWaitHold],
    reply: &requests::InboxWaitSyncResult,
    require_complete: bool,
) -> Result<Vec<RunEvent>, NativeV2SupervisorError> {
    let mut expected: BTreeMap<_, _> = holds
        .iter()
        .map(|hold| (&hold.occurrence_id, hold))
        .collect();
    let mut pairs = BTreeSet::new();
    let mut events = Vec::new();
    let mut voided = BTreeSet::new();
    if !require_complete {
        for wait in current.voided_waits() {
            if let crate::full_v1_reducer::VoidedWait::Inbox(id) = wait {
                voided.insert(id);
            }
        }
    }
    for selection in &reply.outcomes {
        if voided.remove(&selection.occurrence_id) {
            continue;
        }
        let hold = expected
            .remove(&selection.occurrence_id)
            .ok_or(InboxWaitSyncError::InvalidResponse)?;
        if let InboxWaitOutcome::Received { run_id, request_id } = &selection.outcome {
            if hold.from_run_id.as_ref().is_some_and(|id| id != run_id)
                || !openengine_cluster_protocol::is_canonical_uuid_v7(run_id)
                || !pairs.insert((run_id, request_id))
            {
                return Err(InboxWaitSyncError::InvalidResponse.into());
            }
        }
        if matches!(selection.outcome, InboxWaitOutcome::Pending) {
            continue;
        }
        let node = current.branches.iter().find_map(|(id, branch)| {
                matches!(branch.suspension.as_ref(), Some(RunSuspension::Inbox { inbox, .. }) if inbox.occurrence_id == selection.occurrence_id)
                    .then(|| current.executions.get(id)).flatten()
            }).ok_or(InboxWaitSyncError::InvalidResponse)?;
        events.extend(logging::completion_events(
            NodeCompletion {
                reference: node.reference.clone(),
                outcome: requests::outcome(&selection.outcome)
                    .map_err(|_| InboxWaitSyncError::InvalidResponse)?,
            },
            None,
            None,
        )?);
    }
    if require_complete && !expected.is_empty() {
        return Err(InboxWaitSyncError::InvalidResponse.into());
    }
    Ok(events)
}
