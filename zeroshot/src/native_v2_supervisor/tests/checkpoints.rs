use super::*;
use crate::full_v1_reducer::ExecutionBoundary;
use crate::native_v2_supervisor::checkpoints::{
    CheckpointError, CheckpointRestore, CheckpointRestoreSelection, RunCheckpointStore,
};
use openengine_cluster_protocol::RunCheckpointsParams;

#[derive(Clone, Debug)]
struct Observation {
    boundary: Option<ExecutionBoundary>,
    history: Vec<DurableExecution>,
}

pub(super) struct RecordingCheckpointStore {
    driver: Arc<FakeDriver>,
    ledger: Arc<dyn RunLedger>,
    records: StdMutex<Vec<Observation>>,
    discarded: AtomicBool,
}

impl RecordingCheckpointStore {
    pub(super) fn attach(harness: &Harness) -> (NativeV2Supervisor, Arc<Self>) {
        let store = Arc::new(Self {
            driver: harness.driver.clone(),
            ledger: harness.supervisor.ledger.clone(),
            records: StdMutex::default(),
            discarded: AtomicBool::new(false),
        });
        (
            harness
                .supervisor
                .clone()
                .with_checkpoints(Some(store.clone())),
            store,
        )
    }

    async fn record(&self, boundary: Option<ExecutionBoundary>, history: &[DurableExecution]) {
        assert_eq!(
            self.driver.state().active,
            0,
            "workspace capture overlapped a provider"
        );
        assert!(
            !history
                .iter()
                .any(|entry| matches!(entry.state, DurableExecutionState::Active))
        );
        let stored = stored_run(&self.ledger).await;
        assert!(stored.snapshot.active_executions().next().is_none());
        assert!(
            stored.snapshot.terminal.is_none(),
            "checkpoint must precede durable terminalization"
        );
        assert_eq!(durable_history(&stored.snapshot).assert_value(), history);
        self.records
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(Observation {
                boundary,
                history: history.to_vec(),
            });
    }

    fn observations(&self) -> Vec<Observation> {
        self.records
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl RunCheckpointStore for RecordingCheckpointStore {
    async fn enter_settled(
        &self,
        point: crate::native_v2_supervisor::checkpoints::SettledCheckpoint<'_>,
    ) -> Result<(), CheckpointError> {
        let stored = stored_run(&self.ledger).await;
        assert_eq!(point.run_id, &stored.snapshot.run_id);
        assert_eq!(point.through_cursor, &stored.snapshot.cursor);
        assert!(stored.snapshot.active_executions().next().is_none());
        // Exact ledger progress includes bookkeeping and controls, not just completion count.
        assert!(
            crate::v2_run_ledger::cursor_sequence(point.through_cursor).unwrap()
                >= point.history.len() as u64
        );
        self.enter(point.boundary, point.history).await
    }
    async fn suspend(
        &self,
        history: &[DurableExecution],
        _vectors: &[openengine_cluster_protocol::RunVector],
    ) -> Result<(), CheckpointError> {
        let snapshot = stored_run(&self.ledger).await.snapshot;
        assert_eq!(self.driver.state().active, 0);
        assert!(snapshot.active_executions().next().is_none());
        assert_eq!(continuation_history(&snapshot).assert_value(), history);
        self.records
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(Observation {
                boundary: None,
                history: history.to_vec(),
            });
        Ok(())
    }

    async fn retain_delivery_state(
        &self,
        _state: &crate::native_v2_contract::DeliveryCheckpoint,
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
        self.record(Some(boundary.clone()), history).await;
        Ok(())
    }

    async fn finish(&self, history: &[DurableExecution]) -> Result<(), CheckpointError> {
        self.record(None, history).await;
        Ok(())
    }

    async fn discard(&self) -> Result<(), CheckpointError> {
        assert!(stored_run(&self.ledger).await.snapshot.terminal.is_some());
        self.discarded.store(true, Ordering::SeqCst);
        Err(std::io::Error::other("simulated post-terminal cleanup failure").into())
    }
}

pub(super) fn completed_after(millis: u64) -> Behavior {
    Behavior::Complete {
        delay: Duration::from_millis(millis),
        outcome: success_for(NodeRole::Worker),
    }
}

#[tokio::test]
async fn checkpoint_shutdown_stops_before_dispatch_and_preserves_a_latched_graph_failure() {
    use crate::native_v2_supervisor::checkpoints::fake_checkpoint_store;
    for (terminal_graph, capture_root) in [(false, false), (false, true), (true, false)] {
        let root = tempfile::tempdir().assert_value();
        let workspace = root.path().join("workspace");
        std::fs::create_dir(&workspace).assert_value();
        let root_node = if terminal_graph {
            json!({"kind":"fail", "name":"failed", "reason":"rejected"})
        } else {
            sequence(vec![step("worker", 1_000), succeed("done")], null_type())
        };
        let harness = harness(
            graph(root_node, null_type()),
            Value::Null,
            FakeDriver::default(),
        )
        .await;
        let (_request, stopping) = watch::channel(true);
        let store = fake_checkpoint_store(
            root.path(),
            root.path().join("catalog"),
            workspace,
            BTreeSet::new(),
        )
        .with_root_capture_on_start(capture_root)
        .with_stop_request(Some(stopping));
        let supervisor = harness
            .supervisor
            .clone()
            .with_checkpoints(Some(Arc::new(store)));
        let terminal = supervisor.drive().await.assert_value();
        let expected_reason = if terminal_graph {
            "rejected"
        } else {
            "force_stopped"
        };
        assert!(
            matches!(terminal, TerminalResult::Failed { ref reason, .. } if reason.as_str() == expected_reason)
        );
        assert_eq!(
            stored_run(&harness.ledger).await.snapshot.terminal,
            Some(terminal)
        );
        assert!(harness.driver.state().starts.is_empty());
    }
}

pub(super) fn mapped_waves_graph() -> GraphSpec {
    let state = record_type();
    let item_work = json!({
        "kind":"seq", "name":"item_work", "state":state,
        "children":[step("first", 1_000), step("second", 1_000)], "promotedStatePaths":[]
    });
    let batch = json!({
        "kind":"map", "name":"batch", "state":state, "body":item_work,
        "over":{"source":"state", "path":["items"]}, "maxItems":3, "promotedStatePaths":[]
    });
    graph(
        sequence(
            vec![
                step("before", 1_000),
                batch,
                step("after", 1_000),
                succeed("done"),
            ],
            state.clone(),
        ),
        state,
    )
}

#[tokio::test(start_paused = true)]
async fn map_stage_waves_only_offer_the_same_group_checkpoint_when_quiescent() {
    let harness = harness(
        mapped_waves_graph(),
        json!({"items":["a","b","c"]}),
        FakeDriver::scripted([(
            "first",
            vec![
                completed_after(0),
                completed_after(25),
                completed_after(100),
            ],
        )]),
    )
    .await;
    let (supervisor, store) = RecordingCheckpointStore::attach(&harness);
    supervisor.drive().await.assert_value();
    assert!(harness.driver.max_active() >= 2);
    assert_eq!(harness.driver.starts("first"), 3);
    assert_eq!(harness.driver.starts("second"), 3);
    let observations = store.observations();
    let entries = observations
        .iter()
        .filter(|record| record.boundary.is_some())
        .collect::<Vec<_>>();
    let mut names = entries
        .iter()
        .map(|record| record.boundary.as_ref().assert_value().node.as_str())
        .collect::<Vec<_>>();
    names.dedup();
    assert_eq!(names, ["before", "batch", "after"]);
    assert!(entries.first().assert_value().history.is_empty());
    assert_eq!(entries.last().assert_value().history.len(), 7);
    let mapped = entries
        .iter()
        .filter(|record| record.boundary.as_ref().assert_value().node.as_str() == "batch")
        .collect::<Vec<_>>();
    assert!(
        mapped.len() >= 2,
        "fixture must reach a later map stage with no active task"
    );
    let first = mapped.first().assert_value();
    assert_eq!(first.history.len(), 1);
    assert!(mapped.last().assert_value().history.len() > first.history.len());
    assert!(mapped.iter().all(|point| point.boundary == first.boundary));
    assert!(observations.iter().all(|point| point.boundary.is_some()));
    assert!(store.discarded.load(Ordering::SeqCst));
}

pub(super) fn prerequisite(id: u64, node: &str, outcome: WorkerOutcome) -> DurableExecution {
    // Model the private, serialized checkpoint history with positions from the source attempt.
    serde_json::from_value(json!({
        "dispatch_position": id * 100, "node_instance": id, "execution": id,
        "occurrence": {"node": node, "mapIndices": []}, "attempt": 1, "input": null,
        "state": {"Settled": {"position": id * 100 + 1, "outcome": outcome}}
    }))
    .assert_value()
}

fn entry_boundary(name: &str, attempt: u64) -> ExecutionBoundary {
    ExecutionBoundary {
        node: name.parse().assert_value(),
        map_indices: Vec::new(),
        loop_iterations: Vec::new(),
        attempt,
    }
}

#[cfg(unix)]
const CHECKPOINT_SOCKETS: [&str; 4] = [
    "live.sock",
    "stale.sock",
    "nested/live\n\".sock",
    "nested/stale.sock",
];

#[cfg(unix)]
fn bind_checkpoint_sockets(workspace: &std::path::Path) -> Vec<std::os::unix::net::UnixListener> {
    std::fs::create_dir_all(workspace.join("nested")).assert_value();
    let mut live = Vec::new();
    for (index, path) in CHECKPOINT_SOCKETS.iter().enumerate() {
        let socket = std::os::unix::net::UnixListener::bind(workspace.join(path)).assert_value();
        if index % 2 == 0 {
            live.push(socket);
        }
    }
    live
}

#[cfg(unix)]
#[tokio::test]
async fn socket_checkpoints_allow_dispatch_and_restore_regular_files() {
    use std::os::unix::fs::{FileTypeExt, symlink};
    use crate::native_v2_supervisor::checkpoints::{fake_checkpoint_store, list, restore};

    for preexisting in [true, false] {
        // Keep Unix socket addresses short, including on macOS, and avoid redirected ancestors.
        let root =
            tempfile::tempdir_in(std::fs::canonicalize("/tmp").assert_value()).assert_value();
        let workspace = root.path().join("workspace");
        let directory = root.path().join("catalog");
        std::fs::create_dir(&workspace).assert_value();
        std::fs::write(workspace.join("regular"), b"initial").assert_value();
        let mut sockets = if preexisting {
            bind_checkpoint_sockets(&workspace)
        } else {
            Vec::new()
        };
        symlink("live.sock", workspace.join("socket-link")).assert_value();
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let harness = harness(
            graph(
                sequence(
                    vec![
                        step("writer", 10_000),
                        step("after", 10_000),
                        json!({"kind":"fail", "name":"retain", "reason":"retained"}),
                    ],
                    null_type(),
                ),
                null_type(),
            ),
            Value::Null,
            FakeDriver::scripted([("writer", vec![Behavior::Together(barrier.clone())])]),
        )
        .await;
        let store = Arc::new(fake_checkpoint_store(
            root.path(),
            directory.clone(),
            workspace.clone(),
            BTreeSet::from([NodeName::new("writer").assert_value()]),
        ));
        let supervisor = harness.supervisor.clone().with_checkpoints(Some(store));
        let drive = tokio::spawn(async move { supervisor.drive().await });
        let updated = b"checkpoint bytes\0\xff";
        let terminal = tokio::time::timeout(Duration::from_secs(10), async {
            while harness.driver.starts("writer") == 0 {
                if drive.is_finished() {
                    panic!(
                        "checkpoint failed before writer dispatch: {:?}",
                        drive.await
                    );
                }
                tokio::task::yield_now().await;
            }
            // Simulate filesystem effects while the worker holds the execution barrier.
            if !preexisting {
                sockets = bind_checkpoint_sockets(&workspace);
            }
            std::fs::write(workspace.join("regular"), updated).assert_value();
            barrier.wait().await;
            drive.await.assert_value().assert_value()
        })
        .await
        .assert_value();
        assert!(
            matches!(terminal, TerminalResult::Failed { reason, .. } if reason.as_str() == "retained")
        );
        assert_eq!(harness.driver.starts("after"), 1);
        for path in CHECKPOINT_SOCKETS {
            assert!(
                std::fs::symlink_metadata(workspace.join(path))
                    .assert_value()
                    .file_type()
                    .is_socket()
            );
        }
        assert_eq!(sockets.len(), 2);
        let mut logs = super::failure_logs::public_subscription(&harness).await;
        let records = logs.read_available().await.assert_value();
        let mut skips = records
            .iter()
            .map(|r| r.record.message.as_str())
            .filter(|line| line.starts_with("Skipping Unix socket "))
            .collect::<Vec<_>>();
        skips.sort();
        let mut expected = [
            "live.sock",
            "stale.sock",
            "nested/live%0A%22.sock",
            "nested/stale.sock",
        ]
        .iter()
        .flat_map(|path| {
            std::iter::repeat_n(
                format!("Skipping Unix socket \"{path}\" during workspace checkpoint capture",),
                if preexisting { 2 } else { 1 },
            )
        })
        .collect::<Vec<_>>();
        expected.sort();
        assert_eq!(skips, expected);

        let points = list(
            &directory,
            RunCheckpointsParams {
                part_id: None,
                run_id: RunId::new("socket-test"),
                after: None,
                limit: None,
            },
        )
        .assert_value()
        .checkpoints;
        for (node, bytes) in [
            ("writer", b"initial".as_slice()),
            ("after", updated.as_slice()),
        ] {
            let point = points
                .iter()
                .find(|p| p.node.as_str() == node)
                .assert_value();
            restore(
                &CheckpointRestore {
                    restore_workspace: true,
                    directory: directory.clone(),
                    selection: CheckpointRestoreSelection::Checkpoint {
                        checkpoint_id: point.checkpoint_id.clone(),
                    },
                },
                &workspace,
            )
            .await
            .assert_value();
            assert_eq!(
                std::fs::read(workspace.join("regular")).assert_value(),
                bytes
            );
            for path in CHECKPOINT_SOCKETS {
                assert!(std::fs::symlink_metadata(workspace.join(path)).is_err());
            }
            assert_eq!(
                std::fs::read_link(workspace.join("socket-link")).assert_value(),
                std::path::Path::new("live.sock")
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn checkpoint_socket_notices_preserve_path_bytes_within_the_log_bound() {
    use std::os::unix::ffi::OsStringExt;

    let path = std::iter::repeat_n("\x01".repeat(200), 18)
        .chain(["server.sock".to_owned()])
        .collect::<std::path::PathBuf>();
    assert!(
        format!("Skipping Unix socket {path:?} during workspace checkpoint capture").len()
            > crate::v2_run_ledger::MAX_SAFE_LOG_BYTES
    );
    let escaped = std::iter::repeat_n("%01".repeat(200), 18)
        .chain(["server.sock".to_owned()])
        .collect::<Vec<_>>()
        .join("/");
    for (path, escaped) in [
        (path, escaped),
        (
            std::ffi::OsString::from_vec(b"nested/\x01\t\n\r\"\\%\x80\xff\x1b+ .sock".to_vec())
                .into(),
            "nested/%01%09%0A%0D%22%5C%25%80%FF%1B+ .sock".to_owned(),
        ),
        (
            "nested/%01%0A%22%5C%80.sock".into(),
            "nested/%2501%250A%2522%255C%2580.sock".to_owned(),
        ),
    ] {
        let event = super::super::logging::checkpoint_skipped_socket_log(&path).assert_value();
        let RunEvent::SafeLog { line, .. } = event else {
            panic!("expected checkpoint system log");
        };
        assert!(line.as_str().is_ascii());
        assert!(line.as_str().len() <= crate::v2_run_ledger::MAX_SAFE_LOG_BYTES);
        assert_eq!(
            line.as_str(),
            format!("Skipping Unix socket \"{escaped}\" during workspace checkpoint capture"),
        );
    }
}

#[cfg(unix)]
#[test]
fn socket_checkpoint_logs_release_the_single_blocking_worker() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .assert_value();
    let result = runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let root =
                tempfile::tempdir_in(std::fs::canonicalize("/tmp").assert_value()).assert_value();
            let workspace = root.path().join("workspace");
            std::fs::create_dir(&workspace).assert_value();
            let _socket =
                std::os::unix::net::UnixListener::bind(workspace.join("live.sock")).assert_value();
            let harness = harness(
                graph(
                    sequence(vec![step("writer", 1_000), succeed("done")], null_type()),
                    null_type(),
                ),
                Value::Null,
                FakeDriver::default(),
            )
            .await;
            let stored = stored_run(&harness.ledger).await;
            let run_id = stored.snapshot.run_id;
            let ledger = Arc::new(
                crate::v2_run_ledger::sqlite::SqliteRunLedger::open_in_memory().assert_value(),
            );
            ledger
                .create_or_get(CreateRun {
                    run_id: run_id.clone(),
                    submission_key: stored.submission_key,
                    submission_digest: stored.submission_digest,
                    admitted: stored.admitted,
                })
                .await
                .assert_value();
            let store = crate::native_v2_supervisor::checkpoints::fake_checkpoint_store(
                root.path(),
                root.path().join("catalog"),
                workspace,
                BTreeSet::new(),
            );
            store.set_run_log(run_id.clone(), ledger.clone());
            store
                .enter(&entry_boundary("writer", 1), &[])
                .await
                .assert_value();
            let page = ledger.snapshot_and_tail(&run_id, None).await.assert_value();
            assert!(page.events.iter().any(|entry| matches!(
                &entry.event,
                RunEvent::SafeLog { line, .. } if line.as_str() ==
                    "Skipping Unix socket \"live.sock\" during workspace checkpoint capture"
            )));
        })
        .await
    });
    // A failed deadlock control must not make runtime destruction wait on its blocked worker.
    runtime.shutdown_background();
    result.assert_value();
}

#[cfg(unix)]
#[test]
fn checkpoint_socket_exception_preserves_unreadable_files_and_strict_copying() {
    use std::os::unix::fs::PermissionsExt;
    use openengine_cluster_testkit::assertions::AssertError;
    use crate::native_v2_supervisor::checkpoints::filesystem;

    let root = tempfile::tempdir_in(std::fs::canonicalize("/tmp").assert_value()).assert_value();
    let workspace = root.path().join("workspace");
    std::fs::create_dir(&workspace).assert_value();
    let _socket =
        std::os::unix::net::UnixListener::bind(workspace.join("live.sock")).assert_value();
    let error = crate::native_v2_capsule::provider_process::copy_workspace_entry(
        &workspace,
        &root.path().join("strict-copy"),
    )
    .assert_error();
    assert!(
        error
            .to_string()
            .contains("unsupported filesystem entry \"live.sock\"")
    );
    // Root can read mode-000 files; native CI and ordinary local users exercise this control.
    // SAFETY: geteuid only observes the test process identity.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let file = workspace.join("unreadable");
    std::fs::write(&file, b"must not be omitted").assert_value();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o0)).assert_value();
    let snapshots = root.path().join("snapshots");
    let result = filesystem::capture(&workspace, &snapshots, &());
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).assert_value();
    assert_eq!(
        result.assert_error().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert_eq!(std::fs::read_dir(snapshots).assert_value().count(), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn first_checkpoint_rejection_names_the_entry_in_public_run_logs() {
    use openengine_cluster_testkit::assertions::AssertError;
    use std::os::unix::ffi::OsStrExt;

    let root = tempfile::tempdir().assert_value();
    let workspace = root.path().join("workspace");
    std::fs::create_dir(&workspace).assert_value();
    let fifo = std::ffi::CString::new(workspace.join("dev-server.pipe").as_os_str().as_bytes())
        .assert_value();
    // SAFETY: fifo is a live NUL-terminated filename in this test's private directory.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let harness = harness(
        graph(
            sequence(vec![step("first", 1_000), succeed("done")], null_type()),
            null_type(),
        ),
        Value::Null,
        FakeDriver::default(),
    )
    .await;
    let supervisor = harness.supervisor.clone().with_checkpoints(Some(Arc::new(
        crate::native_v2_supervisor::checkpoints::fake_checkpoint_store(
            root.path(),
            root.path().join("catalog"),
            workspace,
            BTreeSet::from([NodeName::new("first").assert_value()]),
        ),
    )));
    let error = supervisor.drive().await.assert_error();
    assert!(matches!(error, NativeV2SupervisorError::Checkpoint(_)));
    supervisor
        .fail_runtime(&error.to_string(), || {})
        .await
        .assert_value();
    assert!(
        stored_run(&harness.ledger)
            .await
            .snapshot
            .executions
            .is_empty()
    );
    let mut logs = super::failure_logs::public_subscription(&harness).await;
    let records = logs.read_available().await.assert_value();
    let failure = format!(
        "Runtime failed: workspace checkpoint is unavailable: {} contains an \
         unsupported filesystem entry \"dev-server.pipe\"",
        if cfg!(target_os = "linux") {
            "candidate"
        } else {
            "workspace"
        },
    );
    assert_eq!(
        records
            .iter()
            .map(|record| record.record.message.as_str())
            .collect::<Vec<_>>(),
        [
            concat!("Zeroshot version: ", env!("CARGO_PKG_VERSION")),
            "Creating workspace checkpoint",
            failure.as_str(),
            "Run failed: runtime_failed",
        ]
    );
}

#[tokio::test]
async fn checkpoint_capture_logs_once_per_new_snapshot_and_not_for_reuse() {
    let root = tempfile::tempdir().assert_value();
    let workspace = root.path().join("workspace");
    std::fs::create_dir(&workspace).assert_value();
    let harness = harness(
        graph(
            sequence(vec![step("writer", 1_000), succeed("done")], null_type()),
            null_type(),
        ),
        Value::Null,
        FakeDriver::default(),
    )
    .await;
    let store = Arc::new(
        crate::native_v2_supervisor::checkpoints::fake_checkpoint_store(
            root.path(),
            root.path().join("catalog"),
            workspace,
            BTreeSet::from([NodeName::new("writer").assert_value()]),
        ),
    );
    let _supervisor = harness
        .supervisor
        .clone()
        .with_checkpoints(Some(store.clone()));
    store
        .enter(&entry_boundary("writer", 1), &[])
        .await
        .assert_value();
    store
        .enter(&entry_boundary("reader", 1), &[])
        .await
        .assert_value();
    store.finish(&[]).await.assert_value();
    let history = [prerequisite(7, "writer", success_for(NodeRole::Worker))];
    store
        .enter(&entry_boundary("after", 1), &history)
        .await
        .assert_value();
    let mut logs = super::failure_logs::public_subscription(&harness).await;
    let records = logs.read_available().await.assert_value();
    assert_eq!(
        records
            .iter()
            .map(|r| r.record.message.as_str())
            .collect::<Vec<_>>(),
        [
            "Creating workspace checkpoint",
            "Workspace checkpoint capture completed",
            "Creating workspace checkpoint",
            "Workspace checkpoint capture completed",
        ]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn hanging_checkpoint_logs_start_before_timeout_and_publishes_nothing() {
    use crate::native_v2_supervisor::checkpoints::{
        restic::ResticProgram, ResticCheckpointStore, ResticCheckpointStoreTestConfig,
    };
    let root = tempfile::tempdir().assert_value();
    let workspace = root.path().join("workspace");
    std::fs::create_dir(&workspace).assert_value();
    let directory = root.path().join("catalog");
    let executable = root.path().join("restic");
    let pid_path = root.path().join("pid");
    let script = format!(
        "#!/bin/sh\nfor arg in \"$@\"; do\nif [ \"$arg\" = backup ]; then\nprintf '%s' \"$$\" > '{}'\nprintf '%s' 'private checkpoint cause' >&2\nexec /bin/sleep 60\nfi\ndone\nexit 0\n",
        pid_path.display()
    );
    openengine_cluster_testkit::fixture::write_executable(&executable, &script, 0o700)
        .assert_value();
    let harness = harness(
        graph(
            sequence(vec![step("first", 1_000), succeed("done")], null_type()),
            null_type(),
        ),
        Value::Null,
        FakeDriver::default(),
    )
    .await;
    let store = Arc::new(
        ResticCheckpointStore::with_program(ResticCheckpointStoreTestConfig {
            directory: directory.clone(),
            repository: root.path().join("repository"),
            workspace,
            writers: BTreeSet::new(),
            program: ResticProgram::test(executable, Vec::new()).assert_value(),
        })
        .with_restic_deadline(tokio::time::Instant::now() + Duration::from_secs(2)),
    );
    let supervisor = harness.supervisor.clone().with_checkpoints(Some(store));
    let drive = supervisor.drive();
    tokio::pin!(drive);
    // Observe the actual ledger while the backup is still pending, rather than inspecting it
    // only after failure. No provider prerequisite or real 15-minute wait is involved.
    tokio::select! {
        result = &mut drive => panic!("capture ended before its start could be observed: {result:?}"),
        () = async {
            loop {
                if pid_path.exists() { break; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        } => {}
    }
    let mut logs = super::failure_logs::public_subscription(&harness).await;
    let records = logs.read_available().await.assert_value();
    assert!(
        records
            .iter()
            .any(|r| r.record.message.as_str() == "Creating workspace checkpoint")
    );
    let error = drive.await.unwrap_err();
    assert!(error.to_string().contains("restic backup timed out"));
    supervisor
        .fail_runtime(&error.to_string(), || {})
        .await
        .assert_value();
    let records = logs.read_available().await.assert_value();
    assert!(
        !records
            .iter()
            .any(|r| r.record.message.as_str() == "Workspace checkpoint capture completed")
    );
    assert!(!records.iter().any(|r| {
        r.record
            .message
            .as_str()
            .contains("private checkpoint cause")
    }));
    assert!(harness.driver.state().starts.is_empty());
    assert!(!directory.join("index.json").exists());
    assert!(!directory.join("latest.json").exists());
    let pid: libc::pid_t = std::fs::read_to_string(pid_path).unwrap().parse().unwrap();
    assert_ne!(unsafe { libc::kill(pid, 0) }, 0);
}

#[tokio::test]
async fn repeated_group_entry_keeps_one_catalog_point_and_its_original_workspace() {
    let root = tempfile::tempdir().assert_value();
    let workspace = root.path().join("workspace");
    let directory = root.path().join("catalog");
    std::fs::create_dir(&workspace).assert_value();
    std::fs::write(workspace.join("state"), "before map").assert_value();
    let store = crate::native_v2_supervisor::checkpoints::fake_checkpoint_store(
        root.path(),
        directory.clone(),
        workspace.clone(),
        BTreeSet::from([
            NodeName::new("first").assert_value(),
            NodeName::new("second").assert_value(),
        ]),
    );
    let boundary = entry_boundary("batch", 0);
    store.enter(&boundary, &[]).await.assert_value();
    std::fs::write(workspace.join("state"), "partial map").assert_value();
    let mut history = vec![prerequisite(1, "first", success_for(NodeRole::Worker))];
    store.enter(&boundary, &history).await.assert_value();
    std::fs::write(workspace.join("state"), "finished map").assert_value();
    history.push(prerequisite(2, "second", success_for(NodeRole::Worker)));
    store
        .enter(&entry_boundary("after", 1), &history)
        .await
        .assert_value();
    let points = crate::native_v2_supervisor::checkpoints::list(
        &directory,
        RunCheckpointsParams {
            part_id: None,
            run_id: RunId::new("catalog-test"),
            after: None,
            limit: None,
        },
    )
    .assert_value()
    .checkpoints;
    assert_eq!(
        points
            .iter()
            .map(|entry| entry.node.as_str())
            .collect::<Vec<_>>(),
        ["batch", "after"]
    );
    let first = points.first().assert_value();
    let restored = crate::native_v2_supervisor::checkpoints::restore(
        &CheckpointRestore {
            restore_workspace: true,
            directory: directory.clone(),
            selection: CheckpointRestoreSelection::Checkpoint {
                checkpoint_id: first.checkpoint_id.clone(),
            },
        },
        &workspace,
    )
    .await
    .assert_value();
    assert!(restored.is_empty());
    assert_eq!(
        std::fs::read_to_string(workspace.join("state")).assert_value(),
        "before map"
    );
    let last = points.last().assert_value();
    let restored = crate::native_v2_supervisor::checkpoints::restore(
        &CheckpointRestore {
            restore_workspace: true,
            directory,
            selection: CheckpointRestoreSelection::Checkpoint {
                checkpoint_id: last.checkpoint_id.clone(),
            },
        },
        &workspace,
    )
    .await
    .assert_value();
    assert_eq!(restored, history);
    assert_eq!(
        std::fs::read_to_string(workspace.join("state")).assert_value(),
        "finished map"
    );
}

struct ConversationCaptureMustNotRun;

#[async_trait]
impl NodeRunner for ConversationCaptureMustNotRun {
    async fn capture_conversations(
        &self,
        _run_id: &RunId,
    ) -> crate::native_v2_runner::conversations::ConversationCapture {
        panic!("delivery-only storage must not select or copy provider files");
    }

    async fn start(
        &self,
        _request: NodeRunRequest,
    ) -> Result<crate::native_v2_runner::NodeHandle, NodeRunnerError> {
        panic!("this boundary has no active executions");
    }

    async fn close_run(&self, _run_id: &RunId) {}
}

#[tokio::test]
async fn delivery_only_boundaries_and_failed_finish_skip_conversation_bytes_and_keep_receipts() {
    use crate::native_v2_supervisor::checkpoints::DeliveryCheckpointStore;
    use crate::native_v2_runner::test_support::delivery_history;
    let root = tempfile::tempdir().assert_value();
    let harness = harness(
        graph(
            json!({"kind":"fail","name":"failed","reason":"rejected"}),
            null_type(),
        ),
        Value::Null,
        FakeDriver::default(),
    )
    .await;
    let mut stored = stored_run(&harness.ledger).await;
    stored.admitted.runtime.workspace_checkpoints = false;
    let history = delivery_history(json!({"owned":"delivery receipt"}));
    let expected = history[0].delivery_checkpoint().cloned();
    harness
        .ledger
        .append(
            &harness.supervisor.run_id,
            history
                .into_iter()
                .map(|execution| RunEvent::PriorExecution { execution })
                .collect(),
        )
        .await
        .assert_value();
    let snapshot = harness
        .ledger
        .append(&harness.supervisor.run_id, vec![RunEvent::RunStarted])
        .await
        .assert_value()
        .snapshot;
    let store = Arc::new(DeliveryCheckpointStore::new(root.path().join("receipts")));
    let mut supervisor = harness.supervisor.with_checkpoints(Some(store.clone()));
    supervisor.runner = Arc::new(ConversationCaptureMustNotRun);
    let boundary = ExecutionBoundary {
        node: NodeName::new("worker").assert_value(),
        map_indices: Vec::new(),
        loop_iterations: Vec::new(),
        attempt: 1,
    };
    supervisor
        .checkpoint_boundary(&stored.admitted, &boundary)
        .await
        .assert_value();
    assert_eq!(store.delivery_state().await.assert_value(), expected);
    supervisor
        .finish_reduction(
            &stored.admitted,
            &snapshot,
            TerminalResult::Failed {
                context: None,
                reason: openengine_cluster_protocol::EnumLabel::new("rejected").assert_value(),
            },
        )
        .await
        .assert_value();
    assert_eq!(store.delivery_state().await.assert_value(), expected);
    assert_eq!(
        std::fs::read_dir(root.path().join("receipts"))
            .assert_value()
            .count(),
        1
    );
}
