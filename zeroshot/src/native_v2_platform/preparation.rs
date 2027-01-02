//! A preparation task owns acceptance, cancellation and cleanup until graph handoff.
use std::panic::AssertUnwindSafe;
use std::time::Duration;

use futures_util::FutureExt;

use super::*;
use crate::native_v2_supervisor::checkpoints::CheckpointRestoreSelection;
use crate::v2_run_ledger::{SafeLogLine, SafeLogStream};

const PREPARATION_TIMEOUT: Duration = Duration::from_secs(30 * 60);

pub(super) struct PreparationStart {
    pub stored: StoredRun,
    pub secrets: RunSecretEnvelope,
    pub controller_claim: Arc<dyn ExclusiveControllerClaim>,
    pub resume: Option<ResumePreparation>,
}

pub(super) struct ResumePreparation {
    pub restore_workspace: bool,
    pub history_through: Option<openengine_cluster_protocol::Cursor>,
    pub source_run_id: RunId,
    pub request_resolution: Option<openengine_cluster_protocol::RequestResolution>,
    pub selection: CheckpointRestoreSelection,
}

pub(super) struct WakePreparation {
    pub continuing: bool,
    pub cancellation: watch::Receiver<bool>,
    pub deadline: tokio::time::Instant,
}

pub(super) struct PreparationTask {
    cancellation: watch::Sender<bool>,
    finished: watch::Sender<bool>,
    failure: Mutex<Option<PreparationFailure>>,
    cleanup_turn: Mutex<()>,
    // Retained after failed cleanup; replay or force can retry without releasing the run lease.
    controller_claim: Arc<dyn ExclusiveControllerClaim>,
}

#[derive(Clone, Copy)]
pub(super) struct PreparationFailure {
    reason: &'static str,
    exit: RunRuntimeExit,
}

impl PreparationFailure {
    pub(super) fn during_handoff(cancelled: bool, error: &NativeV2PlatformError) -> Self {
        match error {
            _ if cancelled => Self::cancelled(),
            NativeV2PlatformError::PreparationTimeout => {
                Self::unavailable("environment_preparation_timeout")
            }
            _ => Self::unavailable("runtime_unavailable"),
        }
    }

    fn unavailable(reason: &'static str) -> Self {
        Self {
            reason,
            exit: RunRuntimeExit::RuntimeLost,
        }
    }

    fn cancelled() -> Self {
        Self {
            reason: "force_stopped",
            exit: RunRuntimeExit::ForceStopped,
        }
    }
}

impl PreparationTask {
    pub(super) fn is_finished(&self) -> bool {
        *self.finished.borrow()
    }

    pub(super) async fn wait(&self) {
        let mut finished = self.finished.subscribe();
        let _ = finished.wait_for(|value| *value).await;
    }
}

struct LedgerPreparationProgress {
    ledger: Arc<dyn RunLedger>,
    run_id: RunId,
}

#[async_trait]
impl PreparationProgress for LedgerPreparationProgress {
    async fn log(&self, line: &str) -> Result<(), CapsuleAllocationUnavailable> {
        let timestamp = crate::native_v2_runner::current_timestamp();
        let line = SafeLogLine::new(line).map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        self.ledger
            .append(
                &self.run_id,
                vec![RunEvent::SafeLog {
                    diagnostic: None,
                    execution: None,
                    timestamp,
                    stream: SafeLogStream::System,
                    line,
                }],
            )
            .await
            .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        Ok(())
    }
}

impl NativeV2PlatformController {
    pub(super) async fn cleanup_allocated_start(
        &self,
        run_id: &RunId,
        cleanup: Arc<dyn CapsuleCleanup>,
        failure: PreparationFailure,
    ) -> Result<(), NativeV2PlatformError> {
        // Runtime-loss cleanup preserves the restored workspace and its recovery lineage.
        cleanup
            .destroy_or_confirm_absent(failure.exit)
            .await
            .map_err(|_| NativeV2SupervisorError::RuntimeCleanup(RuntimeCleanupUnavailable))?;
        if failure.reason == "force_stopped" {
            self.ledger.request_force_stop(run_id).await?;
        }
        self.append_unavailable(run_id, failure.reason).await
    }

    pub(super) async fn start_preparation(
        &self,
        start: PreparationStart,
    ) -> Result<(), NativeV2PlatformError> {
        let run_id = start.stored.snapshot.run_id.clone();
        let task = Arc::new(PreparationTask {
            cancellation: watch::channel(false).0,
            finished: watch::channel(false).0,
            failure: Mutex::new(None),
            cleanup_turn: Mutex::new(()),
            controller_claim: start.controller_claim.clone(),
        });
        self.runtimes
            .lock()
            .await
            .insert(run_id.clone(), RuntimeSlot::Preparing(task.clone()));
        let wait_for_reservation = start.resume.is_some();
        let (reserved, reservation) = tokio::sync::oneshot::channel();
        let controller = self.clone();
        tokio::spawn(async move {
            let result = AssertUnwindSafe(controller.prepare_run(start, &task, reserved))
                .catch_unwind()
                .await
                .unwrap_or_else(|_| Err(PreparationFailure::unavailable("runtime_unavailable")));
            controller.registered.remove(&run_id);
            if let Err(failure) = result {
                *task.failure.lock().await = Some(failure);
                let cleanup =
                    AssertUnwindSafe(controller.retry_preparation_cleanup(&run_id, &task, false))
                        .catch_unwind()
                        .await;
                if !matches!(cleanup, Ok(Ok(()))) {
                    controller.observability.runtime_failed(&run_id);
                }
            }
            task.finished.send_replace(true);
        });
        if wait_for_reservation {
            reservation
                .await
                .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        }
        Ok(())
    }

    async fn prepare_run(
        &self,
        mut start: PreparationStart,
        task: &PreparationTask,
        reserved: tokio::sync::oneshot::Sender<()>,
    ) -> Result<(), PreparationFailure> {
        let mut cancellation = task.cancellation.subscribe();
        let deadline = tokio::time::Instant::now() + PREPARATION_TIMEOUT;
        let progress: Arc<dyn PreparationProgress> = Arc::new(LedgerPreparationProgress {
            ledger: self.ledger.clone(),
            run_id: start.stored.snapshot.run_id.clone(),
        });
        let allocation = AssertUnwindSafe(async {
            self.initialize_preparation(&mut start)
                .await
                .map_err(|_| PreparationFailure::unavailable("runtime_unavailable"))?;
            if let Some(resume) = &start.resume {
                self.allocator
                    .reserve_retained_workspace(RetainedWorkspaceReservation {
                        source_run_id: &resume.source_run_id,
                        run_id: &start.stored.snapshot.run_id,
                        selection: &resume.selection,
                        restore_workspace: resume.restore_workspace,
                    })
                    .await
                    .map_err(retained_failure)?;
            }
            if let Some(mut gate) = self.registered.get(&start.stored.snapshot.run_id) {
                if let Some(decisions) = gate.decisions.take() {
                    self.apply_registered_decisions(&mut start.stored, decisions, None)
                        .await
                        .map_err(|_| {
                            PreparationFailure::unavailable("registered_decision_failed")
                        })?;
                }
                let _ = reserved.send(());
                gate.activated
                    .wait_for(|active| *active)
                    .await
                    .map_err(|_| PreparationFailure::unavailable("activation_cancelled"))?;
            } else {
                let _ = reserved.send(());
            }
            self.prepare_capsule(&start, progress).await
        })
        .catch_unwind();
        let capsule = tokio::select! {
            biased;
            _ = cancellation.wait_for(|value| *value) => return Err(PreparationFailure::cancelled()),
            _ = tokio::time::sleep_until(deadline) => {
                return Err(PreparationFailure::unavailable("environment_preparation_timeout"));
            }
            result = allocation => match result {
                Ok(result) => result?,
                Err(_) => return Err(PreparationFailure::unavailable("runtime_unavailable")),
            },
        };
        // Force waits for the final handoff, then signals the owning engine.
        if *task.cancellation.borrow() {
            return Err(PreparationFailure::cancelled());
        }
        self.start_allocated(AllocatedRunStart {
            stored: start.stored,
            environment: start.secrets.environment,
            controller_claim: task.controller_claim.clone(),
            capsule,
            wake_preparation: Some(WakePreparation {
                continuing: start.resume.is_some_and(|resume| {
                    matches!(resume.selection, CheckpointRestoreSelection::Continue)
                }),
                cancellation,
                deadline,
            }),
        })
        .await
        .map_err(|error| PreparationFailure::during_handoff(*task.cancellation.borrow(), &error))?;
        Ok(())
    }

    async fn initialize_preparation(
        &self,
        start: &mut PreparationStart,
    ) -> Result<(), NativeV2PlatformError> {
        self.observability
            .track_runtime(&start.stored.snapshot, Some(&start.stored.admitted))?;
        crate::native_v2_supervisor::logging::record_run_version(
            self.ledger.as_ref(),
            &mut start.stored,
        )
        .await?;
        if let Some(resume) = &start.resume {
            // Seed before reserving the workspace: a failed copy leaves the source resumable.
            let source = self
                .ledger
                .get(&resume.source_run_id)
                .await?
                .ok_or(RunLedgerError::RunNotFound)?;
            self.reserve_node_instance_floor(
                &mut start.stored,
                source.snapshot.reserved_node_instance(),
            )
            .await?;
            let run_id = &start.stored.snapshot.run_id;
            if let Some((sequence, digest)) = source.snapshot.registered_decision.clone() {
                self.ledger
                    .append(
                        run_id,
                        vec![RunEvent::RegisteredDecisionApplied { sequence, digest }],
                    )
                    .await?;
            }
            crate::v2_run_ledger::vectors::inherit(
                self.ledger.as_ref(),
                self.ledger.as_ref(),
                (&resume.source_run_id, run_id),
                (
                    resume.selection.checkpoint_id().cloned(),
                    resume.history_through.clone(),
                ),
            )
            .await?;
            if matches!(resume.selection, CheckpointRestoreSelection::Continue) {
                let history = match &resume.request_resolution {
                    Some(resolution) => {
                        crate::native_v2_supervisor::request_history(&source.snapshot, resolution)?
                    }
                    None => crate::native_v2_supervisor::continuation_history(&source.snapshot)?,
                };
                let expiry = match (
                    &resume.request_resolution,
                    resume.request_resolution.as_ref().and_then(|r| {
                        crate::native_v2_request::selected(&source.snapshot, r.request_id()).ok()
                    }),
                ) {
                    (
                        Some(openengine_cluster_protocol::RequestResolution::Expiry { .. }),
                        Some(openengine_cluster_protocol::RunSuspension::Request { node, .. }),
                    ) => Some(node),
                    _ => None,
                };
                let mut log =
                    crate::native_v2_supervisor::logging::request_expiry_log(&history, expiry)?;
                for execution in history {
                    let mut events = Vec::new();
                    if matches!(&log, Some((id, _)) if *id == execution.execution) {
                        events.extend(log.take().map(|(_, event)| event));
                    }
                    events.push(RunEvent::PriorExecution { execution });
                    self.ledger.append(run_id, events).await?;
                }
            }
            if let Some(resolution) = &resume.request_resolution {
                let openengine_cluster_protocol::RunSuspension::Request { request, .. } =
                    crate::native_v2_request::selected(&source.snapshot, resolution.request_id())
                        .map_err(NativeV2PlatformError::InvalidRequest)?
                else {
                    return Err(NativeV2SupervisorError::InvalidState.into());
                };
                self.ledger
                    .append(
                        run_id,
                        crate::native_v2_request::acceptance_events(run_id, request, resolution)?,
                    )
                    .await?;
            }
            start.stored = self
                .ledger
                .get(run_id)
                .await?
                .ok_or(RunLedgerError::RunNotFound)?;
        }
        Ok(())
    }

    async fn prepare_capsule(
        &self,
        start: &PreparationStart,
        progress: Arc<dyn PreparationProgress>,
    ) -> Result<AllocatedCapsule, PreparationFailure> {
        progress
            .log("Preparing execution environment")
            .await
            .map_err(|error| PreparationFailure::unavailable(error.failure_code()))?;
        let credentials = source_credentials(&start.secrets)
            .await
            .map_err(|_| PreparationFailure::unavailable("runtime_unavailable"))?;
        let preparation = CapsulePreparation {
            environment: start.secrets.environment.as_ref().clone(),
            progress,
        };
        let run_id = &start.stored.snapshot.run_id;
        if let Some(resume) = &start.resume {
            self.allocator
                .allocate_from_retained(RetainedAllocationRequest {
                    run_id,
                    admitted: &start.stored.admitted,
                    github_token: credentials.github_token.as_deref(),
                    git_credentials: credentials.git_credentials.as_ref(),
                    commit_identity: credentials.commit_identity.as_ref(),
                    commit_co_author: credentials.commit_co_author.as_ref(),
                    preparation,
                    restore_workspace: resume.restore_workspace,
                    selection: resume.selection.clone(),
                    source_run_id: &resume.source_run_id,
                })
                .await
                .map_err(retained_failure)
        } else {
            self.allocator
                .allocate(CapsuleAllocationRequest {
                    run_id,
                    admitted: &start.stored.admitted,
                    github_token: credentials.github_token.as_deref(),
                    git_credentials: credentials.git_credentials.as_ref(),
                    commit_identity: credentials.commit_identity.as_ref(),
                    commit_co_author: credentials.commit_co_author.as_ref(),
                    preparation,
                })
                .await
                .map_err(|error| PreparationFailure::unavailable(error.failure_code()))
        }
    }

    pub(super) async fn reconcile_owned_preparation(
        &self,
        run_id: &RunId,
        runtime: RuntimeSlot,
    ) -> Result<(), NativeV2PlatformError> {
        if let RuntimeSlot::Preparing(task) = runtime {
            if task.is_finished() {
                return self.retry_preparation_cleanup(run_id, &task, false).await;
            }
        }
        Ok(())
    }

    pub(super) async fn retry_preparation_cleanup(
        &self,
        run_id: &RunId,
        task: &PreparationTask,
        force: bool,
    ) -> Result<(), NativeV2PlatformError> {
        let _turn = task.cleanup_turn.lock().await;
        if self
            .ledger
            .get(run_id)
            .await?
            .is_some_and(|stored| stored.snapshot.terminal.is_some())
        {
            self.observability.runtime_finished(run_id);
            self.runtimes.lock().await.remove(run_id);
            return Ok(());
        }
        let failure = if force {
            PreparationFailure::cancelled()
        } else {
            task.failure
                .lock()
                .await
                .unwrap_or(PreparationFailure::unavailable("runtime_lost"))
        };
        self.allocator
            .destroy_or_confirm_absent(run_id, failure.exit)
            .await
            .map_err(|_| NativeV2SupervisorError::RuntimeCleanup(RuntimeCleanupUnavailable))?;
        if force || failure.reason == "force_stopped" {
            self.ledger.request_force_stop(run_id).await?;
        }
        self.append_unavailable(run_id, failure.reason).await?;
        self.runtimes.lock().await.remove(run_id);
        Ok(())
    }

    pub(super) async fn force_preparing(
        &self,
        run_id: &RunId,
        task: &PreparationTask,
    ) -> Result<(), NativeV2PlatformError> {
        task.cancellation.send_replace(true);
        task.wait().await;
        let runtime = self.runtimes.lock().await.get(run_id).cloned();
        match runtime {
            Some(RuntimeSlot::Running(engine)) => self.force_running(run_id, &engine).await,
            Some(RuntimeSlot::Preparing(_)) => {
                self.retry_preparation_cleanup(run_id, task, true).await
            }
            None => Ok(()),
        }
    }
}

fn retained_failure(error: RetainedAllocationUnavailable) -> PreparationFailure {
    match error {
        RetainedAllocationUnavailable::Settled(error) => {
            PreparationFailure::unavailable(error.failure_code())
        }
        RetainedAllocationUnavailable::CleanupUnconfirmed(_) => {
            PreparationFailure::unavailable("runtime_unavailable")
        }
    }
}
