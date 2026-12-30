use super::*;
use crate::native_v2_cli::CliSubscription;
use crate::native_v2_portable_controller::availability::tests::ServedEndpoint;
use crate::native_v2_runner::test_support;
use crate::v2_run_ledger::{CreateRun, RunEvent, SafeLogLine, SafeLogStream, sqlite_crash};
use openengine_cluster_protocol::{
    ClusterStatus, ControllerState, EnumLabel, GetParams, GetResult, InitializeParams,
    InitializeResult, ServerCapabilities, UnixTimestampMillis, WorkerOutcome,
};
use openengine_cluster_server::{BackendError, ClusterBackend, ConnectionContext};
use std::collections::BTreeMap;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

#[tokio::test]
async fn inbox_show_keeps_the_request_while_its_successor_is_starting() {
    super::super::recovery_claim_tests::assert_inbox_show_during_successor_startup().await;
}

#[tokio::test]
async fn inbox_reads_pending_and_expired_requests_without_continuing_them() {
    super::super::backend::request_tests::assert_local_inbox_reads_do_not_continue_requests().await;
}

#[tokio::test]
async fn missing_suspended_workspace_does_not_suggest_checkpoint_resume() {
    use super::super::local_contract_tests::{contract_submission, create_contract_run};
    use serde_json::json;

    for suspension in [
        json!({"reason":"command","node":"worker","createdAt":1000}),
        json!({"reason":"wait","node":"worker","createdAt":1000,"wait":{"dueAt":1}}),
    ] {
        let root = tempfile::tempdir().unwrap();
        let backend = LocalCliBackend::new(
            root.path().join("state"),
            "unused".into(),
            root.path().to_owned(),
            "git".into(),
        );
        let id = RunId::new(uuid::Uuid::now_v7().to_string());
        let submission = contract_submission("missing-suspended-workspace");
        let ledger = create_contract_run(&backend, &id, &submission).await;
        ledger
            .append(
                &id,
                vec![
                    RunEvent::RunStarted,
                    RunEvent::Suspended {
                        suspension: serde_json::from_value(suspension).unwrap(),
                    },
                ],
            )
            .await
            .unwrap();
        let document = LocalRecoveryDocument {
            original_input: None,
            submission,
            workspace: root.path().join("retained workspace-é"),
            delivery_receipt: None,
            local_branch: None,
            invoking_workspace: None,
            request_digest: None,
            workspace_revision: None,
            resumed_from: None,
            delivery_run_id: None,
            successor_run_id: None,
            pending_restore: None,
            workspace_checkpoints_discarded: false,
        };
        assert!(document.submission.runtime.workspace_checkpoints);
        std::fs::create_dir(&document.workspace).unwrap();
        std::fs::write(document.workspace.join("retained.txt"), "original contents").unwrap();
        let removed_workspace = root.path().join("removed-workspace");
        std::fs::rename(&document.workspace, &removed_workspace).unwrap();
        backend.write_recovery_document(&id, &document).unwrap();
        let params = RunStatusParams::new(id);
        let error = backend
            .run_resume_status(None, params.clone())
            .await
            .unwrap_err();
        assert!(matches!(error, NativeV2CliError::Usage(_)), "{error}");
        let message = error.to_string();
        for expected in [
            "no longer exists",
            &*document.workspace.to_string_lossy(),
            "restore the original workspace",
        ] {
            assert!(message.contains(expected), "{message}");
        }
        for unsupported in [
            "--restart",
            "--from-checkpoint",
            "--discard-workspace-changes",
            "empty folder",
        ] {
            assert!(!message.contains(unsupported), "{message}");
        }
        std::fs::rename(&removed_workspace, &document.workspace).unwrap();
        assert!(
            backend
                .run_resume_status(None, params)
                .await
                .unwrap()
                .workspace_recovery
                .recoverable
        );
    }
}

#[tokio::test]
async fn missing_failed_workspace_explains_restart_prerequisite_without_bypassing_restore() {
    use super::super::local_contract_tests::{contract_status, contract_submission};
    use crate::native_v2_supervisor::checkpoints::CheckpointRestoreSelection;
    use openengine_cluster_protocol::CheckpointId;

    let root = tempfile::tempdir().unwrap();
    let backend = LocalCliBackend::new(
        root.path().join("state"),
        "unused".into(),
        root.path().to_owned(),
        "git".into(),
    );
    let id = RunId::new(uuid::Uuid::now_v7().to_string());
    backend.create_run_storage(&id).unwrap();
    let submission = contract_submission("missing-failed-workspace");
    let status = contract_status(&submission, id.clone(), true);
    let mut document = LocalRecoveryDocument {
        original_input: None,
        submission,
        workspace: root.path().join("retained workspace-é"),
        delivery_receipt: None,
        local_branch: None,
        invoking_workspace: None,
        request_digest: None,
        workspace_revision: None,
        resumed_from: None,
        delivery_run_id: None,
        successor_run_id: None,
        pending_restore: None,
        workspace_checkpoints_discarded: false,
    };
    let message = backend
        .recovery_workspace_refusal(&status, &document, false)
        .await
        .unwrap()
        .unwrap();
    for expected in [
        "--from-checkpoint CHECKPOINT_ID --discard-workspace-changes",
        "make the original folder available at that path, then",
        &format!("zeroshot resume {} --restart", id.as_str()),
        "original graph entry",
        "keep the current files",
    ] {
        assert!(message.contains(expected), "{message}");
    }
    document.pending_restore = Some(PendingRestore {
        selection: CheckpointRestoreSelection::Checkpoint {
            checkpoint_id: CheckpointId::new("entry-1").unwrap(),
        },
        snapshot: serde_json::from_value(serde_json::json!(uuid::Uuid::now_v7().to_string()))
            .unwrap(),
        attempt: RunId::new(uuid::Uuid::now_v7().to_string()),
    });
    let interrupted = backend
        .recovery_workspace_refusal(&status, &document, false)
        .await
        .unwrap()
        .unwrap();
    assert!(!interrupted.contains("--restart"), "{interrupted}");
    document.pending_restore = None;
    std::fs::create_dir(&document.workspace).unwrap();
    std::fs::write(document.workspace.join("retained.txt"), "original contents").unwrap();
    assert!(
        backend
            .recovery_workspace_refusal(&status, &document, false)
            .await
            .unwrap()
            .is_none()
    );
}

struct Fixture {
    root: tempfile::TempDir,
    backend: LocalCliBackend,
    id: RunId,
    execution: openengine_cluster_protocol::ExecutionRef,
    vector: openengine_cluster_protocol::RunVector,
}

impl Fixture {
    async fn new(finished: bool, lost: bool) -> Self {
        Self::in_state(finished, lost, None).await
    }

    async fn in_state(finished: bool, lost: bool, state: Option<PathBuf>) -> Self {
        let root = tempfile::tempdir().unwrap();
        // Match the CLI's private state root, including explicit Windows ownership.
        let state = state.unwrap_or_else(|| root.path().join("state"));
        if !state.is_dir() {
            crate::execution::platform::create_private_directory(&state).unwrap();
        }
        let backend =
            LocalCliBackend::new(state, "unused".into(), root.path().to_owned(), "git".into());
        let id = RunId::new(uuid::Uuid::now_v7().to_string());
        let storage = backend.create_run_storage(&id).unwrap();
        let ledger = SqliteRunLedger::open(storage.join("runs.sqlite3")).unwrap();
        ledger
            .create_or_get(CreateRun {
                run_id: id.clone(),
                submission_key: IdempotencyKey::new(id.as_str()).unwrap(),
                submission_digest: Sha256Digest::new("a".repeat(64)).unwrap(),
                admitted: test_support::admitted(),
            })
            .await
            .unwrap();
        let reference = test_support::request(id.as_str(), "worker", (1, 1))
            .invocation
            .reference;
        let vector = openengine_cluster_protocol::RunVector {
            id: openengine_cluster_protocol::VectorId::new("recorded-vector").unwrap(),
            run_id: id.clone(),
            created_at: UnixTimestampMillis::MIN,
            content: openengine_cluster_protocol::RunVectorContent::SuspendRequest {},
        };
        let mut events = vec![
            RunEvent::RunStarted,
            test_support::node_started(&reference, serde_json::Value::Null),
            RunEvent::Vector {
                vector: vector.clone(),
            },
        ];
        // Cross bounded ledger pages, including pages with no watch status changes.
        events.extend((0..300).map(|index| RunEvent::SafeLog {
            execution: Some(reference.execution),
            timestamp: UnixTimestampMillis::MIN,
            stream: SafeLogStream::Output,
            line: SafeLogLine::new(format!("recorded {index}")).unwrap(),
            diagnostic: None,
        }));
        if finished {
            events.push(RunEvent::NodeCompleted {
                completion: crate::native_v2_contract::NodeCompletion {
                    reference,
                    outcome: WorkerOutcome::Verified {
                        output: serde_json::Value::Null,
                        artifacts: vec![],
                    },
                },
            });
            events.push(RunEvent::Terminal {
                result: TerminalResult::Succeeded {
                    output: serde_json::Value::Null,
                },
            });
        }
        ledger.append(&id, events).await.unwrap();
        let observed =
            crate::native_v2_observability::NativeV2Observability::new(Arc::new(ledger.clone()));
        let execution = observed
            .status(RunStatusParams::new(id.clone()))
            .await
            .unwrap();
        let execution = match execution.status {
            RunStatus::Running {
                active_executions, ..
            } => active_executions[0].execution.clone(),
            _ => openengine_cluster_protocol::ExecutionRef::new("finished-execution").unwrap(),
        };
        drop(ledger);
        // Even a finished run with stale readiness must bypass its controller entirely.
        let paths = backend.paths(&id).unwrap();
        let lease = ControllerLease::acquire(paths.lease()).unwrap();
        let pid = if lost {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .arg("--list")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let pid = child.id();
            child.wait().unwrap();
            pid
        } else {
            std::process::id()
        };
        let mut file = private_file(&paths.ready(), FileAccess::CreateNew).unwrap();
        use std::io::Write;
        file.write_all(
            &serde_json::to_vec(
                &crate::native_v2_portable_controller::PortableControllerReady {
                    kind: "zeroshot.portable-controller-ready/v1".into(),
                    run_id: id.clone(),
                    socket: paths.socket(),
                    pid,
                    lease_identity: Some(lease.identity()),
                },
            )
            .unwrap(),
        )
        .unwrap();
        drop(file);
        drop(lease);
        Self {
            root,
            backend,
            id,
            execution,
            vector,
        }
    }
}

#[derive(Debug, PartialEq)]
struct Entry {
    bytes: Option<Vec<u8>>,
    modified: std::time::SystemTime,
    permissions: std::fs::Permissions,
}

fn tree(path: &Path) -> BTreeMap<PathBuf, Entry> {
    let mut entries = BTreeMap::new();
    let metadata = std::fs::metadata(path).unwrap();
    if metadata.is_dir() {
        for child in std::fs::read_dir(path).unwrap() {
            entries.extend(tree(&child.unwrap().path()));
        }
    }
    entries.insert(
        path.to_owned(),
        Entry {
            bytes: metadata.is_file().then(|| {
                // Windows locks also cover reads past EOF. Metadata proves an empty lease's
                // contents without reading its locked byte range through another handle.
                if metadata.len() == 0 {
                    Vec::new()
                } else {
                    std::fs::read(path).unwrap()
                }
            }),
            modified: metadata.modified().unwrap(),
            permissions: metadata.permissions(),
        },
    );
    entries
}

fn readonly(path: &Path) {
    let metadata = std::fs::metadata(path).unwrap();
    if metadata.is_dir() {
        for child in std::fs::read_dir(path).unwrap() {
            readonly(&child.unwrap().path());
        }
    }
    let mut permissions = metadata.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        permissions.set_mode(if metadata.is_dir() { 0o500 } else { 0o400 });
    }
    #[cfg(windows)]
    permissions.set_readonly(true);
    std::fs::set_permissions(path, permissions).unwrap();
}

async fn drain<E: Send>(
    subscription: &mut ChannelSubscription<E>,
    finished: bool,
    _id: &RunId,
) -> usize {
    let mut count = 0;
    loop {
        match subscription.next().await {
            Ok(Some(CliSubscriptionItem::Event(_))) => count += 1,
            Ok(Some(CliSubscriptionItem::Closed {
                reason: SubscriptionCloseReason::Done,
            })) if finished => return count,
            Err(error) if !finished => {
                let message = error.to_string();
                assert!(message.contains("zeroshot resume RUN_ID"), "{message}");
                assert!(message.contains("zeroshot force-stop RUN_ID"), "{message}");
                assert!(message.contains("original submission ID"));
                return count;
            }
            _ => panic!("unexpected replay termination"),
        }
    }
}

#[tokio::test]
async fn inspection_leaves_read_only_running_lost_and_finished_directories_unchanged() {
    for (finished, lost) in [(false, false), (false, true), (true, true)] {
        let fixture = Fixture::new(finished, lost).await;
        sqlite_crash::interrupt(&fixture.backend.paths(&fixture.id).unwrap().ledger());
        let original = tree(fixture.root.path());
        readonly(fixture.root.path());
        let before = tree(fixture.root.path());
        let result = tokio::time::timeout(Duration::from_secs(20), async {
            let status = fixture
                .backend
                .status_local(RunStatusParams::new(fixture.id.clone()))
                .await
                .unwrap();
            assert_eq!(
                matches!(status.status, RunStatus::Finished { .. }),
                finished
            );
            if finished {
                assert!(status.controller.is_none());
            } else {
                assert_eq!(
                    status.controller.unwrap().state,
                    if lost {
                        ControllerState::Lost
                    } else {
                        ControllerState::Unknown
                    }
                );
            }
            let listed = fixture.backend.list_local().await.unwrap();
            assert_eq!(listed.runs.len(), 1);
            assert_eq!(listed.runs[0].controller.is_none(), finished);
            let checkpoints = fixture
                .backend
                .run_checkpoints(
                    None,
                    openengine_cluster_protocol::RunCheckpointsParams {
                        part_id: None,
                        run_id: fixture.id.clone(),
                        after: None,
                        limit: None,
                    },
                )
                .await
                .unwrap();
            assert_eq!(checkpoints.controller.is_none(), finished);
            vector_tests::assert_vectors(&fixture).await;
            let mut watch = fixture
                .backend
                .inspect_watch(RunWatchParams {
                    part_id: None,
                    run_id: fixture.id.clone(),
                    from_cursor: None,
                })
                .await
                .unwrap();
            assert!(drain(&mut watch, finished, &fixture.id).await >= 2);
            let mut logs = fixture
                .backend
                .inspect_logs(RunLogsParams {
                    no_follow: false,
                    tail: None,
                    through_cursor: None,
                    part_id: None,
                    run_id: fixture.id.clone(),
                    from_cursor: None,
                    execution: None,
                })
                .await
                .unwrap();
            assert_eq!(drain(&mut logs, finished, &fixture.id).await, 300);
            let attach = fixture
                .backend
                .inspect_attach(RunAttachParams {
                    part_id: None,
                    run_id: fixture.id.clone(),
                    execution: fixture.execution.clone(),
                })
                .await;
            if finished {
                assert!(attach.is_err());
            } else {
                assert_eq!(drain(&mut attach.unwrap(), false, &fixture.id).await, 300);
            }
        })
        .await;
        let after = tree(fixture.root.path());
        // Restore permissions before assertions so a failure cannot strand the fixture.
        for (path, entry) in original {
            std::fs::set_permissions(path, entry.permissions).unwrap();
        }
        result.unwrap();
        assert_eq!(before, after);
    }
}

#[tokio::test]
async fn force_of_a_recorded_terminal_needs_no_controller() {
    let fixture = Fixture::new(true, false).await;
    let before = tree(fixture.root.path());
    let forced = fixture
        .backend
        .force_once(RunForceParams::new(fixture.id.clone()))
        .await
        .unwrap();
    assert!(matches!(
        forced.status,
        RunStatus::Finished {
            terminal_result: TerminalResult::Succeeded { .. },
            ..
        }
    ));
    assert_eq!(before, tree(fixture.root.path()));
}

#[tokio::test]
async fn steer_and_suspend_leave_a_lost_run_as_recorded() {
    use crate::native_v2_cli::NativeV2CliBackend;
    let lost = Fixture::new(false, true).await;
    let before = tree(lost.root.path());
    let steer = lost
        .backend
        .run_steer(
            None,
            openengine_cluster_protocol::RunSteerParams {
                node: None,
                part_id: None,
                run_id: lost.id.clone(),
                text: "direction".into(),
                mode: openengine_cluster_protocol::SteeringMode::Standing,
            },
        )
        .await
        .map(|_| ());
    let suspend = lost
        .backend
        .run_suspend(None, RunStatusParams::new(lost.id.clone()))
        .await
        .map(|_| ());
    for result in [steer, suspend] {
        let message = result.unwrap_err().to_string();
        for expected in [
            "controller is lost",
            "zeroshot resume",
            "zeroshot force-stop",
        ] {
            assert!(message.contains(expected), "{message}");
        }
    }
    // Only resume and force-stop confirm the loss and record it.
    assert_eq!(before, tree(lost.root.path()));
}

#[tokio::test]
async fn resume_waits_for_an_ended_run_to_release_its_controller_lease() {
    let fixture = Fixture::new(true, false).await;
    let lease_path = fixture.backend.paths(&fixture.id).unwrap().lease();
    let lease = ControllerLease::acquire(lease_path.clone()).unwrap();
    let release = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        drop(lease);
    });
    let started = Instant::now();
    fixture
        .backend
        .confirm_loss_for_resume(&fixture.id)
        .await
        .unwrap();
    assert!(
        started.elapsed() >= Duration::from_millis(100),
        "the recorded end was taken as a free workspace while its controller still held it"
    );
    release.await.unwrap();

    // A controller that never lets go bounds the wait; starting the successor then reports it.
    let _held = ControllerLease::acquire(lease_path).unwrap();
    let backend = fixture
        .backend
        .clone()
        .with_ready_timeout(Duration::from_millis(100));
    tokio::time::timeout(
        Duration::from_secs(5),
        backend.confirm_loss_for_resume(&fixture.id),
    )
    .await
    .unwrap()
    .unwrap();
}

#[tokio::test]
async fn list_skips_a_run_directory_without_a_ledger() {
    use crate::native_v2_cli::NativeV2CliBackend;
    let fixture = Fixture::new(true, false).await;
    // A refused or interrupted start leaves such a directory behind.
    fixture
        .backend
        .create_run_storage(&RunId::new(uuid::Uuid::now_v7().to_string()))
        .unwrap();
    let listed = fixture
        .backend
        .run_list(None, HostedRunListPageParams::default())
        .await
        .unwrap();
    assert_eq!(listed.runs.len(), 1);
    assert_eq!(listed.runs[0].run_id, fixture.id);
    let inbox = fixture
        .backend
        .inbox_list(None, Default::default())
        .await
        .unwrap();
    assert!(inbox.requests.is_empty());
    let cursor = fixture
        .backend
        .inbox_list(
            None,
            openengine_cluster_protocol::InboxListParams {
                after: Some(RunId::new("garbage")),
                limit: None,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(cursor, NativeV2CliError::Usage(message) if message.contains("cursor")));
}

#[tokio::test]
async fn controls_refuse_a_live_pid_or_held_lease_and_only_resume_confirms_loss() {
    let live = Fixture::new(false, false).await;
    let before = tree(live.root.path());
    assert!(
        live.backend
            .confirm_loss_for_resume(&live.id)
            .await
            .is_err()
    );
    assert!(
        live.backend
            .force_once(RunForceParams::new(live.id.clone()))
            .await
            .is_err()
    );
    assert_eq!(before, tree(live.root.path()));
    let lost = Fixture::new(false, true).await;
    let lease = ControllerLease::acquire(lost.backend.paths(&lost.id).unwrap().lease()).unwrap();
    assert!(
        lost.backend
            .confirm_loss_for_resume(&lost.id)
            .await
            .is_err()
    );
    drop(lease);
    lost.backend
        .confirm_loss_for_resume(&lost.id)
        .await
        .unwrap();
    let status = lost
        .backend
        .status_local(RunStatusParams::new(lost.id.clone()))
        .await
        .unwrap();
    assert!(status.controller.is_none());
    assert!(
        matches!(status.status, RunStatus::Finished { terminal_result: TerminalResult::Failed { reason, .. }, .. } if reason.as_str() == "runtime_lost")
    );
}

async fn reconcile(fixture: &Fixture, force: bool) -> Result<(), NativeV2CliError> {
    if force {
        fixture
            .backend
            .force_once(RunForceParams::new(fixture.id.clone()))
            .await
            .map(|_| ())
    } else {
        fixture.backend.confirm_loss_for_resume(&fixture.id).await
    }
}

async fn assert_recovery_can_retry(fixture: &Fixture, force: bool, ready: &[u8]) {
    let paths = fixture.backend.paths(&fixture.id).unwrap();
    assert_eq!(std::fs::read(paths.ready()).unwrap(), ready);
    let status = fixture
        .backend
        .status_local(RunStatusParams::new(fixture.id.clone()))
        .await
        .unwrap();
    assert!(matches!(status.status, RunStatus::Running { .. }));
    assert_eq!(status.controller.unwrap().state, ControllerState::Lost);

    // A failed recovery released its claim; an intervening owner must still fence retries.
    let lease = ControllerLease::acquire(paths.lease()).unwrap();
    assert!(reconcile(fixture, force).await.is_err());
    assert_eq!(std::fs::read(paths.ready()).unwrap(), ready);
    drop(lease);

    reconcile(fixture, force).await.unwrap();
    let status = fixture
        .backend
        .read_recorded_status(RunStatusParams::new(fixture.id.clone()))
        .await
        .unwrap();
    assert!(
        matches!(status.status, RunStatus::Finished { terminal_result: TerminalResult::Failed { reason, .. }, .. } if reason.as_str() == "runtime_lost")
    );
    if !force {
        assert!(!paths.ready().exists());
    }
}

#[tokio::test]
async fn controls_preserve_readiness_when_ledger_is_read_only_and_retry() {
    for force in [false, true] {
        let fixture = Fixture::new(false, true).await;
        let paths = fixture.backend.paths(&fixture.id).unwrap();
        let ready = std::fs::read(paths.ready()).unwrap();
        let original = std::fs::metadata(paths.ledger()).unwrap().permissions();
        let mut permissions = original.clone();
        permissions.set_readonly(true);
        std::fs::set_permissions(paths.ledger(), permissions).unwrap();
        let result = reconcile(&fixture, force).await;
        std::fs::set_permissions(paths.ledger(), original).unwrap();
        assert!(result.is_err());
        assert_recovery_can_retry(&fixture, force, &ready).await;
    }
}

#[tokio::test]
async fn controls_preserve_readiness_when_loss_append_fails_and_retry() {
    for force in [false, true] {
        let fixture = Fixture::new(false, true).await;
        let paths = fixture.backend.paths(&fixture.id).unwrap();
        let ready = std::fs::read(paths.ready()).unwrap();
        let connection = rusqlite::Connection::open(paths.ledger()).unwrap();
        connection
            .execute_batch(
                "CREATE TRIGGER reject_recovery BEFORE INSERT ON v2_run_events
                 BEGIN SELECT RAISE(ABORT, 'recovery persistence refused'); END;",
            )
            .unwrap();
        assert!(reconcile(&fixture, force).await.is_err());
        connection
            .execute_batch("DROP TRIGGER reject_recovery")
            .unwrap();
        drop(connection);
        assert_recovery_can_retry(&fixture, force, &ready).await;
    }
}

/// Stands in for a live controller. Without a `status`, its status read waits for storage.
struct LiveController {
    status: Option<RunStatusResult>,
    stopped: RunStatusResult,
    forced: AtomicBool,
    force_gate: Option<Arc<ForceGate>>,
}

#[derive(Default)]
struct ForceGate {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

impl LiveController {
    fn new(status: Option<RunStatusResult>, recorded: &RunStatusResult) -> Arc<Self> {
        Arc::new(Self {
            status,
            stopped: failed(recorded, "force_stopped"),
            forced: AtomicBool::new(false),
            force_gate: None,
        })
    }
}

#[async_trait]
impl ClusterBackend for LiveController {
    async fn initialize(
        &self,
        _context: &ConnectionContext,
        _params: InitializeParams,
    ) -> Result<InitializeResult, BackendError> {
        Ok(InitializeResult::new(
            ServerCapabilities::default(),
            ClusterStatus::empty(),
        ))
    }

    async fn get(
        &self,
        _context: &ConnectionContext,
        _params: GetParams,
    ) -> Result<GetResult, BackendError> {
        Ok(GetResult::empty())
    }

    async fn run_status(
        &self,
        _context: &ConnectionContext,
        _params: RunStatusParams,
    ) -> Result<RunStatusResult, BackendError> {
        match &self.status {
            Some(status) => Ok(status.clone()),
            None => std::future::pending().await,
        }
    }

    async fn run_force(
        &self,
        _context: &ConnectionContext,
        params: RunForceParams,
    ) -> Result<RunForceResult, BackendError> {
        assert_eq!(params, RunForceParams::new(self.stopped.run_id.clone()));
        self.forced.store(true, Ordering::SeqCst);
        if let Some(gate) = &self.force_gate {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        let stopped = self
            .status
            .as_ref()
            .filter(|status| matches!(status.status, RunStatus::Finished { .. }))
            .cloned()
            .unwrap_or_else(|| self.stopped.clone());
        Ok(RunForceResult {
            workspace: None,
            steering: Default::default(),
            context_sources: Vec::new(),
            part_id: stopped.run_id.clone(),
            current_part_id: stopped.run_id.clone(),
            run_id: stopped.run_id,
            title: stopped.title,
            source: stopped.source,
            size: stopped.size,
            at_cursor: stopped.at_cursor,
            status: stopped.status,
            controller: None,
            delivery_status: stopped.delivery_status,
            workspace_recovery: stopped.workspace_recovery,
        })
    }
}

#[path = "force_tests.rs"]
mod force_tests;

#[path = "request_tests.rs"]
mod request_tests;

#[path = "vector_tests.rs"]
mod vector_tests;

fn failed(recorded: &RunStatusResult, reason: &str) -> RunStatusResult {
    let mut status = recorded.clone();
    status.status = RunStatus::Finished {
        terminal_result: TerminalResult::Failed {
            reason: EnumLabel::new(reason).unwrap(),
            context: None,
        },
        metadata: Default::default(),
    };
    status
}

#[tokio::test]
async fn force_reaches_a_live_controller_whose_status_read_waits_for_storage() {
    let fixture = Fixture::new(false, false).await;
    let params = RunStatusParams::new(fixture.id.clone());
    let recorded = fixture
        .backend
        .read_recorded_status(params.clone())
        .await
        .unwrap();
    let controller = LiveController::new(None, &recorded);
    let _endpoint = ServedEndpoint::start(
        &fixture.backend.paths(&fixture.id).unwrap(),
        controller.clone(),
    );
    // Inspection cannot tell this controller from a stalled one and never calls it lost.
    let status = fixture.backend.status_local(params).await.unwrap();
    assert!(matches!(status.status, RunStatus::Running { .. }));
    assert_eq!(status.controller.unwrap().state, ControllerState::Unknown);
    // The stop request still reaches it: a live controller stops owned work before it waits
    // for storage, so the request must not wait for a status reply first.
    let forced = tokio::time::timeout(
        Duration::from_secs(30),
        fixture
            .backend
            .force_once(RunForceParams::new(fixture.id.clone())),
    )
    .await
    .expect("the force request settles")
    .expect("the force request reaches the live controller");
    assert!(controller.forced.load(Ordering::SeqCst));
    assert!(
        matches!(forced.status, RunStatus::Finished { terminal_result: TerminalResult::Failed { reason, .. }, .. } if reason.as_str() == "force_stopped")
    );
}

#[tokio::test]
async fn an_unreadable_ledger_does_not_hide_a_responding_controller() {
    let fixture = Fixture::new(false, false).await;
    let params = RunStatusParams::new(fixture.id.clone());
    let recorded = fixture
        .backend
        .read_recorded_status(params.clone())
        .await
        .unwrap();
    let paths = fixture.backend.paths(&fixture.id).unwrap();
    std::fs::write(paths.ledger(), b"not a database").unwrap();

    // Without a controller that answers, the read error stands and nothing is written.
    let before = tree(fixture.root.path());
    assert!(fixture.backend.status_local(params.clone()).await.is_err());
    assert!(fixture.backend.list_local().await.unwrap().runs.is_empty());
    assert_eq!(before, tree(fixture.root.path()));

    // A controller that could not persist its failure still reports it.
    let unpersisted = failed(&recorded, "runtime_failed");
    let _endpoint = ServedEndpoint::start(
        &paths,
        LiveController::new(Some(unpersisted.clone()), &recorded),
    );
    let status = fixture.backend.status_local(params).await.unwrap();
    assert_eq!(status.status, unpersisted.status);
    assert!(status.controller.is_none());
    let listed = fixture.backend.list_local().await.unwrap().runs;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].status, unpersisted.status);
}

#[path = "steer_tests.rs"]
mod steer_tests;
