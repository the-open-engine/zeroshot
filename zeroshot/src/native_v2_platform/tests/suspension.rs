use super::*;
use crate::native_v2_files::inputs;
use openengine_cluster_testkit::assertions::AssertError;
use crate::full_v1_reducer::{DurableExecution, ExecutionBoundary};
use crate::native_v2_supervisor::checkpoints::{
    CheckpointError, CheckpointRestoreSelection, RunCheckpointStore,
};
use openengine_cluster_protocol::{
    RunResumeParams, RunSuspendParams, RunSuspension, RunVector, RunVectorContent,
    RunVectorsParams, UnixTimestampMillis, WorkspaceRecovery,
};
use std::sync::atomic::AtomicU64;

#[path = "suspension/registered.rs"]
mod registered;

#[path = "suspension/races.rs"]
mod races;

#[path = "suspension/initialization.rs"]
mod initialization;

#[path = "suspension/request_bounds.rs"]
mod request_bounds;

#[path = "suspension/request_values.rs"]
mod request_values;

#[path = "suspension/request_artifacts.rs"]
mod request_artifacts;

#[path = "suspension/v5.rs"]
mod v5;

#[path = "suspension/public_controls.rs"]
mod public_controls;

#[path = "suspension/branches.rs"]
mod branches;

#[path = "suspension/publication.rs"]
mod publication;
use crate::native_v2_supervisor::publication_test_store::PublicationStore;

#[path = "suspension/live_files.rs"]
mod live_files;

#[path = "suspension/rewind.rs"]
mod rewind;

#[derive(Default)]
struct SuspensionStore {
    registered: bool,
    file_publisher: Option<Arc<dyn crate::native_v2_files::publication::RunFilePublisher>>,
    live_files: Option<Arc<live_files::ReplayedFile>>,
    wake_answers: StdMutex<Vec<crate::native_v2_hosting::HostedRequestContinuation>>,
    retained_ledger: bool,
    entries: StdMutex<Vec<(ExecutionBoundary, usize)>>,
    publication: Option<Arc<PublicationStore>>,
    published: StdMutex<Vec<RunVector>>,
    /// Set when the next retained allocation restarts a failed run instead of continuing a
    /// suspended one.
    restart: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl RunCheckpointStore for SuspensionStore {
    async fn retain_delivery_state(
        &self,
        _: &crate::native_v2_contract::DeliveryCheckpoint,
    ) -> Result<(), CheckpointError> {
        Ok(())
    }
    async fn delivery_state(
        &self,
    ) -> Result<Option<crate::native_v2_contract::DeliveryCheckpoint>, CheckpointError> {
        Ok(None)
    }
    async fn enter(
        &self,
        boundary: &ExecutionBoundary,
        history: &[DurableExecution],
    ) -> Result<(), CheckpointError> {
        self.entries
            .lock()
            .unwrap()
            .push((boundary.clone(), history.len()));
        Ok(())
    }
    async fn finish(&self, _: &[DurableExecution]) -> Result<(), CheckpointError> {
        Ok(())
    }
    async fn suspend(
        &self,
        history: &[DurableExecution],
        vectors: &[RunVector],
    ) -> Result<(), CheckpointError> {
        if self.retained_ledger {
            // Like local storage, suspension publishes nothing: the ledger stays authoritative.
            return Ok(());
        }
        assert_eq!(
            history.len(),
            1,
            "settled wait is part of the stored continuation"
        );
        *self.published.lock().assert_value() = vectors.to_vec();
        if let Some(store) = &self.publication {
            store.suspend(history, vectors).await?;
        }
        Ok(())
    }
}

struct SuspensionAllocator {
    runtime: Arc<FakeAllocator>,
    policy: crate::native_v2_wait::WaitPolicy,
    store: Arc<SuspensionStore>,
    successors: StdMutex<BTreeMap<RunId, RunId>>,
    preparation_gate: Option<watch::Sender<bool>>,
}

impl SuspensionAllocator {
    fn new(runtime: Arc<FakeAllocator>) -> Self {
        Self {
            runtime,
            policy: Default::default(),
            store: Arc::new(SuspensionStore::default()),
            successors: StdMutex::default(),
            preparation_gate: None,
        }
    }
}

#[async_trait]
impl CapsuleAllocator for SuspensionAllocator {
    fn registered_workflows(&self) -> bool {
        self.store.registered
    }

    async fn accept_answer_files(
        &self,
        request: inputs::InputAdmission<'_>,
    ) -> Result<inputs::FrozenFileInputs, String> {
        let mut value = request.value.clone();
        inputs::visit(request.schema, &mut value, "", &mut |_, file| {
            let replay = self
                .store
                .live_files
                .as_ref()
                .ok_or("file inputs disabled")?;
            let mut rejected = replay.rejected.lock().unwrap();
            match rejected.as_ref() {
                None => {
                    *rejected = Some(request.run_id.clone());
                    return Err("pin failed".into());
                }
                Some(id) if id == request.run_id => {
                    return Err("file admission was released".into());
                }
                _ => {}
            }
            *file = json!("/frozen/report.csv");
            Ok(())
        })?;
        Ok(inputs::FrozenFileInputs {
            run_id: request.run_id.clone(),
            value,
            claim: None,
        })
    }

    async fn materialize_answer_files(&self, _: &RunId) -> Result<Vec<std::path::PathBuf>, String> {
        let replay = self
            .store
            .live_files
            .as_ref()
            .ok_or("file inputs disabled")?;
        replay.entered.notify_one();
        replay.release.notified().await;
        Ok(vec!["/frozen".into()])
    }

    async fn try_seal_request_answers(
        &self,
        _run_id: &RunId,
        expected_count: usize,
    ) -> Result<crate::native_v2_hosting::HostedWakeAnswers, CapsuleAllocationUnavailable> {
        use crate::native_v2_hosting::HostedWakeAnswers;
        let answers = self.store.wake_answers.lock().assert_value();
        if answers.len() == expected_count {
            Ok(HostedWakeAnswers::Sealed)
        } else {
            Ok(HostedWakeAnswers::Pending(answers.clone()))
        }
    }

    fn retains_suspended_ledger(&self) -> bool {
        self.store.retained_ledger
    }

    fn supports_request_ask(&self) -> bool {
        true
    }
    fn request_grace(&self) -> Duration {
        self.policy.in_place_threshold.unwrap_or_default()
    }
    fn suspension_policy(&self) -> Option<crate::native_v2_wait::WaitPolicy> {
        Some(self.policy.clone())
    }
    async fn claim_controller(
        &self,
        run: &RunId,
    ) -> Result<Arc<dyn ExclusiveControllerClaim>, ControllerClaimUnavailable> {
        self.runtime.claim_controller(run).await
    }
    async fn allocate(
        &self,
        request: CapsuleAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, CapsuleAllocationUnavailable> {
        let mut capsule = self.runtime.allocate(request).await?;
        capsule.checkpoints = Some(self.store.clone());
        capsule.file_publisher = self.store.file_publisher.clone();
        if let Some(store) = &self.store.publication {
            capsule.cleanup = store.clone();
        }
        Ok(capsule)
    }
    async fn reserve_retained_workspace(
        &self,
        request: RetainedWorkspaceReservation<'_>,
    ) -> Result<(), RetainedAllocationUnavailable> {
        let source = request.source_run_id;
        let run_id = request.run_id;
        let mut successors = self.successors.lock().assert_value();
        if successors.contains_key(source) {
            return Err(CapsuleAllocationUnavailable::Runtime.into());
        }
        successors.insert(source.clone(), run_id.clone());
        Ok(())
    }
    async fn allocate_from_retained(
        &self,
        request: RetainedAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, RetainedAllocationUnavailable> {
        assert_eq!(
            request.selection,
            if self.store.restart.load(Ordering::SeqCst) {
                CheckpointRestoreSelection::Latest
            } else {
                CheckpointRestoreSelection::Continue
            }
        );
        assert_eq!(
            self.successors
                .lock()
                .assert_value()
                .get(request.source_run_id),
            Some(request.run_id)
        );
        if let Some(gate) = &self.preparation_gate {
            let mut released = gate.subscribe();
            released
                .wait_for(|released| *released)
                .await
                .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        }
        self.allocate(CapsuleAllocationRequest {
            run_id: request.run_id,
            admitted: request.admitted,
            preparation: request.preparation,
            github_token: request.github_token,
            git_credentials: request.git_credentials,
            commit_identity: request.commit_identity,
            commit_co_author: request.commit_co_author,
        })
        .await
        .map_err(Into::into)
    }
    async fn workspace_recovery(&self, id: &RunId) -> WorkspaceRecovery {
        let links = self.successors.lock().assert_value();
        let successor = links.get(id).cloned();
        let resumed_from = links
            .iter()
            .find_map(|(source, next)| (next == id).then(|| source.clone()));
        WorkspaceRecovery {
            recoverable: successor.is_none(),
            successor_run_id: successor,
            resumed_from,
            ..Default::default()
        }
    }
    async fn destroy_or_confirm_absent(
        &self,
        run: &RunId,
        exit: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        self.runtime.destroy_or_confirm_absent(run, exit).await
    }
}

fn wait_request() -> RunSubmitParams {
    let mut request = request(Value::Null);
    request.submission.graph = serde_json::from_value(json!({
        "profile":"openengine.graph.full/v1", "initialInput":{"kind":"record","fields":{"durationMs":{"required":true,"type":{"kind":"integer"}}}},
        "policy":{"policy":"policy.native-v2@1","default":"deny"},
        "root":{"kind":"seq","name":"root","state":{"kind":"record","fields":{"durationMs":{"required":true,"type":{"kind":"integer"}}}},"promotedStatePaths":[],"children":[
            {"kind":"verifier","name":"wait","worker":crate::native_v2_wait::WAIT_WORKER_REF,
             "input":crate::native_v2_wait::input_schema().assert_value(),"output":{"kind":"null"},
             "signals":crate::native_v2_wait::signal_labels().assert_value(),
             "diagnostic":crate::native_v2_wait::diagnostic_schema().assert_value(),
             "inputBindings":[{"target":["durationMs"],"value":{"source":"state","path":["durationMs"]}}],"writeBindings":[],"attempts":1},
            {"kind":"step","name":"worker","worker":"agent.worker@1","instructions":"Work",
             "input":{"kind":"null"},"output":{"kind":"null"},"inputBindings":[],"writeBindings":[],"attempts":1},
            {"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}
        ]}
    })).assert_value();
    request.submission.initial_input = json!({"durationMs":7200000});
    let mut runtime = serde_json::to_value(&request.submission.runtime).assert_value();
    runtime["nodes"]
        .as_object_mut()
        .assert_value()
        .remove("deliver");
    runtime["nodes"]["wait"] = json!({"kind":"request"});
    request.submission.runtime = serde_json::from_value(runtime).assert_value();
    request
}

pub(super) fn resume_params(run: &RunId) -> RunResumeParams {
    RunResumeParams {
        if_revision: None,
        public_answer: None,
        answer_actor: None,
        discard_workspace_changes: None,
        runtime: None,
        part_id: run.clone(),
        run_id: run.clone(),
        successor_run_id: RunId::new("wait-successor"),
        from: None,
        connections: BTreeMap::from([(
            ConnectionKey::new("test").assert_value(),
            test_connection_values("fresh-secret"),
        )]),
        connection_resolver: None,
        github_token: None,
        git_credentials: None,
        commit_identity: None,
        answer_vector_id: None,
        commit_co_author: None,
    }
}

#[tokio::test]
async fn hosted_checkpointless_runs_refuse_manual_suspend_without_changing_history() {
    let driver = Arc::new(FakeDriver::new(Behavior::Hang));
    let (ledger, _, runtime) = runtime_parts(driver.clone());
    let allocator = Arc::new(SuspensionAllocator::new(runtime));
    let controller = NativeV2PlatformController::new_with_delivery_policy(
        ledger.clone(),
        allocator,
        DeliveryPolicy::Optional,
    )
    .await
    .assert_value()
    .with_hosted_workspace_checkpoint_opt_out(true);
    let mut request = request(Value::Null);
    request.submission.runtime.workspace_checkpoints = false;
    let receipt = submit_test_request(&controller, request)
        .await
        .assert_value();
    driver.wait_started().await;
    let error = controller
        .suspend(RunSuspendParams::new(receipt.run_id.clone()))
        .await
        .assert_error();
    assert!(matches!(error, NativeV2PlatformError::InvalidRequest(_)));
    assert!(error.to_string().contains("workspaceCheckpoints is false"));
    let stored = ledger
        .get(&receipt.run_id)
        .await
        .assert_value()
        .assert_value();
    assert!(!stored.snapshot.suspend_requested);
    assert!(stored.snapshot.suspension.is_none());
    controller
        .force(RunForceParams::new(receipt.run_id))
        .await
        .assert_value();
}

#[tokio::test]
async fn hosted_checkpointless_failure_keeps_history_but_refuses_recovery_before_allocation() {
    let driver = Arc::new(FakeDriver::new(Behavior::Complete));
    let (ledger, _, runtime) = runtime_parts(driver.clone());
    let allocator = Arc::new(SuspensionAllocator::new(runtime));
    let controller = NativeV2PlatformController::new_with_delivery_policy(
        ledger.clone(),
        allocator.clone(),
        DeliveryPolicy::Optional,
    )
    .await
    .assert_value()
    .with_hosted_workspace_checkpoint_opt_out(true);
    let mut request = request(Value::Null);
    request.submission.runtime.workspace_checkpoints = false;
    persist_request(ledger.as_ref(), &request).await;
    ledger
        .append(&request.run_id, vec![RunEvent::RunStarted])
        .await
        .assert_value();
    let read_source = async || {
        ledger
            .get(&request.run_id)
            .await
            .assert_value()
            .assert_value()
    };
    let stored = read_source().await;
    let live_error = controller
        .resume(resume_params(&request.run_id))
        .await
        .assert_error();
    assert!(matches!(
        live_error,
        NativeV2PlatformError::Allocation(CapsuleAllocationUnavailable::Runtime)
    ));
    append_terminal_failure(
        ledger.as_ref(),
        &stored,
        "worker_failed",
        WorkerOutcome::declared_failure(WorkerErrorCode::Crash),
    )
    .await
    .assert_value();
    let before = read_source().await;
    let status = controller
        .status(RunStatusParams::new(request.run_id.clone()))
        .await
        .assert_value();
    assert!(matches!(status.status, RunStatus::Finished { .. }));
    assert!(!status.workspace_recovery.recoverable);
    for from in [
        None,
        Some(openengine_cluster_protocol::RunResumeFrom::Checkpoint {
            checkpoint_id: openengine_cluster_protocol::CheckpointId::new("missing").assert_value(),
        }),
    ] {
        let mut params = resume_params(&request.run_id);
        params.from = from;
        let error = controller.resume(params).await.assert_error();
        assert!(matches!(error, NativeV2PlatformError::InvalidRequest(_)));
        assert!(error.to_string().contains("workspaceCheckpoints is false"));
    }
    let after = read_source().await;
    assert_eq!(after.snapshot, before.snapshot);
    assert!(allocator.successors.lock().assert_value().is_empty());
    assert_eq!(driver.starts.load(Ordering::SeqCst), 0);
    assert_eq!(controller.list().await.assert_value().len(), 1);

    allocator
        .successors
        .lock()
        .assert_value()
        .insert(request.run_id.clone(), RunId::new("claimed-successor"));
    let claimed_error = controller
        .resume(resume_params(&request.run_id))
        .await
        .assert_error();
    assert!(matches!(
        claimed_error,
        NativeV2PlatformError::InvalidRequest(_)
    ));
    assert!(
        claimed_error
            .to_string()
            .contains("already claimed by claimed-successor")
    );
}

#[tokio::test]
async fn pending_continuation_reserves_source_against_duplicate_resume_and_force_stop() {
    let driver = Arc::new(FakeDriver::new(Behavior::Complete));
    let (ledger, cleanup, runtime) = runtime_parts(driver.clone());
    let source = seed_controller_reconstructed_run(&ledger, "reserved-source").await;
    ledger
        .append(
            &source,
            vec![
                RunEvent::RunStarted,
                RunEvent::Suspended {
                    suspension: RunSuspension::Command {
                        node: NodeName::new("worker").assert_value(),
                        created_at: UnixTimestampMillis::new(1).assert_value(),
                    },
                },
            ],
        )
        .await
        .assert_value();
    let gate = watch::channel(false).0;
    let allocator = Arc::new(SuspensionAllocator {
        runtime,
        policy: Default::default(),
        store: Arc::new(SuspensionStore::default()),
        successors: StdMutex::default(),
        preparation_gate: Some(gate.clone()),
    });
    let controller = NativeV2PlatformController::new_with_delivery_policy(
        ledger.clone(),
        allocator,
        DeliveryPolicy::Optional,
    )
    .await
    .assert_value();
    let first = controller
        .resume(resume_params(&source))
        .await
        .assert_value();
    let before = controller
        .status(RunStatusParams::new(source.clone()))
        .await
        .assert_value();
    assert_eq!(
        before.workspace_recovery.successor_run_id.as_ref(),
        Some(&first.run_id)
    );
    assert!(!before.workspace_recovery.recoverable);
    let mut second = resume_params(&source);
    second.successor_run_id = RunId::new("competing-successor");
    let error = controller.resume(second).await.unwrap_err();
    assert!(error.to_string().contains("Run state changed"), "{error}");
    assert!(!error.to_string().contains(first.current_part_id.as_str()));
    assert_eq!(ledger.list().await.assert_value().len(), 2);
    let forced = controller
        .force(RunForceParams::new(source.clone()))
        .await
        .assert_value();
    assert_eq!(forced.status, before.status);
    let after = controller
        .status(RunStatusParams::new(source))
        .await
        .assert_value();
    assert_eq!(
        after, before,
        "force-stop must not change an accepted continuation's source"
    );
    assert!(
        cleanup.exits().is_empty(),
        "source storage must remain untouched"
    );
    tokio::task::yield_now().await;
    assert_eq!(driver.starts.load(Ordering::SeqCst), 0);
    assert!(
        ledger
            .get(&first.run_id)
            .await
            .assert_value()
            .assert_value()
            .snapshot
            .terminal
            .is_none()
    );
    gate.send_replace(true);
    assert!(matches!(
        terminal(&controller, &first.run_id).await,
        TerminalResult::Succeeded { .. }
    ));
}

#[tokio::test]
async fn suspension_restart_due_guard_and_continuation_preserve_state_and_vectors() {
    let driver = Arc::new(FakeDriver::new(Behavior::Complete));
    let (ledger, cleanup, runtime) = runtime_parts(driver.clone());
    let clock = Arc::new(AtomicU64::new(1_762_905_600_000));
    let read_clock = clock.clone();
    let allocator = Arc::new(SuspensionAllocator {
        runtime,
        store: Arc::new(SuspensionStore::default()),
        successors: StdMutex::default(),
        preparation_gate: None,
        policy: crate::native_v2_wait::WaitPolicy {
            in_place_threshold: Some(Duration::from_secs(3600)),
            wall_clock: Arc::new(move || {
                UnixTimestampMillis::new(read_clock.load(Ordering::SeqCst)).assert_value()
            }),
        },
    });
    let controller = NativeV2PlatformController::new_with_delivery_policy(
        ledger.clone(),
        allocator.clone(),
        DeliveryPolicy::Optional,
    )
    .await
    .assert_value();
    let receipt = submit_test_request(&controller, wait_request())
        .await
        .unwrap_or_else(|error| panic!("wait admission: {error}"));
    let status = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let status = controller
                .status(RunStatusParams::new(receipt.run_id.clone()))
                .await
                .assert_value();
            if matches!(status.status, RunStatus::Suspended { .. }) {
                break status;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .assert_value();
    assert!(matches!(
        status.status,
        RunStatus::Suspended {
            suspension: RunSuspension::Wait { .. },
            ..
        }
    ));
    assert!(!status.workspace_recovery.recoverable);
    assert!(!status.workspace_recovery.connection_requirements.is_empty());
    assert_eq!(driver.starts.load(Ordering::SeqCst), 0);
    assert_eq!(cleanup.exits(), vec![RunRuntimeExit::Suspended]);
    controller.wait_runtime_settled(&receipt.run_id).await;
    drop(controller);
    let controller = NativeV2PlatformController::new_with_delivery_policy(
        ledger.clone(),
        allocator.clone(),
        DeliveryPolicy::Optional,
    )
    .await
    .assert_value();
    let params = resume_params(&receipt.run_id);
    clock.fetch_add(7_199_999, Ordering::SeqCst);
    let mut invalid = params.clone();
    invalid.connections.clear(); // The due guard must precede fresh credential resolution.
    let error = controller.resume(invalid).await.unwrap_err();
    assert!(error.to_string().contains("due at"), "{error}");
    assert_eq!(ledger.list().await.assert_value().len(), 1);
    clock.fetch_add(1, Ordering::SeqCst);
    assert!(
        controller
            .status(RunStatusParams::new(receipt.run_id.clone()))
            .await
            .assert_value()
            .workspace_recovery
            .recoverable
    );
    let resumed = controller.resume(params.clone()).await.assert_value();
    assert!(matches!(
        terminal(&controller, &resumed.run_id).await,
        TerminalResult::Succeeded { .. }
    ));
    assert_eq!(
        driver.starts.load(Ordering::SeqCst),
        1,
        "the settled wait never reaches a provider"
    );
    let page = controller
        .vectors(RunVectorsParams {
            part_id: None,
            run_id: resumed.run_id,
            after: None,
            limit: None,
        })
        .await
        .assert_value();
    assert_eq!(
        page.vectors[..2],
        allocator
            .store
            .published
            .lock()
            .assert_value()
            .iter()
            .cloned()
            .map(Into::into)
            .collect::<Vec<openengine_cluster_protocol::RunVectorSummary>>()
    );
    assert!(matches!(
        page.vectors[2].content,
        openengine_cluster_protocol::RunVectorSummaryContent::Continuation { .. }
    ));
    let error = controller.resume(params).await.unwrap_err();
    assert!(error.to_string().contains("Run state changed"));
    assert!(!error.to_string().contains("wait-successor"));
    assert!(matches!(
        controller
            .force(RunForceParams::new(receipt.run_id))
            .await
            .assert_value()
            .status,
        RunStatus::Suspended { .. }
    ));
}

#[tokio::test]
async fn default_host_waits_in_place_until_command_suspension_and_force_is_final() {
    let driver = Arc::new(FakeDriver::new(Behavior::Complete));
    let (ledger, cleanup, runtime) = runtime_parts(driver.clone());
    let allocator = Arc::new(SuspensionAllocator {
        runtime,
        policy: crate::native_v2_wait::WaitPolicy {
            wall_clock: Arc::new(|| UnixTimestampMillis::new(1_762_905_600_000).assert_value()),
            ..Default::default()
        },
        store: Arc::new(SuspensionStore::default()),
        successors: StdMutex::default(),
        preparation_gate: None,
    });
    let controller = NativeV2PlatformController::new_with_delivery_policy(
        ledger,
        allocator,
        DeliveryPolicy::Optional,
    )
    .await
    .assert_value();
    let mut request = wait_request();
    request.submission.initial_input = json!({"durationMs":86_400_000});
    let run = submit_test_request(&controller, request)
        .await
        .assert_value()
        .run_id;
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let status = controller.status(RunStatusParams::new(run.clone())).await.assert_value();
            if matches!(status.status, RunStatus::Running {ref active_executions, ..} if active_executions.iter().any(|execution| execution.node.as_str() == "wait")) {
                break;
            }
            tokio::task::yield_now().await;
        }
    }).await.assert_value();
    assert_eq!(driver.starts.load(Ordering::SeqCst), 0);
    // A stop signal may stop live work; it must leave a suspension alone.
    assert!(!controller.holds_suspension(&run).await);
    controller
        .suspend(RunSuspendParams::new(run.clone()))
        .await
        .assert_value();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let status = controller
                .status(RunStatusParams::new(run.clone()))
                .await
                .assert_value();
            if matches!(
                status.status,
                RunStatus::Suspended {
                    suspension: RunSuspension::Wait { .. },
                    ..
                }
            ) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .assert_value();
    controller.wait_runtime_settled(&run).await;
    assert_eq!(cleanup.exits(), vec![RunRuntimeExit::Suspended]);
    assert!(controller.holds_suspension(&run).await);
    let mut params = resume_params(&run);
    params.connections.clear();
    assert!(
        controller
            .resume(params.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("due at")
    );
    // Without its workspace the attempt could never continue, yet would stay suspended.
    assert!(matches!(
        controller
            .discard_workspace(RunDiscardWorkspaceParams { part_id: None, run_id: run.clone() })
            .await,
        Err(NativeV2PlatformError::InvalidRequest(message)) if message.contains("force-stop")
    ));
    let forced = controller
        .force(RunForceParams::new(run.clone()))
        .await
        .assert_value();
    assert!(
        matches!(forced.status, RunStatus::Finished {terminal_result:TerminalResult::Failed {ref reason, ..}, ..} if reason.as_str() == "force_stopped")
    );
    assert!(controller.resume(params).await.is_err());
    controller
        .discard_workspace(RunDiscardWorkspaceParams {
            part_id: None,
            run_id: run.clone(),
        })
        .await
        .assert_value();
    let late = controller
        .steer(openengine_cluster_protocol::RunSteerParams {
            node: None,
            part_id: None,
            run_id: run,
            text: "late".to_owned(),
            mode: openengine_cluster_protocol::SteeringMode::Standing,
        })
        .await;
    // The ledger's refusal by run state is the caller's to correct, not an internal error.
    assert!(
        matches!(&late, Err(NativeV2PlatformError::InvalidRequest(message))
            if message.contains("already terminal")),
        "{:?}",
        late.map(|_| ()).map_err(|error| error.to_string())
    );
}

#[tokio::test]
async fn hosts_without_opt_in_refuse_wait_plans_and_suspend_without_effects() {
    let harness = harness(Behavior::Hang).await;
    assert!(matches!(
        submit_test_request(&harness.controller, wait_request()).await,
        Err(NativeV2PlatformError::Admission(_))
    ));
    assert!(harness.ledger.list().await.assert_value().is_empty());
    let receipt = submit_test_request(&harness.controller, request(Value::Null))
        .await
        .assert_value();
    harness.driver.wait_started().await;
    assert!(matches!(
        harness
            .controller
            .suspend(RunSuspendParams::new(receipt.run_id.clone()))
            .await,
        Err(NativeV2PlatformError::InvalidRequest(_))
    ));
    assert!(
        !harness
            .ledger
            .get(&receipt.run_id)
            .await
            .assert_value()
            .assert_value()
            .snapshot
            .suspend_requested
    );
    harness
        .controller
        .force(RunForceParams::new(receipt.run_id))
        .await
        .assert_value();
}

#[path = "suspension/requests.rs"]
mod requests;
