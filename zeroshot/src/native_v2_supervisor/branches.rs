use super::*;
use crate::full_v1_reducer::{BranchCheckpoint, ExecutionBoundary};
use openengine_cluster_protocol::{RunSuspension, UnixTimestampMillis};

impl NativeV2Supervisor {
    /// A controller recovering a committed file publication owns no workers. Publish the
    /// recovered request, then suspend only if the actual frontier can stop here.
    pub(crate) async fn recover_branch_publication(
        &self,
        stored: &StoredRun,
    ) -> Result<bool, NativeV2SupervisorError> {
        let pending = stored
            .snapshot
            .pending_request
            .clone()
            .ok_or(NativeV2SupervisorError::InvalidState)?;
        self.publish_pending_request(pending).await?;
        let snapshot = self.snapshot().await?;
        let Some(hold) = Self::parked_frontier(&stored.admitted, &snapshot)? else {
            return Ok(false);
        };
        self.suspend_recovered_branch(hold).await
    }

    /// A cleanly parked frontier has no unconfirmed publication, work, or join decision.
    pub(crate) fn parked_frontier<'a>(
        admitted: &AdmittedRun,
        snapshot: &'a RunSnapshot,
    ) -> Result<Option<&'a RunSuspension>, NativeV2SupervisorError> {
        if snapshot.phase != RunPhase::Running
            || snapshot.force_stop_requested
            || snapshot.primary_graph.is_some()
            || snapshot.pending_request.is_some()
            || snapshot.active_executions().next().is_some()
        {
            return Ok(None);
        }
        let Some(hold) = snapshot
            .branches
            .values()
            .filter_map(|branch| branch.suspension.as_ref())
            .min_by_key(|hold| (hold.due_at().is_none(), hold.due_at()))
        else {
            return Ok(None);
        };
        let reduction = reduce(admitted, snapshot)?;
        let runnable = reduction.terminal.is_some()
            || reduction.decisions.iter().any(|decision| {
                matches!(
                    decision,
                    Decision::Dispatch { .. } | Decision::VoidLoser { .. }
                )
            });
        Ok((!runnable).then_some(hold))
    }

    pub(crate) async fn suspend_recovered_branch(
        &self,
        hold: &RunSuspension,
    ) -> Result<bool, NativeV2SupervisorError> {
        match self.suspend_at(hold.clone()).await {
            Err(NativeV2SupervisorError::Suspended) => Ok(true),
            Ok(()) => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn replace_file_inputs(&self, roots: Vec<std::path::PathBuf>) {
        self.runner.replace_file_inputs(roots);
    }

    pub(crate) async fn wait_started(&self) {
        let mut started = self.run_started.subscribe();
        let _ = started.wait_for(|ready| *ready).await;
    }

    pub(crate) async fn branch_answer_turn(&self) -> tokio::sync::OwnedMutexGuard<()> {
        self.branch_turn.clone().lock_owned().await
    }

    /// The caller holds the branch turn from input admission through durable settlement.
    pub(crate) async fn answer_branch(
        &self,
        snapshot: &RunSnapshot,
        resolution: &openengine_cluster_protocol::RequestResolution,
    ) -> Result<(), String> {
        let hold = crate::native_v2_request::selected(snapshot, resolution.request_id())?;
        let events = branch_answer_events(snapshot, hold, resolution)?;
        self.ledger
            .append(&self.run_id, events)
            .await
            .map_err(|e| e.to_string())?;
        self.branch_changed.notify_one();
        Ok(())
    }

    pub(super) async fn park_branch(
        &self,
        execution: ExecutionId,
        boundary: ExecutionBoundary,
        suspension: RunSuspension,
    ) -> Result<(), NativeV2SupervisorError> {
        let mut events: Vec<_> = super::publication::request_vector(&self.run_id, &suspension)
            .into_iter()
            .collect();
        events.push(RunEvent::BranchParked {
            execution,
            checkpoint: Box::new(BranchCheckpoint {
                received_files: false,
                boundary,
                suspension: Some(suspension),
            }),
        });
        self.ledger.append(&self.run_id, events).await?;
        Ok(())
    }

    /// Batch consecutive worker starts in reducer order. Builtins publish their own start
    /// and hold before the next batch, preserving the history prefix seen by replay.
    pub(super) async fn dispatch_frontier(
        &self,
        program: &RunProgram,
        reduction: crate::full_v1_reducer::Reduction,
        active: &mut ActiveDispatches,
    ) -> Result<bool, NativeV2SupervisorError> {
        let boundary = reduction.boundary.as_ref().filter(|b| b.attempt == 0);
        let mut paths = BTreeMap::new();
        let mut dispatches = dispatch_decisions(&self.run_id, reduction.decisions, &mut paths);
        for dispatch in &mut dispatches {
            dispatch.reference.public_run_id = program.admitted.public_run_id.clone();
        }
        let had_dispatches = !dispatches.is_empty();
        let mut workers = Vec::new();
        for dispatch in dispatches {
            if !matches!(
                dispatch.worker.as_str(),
                crate::native_v2_request::ASK_WORKER_REF | crate::native_v2_wait::WAIT_WORKER_REF
            ) {
                workers.push(dispatch);
                continue;
            }
            if !self
                .dispatch(program, std::mem::take(&mut workers), active)
                .await?
            {
                return Ok(true);
            }
            if dispatch.worker.as_str() == crate::native_v2_request::ASK_WORKER_REF {
                let artifacts = paths
                    .remove(&dispatch.reference.execution)
                    .unwrap_or_default();
                self.execute_request(program, &dispatch, (artifacts, boundary))
                    .await?;
            } else {
                self.execute_wait(&dispatch, boundary).await?;
            }
        }
        self.dispatch(program, workers, active).await?;
        Ok(had_dispatches)
    }

    pub(super) async fn await_branches(
        &self,
        snapshot: &RunSnapshot,
        active: &mut ActiveDispatches,
        turn: tokio::sync::MutexGuard<'_, ()>,
    ) -> Result<(), NativeV2SupervisorError> {
        let now = (self.wall_clock)();
        let ParkedBranches {
            timer,
            request,
            keep_timer,
        } = ParkedBranches::collect(snapshot, self.wait_threshold)?;
        if let Some((due, _, id)) = timer
            && due <= now
        {
            return self.complete_wait(&snapshot.executions[id].reference).await;
        }
        if active.is_quiescent(snapshot) && (!keep_timer || snapshot.suspend_requested) {
            let hold = timer
                .map(|(_, hold, _)| hold)
                .or(request)
                .ok_or(NativeV2SupervisorError::InvalidState)?;
            if let Some(store) = &self.checkpoints {
                self.capture_conversations(store.as_ref()).await?;
            }
            return self.suspend_at(hold.clone()).await;
        }
        drop(turn);
        let sleep = Duration::from_millis(timer.map_or(60_000, |(due, _, _)| {
            due.get().saturating_sub(now.get()).min(60_000)
        }));
        self.wait_for_branch_change(active, snapshot.suspend_requested, sleep)
            .await
    }

    async fn wait_for_branch_change(
        &self,
        active: &mut ActiveDispatches,
        suspend_requested: bool,
        sleep: Duration,
    ) -> Result<(), NativeV2SupervisorError> {
        let mut suspend = self.suspend_signal.subscribe();
        let mut stop = self.resolution_stop.subscribe();
        if *stop.borrow() || (*suspend.borrow() && !suspend_requested) {
            return Ok(());
        }
        tokio::select! {
            finished = Self::next_finished(active), if !active.tasks.is_empty() => {
                self.settle(finished?, &mut active.pending_voids).await?;
            }
            _ = self.branch_changed.notified() => {},
            _ = tokio::time::sleep(sleep) => {},
            _ = suspend.changed() => {},
            _ = stop.changed() => {},
        }
        Ok(())
    }
}

pub(crate) fn branch_answer_events(
    snapshot: &RunSnapshot,
    hold: &RunSuspension,
    resolution: &openengine_cluster_protocol::RequestResolution,
) -> Result<Vec<RunEvent>, String> {
    use crate::native_v2_request::RequestOutcome;
    let node = crate::native_v2_request::pending_execution(snapshot, hold)
        .ok_or("request is no longer pending")?;
    let RunSuspension::Request { request, .. } = hold else {
        return Err("request is no longer pending".into());
    };
    let mut events =
        crate::native_v2_request::acceptance_events(&snapshot.run_id, request, resolution)
            .map_err(|error| error.to_string())?;
    events.extend(
        logging::completion_events(
            NodeCompletion {
                reference: node.reference.clone(),
                outcome: resolution.outcome(),
            },
            None,
            None,
        )
        .map_err(|error| error.to_string())?,
    );
    Ok(events)
}

/// The earliest timer represents a suspended group to the host. A short timer keeps
/// the controller in place even when another branch is waiting for a person.
struct ParkedBranches<'a> {
    timer: Option<(UnixTimestampMillis, &'a RunSuspension, &'a ExecutionId)>,
    request: Option<&'a RunSuspension>,
    keep_timer: bool,
}

impl<'a> ParkedBranches<'a> {
    fn collect(
        snapshot: &'a RunSnapshot,
        threshold: Option<Duration>,
    ) -> Result<Self, NativeV2SupervisorError> {
        let mut timer = None;
        let mut request = None;
        let mut keep_timer = false;
        for (id, branch) in &snapshot.branches {
            let Some(hold) = &branch.suspension else {
                continue;
            };
            match hold {
                RunSuspension::Wait {
                    wait, created_at, ..
                } => {
                    let duration =
                        Duration::from_millis(wait.due_at.get().saturating_sub(created_at.get()));
                    keep_timer |= threshold.is_none_or(|threshold| duration < threshold);
                    if timer.is_none_or(|(due, _, _)| wait.due_at < due) {
                        timer = Some((wait.due_at, hold, id));
                    }
                }
                RunSuspension::Request { .. } => {
                    request.get_or_insert(hold);
                }
                RunSuspension::Command { .. } => return Err(NativeV2SupervisorError::InvalidState),
            }
        }
        Ok(Self {
            timer,
            request,
            keep_timer,
        })
    }
}
