//! Rewinding a hosted run: which sources and selections a resume accepts, and the history
//! boundary and workspace selection that its successor is handed.

use super::*;
use crate::native_v2_supervisor::checkpoints::{CheckpointRestore, checkpoint_history_through};
use openengine_cluster_protocol::{CheckpointId, Cursor, RunResumeFrom};
use sha2::{Digest, Sha256};
use std::sync::atomic::AtomicBool;

type Boundary = Box<dyn Fn(&RunId, &CheckpointId) -> Result<Cursor, CheckpointError> + Send + Sync>;

/// What a successor reserved on its host: the source, the successor, the workspace selection
/// and whether the files of that selection replace the current ones.
type Reservation = (RunId, RunId, CheckpointRestoreSelection, bool);

#[path = "rewind/public.rs"]
mod public;

/// A host that retains workspaces and answers where the history stood at a checkpoint.
struct RewindHost {
    runtime: Arc<FakeAllocator>,
    boundary: Boundary,
    refuse_reservations: AtomicBool,
    reserved: StdMutex<Vec<Reservation>>,
    inventory: Vec<openengine_cluster_protocol::RunCheckpoint>,
    checkpoint_reads: AtomicUsize,
}

impl RewindHost {
    fn new(
        runtime: Arc<FakeAllocator>,
        boundary: impl Fn(&RunId, &CheckpointId) -> Result<Cursor, CheckpointError>
        + Send
        + Sync
        + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            runtime,
            boundary: Box::new(boundary),
            refuse_reservations: AtomicBool::new(false),
            reserved: StdMutex::default(),
            inventory: Vec::new(),
            checkpoint_reads: AtomicUsize::new(0),
        })
    }

    fn reserved(&self) -> Vec<Reservation> {
        self.reserved.lock().assert_value().clone()
    }
}

#[async_trait]
impl CapsuleAllocator for RewindHost {
    fn supports_request_ask(&self) -> bool {
        true
    }
    fn suspension_policy(&self) -> Option<crate::native_v2_wait::WaitPolicy> {
        Some(Default::default())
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
        self.runtime.allocate(request).await
    }
    async fn reserve_retained_workspace(
        &self,
        request: RetainedWorkspaceReservation<'_>,
    ) -> Result<(), RetainedAllocationUnavailable> {
        if self.refuse_reservations.load(Ordering::SeqCst) {
            return Err(CapsuleAllocationUnavailable::Runtime.into());
        }
        self.reserved.lock().assert_value().push((
            request.source_run_id.clone(),
            request.run_id.clone(),
            request.selection.clone(),
            request.restore_workspace,
        ));
        Ok(())
    }
    async fn allocate_from_retained(
        &self,
        request: RetainedAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, RetainedAllocationUnavailable> {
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
        let reserved = self.reserved.lock().assert_value();
        let successor_run_id = reserved
            .iter()
            .find_map(|(source, next, ..)| (source == id).then(|| next.clone()));
        let resumed_from = reserved
            .iter()
            .find_map(|(source, next, ..)| (next == id).then(|| source.clone()));
        WorkspaceRecovery {
            recoverable: successor_run_id.is_none(),
            successor_run_id,
            resumed_from,
            ..Default::default()
        }
    }
    async fn checkpoint_history_through(
        &self,
        run: &RunId,
        id: &CheckpointId,
    ) -> Result<Cursor, CheckpointError> {
        (self.boundary)(run, id)
    }
    async fn checkpoints(
        &self,
        params: openengine_cluster_protocol::RunCheckpointsParams,
    ) -> Result<openengine_cluster_protocol::RunCheckpointsResult, CheckpointError> {
        self.checkpoint_reads.fetch_add(1, Ordering::SeqCst);
        let start = params.after.as_ref().map_or(0, |id| {
            self.inventory
                .iter()
                .position(|entry| &entry.checkpoint_id == id)
                .unwrap()
                + 1
        });
        // A short page forces public recovery to consume the complete inventory.
        let checkpoints = self
            .inventory
            .iter()
            .skip(start)
            .take(1)
            .cloned()
            .collect::<Vec<_>>();
        Ok(openengine_cluster_protocol::RunCheckpointsResult {
            run_id: params.run_id.clone(),
            part_id: params.run_id,
            controller: None,
            next_after: (start + checkpoints.len() < self.inventory.len())
                .then(|| checkpoints.last().unwrap().checkpoint_id.clone()),
            checkpoints,
        })
    }
    async fn destroy_or_confirm_absent(
        &self,
        run: &RunId,
        exit: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        self.runtime.destroy_or_confirm_absent(run, exit).await
    }
}

/// These runs keep no checkpoint: asking for the history of one is a test error.
fn no_checkpoints(_: &RunId, id: &CheckpointId) -> Result<Cursor, CheckpointError> {
    panic!("no test selects checkpoint {}", id.as_str())
}

async fn started(ledger: &Arc<FakeRunLedger>, key: &str) -> RunId {
    let mut request = request_with_key(Value::Null, key);
    request.run_id = RunId::new(uuid::Uuid::now_v7().to_string());
    persist_request(ledger.as_ref(), &request).await;
    ledger
        .append(&request.run_id, vec![RunEvent::RunStarted])
        .await
        .assert_value();
    request.run_id
}

/// A run that a command suspended at its worker.
async fn suspended_source(ledger: &Arc<FakeRunLedger>, key: &str) -> RunId {
    let source = started(ledger, key).await;
    let suspension = RunSuspension::Command {
        node: NodeName::new("worker").assert_value(),
        created_at: UnixTimestampMillis::new(1).assert_value(),
    };
    ledger
        .append(&source, vec![RunEvent::Suspended { suspension }])
        .await
        .assert_value();
    source
}

/// A run whose worker crashed. Returns the run and the position just before it failed.
async fn failed_source(ledger: &Arc<FakeRunLedger>, key: &str) -> (RunId, Cursor) {
    let source = started(ledger, key).await;
    let stored = ledger.get(&source).await.assert_value().assert_value();
    append_terminal_failure(
        ledger.as_ref(),
        &stored,
        "worker_failed",
        WorkerOutcome::declared_failure(WorkerErrorCode::Crash),
    )
    .await
    .assert_value();
    (source, stored.snapshot.cursor)
}

async fn hosted(ledger: &Arc<FakeRunLedger>, host: Arc<RewindHost>) -> NativeV2PlatformController {
    NativeV2PlatformController::new_with_delivery_policy(
        ledger.clone(),
        host,
        DeliveryPolicy::Optional,
    )
    .await
    .assert_value()
}

fn in_part(part: &RunId, cursor: &Cursor) -> Cursor {
    crate::native_v2_observability::lineage::part_cursor(part, cursor)
}

fn start_of(part: &RunId) -> Cursor {
    in_part(part, &crate::v2_run_ledger::initial_cursor())
}

/// The receipt a successor wrote for its own continuation: the selected checkpoint, the
/// surviving history boundary and the part it continues.
async fn receipt(
    ledger: &FakeRunLedger,
    part: &RunId,
) -> (Option<CheckpointId>, Option<Cursor>, RunId) {
    let vector = ledger
        .owned_continuation(part)
        .await
        .assert_value()
        .assert_value();
    match vector.content {
        RunVectorContent::Continuation {
            checkpoint_id,
            history_through,
            resumed_from,
        } => (checkpoint_id, history_through, resumed_from),
        other => panic!("a successor's own receipt is a continuation: {other:?}"),
    }
}

fn selecting(source: &RunId, successor: &str, from: RunResumeFrom) -> RunResumeParams {
    let mut params = resume_params(source);
    params.successor_run_id = RunId::new(successor);
    params.from = Some(from);
    params
}

fn refusal(error: &NativeV2PlatformError) -> &str {
    match error {
        NativeV2PlatformError::InvalidRequest(message) => message,
        other => panic!("expected a refusal the caller can correct: {other}"),
    }
}

#[tokio::test]
async fn a_suspended_run_restarts_at_the_graph_entry_with_its_history_cut_to_the_start() {
    let (ledger, _, runtime) = runtime_parts(Arc::new(FakeDriver::new(Behavior::Complete)));
    let source = suspended_source(&ledger, "restarted").await;
    assert!(
        ledger
            .get(&source)
            .await
            .assert_value()
            .assert_value()
            .admitted
            .public_run_id
            .is_none()
    );
    let host = RewindHost::new(runtime, no_checkpoints);
    let controller = hosted(&ledger, host.clone()).await;

    let resumed = controller
        .resume(selecting(&source, "restart", RunResumeFrom::Restart {}))
        .await
        .assert_value();
    assert_eq!(resumed.resumed_from, source);
    assert_eq!(resumed.current_part_id, resumed.run_id);
    assert_eq!(
        ledger
            .get(&resumed.run_id)
            .await
            .assert_value()
            .assert_value()
            .admitted
            .public_run_id,
        Some(source.clone())
    );
    // A restart continues nothing: the host is asked for the latest files, not for the
    // suspended continuation, and every earlier event of the run is discarded.
    assert_eq!(
        host.reserved(),
        vec![(
            source.clone(),
            resumed.run_id.clone(),
            CheckpointRestoreSelection::Latest,
            false
        )]
    );
    assert_eq!(
        receipt(&ledger, &resumed.run_id).await,
        (None, Some(start_of(&source)), source.clone())
    );
    assert!(matches!(
        terminal(&controller, &resumed.run_id).await,
        TerminalResult::Succeeded { .. }
    ));
    // The plain continuation of a suspended run, by contrast, discards nothing.
    let continued = suspended_source(&ledger, "continued").await;
    let next = controller
        .resume({
            let mut params = resume_params(&continued);
            params.successor_run_id = RunId::new("continuation");
            params
        })
        .await
        .assert_value();
    assert_eq!(
        host.reserved()[1],
        (
            continued.clone(),
            next.run_id.clone(),
            CheckpointRestoreSelection::Continue,
            false
        )
    );
    assert_eq!(
        receipt(&ledger, &next.run_id).await,
        (None, None, continued)
    );
}

#[tokio::test]
async fn discarding_files_on_a_suspended_run_needs_a_checkpoint_or_the_graph_entry() {
    let (ledger, _, runtime) = runtime_parts(Arc::new(FakeDriver::new(Behavior::Complete)));
    let source = suspended_source(&ledger, "suspended").await;
    let (failed, _) = failed_source(&ledger, "failed").await;
    let host = RewindHost::new(runtime, no_checkpoints);
    let controller = hosted(&ledger, host.clone()).await;

    // Continuing where the run stopped names no saved files to go back to.
    let mut params = resume_params(&source);
    params.discard_workspace_changes = Some(true);
    let error = controller.resume(params.clone()).await.assert_error();
    assert_eq!(
        refusal(&error),
        "file discard requires a checkpoint or root selection"
    );
    assert_eq!(ledger.list().await.assert_value().len(), 2);
    assert!(host.reserved().is_empty());

    params.from = Some(RunResumeFrom::Restart {});
    let restarted = controller.resume(params).await.assert_value();
    // A failed run has no continuation to keep, so its default resume may discard files.
    let mut params = resume_params(&failed);
    params.successor_run_id = RunId::new("retry");
    params.discard_workspace_changes = Some(true);
    let retried = controller.resume(params).await.assert_value();
    assert_eq!(
        host.reserved(),
        vec![
            (
                source,
                restarted.run_id,
                CheckpointRestoreSelection::Latest,
                true
            ),
            (
                failed.clone(),
                retried.run_id.clone(),
                CheckpointRestoreSelection::Latest,
                true
            ),
        ]
    );
    assert_eq!(
        receipt(&ledger, &retried.run_id).await,
        (None, Some(start_of(&failed)), failed)
    );
}

#[tokio::test]
async fn a_checkpoint_selection_hands_the_successor_the_history_boundary_its_host_kept() {
    let (ledger, _, runtime) = runtime_parts(Arc::new(FakeDriver::new(Behavior::Complete)));
    let (source, before_failure) = failed_source(&ledger, "rewound").await;
    let kept = CheckpointId::new("before-the-worker").assert_value();
    let boundary = in_part(&source, &before_failure);
    let asked = Arc::new(StdMutex::new(Vec::new()));
    let host = RewindHost::new(runtime, {
        let (asked, boundary) = (asked.clone(), boundary.clone());
        move |run, id| {
            asked.lock().assert_value().push((run.clone(), id.clone()));
            Ok(boundary.clone())
        }
    });
    let controller = hosted(&ledger, host.clone()).await;

    let selection = RunResumeFrom::Checkpoint {
        checkpoint_id: kept.clone(),
    };
    let resumed = controller
        .resume(selecting(&source, "rewind", selection))
        .await
        .assert_value();
    assert_eq!(
        *asked.lock().assert_value(),
        vec![(source.clone(), kept.clone())]
    );
    assert_eq!(
        host.reserved(),
        vec![(
            source.clone(),
            resumed.run_id.clone(),
            CheckpointRestoreSelection::Checkpoint {
                checkpoint_id: kept.clone()
            },
            false
        )]
    );
    assert_eq!(
        receipt(&ledger, &resumed.run_id).await,
        (Some(kept), Some(boundary), source)
    );
}

#[tokio::test]
async fn a_checkpoint_boundary_outside_the_surviving_history_is_refused_before_a_successor() {
    let (ledger, _, runtime) = runtime_parts(Arc::new(FakeDriver::new(Behavior::Complete)));
    let (source, _) = failed_source(&ledger, "misplaced").await;
    let host = RewindHost::new(runtime, |_, _| {
        Ok(start_of(&RunId::new("a-part-of-another-run")))
    });
    let controller = hosted(&ledger, host.clone()).await;

    let selection = RunResumeFrom::Checkpoint {
        checkpoint_id: CheckpointId::new("elsewhere").assert_value(),
    };
    let error = controller
        .resume(selecting(&source, "rewind", selection))
        .await
        .assert_error();
    assert!(
        matches!(
            error,
            NativeV2PlatformError::Ledger(RunLedgerError::InvalidCursor)
        ),
        "{error}"
    );
    assert_eq!(ledger.list().await.assert_value().len(), 1);
    assert!(host.reserved().is_empty());
}

/// A recovery point in the shape that earlier releases saved: no exact history boundary.
fn save_point_without_boundary(catalog: &std::path::Path, id: &CheckpointId) {
    let points = catalog.join("points");
    std::fs::create_dir_all(&points).assert_value();
    let digest = Sha256::digest(id.as_str().as_bytes());
    let point = json!({
        "version": 1,
        "seedFormat": 1,
        "snapshot": uuid::Uuid::now_v7().to_string(),
        "descriptor": {
            "checkpointId": id, "sequence": 1, "node": "worker",
            "mapIndices": [], "loopIterations": [], "createdAt": 1
        }
    });
    std::fs::write(
        points.join(format!("{digest:x}.json")),
        serde_json::to_vec(&point).assert_value(),
    )
    .assert_value();
}

#[tokio::test]
async fn a_checkpoint_without_an_exact_history_boundary_is_refused_with_the_restart_it_leaves() {
    let (ledger, _, runtime) = runtime_parts(Arc::new(FakeDriver::new(Behavior::Complete)));
    let (source, _) = failed_source(&ledger, "earlier-version").await;
    let catalog = tempfile::tempdir().assert_value();
    let legacy = CheckpointId::new("saved-by-an-earlier-version").assert_value();
    save_point_without_boundary(catalog.path(), &legacy);
    let directory = catalog.path().to_owned();
    let host = RewindHost::new(runtime, move |_, id| {
        checkpoint_history_through(&CheckpointRestore {
            directory: directory.clone(),
            restore_workspace: false,
            selection: CheckpointRestoreSelection::Checkpoint {
                checkpoint_id: id.clone(),
            },
        })
    });
    let controller = hosted(&ledger, host.clone()).await;

    let selection = RunResumeFrom::Checkpoint {
        checkpoint_id: legacy,
    };
    let error = controller
        .resume(selecting(&source, "rewind", selection))
        .await
        .assert_error();
    let message = refusal(&error);
    assert!(
        message.contains("earlier Zeroshot version") && message.contains("--restart"),
        "{message}"
    );
    // A checkpoint that the host cannot read at all is the host's failure, not the caller's.
    let selection = RunResumeFrom::Checkpoint {
        checkpoint_id: CheckpointId::new("never-saved").assert_value(),
    };
    let error = controller
        .resume(selecting(&source, "rewind", selection))
        .await
        .assert_error();
    assert!(
        matches!(error, NativeV2PlatformError::Checkpoint(_)),
        "{error}"
    );
    assert_eq!(ledger.list().await.assert_value().len(), 1);
    assert!(host.reserved().is_empty());

    // The refusal names the way out, and that way is open.
    let restarted = controller
        .resume(selecting(&source, "restart", RunResumeFrom::Restart {}))
        .await
        .assert_value();
    assert_eq!(
        receipt(&ledger, &restarted.run_id).await,
        (None, Some(start_of(&source)), source)
    );
}

#[tokio::test]
async fn a_successor_id_whose_first_attempt_lost_its_reservation_cannot_be_reused() {
    let (ledger, _, runtime) = runtime_parts(Arc::new(FakeDriver::new(Behavior::Complete)));
    let (source, _) = failed_source(&ledger, "retried").await;
    let host = RewindHost::new(runtime, no_checkpoints);
    let controller = hosted(&ledger, host.clone()).await;

    host.refuse_reservations.store(true, Ordering::SeqCst);
    let params = resume_params(&source);
    let error = controller.resume(params.clone()).await.assert_error();
    assert!(
        matches!(
            error,
            NativeV2PlatformError::Allocation(CapsuleAllocationUnavailable::Runtime)
        ),
        "{error}"
    );
    // The refused attempt is recorded as a failed run of its own and has released its claim.
    assert!(matches!(
        terminal(&controller, &params.successor_run_id).await,
        TerminalResult::Failed { .. }
    ));
    controller
        .wait_runtime_settled(&params.successor_run_id)
        .await;
    host.refuse_reservations.store(false, Ordering::SeqCst);
    let error = controller.resume(params.clone()).await.assert_error();
    assert!(
        matches!(
            error,
            NativeV2PlatformError::Ledger(RunLedgerError::RunIdConflict)
        ),
        "{error}"
    );
    assert!(host.reserved().is_empty());

    // The source stayed resumable under a new successor id.
    let mut retry = params;
    retry.successor_run_id = RunId::new("second-attempt");
    let resumed = controller.resume(retry).await.assert_value();
    assert_eq!(host.reserved()[0].1, resumed.run_id);
}

#[tokio::test]
async fn a_public_resume_refuses_retired_physical_selectors_before_dispatch() {
    let harness = harness(Behavior::Complete).await;
    let (source, _) = failed_source(&harness.ledger, "addressed").await;
    let mut params = serde_json::to_value(resume_params(&source)).assert_value();
    params["partId"] = json!("another-part");
    assert!(serde_json::from_value::<RunResumeParams>(params).is_err());
    assert_eq!(harness.ledger.list().await.assert_value().len(), 1);
}

fn answers() -> [RunResumeFrom; 2] {
    [
        RunResumeFrom::Answer {
            request_id: None,
            signals: BTreeMap::new(),
            output: Value::Null,
        },
        RunResumeFrom::Expiry { request_id: None },
    ]
}

#[tokio::test]
async fn a_host_without_questions_refuses_answers_and_expiries_before_reading_the_run() {
    let harness = harness(Behavior::Complete).await;
    for from in answers() {
        // The run does not even exist: the host's refusal comes first.
        let params = selecting(&RunId::new("never-submitted"), "successor", from);
        let error = harness.controller.resume(params).await.assert_error();
        assert_eq!(
            refusal(&error),
            "host does not enable openengine.request-ask/v1"
        );
    }
}

#[tokio::test]
async fn an_answer_is_refused_for_a_run_that_failed_instead_of_asking() {
    let (ledger, _, runtime) = runtime_parts(Arc::new(FakeDriver::new(Behavior::Complete)));
    let (source, _) = failed_source(&ledger, "failed").await;
    let allocator = Arc::new(SuspensionAllocator::new(runtime));
    let controller = NativeV2PlatformController::new_with_delivery_policy(
        ledger.clone(),
        allocator.clone(),
        DeliveryPolicy::Optional,
    )
    .await
    .assert_value();
    for from in answers() {
        let error = controller
            .resume(selecting(&source, "successor", from))
            .await
            .assert_error();
        assert_eq!(refusal(&error), "answer requires a suspended run");
    }
    assert_eq!(ledger.list().await.assert_value().len(), 1);
    assert!(allocator.successors.lock().assert_value().is_empty());
}
