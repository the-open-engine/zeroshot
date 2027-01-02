use super::*;

mod resolution;
mod start;

impl NativeV2Supervisor {
    pub(super) async fn dispatch(
        &self,
        program: &RunProgram,
        dispatches: Vec<Dispatch>,
        active: &mut ActiveDispatches,
    ) -> Result<bool, NativeV2SupervisorError> {
        if self.force_requested.load(Ordering::Acquire) {
            return Ok(false);
        }
        if dispatches.is_empty() {
            return Ok(true);
        }
        if !self.record_dispatches(&dispatches).await? {
            return Ok(false);
        }
        for dispatch in dispatches {
            self.start_dispatch(program, dispatch, active).await?;
        }
        Ok(true)
    }

    pub(super) async fn record_dispatches(
        &self,
        dispatches: &[Dispatch],
    ) -> Result<bool, NativeV2SupervisorError> {
        let events = dispatches
            .iter()
            .map(|dispatch| RunEvent::NodeStarted {
                reference: dispatch.reference.clone(),
                occurrence: dispatch.occurrence.clone(),
                attempt: dispatch.attempt,
                input: dispatch.input.clone(),
            })
            .collect();
        self.append_dispatch_events(events).await
    }

    pub(super) async fn append_dispatch_events(
        &self,
        events: Vec<RunEvent>,
    ) -> Result<bool, NativeV2SupervisorError> {
        if let Err(error) = self.ledger.append(&self.run_id, events).await {
            if let Ok(snapshot) = self.snapshot().await
                && (snapshot.force_stop_requested || snapshot.terminal.is_some())
            {
                return Ok(false);
            }
            return Err(error.into());
        }
        Ok(true)
    }

    pub(super) async fn start_dispatch(
        &self,
        program: &RunProgram,
        dispatch: Dispatch,
        active: &mut ActiveDispatches,
    ) -> Result<(), NativeV2SupervisorError> {
        let binding = program
            .admitted
            .runtime
            .nodes()
            .get(&dispatch.reference.node)
            .cloned()
            .ok_or(NativeV2SupervisorError::InvalidState)?;
        let instructions = program
            .instructions
            .get(&dispatch.reference.node)
            .cloned()
            .ok_or(NativeV2SupervisorError::InvalidState)?;
        let timeout = *program
            .timeouts
            .get(&dispatch.reference.node)
            .ok_or(NativeV2SupervisorError::InvalidState)?;
        let invocation = NodeInvocation {
            reference: dispatch.reference,
            worker: dispatch.worker,
            instructions,
            input: dispatch.input,
            binding,
        };
        let (cancel, receiver) = oneshot::channel();
        active
            .cancellations
            .insert(invocation.reference.execution, cancel);
        let pending = start::PendingNode {
            invocation,
            dispatch: crate::native_v2_runner::NodeDispatchMetadata {
                attempt: dispatch.attempt.get(),
                iteration: dispatch.iteration,
            },
        };
        active
            .tasks
            .spawn(self.clone().run_pending_node(pending, timeout, receiver));
        Ok(())
    }

    pub(super) async fn register_live(
        &self,
        reference: &ExecutionRef,
        handle: &mut NodeHandle,
    ) -> Result<Option<Box<dyn LiveOutputRegistration>>, LiveOutputUnavailable> {
        let Some(registrar) = &self.live_output else {
            return Ok(None);
        };
        let source = handle.live_output_source().ok_or(LiveOutputUnavailable)?;
        registrar.register(reference, source).await.map(Some)
    }

    pub(super) async fn cancel_voids(
        &self,
        program: &RunProgram,
        voids: Vec<(ExecutionId, ExecutionVoidReason)>,
        active: &mut ActiveDispatches,
    ) -> Result<(), NativeV2SupervisorError> {
        let snapshot = self.snapshot().await?;
        let (parked, voids): (Vec<_>, Vec<_>) = voids.into_iter().partition(|(id, _)| {
            snapshot
                .branches
                .get(id)
                .is_some_and(|branch| branch.suspension.is_some())
        });
        for (id, reason) in parked {
            let reference = snapshot.executions[&id].reference.clone();
            self.ledger
                .append(
                    &self.run_id,
                    vec![RunEvent::ExecutionVoided { reference, reason }],
                )
                .await?;
            self.abandon_handoff(program, &snapshot.executions[&id])
                .await?;
        }
        // Retire parked waits before cancellation cleanup can block. A receipt can
        // change the frontier again, so acknowledge every resulting cut first.
        if snapshot.inbox_frontier_cut.is_some() {
            while self.publish_inbox_frontier().await? {}
        }
        let targets = voids
            .into_iter()
            .map(|(execution, reason)| {
                active.pending_voids.insert(execution, reason);
                let cancel = active
                    .cancellations
                    .remove(&execution)
                    .ok_or(NativeV2SupervisorError::InvalidState)?;
                let _ = cancel.send(ExecutionInterrupt::Void);
                Ok(execution)
            })
            .collect::<Result<BTreeSet<_>, NativeV2SupervisorError>>()?;
        while targets
            .iter()
            .any(|execution| active.pending_voids.contains_key(execution))
        {
            let finished = Self::next_finished(active).await?;
            self.settle(finished, &mut active.pending_voids).await?;
        }
        Ok(())
    }

    pub(super) async fn settle(
        &self,
        finished: FinishedDispatch,
        pending_voids: &mut BTreeMap<ExecutionId, ExecutionVoidReason>,
    ) -> Result<(), NativeV2SupervisorError> {
        self.require_finished_cleanup(&finished).await?;
        let snapshot = self.snapshot().await?;
        let has_detail = matches!(
            &finished.result,
            DispatchResult::Completed(Err(error)) if !matches!(error, NodeRunnerError::Driver)
        );
        if let Some(reason) = pending_voids.remove(&finished.execution) {
            let mut events = finished.failure_log()?.into_iter().collect::<Vec<_>>();
            events.push(RunEvent::ExecutionVoided {
                reference: finished.reference,
                reason,
            });
            super::logging::clear_recorded_diagnostics(&mut events, &snapshot, has_detail);
            self.ledger.append(&self.run_id, events).await?;
            return Ok(());
        }
        let force = self.force_requested.load(Ordering::Acquire) || snapshot.force_stop_requested;
        let mut events = finished.completion_events(force)?;
        super::logging::clear_recorded_diagnostics(&mut events, &snapshot, has_detail);
        self.ledger.append(&self.run_id, events).await?;
        Ok(())
    }

    pub(super) async fn append_terminal(
        &self,
        terminal: TerminalResult,
    ) -> Result<TerminalResult, NativeV2SupervisorError> {
        let appended = self
            .ledger
            .append(&self.run_id, vec![RunEvent::Terminal { result: terminal }])
            .await?;
        appended
            .snapshot
            .terminal
            .ok_or(NativeV2SupervisorError::InvalidState)
    }

    async fn stop_runtime_tasks(
        &self,
        tasks: &mut JoinSet<FinishedDispatch>,
    ) -> Result<Vec<RunEvent>, NativeV2SupervisorError> {
        self.resolution_stop.send_replace(true);
        self.runner.close_run(&self.run_id).await;
        self.drain_terminalizing_tasks(tasks).await
    }

    pub(super) async fn terminalize_force(
        &self,
        tasks: &mut JoinSet<FinishedDispatch>,
    ) -> Result<TerminalResult, NativeV2SupervisorError> {
        let logs = self.stop_runtime_tasks(tasks).await?;
        let result = async {
            let snapshot = self.snapshot().await?;
            if let Some(terminal) = snapshot.terminal {
                return Ok(terminal);
            }
            self.cleanup_runtime(RunRuntimeExit::ForceStopped).await?;
            let mut events = logs.clone();
            events.extend(super::logging::terminal_failure_events(
                &snapshot,
                "force_stopped",
                WorkerOutcome::stopped(),
            )?);
            let appended = self.ledger.append(&self.run_id, events).await?;
            appended
                .snapshot
                .terminal
                .ok_or(NativeV2SupervisorError::InvalidState)
        }
        .await;
        self.preserve_terminalization_logs(logs, result).await
    }

    pub(super) async fn terminalize_lost(
        &self,
        tasks: &mut JoinSet<FinishedDispatch>,
    ) -> Result<TerminalResult, NativeV2SupervisorError> {
        let logs = self.stop_runtime_tasks(tasks).await?;
        let result = async {
            self.cleanup_runtime(RunRuntimeExit::RuntimeLost).await?;
            self.append_runtime_failure("runtime_lost", logs.clone())
                .await
        }
        .await;
        self.preserve_terminalization_logs(logs, result).await
    }

    pub(super) async fn terminalize_input_failure(
        &self,
        tasks: &mut JoinSet<FinishedDispatch>,
        cause: &str,
    ) -> Result<TerminalResult, NativeV2SupervisorError> {
        // Preserve the deterministic cause before cancellation or cleanup adds other failures.
        self.record_failure_logs(vec![super::logging::runtime_failure_log(cause)?])
            .await;
        let logs = self.stop_runtime_tasks(tasks).await?;
        let result = async {
            self.cleanup_runtime(RunRuntimeExit::Failed).await?;
            self.append_runtime_failure("runtime_failed", logs.clone())
                .await
        }
        .await;
        self.preserve_terminalization_logs(logs, result).await
    }

    pub(super) async fn append_runtime_failure(
        &self,
        reason: &str,
        mut events: Vec<RunEvent>,
    ) -> Result<TerminalResult, NativeV2SupervisorError> {
        let snapshot = self.snapshot().await?;
        if let Some(terminal) = snapshot.terminal {
            return Ok(terminal);
        }
        if !snapshot.force_stop_requested
            && !self.force_requested.load(Ordering::Acquire)
            && let (Some(store), Some(state)) = (&self.checkpoints, snapshot.delivery_checkpoint()?)
        {
            store.retain_delivery_state(&state).await?;
        }
        events.extend(super::logging::terminal_failure_events(
            &snapshot,
            reason,
            WorkerOutcome::declared_failure(WorkerErrorCode::Crash),
        )?);
        let appended = self.ledger.append(&self.run_id, events).await?;
        appended
            .snapshot
            .terminal
            .ok_or(NativeV2SupervisorError::InvalidState)
    }
}
