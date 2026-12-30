//! Read-only local inspection. Recovery ownership belongs exclusively to control operations.
use super::*;
use crate::native_v2_observability::NativeV2Observability;
use crate::native_v2_portable_controller::availability::{
    ControllerAvailability, check_controller_with_timeout,
};
use crate::native_v2_cli::CliSubscriptionItem;
use openengine_cluster_protocol::{RunStatus, SubscriptionCloseReason};

enum Inspection {
    /// The run's controller answered: its status is current and streams follow it.
    Controller(Arc<PortableControllerTransport>, RunStatusResult),
    /// Retained history alone: a finished run, or one whose controller does not answer.
    Recorded(NativeV2Observability, RunStatusResult),
}

impl LocalCliBackend {
    /// Applies the retained-history reader's directory boundary, including native reparse
    /// checks. The returned handle keeps that directory open while its ledger is read.
    pub(super) fn recorded_storage(
        &self,
        id: &RunId,
    ) -> Result<(PortableControllerPaths, File), NativeV2CliError> {
        let (paths, directory) = self.recorded_directory(id)?;
        require_run_ledger(&paths, id)?;
        Ok((paths, directory))
    }

    pub(super) fn recorded_directory(
        &self,
        id: &RunId,
    ) -> Result<(PortableControllerPaths, File), NativeV2CliError> {
        let paths = PortableControllerPaths::new(self.run_storage(id)?);
        let directory =
            crate::execution::platform::open_directory(paths.storage()).map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    NativeV2CliError::RunNotFound {
                        run_id: id.as_str().to_owned(),
                    }
                } else {
                    local_io(error)
                }
            })?;
        Ok((paths, directory))
    }

    pub(super) fn report_runtime_failure(&self, id: &RunId) {
        // Validate and retain the same directory boundary as ledger inspection, but do not
        // require a readable ledger to report why the controller failed.
        let Ok((paths, _directory)) = self.recorded_directory(id) else {
            return;
        };
        if let Some(report) =
            crate::native_v2_portable_controller::process::read_runtime_failure(&paths)
        {
            use std::io::Write;
            let _ = writeln!(std::io::stderr(), "zeroshot: controller failure: {report}");
        }
    }

    // Control fast paths require a durable terminal, not a live runtime-failure projection.
    pub(super) async fn read_recorded_status(
        &self,
        params: RunStatusParams,
    ) -> Result<RunStatusResult, NativeV2CliError> {
        let (paths, _directory) = self.recorded_directory(&params.run_id)?;
        Ok(read_ledger(&paths, &params.run_id).await?.1)
    }

    async fn inspect_run(
        &self,
        id: &RunId,
        timeout: Duration,
    ) -> Result<Inspection, NativeV2CliError> {
        let deadline = Instant::now() + timeout;
        let (paths, _directory) = self.recorded_directory(id)?;
        let (observation, mut status) = match read_ledger(&paths, id).await {
            Ok(recorded) => recorded,
            // A controller that still answers reports what its ledger cannot, such as a runtime
            // failure it could not persist. Without such an answer the read error stands.
            Err(error) => {
                return match check_controller_with_timeout(
                    &paths,
                    id,
                    deadline.saturating_duration_since(Instant::now()),
                )
                .await
                {
                    ControllerAvailability::Responding(connection, current) => {
                        Ok(Inspection::Controller(connection, *current))
                    }
                    ControllerAvailability::Unavailable {
                        timed_out: true, ..
                    } => Err(controller_request_timeout(id, "status")),
                    _ => Err(error),
                };
            }
        };
        if !matches!(
            status.status,
            RunStatus::Finished { .. } | RunStatus::Suspended { .. }
        ) {
            match check_controller_with_timeout(
                &paths,
                id,
                deadline.saturating_duration_since(Instant::now()),
            )
            .await
            {
                ControllerAvailability::Responding(connection, current) => {
                    return Ok(Inspection::Controller(connection, *current));
                }
                ControllerAvailability::Embedded(controller)
                | ControllerAvailability::Unavailable {
                    observation: controller,
                    ..
                } => {
                    // The controller may have committed its terminal while the probe was in
                    // flight. Durable completion wins over an availability observation.
                    if let Ok(current) = observation.status(RunStatusParams::new(id.clone())).await
                    {
                        status = current;
                    }
                    if !matches!(
                        status.status,
                        RunStatus::Finished { .. } | RunStatus::Suspended { .. }
                    ) {
                        status.controller = Some(controller);
                    }
                }
            }
        }
        Ok(Inspection::Recorded(observation, status))
    }

    pub(super) async fn inspect_status(
        &self,
        params: RunStatusParams,
        timeout: Duration,
    ) -> Result<RunStatusResult, NativeV2CliError> {
        Ok(match self.inspect_run(&params.run_id, timeout).await? {
            Inspection::Controller(_, status) | Inspection::Recorded(_, status) => status,
        })
    }

    pub(super) async fn inspect_watch(
        &self,
        params: RunWatchParams,
    ) -> Result<ChannelSubscription<CliRunWatchEventNotification>, NativeV2CliError> {
        let (observation, status) = match self
            .inspect_run(&params.run_id, DEFAULT_READY_TIMEOUT)
            .await?
        {
            Inspection::Controller(transport, _) => {
                return controller_request(
                    &params.run_id.clone(),
                    "watch",
                    spawn_watch(transport, params).established(),
                )
                .await;
            }
            Inspection::Recorded(observation, status) => (observation, status),
        };
        let family = params.part_id.is_none().then(|| self.clone());
        let (_, mut replay) = observation.watch(params).await.map_err(local_error)?;
        Ok(ChannelSubscription::recorded(move |sender| async move {
            let result = async {
                while let Some(event) = replay
                    .recv_recorded(&status.at_cursor)
                    .await
                    .map_err(local_error)?
                {
                    if sender
                        .send(Ok(CliSubscriptionItem::Event(event.into())))
                        .await
                        .is_err()
                    {
                        return Ok(());
                    }
                }
                finish_recorded(&sender, &status, family.as_ref()).await
            }
            .await;
            if let Err(error) = result {
                let _ = sender.send(Err(error)).await;
            }
        }))
    }

    pub(super) async fn inspect_logs(
        &self,
        params: RunLogsParams,
    ) -> Result<ChannelSubscription<RunLogEventNotification>, NativeV2CliError> {
        let (observation, status) = match self
            .inspect_run(&params.run_id, DEFAULT_READY_TIMEOUT)
            .await?
        {
            Inspection::Controller(transport, _) => {
                return controller_request(
                    &params.run_id.clone(),
                    "logs",
                    spawn_logs(transport, params).established(),
                )
                .await;
            }
            Inspection::Recorded(observation, status) => (observation, status),
        };
        let finite = params.no_follow;
        let through = params
            .through_cursor
            .clone()
            .unwrap_or_else(|| status.at_cursor.clone());
        let family = params.part_id.is_none().then(|| self.clone());
        let (_, mut replay) = observation.logs(params).await.map_err(local_error)?;
        Ok(ChannelSubscription::recorded(move |sender| async move {
            let result = async {
                while let Some(event) = replay.recv_recorded(&through).await.map_err(local_error)? {
                    if sender
                        .send(Ok(CliSubscriptionItem::Event(event)))
                        .await
                        .is_err()
                    {
                        return Ok(());
                    }
                }
                if finite {
                    let _ = sender
                        .send(Ok(CliSubscriptionItem::Closed {
                            reason: openengine_cluster_protocol::SubscriptionCloseReason::Done,
                        }))
                        .await;
                    Ok(())
                } else {
                    finish_recorded(&sender, &status, family.as_ref()).await
                }
            }
            .await;
            if let Err(error) = result {
                let _ = sender.send(Err(error)).await;
            }
        }))
    }

    pub(super) async fn inspect_attach(
        &self,
        params: RunAttachParams,
    ) -> Result<ChannelSubscription<RunAttachEventNotification>, NativeV2CliError> {
        let (observation, status) = match self
            .inspect_run(&params.run_id, DEFAULT_READY_TIMEOUT)
            .await?
        {
            Inspection::Controller(transport, _) => {
                return controller_request(
                    &params.run_id.clone(),
                    "attach",
                    spawn_attach(transport, params).established(),
                )
                .await;
            }
            Inspection::Recorded(observation, status) => (observation, status),
        };
        if matches!(
            status.status,
            RunStatus::Finished { .. } | RunStatus::Suspended { .. }
        ) {
            return Err(local_message("execution is not active"));
        }
        let (_, mut replay) = observation
            .logs(RunLogsParams {
                no_follow: false,
                tail: None,
                through_cursor: None,
                part_id: None,
                run_id: params.run_id.clone(),
                from_cursor: None,
                execution: Some(params.execution.clone()),
            })
            .await
            .map_err(local_error)?;
        Ok(ChannelSubscription::recorded(move |sender| async move {
            let result = async {
                while let Some(log) = replay
                    .recv_recorded(&status.at_cursor)
                    .await
                    .map_err(local_error)?
                {
                    let event = RunAttachEventNotification {
                        subscription_id: log.subscription_id,
                        part_id: params.run_id.clone(),
                        run_id: params.run_id.clone(),
                        execution: params.execution.clone(),
                        event: openengine_cluster_protocol::AgentAttachEvent::Output {
                            text: openengine_cluster_protocol::BoundedAssistantOutput::new(
                                log.record.message.as_str(),
                            )
                            .map_err(local_error)?,
                        },
                    };
                    if sender
                        .send(Ok(CliSubscriptionItem::Event(event)))
                        .await
                        .is_err()
                    {
                        return Ok(());
                    }
                }
                finish_recorded(&sender, &status, None).await
            }
            .await;
            if let Err(error) = result {
                let _ = sender.send(Err(error)).await;
            }
        }))
    }

    /// Shared eligibility checks keep inspection's boolean and resume's diagnostic in agreement.
    pub(super) async fn recovery_workspace_refusal(
        &self,
        status: &RunStatusResult,
        document: &LocalRecoveryDocument,
        rewinding: bool,
    ) -> Result<Option<String>, NativeV2CliError> {
        let failed = matches!(
            status.status,
            openengine_cluster_protocol::RunStatus::Finished {
                terminal_result: TerminalResult::Failed { .. },
                ..
            }
        );
        let loss_observed = status.controller.as_ref().is_some_and(|observation| {
            observation.state == openengine_cluster_protocol::ControllerState::Lost
        });
        let suspended = match &status.status {
            openengine_cluster_protocol::RunStatus::Suspended { suspension, .. } => suspension
                .due_at()
                .is_none_or(|due| rewinding || crate::native_v2_runner::current_timestamp() >= due),
            _ => false,
        };
        let stopped_suspension = if matches!(
            &status.status,
            openengine_cluster_protocol::RunStatus::Finished {
                terminal_result: TerminalResult::Failed { reason, .. }, ..
            } if reason.as_str() == "force_stopped"
        ) {
            let ledger =
                SqliteRunLedger::open_read_only(self.existing_run_paths(&status.run_id)?.ledger())
                    .map_err(local_error)?;
            ledger
                .get(&status.run_id)
                .await
                .map_err(local_error)?
                .is_some_and(|run| run.snapshot.suspension.is_some())
        } else {
            false
        };
        if stopped_suspension {
            return Ok(Some("its suspension was force-stopped".to_owned()));
        }
        if !(failed || suspended || loss_observed) {
            use openengine_cluster_protocol::RunStatus;
            return Ok(Some(match &status.status {
                RunStatus::Admitted {} => "it has not started".to_owned(),
                RunStatus::Running { .. } => "it is still running".to_owned(),
                RunStatus::Stopping { .. } => "it is still stopping".to_owned(),
                RunStatus::Finished { .. } => "it succeeded".to_owned(),
                RunStatus::Suspended { suspension, .. } => match suspension.due_at() {
                    Some(due) => format!("its wait is due at {}", due.get()),
                    None => "it is not ready to continue".to_owned(),
                },
            }));
        }
        let workspace = document.workspace.display();
        match std::fs::metadata(&document.workspace) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => {
                return Ok(Some(format!(
                    "its workspace path {workspace} is not a folder"
                )));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let hint = if document
                    .submission
                    .workspace
                    .as_ref()
                    .is_some_and(|workspace| workspace.is_in_place())
                {
                    "; make the original folder available at that path, then resume with its current contents; in-place runs never snapshot or restore the folder".to_owned()
                } else if matches!(status.status, RunStatus::Suspended { .. }) {
                    "; restore the original workspace at that path before resuming".to_owned()
                } else if document.workspace_checkpoints_enabled() {
                    let restart = if document.pending_restore.is_none() {
                        format!(
                            "; alternatively, make the original folder available at that path, then run `zeroshot resume {} --restart` to restart at the original graph entry and keep the current files",
                            status.run_id.as_str()
                        )
                    } else {
                        String::new()
                    };
                    format!(
                        "; to restore a checkpoint, \
                     create a new empty folder at that path, then run `zeroshot resume {} \
                     --from-checkpoint CHECKPOINT_ID --discard-workspace-changes`{restart}",
                        status.run_id.as_str()
                    )
                } else {
                    String::new()
                };
                return Ok(Some(format!(
                    "its workspace folder {workspace} no longer exists{hint}"
                )));
            }
            Err(error) => {
                return Ok(Some(format!(
                    "its workspace folder {workspace} could not be accessed: {error}"
                )));
            }
        }
        self.recovery_workspace_claim_refusal(&status.run_id)
    }

    /// Explicit controls may recover a confirmed dead controller. Inspection never calls this.
    pub(super) async fn confirm_loss_for_resume(&self, id: &RunId) -> Result<(), NativeV2CliError> {
        let status = self
            .read_recorded_status(RunStatusParams::new(id.clone()))
            .await;
        if status.is_ok_and(|status| {
            matches!(
                status.status,
                RunStatus::Finished { .. } | RunStatus::Suspended { .. }
            )
        }) {
            // The end is durable moments before its controller exits and frees the workspace
            // lease that a successor needs.
            let lease = self.existing_run_paths(id)?.lease();
            let deadline = Instant::now() + self.ready_timeout;
            while Instant::now() < deadline
                && ControllerLease::probe(&lease).is_ok_and(|probe| probe.held)
            {
                sleep(CONTROLLER_HANDOFF_RETRY_DELAY).await;
            }
            return Ok(());
        }
        let paths = self.existing_run_paths(id)?;
        match check_controller_with_timeout(&paths, id, DEFAULT_READY_TIMEOUT).await {
            ControllerAvailability::Responding(_, status) => {
                let reason = match status.status {
                    RunStatus::Admitted {} => "it has not started",
                    RunStatus::Running { .. } => "it is still running",
                    RunStatus::Stopping { .. } => "it is still stopping",
                    _ => "its controller has not durably settled",
                };
                return Err(NativeV2CliError::Usage(format!(
                    "run cannot be resumed: {reason}"
                )));
            }
            ControllerAvailability::Unavailable {
                observation: observed,
                ..
            } if observed.state == openengine_cluster_protocol::ControllerState::Lost => {
                // Recovery acquires and verifies the existing lease before any ledger write.
                let controller = PortableRunController::confirm_loss(paths, id.clone())
                    .await
                    .map_err(local_error)?;
                drop(controller);
                return Ok(());
            }
            _ => {}
        }
        Err(local_message(format!(
            "controller availability is unknown; run {} is still owned or unreachable",
            id.as_str()
        )))
    }
}

fn require_run_ledger(paths: &PortableControllerPaths, id: &RunId) -> Result<(), NativeV2CliError> {
    if require_existing_ledger(&paths.ledger()).map_err(local_io)? {
        Ok(())
    } else {
        Err(NativeV2CliError::RunNotFound {
            run_id: id.as_str().to_owned(),
        })
    }
}

/// Opens the retained ledger without a controller, a schema change or a write.
async fn read_ledger(
    paths: &PortableControllerPaths,
    id: &RunId,
) -> Result<(NativeV2Observability, RunStatusResult), NativeV2CliError> {
    require_run_ledger(paths, id)?;
    let ledger = Arc::new(SqliteRunLedger::open_read_only(paths.ledger()).map_err(local_error)?);
    let observation = NativeV2Observability::new(ledger);
    let status = observation
        .status(RunStatusParams::new(id.clone()))
        .await
        .map_err(local_error)?;
    Ok((observation, status))
}

async fn finish_recorded<E>(
    sender: &tokio::sync::mpsc::Sender<Result<CliSubscriptionItem<E>, NativeV2CliError>>,
    status: &RunStatusResult,
    family: Option<&LocalCliBackend>,
) -> Result<(), NativeV2CliError> {
    if !matches!(
        status.status,
        RunStatus::Finished { .. } | RunStatus::Suspended { .. }
    ) {
        // A lost controller can leave a nonterminal last record. After an
        // accepted handoff that record is the end of this physical ledger.
        match family {
            Some(backend)
                if backend
                    .next_stream_part(&status.run_id, false)
                    .await?
                    .is_some() => {}
            _ => return Err(controller_unavailable(status)),
        }
    }
    let _ = sender
        .send(Ok(CliSubscriptionItem::Closed {
            reason: SubscriptionCloseReason::Done,
        }))
        .await;
    Ok(())
}

pub(super) fn controller_unavailable(status: &RunStatusResult) -> NativeV2CliError {
    let state = match status.controller.as_ref().map(|value| value.state) {
        Some(openengine_cluster_protocol::ControllerState::Lost) => "lost",
        _ => "unknown or unreachable",
    };
    local_message(format!(
        "controller is {state}; recorded state is unchanged. Use `zeroshot resume RUN_ID` or `zeroshot force-stop RUN_ID` with the original submission ID"
    ))
}

#[cfg(test)]
#[path = "inspection/tests.rs"]
mod tests;
