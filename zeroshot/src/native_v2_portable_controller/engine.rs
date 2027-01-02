use std::sync::Arc;
use std::io::Write;

use async_trait::async_trait;
use openengine_cluster_protocol::RunId;
use tokio::sync::watch;

use crate::native_v2_admission::DeliveryPolicy;
use crate::native_v2_platform::{
    CapsuleCleanup, CapsuleCleanupUnavailable, CapsuleDestroyed, ExclusiveControllerClaim,
};
use crate::native_v2_runner::NodeRunner;
use crate::native_v2_observability::NativeV2Observability;
use crate::native_v2_target_authority::{NewOperatorDiagnostic, OperatorDiagnosticStore};
use crate::native_v2_supervisor::{RunEnvironment, RunRuntimeExit};
use crate::v2_run_ledger::RunLedger;

pub struct PortableRuntime {
    pub file_publisher: Option<Arc<dyn crate::native_v2_files::publication::RunFilePublisher>>,
    pub vector_seed: Vec<openengine_cluster_protocol::RunVector>,
    pub checkpoints: Option<Arc<dyn crate::native_v2_supervisor::checkpoints::RunCheckpointStore>>,
    pub execution_seed: Vec<crate::full_v1_reducer::DurableExecution>,
    pub runner: Arc<dyn NodeRunner>,
    pub launch_controller: Option<Arc<dyn crate::native_v2_request::launch::RunLaunchController>>,
    pub cleanup: Arc<dyn CapsuleCleanup>,
    pub node_instance_floor: u64,
}

/// The shared one-run execution boundary used by hosted and standalone controllers.
pub struct PortableRunEngine {
    supervisor: Arc<crate::native_v2_supervisor::NativeV2Supervisor>,
    removable: watch::Receiver<bool>,
}

pub struct PortableRunEngineBootstrap {
    pub request_inbox: Option<Arc<dyn crate::native_v2_hosting::HostedWorkspaceStorage>>,
    pub wait_policy: crate::native_v2_wait::WaitPolicy,
    pub(crate) request_grace: std::time::Duration,
    pub run_id: RunId,
    pub ledger: Arc<dyn RunLedger>,
    pub environment: RunEnvironment,
    pub runtime: PortableRuntime,
    pub loss: watch::Receiver<bool>,
    pub controller_claim: Arc<dyn ExclusiveControllerClaim>,
    pub delivery_policy: DeliveryPolicy,
    pub observability: NativeV2Observability,
    pub(crate) operator_diagnostics: Arc<OperatorDiagnosticStore>,
    pub(crate) local_runtime_failure_report: Option<Arc<super::process::LocalRuntimeFailureReport>>,
}

impl PortableRunEngine {
    #[must_use]
    pub fn start(bootstrap: PortableRunEngineBootstrap) -> Arc<Self> {
        let PortableRunEngineBootstrap {
            request_inbox,
            wait_policy,
            request_grace,
            run_id,
            ledger,
            environment,
            runtime,
            mut loss,
            controller_claim,
            delivery_policy,
            observability,
            operator_diagnostics,
            local_runtime_failure_report,
        } = bootstrap;
        let postmortem = runtime.runner.postmortem();
        let supervisor = Arc::new(
            crate::native_v2_supervisor::NativeV2Supervisor::new(
                run_id.clone(),
                ledger,
                runtime.runner,
                Arc::new(environment),
            )
            .with_wait_threshold(wait_policy.in_place_threshold)
            .with_request_grace(request_grace)
            .with_request_inbox(request_inbox)
            .with_wall_clock(wait_policy.wall_clock)
            .with_postmortem(postmortem)
            .with_launch_controller(runtime.launch_controller)
            .with_file_publisher(runtime.file_publisher)
            .with_checkpoints(runtime.checkpoints)
            .with_delivery_policy(delivery_policy)
            .with_live_output(Arc::new(observability.clone()))
            .with_runtime_cleanup(Arc::new(PortableRuntimeCleanup(runtime.cleanup))),
        );
        let (removable_sender, removable) = watch::channel(false);
        let engine = Arc::new(Self {
            supervisor: supervisor.clone(),
            removable,
        });
        tokio::spawn(async move {
            let _controller_claim = controller_claim;
            let drive_supervisor = supervisor.clone();
            let result = tokio::spawn(async move {
                let drive = drive_supervisor.drive();
                tokio::pin!(drive);
                tokio::select! {
                    result = &mut drive => result,
                    () = wait_for_runtime_loss(&mut loss) => {
                        drive_supervisor.runtime_lost().await;
                        drive.await
                    }
                }
            })
            .await;
            let result = match result {
                Ok(Err(crate::native_v2_supervisor::NativeV2SupervisorError::Suspended)) => {
                    Ok(Ok(()))
                }
                other => other.map(|result| result.map(|_| ())),
            };
            match task_result(result) {
                Ok(_) => observability.runtime_finished(&run_id),
                Err(cause) => {
                    // Preserve the known cause before cleanup, persistence, or stderr can block.
                    if let Some(report) = &local_runtime_failure_report {
                        report.record(&cause);
                    }
                    let mut details = format!("supervisor.drive: {cause}");
                    record_runtime_failure(
                        &operator_diagnostics,
                        &run_id,
                        "supervisor.drive",
                        details.clone(),
                    );
                    let failed_observability = observability.clone();
                    let failed_run_id = run_id.clone();
                    let public_cause = cause.clone();
                    let recovery = task_result(
                        tokio::spawn(async move {
                            supervisor
                                .fail_runtime(&cause, || {
                                    failed_observability
                                        .runtime_failed_with_cause(&failed_run_id, &cause)
                                })
                                .await
                        })
                        .await,
                    );
                    if let Err(error) = recovery {
                        let recovery_details = format!("Failure cleanup/persistence: {error}");
                        record_runtime_failure(
                            &operator_diagnostics,
                            &run_id,
                            "supervisor.fail_runtime",
                            recovery_details.clone(),
                        );
                        details.push('\n');
                        details.push_str(&recovery_details);
                    }
                    let _ = writeln!(
                        std::io::stderr(),
                        "run {} runtime_failed: {details}",
                        run_id.as_str()
                    );
                    observability.runtime_failed_with_cause(&run_id, &public_cause);
                    observability.refresh_runtime(&run_id).await;
                }
            }
            // Removal follows an explicit observed outcome, never a dropped false sender.
            removable_sender.send_replace(true);
        });
        engine
    }

    pub async fn suspend(
        &self,
    ) -> Result<(), crate::native_v2_supervisor::NativeV2SupervisorError> {
        self.supervisor.suspend().await
    }

    pub(crate) fn replace_file_inputs(&self, roots: Vec<std::path::PathBuf>) {
        self.supervisor.replace_file_inputs(roots);
    }

    pub(crate) async fn wait_started(&self) {
        tokio::select! {
            () = self.supervisor.wait_started() => {},
            _ = self.wait_removable() => {},
        }
    }

    pub(crate) async fn branch_answer_turn(
        &self,
    ) -> tokio::sync::OwnedMutexGuard<crate::native_v2_supervisor::AdmittedAnswers> {
        self.supervisor.branch_answer_turn().await
    }

    pub(crate) async fn answer_branch(
        &self,
        snapshot: &crate::v2_run_ledger::RunSnapshot,
        resolution: &openengine_cluster_protocol::RequestResolution,
    ) -> Result<(), String> {
        self.supervisor.answer_branch(snapshot, resolution).await
    }

    pub(crate) async fn steer(
        &self,
        params: openengine_cluster_protocol::RunSteerParams,
    ) -> Result<openengine_cluster_protocol::RunSteerResult, crate::v2_run_ledger::RunLedgerError>
    {
        self.supervisor.steer(params).await
    }

    pub(crate) fn suspending(&self) -> bool {
        self.supervisor.suspending()
    }

    pub async fn force_stop(
        &self,
    ) -> Result<(), crate::native_v2_supervisor::NativeV2SupervisorError> {
        self.supervisor.force_stop().await?;
        self.supervisor.drive().await.map(|_| ())
    }

    pub async fn wait_removable(&self) -> bool {
        wait_for_removability(self.removable.clone()).await
    }
}

fn record_runtime_failure(
    diagnostics: &OperatorDiagnosticStore,
    run_id: &RunId,
    operation: &'static str,
    details: String,
) {
    // These are typed platform errors. Never render a panic payload, provider response,
    // environment value, or arbitrary SQLite query/trigger text here.
    diagnostics.record(NewOperatorDiagnostic {
        run_id: run_id.clone(),
        code: "runtime_failed",
        operation,
        exit_status: None,
        stdout: String::new(),
        stderr: details,
        stdout_truncated: false,
        stderr_truncated: false,
    });
}

async fn wait_for_removability(mut removable: watch::Receiver<bool>) -> bool {
    while !*removable.borrow_and_update() && removable.changed().await.is_ok() {}
    *removable.borrow()
}

fn task_result<T>(
    result: Result<
        Result<T, crate::native_v2_supervisor::NativeV2SupervisorError>,
        tokio::task::JoinError,
    >,
) -> Result<T, String> {
    match result {
        Ok(result) => result.map_err(|error| error.to_string()),
        Err(error) if error.is_panic() => Err("supervisor task panicked".to_owned()),
        Err(_) => Err("supervisor task was cancelled".to_owned()),
    }
}

async fn wait_for_runtime_loss(loss: &mut watch::Receiver<bool>) {
    loop {
        if *loss.borrow_and_update() || loss.changed().await.is_err() {
            return;
        }
    }
}

struct PortableRuntimeCleanup(Arc<dyn CapsuleCleanup>);

#[async_trait]
impl crate::native_v2_supervisor::RunRuntimeCleanup for PortableRuntimeCleanup {
    async fn cleanup(
        &self,
        exit: RunRuntimeExit,
    ) -> Result<(), crate::native_v2_supervisor::RuntimeCleanupUnavailable> {
        self.0
            .destroy_or_confirm_absent(exit)
            .await
            .map(|_| ())
            .map_err(|_| crate::native_v2_supervisor::RuntimeCleanupUnavailable)
    }
}

impl PortableRuntime {
    #[must_use]
    pub fn new(runner: Arc<dyn NodeRunner>) -> Self {
        Self {
            runner,
            launch_controller: None,
            file_publisher: None,
            checkpoints: None,
            execution_seed: Vec::new(),
            node_instance_floor: Default::default(),
            vector_seed: Vec::new(),
            cleanup: Arc::new(ConfirmedCleanup),
        }
    }

    #[must_use]
    pub fn with_cleanup(runner: Arc<dyn NodeRunner>, cleanup: Arc<dyn CapsuleCleanup>) -> Self {
        Self {
            runner,
            launch_controller: None,
            file_publisher: None,
            cleanup,
            checkpoints: None,
            execution_seed: Vec::new(),
            node_instance_floor: Default::default(),
            vector_seed: Vec::new(),
        }
    }
}

pub(super) struct ConfirmedCleanup;

#[async_trait]
impl CapsuleCleanup for ConfirmedCleanup {
    async fn destroy_or_confirm_absent(
        &self,
        _exit: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        Ok(CapsuleDestroyed::confirmed())
    }
}

#[cfg(test)]
#[path = "engine/tests.rs"]
mod tests;
