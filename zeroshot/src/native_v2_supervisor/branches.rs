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
        if crate::native_v2_request::inbox::active_holds(&snapshot)
            .iter()
            .any(|hold| hold.warm_until > (self.wall_clock)())
        {
            return Ok(false);
        }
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

    pub(crate) fn notify_branch_changed(&self) {
        self.branch_changed.notify_one();
    }

    pub(crate) async fn branch_answer_turn(&self) -> tokio::sync::OwnedMutexGuard<AdmittedAnswers> {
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
                voided_wait: None,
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
        let boundary = reduction.boundary.as_ref();
        let group = boundary.filter(|b| b.attempt == 0);
        // Park a single question just like a branch so the live answer path can settle
        // its execution under the same turn as automatic suspension.
        let question = if self.request_grace.is_zero() && !self.registered {
            group
        } else {
            boundary
        };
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
                crate::native_v2_request::ASK_WORKER_REF
                    | crate::native_v2_wait::WAIT_WORKER_REF
                    | crate::native_v2_request::inbox::INBOX_WORKER_REF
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
                self.execute_request(program, &dispatch, (artifacts, question))
                    .await?;
            } else if dispatch.worker.as_str() == crate::native_v2_request::inbox::INBOX_WORKER_REF
            {
                self.execute_inbox(program, &dispatch, boundary).await?;
            } else {
                self.execute_wait(&dispatch, group).await?;
            }
        }
        self.dispatch(program, workers, active).await?;
        Ok(had_dispatches)
    }

    pub(super) async fn release_when_idle(&self) -> bool {
        if self.registered {
            return true;
        }
        match &self.request_inbox {
            Some(storage) => storage.release_when_idle(&self.run_id).await,
            None => false,
        }
    }

    pub(super) async fn await_branches(
        &self,
        snapshot: &RunSnapshot,
        active: &mut ActiveDispatches,
        mut turn: tokio::sync::MutexGuard<'_, AdmittedAnswers>,
    ) -> Result<(), NativeV2SupervisorError> {
        if self.sync_inbox_frontier(snapshot, true).await? {
            return Ok(());
        }
        let now = if self.registered
            && snapshot
                .branches
                .values()
                .any(|b| matches!(b.suspension, Some(RunSuspension::Wait { .. })))
        {
            let Some(now) = self.timer_time().await? else {
                return Ok(());
            };
            now
        } else {
            (self.wall_clock)()
        };
        let ParkedBranches {
            timer,
            request,
            keep_in_place,
            sleep,
        } = ParkedBranches::collect(snapshot, self.wait_threshold, self.request_grace, now)?;
        if let Some((due, _, id)) = timer
            && due <= now
        {
            return self.complete_wait(&snapshot.executions[id].reference).await;
        }
        // The host serializes expiry with answer admission. An accepted reply can still
        // need redelivery after file I/O fails. A voided branch no longer owns a hold.
        turn.retain(|id| crate::native_v2_request::selected(snapshot, Some(id)).is_ok());
        if turn.is_empty()
            && active.is_quiescent(snapshot)
            && (!keep_in_place || snapshot.suspend_requested || self.release_when_idle().await)
        {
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
    keep_in_place: bool,
    sleep: Duration,
}

impl<'a> ParkedBranches<'a> {
    fn collect(
        snapshot: &'a RunSnapshot,
        threshold: Option<Duration>,
        request_grace: Duration,
        now: UnixTimestampMillis,
    ) -> Result<Self, NativeV2SupervisorError> {
        let mut timer = None;
        let mut request = None;
        let mut keep_in_place = false;
        let mut sleep = Duration::from_secs(60);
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
                    keep_in_place |= threshold.is_none_or(|threshold| duration < threshold);
                    sleep = sleep.min(Duration::from_millis(
                        wait.due_at.get().saturating_sub(now.get()),
                    ));
                    if timer.is_none_or(|(due, _, _)| wait.due_at < due) {
                        timer = Some((wait.due_at, hold, id));
                    }
                }
                RunSuspension::Request {
                    created_at,
                    request: question,
                    ..
                } => {
                    request.get_or_insert(hold);
                    // The issue time survives sibling work and restores. At the deadline
                    // an idle run can suspend even if the host has not scanned it yet.
                    let age = Duration::from_millis(now.get().saturating_sub(created_at.get()));
                    let until_due =
                        Duration::from_millis(question.expires_at.get().saturating_sub(now.get()));
                    let remaining = request_grace.saturating_sub(age).min(until_due);
                    if !remaining.is_zero() {
                        keep_in_place = true;
                        sleep = sleep.min(remaining);
                    }
                }
                RunSuspension::Inbox { inbox, .. } => {
                    request.get_or_insert(hold);
                    let remaining =
                        Duration::from_millis(inbox.warm_until.get().saturating_sub(now.get()));
                    keep_in_place |= !remaining.is_zero();
                    sleep = sleep.min(Duration::from_secs(1));
                    if !remaining.is_zero() {
                        sleep = sleep.min(remaining);
                    }
                }
                RunSuspension::Command { .. } => return Err(NativeV2SupervisorError::InvalidState),
            }
        }
        Ok(Self {
            timer,
            request,
            keep_in_place,
            sleep,
        })
    }
}
