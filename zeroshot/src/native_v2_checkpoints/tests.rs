use std::fs;
use std::path::PathBuf;

use openengine_cluster_protocol::{PositiveInteger, RunId, WorkerErrorCode, WorkerOutcome};
use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::json;

use super::*;
use crate::full_v1_reducer::{ExecutionId, HistoryPosition, NodeInstanceId, StructuralOccurrence};

#[path = "restore_tests.rs"]
mod restore_tests;

#[test]
fn workspace_discard_rejects_redirected_roots_before_removing_catalogs() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("checkpoints");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("index.json"), "[]").unwrap();
    let outside = root.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("sentinel"), "unrelated").unwrap();
    let repository = root.path().join("repository");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &repository).unwrap();
    #[cfg(windows)]
    assert!(
        std::process::Command::new("cmd.exe")
            .args(["/c", "mklink", "/J"])
            .arg(&repository)
            .arg(&outside)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(discard_workspace_lineage(&directory, &repository).is_err());
    assert_eq!(
        fs::read_to_string(outside.join("sentinel")).unwrap(),
        "unrelated"
    );
    assert_eq!(
        fs::read_to_string(directory.join("index.json")).unwrap(),
        "[]"
    );
    #[cfg(unix)]
    fs::remove_file(repository).unwrap();
    #[cfg(windows)]
    fs::remove_dir(repository).unwrap();
}

struct Fixture {
    _root: tempfile::TempDir,
    directory: PathBuf,
    workspace: PathBuf,
    store: ResticCheckpointStore,
}

impl Fixture {
    fn new() -> Self {
        let root =
            tempfile::tempdir_in(std::env::temp_dir().canonicalize().assert_value()).assert_value();
        let directory = root.path().join("checkpoints");
        let workspace = root.path().join("workspace");
        fs::create_dir(&workspace).assert_value();
        fs::write(workspace.join("source"), "initial").assert_value();
        let store = fake_checkpoint_store(
            root.path(),
            directory.clone(),
            workspace.clone(),
            BTreeSet::from([NodeName::new("writer").assert_value()]),
        );
        Self {
            _root: root,
            directory,
            workspace,
            store,
        }
    }

    fn points(&self) -> Vec<RunCheckpoint> {
        list(
            &self.directory,
            RunCheckpointsParams {
                part_id: None,
                run_id: RunId::new("checkpoint-store-tests"),
                after: None,
                limit: None,
            },
        )
        .assert_value()
        .checkpoints
    }

    fn selection(&self, point: &RunCheckpoint) -> CheckpointRestore {
        CheckpointRestore {
            restore_workspace: true,
            directory: self.directory.clone(),
            selection: CheckpointRestoreSelection::Checkpoint {
                checkpoint_id: point.checkpoint_id.clone(),
            },
        }
    }

    async fn restore(&self, checkpoint: &RunCheckpoint) -> Vec<DurableExecution> {
        restore(&self.selection(checkpoint), &self.workspace)
            .await
            .unwrap_or_else(|error| panic!("checkpoint restore failed: {error:?}"))
    }

    async fn input_checkpoint(&self, node: &str) -> RunCheckpoint {
        self.store.enter(&boundary(node), &[]).await.assert_value();
        self.points().remove(0)
    }

    async fn restore_latest(&self) -> Vec<DurableExecution> {
        restore(
            &CheckpointRestore {
                restore_workspace: true,
                directory: self.directory.clone(),
                selection: CheckpointRestoreSelection::Latest,
            },
            &self.workspace,
        )
        .await
        .unwrap_or_else(|error| panic!("latest restore failed: {error:?}"))
    }

    fn snapshot_count(&self) -> usize {
        fs::read_dir(self.directory.join("snapshots"))
            .assert_value()
            .count()
    }

    fn source(&self) -> String {
        fs::read_to_string(self.workspace.join("source")).assert_value()
    }

    fn restic_control(&self, name: &str) -> PathBuf {
        self._root.path().join("repository").join(name)
    }
}

#[cfg(unix)]
#[tokio::test]
async fn capture_removes_readonly_copied_directories_from_disposable_staging() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    let readonly = fixture.workspace.join("readonly");
    fs::create_dir(&readonly).assert_value();
    fs::write(readonly.join("source"), "retained").assert_value();
    fs::set_permissions(&readonly, fs::Permissions::from_mode(0o555)).assert_value();

    fixture.input_checkpoint("writer").await;

    assert_eq!(
        fs::read_dir(fixture.directory.join("staging"))
            .assert_value()
            .count(),
        0
    );
    assert_eq!(
        fs::metadata(&readonly).assert_value().permissions().mode() & 0o777,
        0o555
    );
    fs::set_permissions(&readonly, fs::Permissions::from_mode(0o700)).assert_value();
}

#[tokio::test]
async fn catalog_pages_exclusively_and_rejects_invalid_or_unknown_cursors() {
    let fixture = Fixture::new();
    let first = fixture.input_checkpoint("writer").await;
    let snapshot = catalog::point(&fixture.directory, &first.checkpoint_id)
        .assert_value()
        .snapshot;
    for node in ["reader", "writer"] {
        catalog::publish(
            &fixture.directory,
            boundary(node),
            snapshot.clone(),
            (Vec::new(), None),
        )
        .assert_value();
    }

    let run_id = RunId::new("checkpoint-pages");
    assert_eq!(
        catalog::list(
            &fixture.directory,
            RunCheckpointsParams {
                part_id: None,
                run_id: run_id.clone(),
                after: None,
                limit: Some(0),
            },
        )
        .unwrap_err()
        .0
        .kind(),
        std::io::ErrorKind::InvalidData
    );

    let first_page = catalog::list(
        &fixture.directory,
        RunCheckpointsParams {
            part_id: None,
            run_id: run_id.clone(),
            after: None,
            limit: Some(1),
        },
    )
    .assert_value();
    assert_eq!(first_page.checkpoints, vec![first.clone()]);
    assert_eq!(first_page.next_after, Some(first.checkpoint_id.clone()));

    let tail = catalog::list(
        &fixture.directory,
        RunCheckpointsParams {
            part_id: None,
            run_id: run_id.clone(),
            after: first_page.next_after,
            limit: Some(100),
        },
    )
    .assert_value();
    assert_eq!(tail.run_id, run_id);
    assert_eq!(tail.checkpoints.len(), 2);
    assert!(tail.next_after.is_none());

    let error = catalog::list(
        &fixture.directory,
        RunCheckpointsParams {
            part_id: None,
            run_id: RunId::new("checkpoint-pages"),
            after: Some(CheckpointId::new("unknown-checkpoint").assert_value()),
            limit: Some(1),
        },
    )
    .unwrap_err();
    assert_eq!(error.0.kind(), std::io::ErrorKind::InvalidData);
}

#[tokio::test]
async fn catalog_rejects_tampered_point_identity_and_format_and_malformed_metadata() {
    let fixture = Fixture::new();
    let checkpoint = fixture.input_checkpoint("writer").await;
    let point_path = fs::read_dir(fixture.directory.join("points"))
        .assert_value()
        .next()
        .assert_value()
        .assert_value()
        .path();
    let original: serde_json::Value =
        serde_json::from_slice(&fs::read(&point_path).assert_value()).assert_value();

    let mut incompatible = original.clone();
    incompatible["version"] = json!(RECOVERY_POINT_FORMAT + 1);
    fs::write(
        &point_path,
        serde_json::to_vec(&incompatible).assert_value(),
    )
    .assert_value();
    assert_eq!(
        catalog::point(&fixture.directory, &checkpoint.checkpoint_id)
            .unwrap_err()
            .0
            .kind(),
        std::io::ErrorKind::InvalidData
    );

    let mut mismatched = original;
    mismatched["descriptor"]["checkpointId"] = json!("different-checkpoint");
    fs::write(&point_path, serde_json::to_vec(&mismatched).assert_value()).assert_value();
    assert_eq!(
        catalog::point(&fixture.directory, &checkpoint.checkpoint_id)
            .unwrap_err()
            .0
            .kind(),
        std::io::ErrorKind::InvalidData
    );

    fs::write(fixture.directory.join("index.json"), b"{").assert_value();
    assert_eq!(
        catalog::list(
            &fixture.directory,
            RunCheckpointsParams {
                part_id: None,
                run_id: RunId::new("malformed-catalog"),
                after: None,
                limit: None,
            },
        )
        .unwrap_err()
        .0
        .kind(),
        std::io::ErrorKind::InvalidData
    );
}

#[test]
fn catalog_atomic_write_removes_temporary_data_when_serialization_fails() {
    let root = tempfile::tempdir().assert_value();
    let directory = root.path().join("catalog");
    let destination = directory.join("point.json");
    let invalid_json_object = std::collections::BTreeMap::from([(vec![0_u8], ())]);
    let error = catalog::write_atomic(&destination, &invalid_json_object).unwrap_err();
    assert_eq!(error.0.kind(), std::io::ErrorKind::InvalidData);
    assert!(!destination.exists());
    assert_eq!(fs::read_dir(directory).assert_value().count(), 0);
}

#[tokio::test]
async fn restart_restores_latest_workspace_without_reading_the_checkpoint_seed() {
    let fixture = Fixture::new();
    let point = fixture.input_checkpoint("writer").await;
    fs::write(
        catalog::seed_path(&fixture.directory, &point.checkpoint_id),
        "incompatible seed",
    )
    .assert_value();
    fs::write(fixture.workspace.join("source"), "partial failed write").assert_value();

    let seed = fixture.restore_latest().await;

    assert!(seed.is_empty());
    assert_eq!(fixture.source(), "initial");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn restore_stages_beside_a_workspace_on_another_filesystem() {
    use std::os::unix::fs::MetadataExt as _;

    let state = tempfile::tempdir().assert_value();
    let Ok(workspace_root) = tempfile::Builder::new()
        .prefix("zeroshot-restore-")
        .tempdir_in("/dev/shm")
    else {
        return;
    };
    if state.path().metadata().assert_value().dev()
        == workspace_root.path().metadata().assert_value().dev()
    {
        return;
    }
    let workspace = workspace_root.path().join("workspace");
    let directory = state.path().join("checkpoints");
    fs::create_dir(&workspace).assert_value();
    fs::write(workspace.join("source"), "saved").assert_value();
    let store = fake_checkpoint_store(
        state.path(),
        directory.clone(),
        workspace.clone(),
        BTreeSet::from([NodeName::new("writer").assert_value()]),
    );
    store.enter(&boundary("writer"), &[]).await.assert_value();
    let point = list(
        &directory,
        RunCheckpointsParams {
            part_id: None,
            run_id: RunId::new("cross-filesystem"),
            after: None,
            limit: None,
        },
    )
    .assert_value()
    .checkpoints
    .remove(0);
    fs::write(workspace.join("source"), "corrupt").assert_value();

    restore(
        &CheckpointRestore {
            restore_workspace: true,
            directory,
            selection: CheckpointRestoreSelection::Checkpoint {
                checkpoint_id: point.checkpoint_id,
            },
        },
        &workspace,
    )
    .await
    .assert_value();

    assert_eq!(
        fs::read_to_string(workspace.join("source")).assert_value(),
        "saved"
    );
}

fn boundary(node: &str) -> ExecutionBoundary {
    ExecutionBoundary {
        node: NodeName::new(node).assert_value(),
        map_indices: Vec::new(),
        loop_iterations: Vec::new(),
        attempt: 1,
    }
}

fn settled(node: &str, sequence: u64) -> DurableExecution {
    let occurrence = StructuralOccurrence {
        node: boundary(node).node,
        map_indices: Vec::new(),
    };
    DurableExecution {
        origin_run_id: None,
        branch: None,
        delivery_state: None,
        dispatch_position: HistoryPosition::new(sequence * 2).assert_value(),
        node_instance: NodeInstanceId::new(sequence).assert_value(),
        execution: ExecutionId::new(sequence).assert_value(),
        occurrence,
        attempt: PositiveInteger::new(1).assert_value(),
        input: json!({"input": node}),
        state: DurableExecutionState::Settled {
            position: HistoryPosition::new(sequence * 2 + 1).assert_value(),
            outcome: WorkerOutcome::Verified {
                output: json!({"output": node}),
                artifacts: Vec::new(),
            },
        },
    }
}

#[tokio::test]
async fn input_checkpoints_restore_matching_workspace_bytes_and_execution_history() {
    let fixture = Fixture::new();
    assert!(!fixture.directory.exists());
    fixture
        .store
        .enter(&boundary("writer"), &[])
        .await
        .assert_value();
    fs::write(fixture.workspace.join("source"), "writer output").assert_value();
    let history = vec![settled("writer", 1)];
    fixture
        .store
        .enter(&boundary("reader"), &history)
        .await
        .assert_value();
    let points = fixture.points();
    assert_eq!(points.len(), 2);
    assert_eq!(fixture.snapshot_count(), 2);
    fs::write(fixture.workspace.join("failed-only"), "partial").assert_value();
    assert!(fixture.restore(&points[0]).await.is_empty());
    assert_eq!(fixture.source(), "initial");
    assert!(!fixture.workspace.join("failed-only").exists());
    assert_eq!(fixture.restore(&points[1]).await, history);
    assert_eq!(fixture.source(), "writer output");
}

#[tokio::test]
async fn forward_branch_checkpoint_keeps_the_entry_workspace_selectable() {
    let fixture = Fixture::new();
    let mut group = boundary("group");
    group.attempt = 0;
    fixture.store.enter(&group, &[]).await.unwrap();
    fs::write(fixture.workspace.join("source"), "completed sibling").unwrap();
    let mut parked = settled("timer", 2);
    parked.state = DurableExecutionState::Active;
    parked.branch = Some(Box::new(crate::full_v1_reducer::BranchCheckpoint {
        voided_wait: None,
        received_files: false,
        boundary: group,
        suspension: Some(
            serde_json::from_value(json!({
                "reason":"wait","node":"timer","createdAt":10,"wait":{"dueAt":100}
            }))
            .unwrap(),
        ),
    }));
    let history = [settled("writer", 1), parked];
    fixture.store.suspend(&history, &[]).await.unwrap();
    let points = fixture.points();
    assert_eq!(points.len(), 1);
    // Simulate losing the controller after capturing the forward workspace but before
    // publishing its latest pointer. Recovery must publish the original bytes.
    fs::remove_file(fixture.directory.join("latest.json")).unwrap();
    fs::write(fixture.workspace.join("source"), "later edit").unwrap();
    let reopened = ResticCheckpointStore::reopen(
        &fixture.directory,
        fixture.workspace.clone(),
        BTreeSet::from([NodeName::new("writer").unwrap()]),
    )
    .unwrap();
    reopened.suspend(&history, &[]).await.unwrap();
    assert_eq!(fixture.snapshot_count(), 2);
    fixture.restore_latest().await;
    assert_eq!(fixture.source(), "completed sibling");
    assert!(fixture.restore(&points[0]).await.is_empty());
    assert_eq!(fixture.source(), "initial");
}

#[tokio::test]
async fn readonly_visits_share_snapshot_bytes_but_keep_distinct_input_histories() {
    let fixture = Fixture::new();
    let writer_history = vec![settled("writer", 1)];
    fixture
        .store
        .enter(&boundary("reader"), &writer_history)
        .await
        .assert_value();
    let mut reader_history = writer_history.clone();
    reader_history.push(settled("reader", 2));
    fixture
        .store
        .enter(&boundary("reviewer"), &reader_history)
        .await
        .assert_value();
    let points = fixture.points();
    assert_eq!(points.len(), 2);
    assert_eq!(fixture.snapshot_count(), 1);
    assert_eq!(fixture.restore(&points[0]).await, writer_history);
    assert_eq!(fixture.restore(&points[1]).await, reader_history);
}

#[tokio::test]
async fn repeated_map_batches_publish_one_input_checkpoint_for_the_atomic_group() {
    let fixture = Fixture::new();
    let mut group = boundary("map-group");
    group.loop_iterations = vec![2];
    fixture.store.enter(&group, &[]).await.assert_value();
    fs::write(fixture.workspace.join("source"), "first batch output").assert_value();
    let mut writer = settled("writer", 1);
    writer.occurrence.map_indices = vec![0];
    fixture.store.enter(&group, &[writer]).await.assert_value();
    let points = fixture.points();
    assert_eq!(points.len(), 1);
    assert_eq!(points[0].loop_iterations, vec![2]);
    assert_eq!(fixture.snapshot_count(), 1);
    assert!(fixture.restore(&points[0]).await.is_empty());
    assert_eq!(fixture.source(), "initial");
}

#[tokio::test]
async fn final_partial_workspace_does_not_replace_the_failed_visits_input_checkpoint() {
    let fixture = Fixture::new();
    let point = fixture.input_checkpoint("writer").await;
    fs::write(fixture.workspace.join("source"), "partial failed edits").assert_value();
    let mut writer = settled("writer", 1);
    writer.state = DurableExecutionState::Settled {
        position: HistoryPosition::new(3).assert_value(),
        outcome: WorkerOutcome::declared_failure(WorkerErrorCode::Refusal),
    };
    fixture.store.finish(&[writer]).await.assert_value();
    assert_eq!(fixture.points().len(), 1);
    assert_eq!(fixture.snapshot_count(), 2);
    assert!(fixture.restore(&point).await.is_empty());
    assert_eq!(fixture.source(), "initial");
    assert!(fixture.restore_latest().await.is_empty());
    assert_eq!(fixture.source(), "partial failed edits");
}

#[tokio::test]
async fn active_executions_cannot_publish_or_finish_a_checkpoint() {
    let fixture = Fixture::new();
    let mut active = settled("writer", 1);
    active.state = DurableExecutionState::Active;
    assert!(
        fixture
            .store
            .enter(&boundary("reader"), std::slice::from_ref(&active))
            .await
            .is_err()
    );
    assert!(fixture.store.finish(&[active]).await.is_err());
    assert!(!fixture.directory.exists());
}

#[tokio::test]
async fn failed_backup_does_not_publish_and_the_prior_checkpoint_stays_restorable() {
    let fixture = Fixture::new();
    let point = fixture.input_checkpoint("writer").await;
    fs::write(fixture.workspace.join("source"), "uncommitted update").assert_value();
    fs::write(fixture.restic_control("fail-backup"), "fail").assert_value();

    assert!(
        fixture
            .store
            .enter(&boundary("reader"), &[settled("writer", 1)])
            .await
            .is_err()
    );
    assert_eq!(fixture.points(), std::slice::from_ref(&point));
    assert_eq!(fixture.snapshot_count(), 1);

    fs::remove_file(fixture.restic_control("fail-backup")).assert_value();
    fixture.restore(&point).await;
    assert_eq!(fixture.source(), "initial");
}

/// Hosted preparation drops a pending restore on force-stop or at its timeout and then cleans up
/// the workspace. Replacement must therefore never run beside a restore that is still pending.
#[tokio::test]
async fn restore_without_a_stop_request_replaces_the_workspace_within_one_poll() {
    use std::future::Future;
    use std::task::Poll;

    let fixture = Fixture::new();
    let point = fixture.input_checkpoint("writer").await;
    fs::write(fixture.workspace.join("source"), "live edits").assert_value();
    let selection = fixture.selection(&point);
    let mut restoring = std::pin::pin!(restore(&selection, &fixture.workspace));

    loop {
        let polled =
            std::future::poll_fn(|context| Poll::Ready(restoring.as_mut().poll(context))).await;
        if let Poll::Ready(result) = polled {
            result.assert_value();
            break;
        }
        // A replacement that had moved off this future would finish during this pause.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(
            fixture.source(),
            "live edits",
            "the workspace changed while its restore was still pending"
        );
    }

    assert_eq!(fixture.source(), "initial");
}

#[tokio::test(flavor = "current_thread")]
async fn unborn_git_checkpoint_restores_without_a_stop_receiver() {
    for attempt in [false, true] {
        let fixture = Fixture::new();
        let git = |args: &[&str]| {
            let result = std::process::Command::new("git")
                .current_dir(&fixture.workspace)
                .args(args)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&result.stderr)
            );
            result.stdout
        };
        git(&["init", "--initial-branch=unborn"]);
        git(&["add", "source"]);
        let point = fixture.input_checkpoint("writer").await;
        fs::write(fixture.workspace.join("source"), "later edits").unwrap();
        git(&["add", "source"]);
        let selection = fixture.selection(&point);
        if attempt {
            restore_attempt(
                &selection,
                &fixture.workspace,
                RestoreAttempt {
                    owner: &RunId::new("0199f33f-3b44-7d21-9000-000000000001"),
                    deadline: Instant::now() + std::time::Duration::from_secs(60),
                },
            )
            .await
            .unwrap();
        } else {
            restore(&selection, &fixture.workspace).await.unwrap();
        }
        assert_eq!(fixture.source(), "initial");
        assert_eq!(git(&["symbolic-ref", "HEAD"]), b"refs/heads/unborn\n");
        assert_eq!(git(&["show", ":source"]), b"initial");
        assert!(
            !std::process::Command::new("git")
                .current_dir(&fixture.workspace)
                .args(["rev-parse", "--verify", "HEAD"])
                .output()
                .unwrap()
                .status
                .success()
        );
    }
}

#[tokio::test]
async fn failed_restore_does_not_touch_the_live_workspace_and_can_be_retried() {
    let fixture = Fixture::new();
    let point = fixture.input_checkpoint("writer").await;
    fs::write(fixture.workspace.join("source"), "live edits").assert_value();
    fs::write(fixture.restic_control("fail-restore"), "fail").assert_value();

    assert!(
        restore(&fixture.selection(&point), &fixture.workspace,)
            .await
            .is_err()
    );
    assert_eq!(fixture.source(), "live edits");

    fs::remove_file(fixture.restic_control("fail-restore")).assert_value();
    fixture.restore(&point).await;
    assert_eq!(fixture.source(), "initial");
}

#[tokio::test]
async fn invalid_restic_snapshot_mapping_is_rejected_before_workspace_changes() {
    let fixture = Fixture::new();
    let point = fixture.input_checkpoint("writer").await;
    let mapping = fs::read_dir(fixture.directory.join("snapshots"))
        .assert_value()
        .next()
        .assert_value()
        .assert_value()
        .path();
    fs::write(mapping, br#"{"format":1,"resticSnapshot":"../repository"}"#).assert_value();
    fs::write(fixture.workspace.join("source"), "live edits").assert_value();

    assert!(
        restore(&fixture.selection(&point), &fixture.workspace,)
            .await
            .is_err()
    );
    assert_eq!(fixture.source(), "live edits");
}

#[tokio::test]
async fn storage_identity_and_snapshot_formats_fail_closed_without_losing_the_prior_point() {
    let fixture = Fixture::new();
    let point = fixture.input_checkpoint("writer").await;
    let storage_path = fixture.directory.join("storage.json");
    let storage: serde_json::Value =
        serde_json::from_slice(&fs::read(&storage_path).assert_value()).assert_value();
    let mapping_path = fs::read_dir(fixture.directory.join("snapshots"))
        .assert_value()
        .next()
        .assert_value()
        .assert_value()
        .path();
    let mapping: serde_json::Value =
        serde_json::from_slice(&fs::read(&mapping_path).assert_value()).assert_value();

    let mut changed_storage = storage.clone();
    changed_storage["repository"] = json!(fixture._root.path().join("other-repository"));
    fs::write(
        &storage_path,
        serde_json::to_vec(&changed_storage).assert_value(),
    )
    .assert_value();
    let reopened = fake_checkpoint_store(
        fixture._root.path(),
        fixture.directory.clone(),
        fixture.workspace.clone(),
        BTreeSet::from([NodeName::new("writer").assert_value()]),
    );
    assert!(
        reopened
            .enter(&boundary("reader"), &[settled("writer", 1)])
            .await
            .is_err()
    );
    assert_eq!(fixture.points(), vec![point.clone()]);

    let restore_metadata = || {
        fs::write(&storage_path, serde_json::to_vec(&storage).assert_value()).assert_value();
        fs::write(&mapping_path, serde_json::to_vec(&mapping).assert_value()).assert_value();
    };
    for (path, original) in [(&storage_path, &storage), (&mapping_path, &mapping)] {
        restore_metadata();
        let mut incompatible = original.clone();
        incompatible["format"] = json!(STORAGE_FORMAT + 1);
        fs::write(path, serde_json::to_vec(&incompatible).assert_value()).assert_value();
        assert!(validate_selection(&fixture.selection(&point)).is_err());
    }

    restore_metadata();
    fs::write(fixture.workspace.join("source"), "live edits").assert_value();
    fixture.restore(&point).await;
    assert_eq!(fixture.source(), "initial");
}

#[tokio::test]
async fn real_restic_deduplicates_incremental_stages_and_restores_the_latest_bytes() {
    let Some(executable) = std::env::var_os("ZEROSHOT_RESTIC") else {
        return;
    };
    let root = tempfile::tempdir().assert_value();
    let directory = root.path().join("checkpoints");
    let repository = root.path().join("lineage");
    let workspace = root.path().join("workspace");
    fs::create_dir(&workspace).assert_value();
    let mut bytes = vec![0_u8; 32 * 1024 * 1024];
    let mut value = 0x9e37_79b9_7f4a_7c15_u64;
    for chunk in bytes.chunks_mut(8) {
        value ^= value << 7;
        value ^= value >> 9;
        value ^= value << 8;
        chunk.copy_from_slice(&value.to_le_bytes()[..chunk.len()]);
    }
    fs::write(workspace.join("large.bin"), &bytes).assert_value();
    let program = restic::ResticProgram::test(PathBuf::from(executable), Vec::new()).assert_value();
    let store = ResticCheckpointStore::with_program(ResticCheckpointStoreTestConfig {
        directory: directory.clone(),
        repository: repository.clone(),
        workspace: workspace.clone(),
        writers: BTreeSet::from([NodeName::new("writer").assert_value()]),
        program,
    });

    store.enter(&boundary("writer"), &[]).await.assert_value();
    bytes[..4096].fill(0xa5);
    fs::write(workspace.join("large.bin"), &bytes).assert_value();
    store
        .enter(&boundary("reader"), &[settled("writer", 1)])
        .await
        .assert_value();

    let points = list(
        &directory,
        RunCheckpointsParams {
            part_id: None,
            run_id: RunId::new("real-restic-test"),
            after: None,
            limit: None,
        },
    )
    .assert_value()
    .checkpoints;
    fs::write(workspace.join("large.bin"), "corrupt live workspace").assert_value();
    restore(
        &CheckpointRestore {
            restore_workspace: true,
            directory: directory.clone(),
            selection: CheckpointRestoreSelection::Checkpoint {
                checkpoint_id: points[1].checkpoint_id.clone(),
            },
        },
        &workspace,
    )
    .await
    .assert_value();
    assert_eq!(fs::read(workspace.join("large.bin")).assert_value(), bytes);
    assert_eq!(
        fs::read_dir(directory.join("staging"))
            .assert_value()
            .count(),
        0
    );

    fn stored_bytes(path: &std::path::Path) -> u64 {
        let metadata = fs::symlink_metadata(path).assert_value();
        if metadata.is_dir() {
            fs::read_dir(path)
                .assert_value()
                .map(|entry| stored_bytes(&entry.assert_value().path()))
                .sum()
        } else {
            metadata.len()
        }
    }
    let repository_bytes = stored_bytes(&repository);
    let two_full_copies = (bytes.len() * 2) as u64;
    assert!(
        repository_bytes < two_full_copies * 3 / 4,
        "Restic used {repository_bytes} bytes for {two_full_copies} bytes of full copies"
    );
}

#[tokio::test]
async fn attempt_restores_own_their_stage_and_remove_only_that_stage() {
    let fixture = Fixture::new();
    let point = fixture.input_checkpoint("writer").await;
    let selection = fixture.selection(&point);
    let owner = RunId::new(uuid::Uuid::now_v7().to_string());
    let parent = fixture.workspace.parent().assert_value().to_owned();
    let owned = parent.join(format!(".zeroshot-restore-{}", owner.as_str()));
    let unrelated = parent.join(format!(".zeroshot-restore-{}", uuid::Uuid::now_v7()));
    for stage in [&owned, &unrelated] {
        fs::create_dir(stage).assert_value();
        fs::write(stage.join("partial"), "interrupted extraction").assert_value();
    }
    fs::write(fixture.workspace.join("source"), "live edits").assert_value();

    let seed = restore_attempt(
        &selection,
        &fixture.workspace,
        RestoreAttempt {
            owner: &owner,
            deadline: Instant::now() + std::time::Duration::from_secs(60),
        },
    )
    .await
    .assert_value();

    assert!(seed.is_empty());
    assert_eq!(fixture.source(), "initial");
    assert!(!owned.exists() && unrelated.exists());
    fs::create_dir(&owned).assert_value();
    remove_restore_stage(&fixture.workspace, &owner).assert_value();
    assert!(!owned.exists() && unrelated.exists());
    assert!(remove_restore_stage(&fixture.workspace, &RunId::new("../outside")).is_err());
}

#[tokio::test]
async fn damaged_selected_seed_fails_before_the_workspace_changes() {
    let fixture = Fixture::new();
    let point = fixture.input_checkpoint("writer").await;
    fs::write(
        catalog::seed_path(&fixture.directory, &point.checkpoint_id),
        "incompatible seed",
    )
    .assert_value();
    fs::write(fixture.workspace.join("source"), "live edits").assert_value();
    let selection = fixture.selection(&point);

    assert!(pin(&selection).is_err());
    let error = restore(&selection, &fixture.workspace).await.unwrap_err();
    assert!(
        error
            .to_string()
            .contains("reading the execution seed failed"),
        "{error}"
    );
    assert_eq!(fixture.source(), "live edits");
}

fn acknowledged_checkpoint(
    execution: &mut crate::full_v1_reducer::DurableExecution,
) -> &mut crate::native_v2_contract::DeliveryCheckpoint {
    let Some(crate::full_v1_reducer::DeliveryHistory::Acknowledged(checkpoint)) =
        &mut execution.delivery_state
    else {
        panic!("expected checkpoint-only history");
    };
    checkpoint
}

#[tokio::test]
async fn workspace_checkpoint_restores_owned_delivery_receipts_independently_of_worker_output() {
    let fixture = Fixture::new();
    fixture.input_checkpoint("writer").await;
    let mut delivery = settled("deliver", 1);
    let status = crate::native_v2_runner::test_support::delivery_progress();
    delivery.delivery_state = Some(crate::full_v1_reducer::DeliveryHistory::Observed {
        status: status.clone(),
        checkpoint: Some(crate::native_v2_runner::test_support::delivery_checkpoint(
            json!({"github":[["thread","verified-version","reply-id"]]}),
            2,
        )),
    });
    let mut later_repair = settled("writer", 2);
    if let DurableExecutionState::Settled { outcome, .. } = &mut later_repair.state {
        *outcome = WorkerOutcome::Verified {
            output: json!({"reviewResponses":[]}),
            artifacts: Vec::new(),
        };
    }
    let history = vec![delivery, later_repair];
    fixture
        .store
        .enter(&boundary("reader"), &history)
        .await
        .assert_value();
    let point = fixture.points().pop().assert_value();
    let restored = fixture.restore(&point).await;
    assert_eq!(restored, history);
    assert!(restored[0].delivery_checkpoint().is_some());
    assert_eq!(restored[0].delivery_progress(), Some(status.as_ref()));
    fixture.store.finish(&history).await.assert_value();
    assert!(
        fixture.restore_latest().await.is_empty(),
        "a restart imports no checkpoint seed"
    );
    let recovered = ResticCheckpointStore::with_program(ResticCheckpointStoreTestConfig {
        directory: fixture.directory.join("successor"),
        repository: fixture.store.repository.clone(),
        workspace: fixture.workspace.clone(),
        writers: fixture.store.writers.clone(),
        program: fixture.store.program.clone(),
    });
    assert_eq!(
        recovered.delivery_state().await.assert_value(),
        restored[0].delivery_checkpoint().cloned()
    );
    let mut older = history.clone();
    older[0].delivery_state = Some(crate::full_v1_reducer::DeliveryHistory::Acknowledged(
        crate::native_v2_runner::test_support::delivery_checkpoint(json!({"github":[]}), 1),
    ));
    recovered
        .enter(&boundary("writer"), &older)
        .await
        .assert_value();
    assert_eq!(
        recovered.delivery_state().await.assert_value(),
        restored[0].delivery_checkpoint().cloned(),
        "rewinding graph history cannot roll back external-effect facts"
    );
}

#[tokio::test]
async fn disabled_workspace_snapshots_keep_newest_delivery_generation_and_discard_only_owned_metadata()
 {
    let root = tempfile::tempdir().assert_value();
    let repository = root.path().join("lineage");
    let history =
        crate::native_v2_runner::test_support::delivery_history(json!({"receipts":"verified"}));
    let original = DeliveryCheckpointStore::new(repository.clone());
    original
        .enter(&boundary("worker"), &history)
        .await
        .assert_value();
    drop(original);
    let recovered = DeliveryCheckpointStore::new(repository.clone());
    recovered
        .enter(&boundary("deliver"), &[])
        .await
        .assert_value();
    let mut older = history.clone();
    acknowledged_checkpoint(&mut older[0]).generation = PositiveInteger::new(1).assert_value();
    recovered.finish(&older).await.assert_value();
    assert_eq!(
        recovered.delivery_state().await.assert_value(),
        history[0].delivery_checkpoint().cloned()
    );
    let mut conflict = history.clone();
    acknowledged_checkpoint(&mut conflict[0]).state = json!({"receipts":"conflicting"});
    assert!(recovered.finish(&conflict).await.is_err());
    assert_eq!(
        recovered.delivery_state().await.assert_value(),
        history[0].delivery_checkpoint().cloned()
    );
    assert_eq!(std::fs::read_dir(&repository).assert_value().count(), 1);
    std::fs::write(repository.join("unrelated"), "retained").assert_value();
    recovered.discard().await.assert_value();
    recovered.discard().await.assert_value();
    assert!(recovered.delivery_state().await.assert_value().is_none());
    assert!(repository.join("unrelated").is_file());
}

#[tokio::test]
async fn delivery_only_retention_does_not_capture_workspace_and_keeps_generation_fences() {
    let fixture = Fixture::new();
    let latest = crate::native_v2_runner::test_support::delivery_checkpoint(
        json!({"owned":"verified revision"}),
        2,
    );
    fixture
        .store
        .retain_delivery_state(&latest)
        .await
        .assert_value();
    let older = crate::native_v2_runner::test_support::delivery_checkpoint(json!({}), 1);
    fixture
        .store
        .retain_delivery_state(&older)
        .await
        .assert_value();
    assert_eq!(
        fixture.store.delivery_state().await.assert_value(),
        Some(latest)
    );
    let conflict = crate::native_v2_runner::test_support::delivery_checkpoint(json!({}), 2);
    assert!(
        fixture
            .store
            .retain_delivery_state(&conflict)
            .await
            .is_err()
    );
    assert!(!fixture.store.directory.join("latest.json").exists());
    assert!(!fixture.store.directory.join("index.json").exists());
}

#[tokio::test]
async fn stopped_snapshot_operations_preserve_acknowledged_delivery_generation() {
    for final_snapshot in [false, true] {
        let fixture = Fixture::new();
        let (_stop, stopping) = tokio::sync::watch::channel(true);
        let store = fixture.store.with_stop_request(Some(stopping));
        let mut history = crate::native_v2_runner::test_support::delivery_history(
            json!({"owned":"verified conversation revision"}),
        );
        acknowledged_checkpoint(&mut history[0]).generation =
            openengine_cluster_protocol::PositiveInteger::new(2).assert_value();
        let result = if final_snapshot {
            store.finish(&history).await
        } else {
            store.enter(&boundary("writer"), &history).await
        };
        assert!(result.unwrap_err().was_stopped());
        assert_eq!(
            store.delivery_state().await.assert_value(),
            history[0].delivery_checkpoint().cloned()
        );
        let recovered = DeliveryCheckpointStore::new(store.repository.clone());
        assert_eq!(
            recovered.delivery_state().await.assert_value(),
            history[0].delivery_checkpoint().cloned()
        );
        assert!(!fixture.directory.join("latest.json").exists());
        assert!(!fixture.directory.join("index.json").exists());
    }
}

#[tokio::test]
async fn unrestorable_conversations_are_distinct_from_checkpoints_without_conversations() {
    let fixture = Fixture::new();
    let node = NodeName::new("writer").assert_value();
    let reason = |files: Option<ConversationFiles>| {
        files.map(|files| {
            files
                .conversation(NodeInstanceId::new(1).assert_value(), &node)
                .err()
                .assert_value()
        })
    };
    let continued = CheckpointRestore {
        restore_workspace: true,
        directory: fixture.directory.clone(),
        selection: CheckpointRestoreSelection::Continue,
    };
    // Before the first checkpoint there is no latest pointer, and so no conversation.
    assert_eq!(
        reason(restore_checkpoint_conversations(&continued, None, &[]).await),
        None
    );
    fixture.input_checkpoint("writer").await;
    assert_eq!(
        reason(restore_checkpoint_conversations(&continued, None, &[]).await),
        None
    );
    fs::write(fixture.restic_control("fail-restore"), "fail").assert_value();
    let store = fake_checkpoint_store(
        fixture._root.path(),
        fixture.directory.clone(),
        fixture.workspace.clone(),
        BTreeSet::new(),
    )
    .with_conversation_restore(Some(continued.clone()));
    for files in [
        restore_checkpoint_conversations(&continued, None, &[]).await,
        store.restored_conversations().await,
    ] {
        assert_eq!(
            reason(files),
            Some("checkpoint conversation could not be restored")
        );
    }
}

#[tokio::test]
async fn root_restart_does_not_inherit_an_answer_or_rewind_conversation() {
    let root = tempfile::tempdir().assert_value();
    for selection in [
        CheckpointRestoreSelection::Root,
        CheckpointRestoreSelection::Latest,
    ] {
        let restore = CheckpointRestore {
            restore_workspace: false,
            directory: root.path().join("answered"),
            selection,
        };
        let source =
            successor_conversations(restore, &root.path().join("restarted")).assert_value();
        assert!(
            restore_checkpoint_conversations(&source, None, &[])
                .await
                .is_none()
        );
    }
}

#[tokio::test]
async fn git_checkpoints_restore_mutable_inputs_without_staging_them() {
    let mut fixture = Fixture::new();
    let inputs = fixture._root.path().join("run-inputs");
    fs::create_dir(&inputs).unwrap();
    fs::write(inputs.join("data.csv"), "accepted original").unwrap();
    fixture.store = fixture.store.with_file_inputs(vec![inputs.clone()]);
    let git = |args: &[&str]| {
        let result = std::process::Command::new("git")
            .current_dir(&fixture.workspace)
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    };
    git(&["init"]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "add",
        ".",
    ]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-m",
        "seed",
    ]);
    fs::write(fixture.workspace.join("normal-edit"), "workspace edit").unwrap();
    fs::write(inputs.join("data.csv"), "selected input edit").unwrap();
    let checkpoint = fixture.input_checkpoint("writer").await;
    fs::write(
        fixture.workspace.join("normal-edit"),
        "later workspace edit",
    )
    .unwrap();
    fs::write(inputs.join("data.csv"), "later input edit").unwrap();
    fixture.restore(&checkpoint).await;
    assert_eq!(
        fs::read_to_string(inputs.join("data.csv")).unwrap(),
        "selected input edit"
    );
    assert_eq!(
        fs::read_to_string(fixture.workspace.join("normal-edit")).unwrap(),
        "workspace edit"
    );
    git(&["add", "--all"]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-m",
        "delivery",
    ]);
    let files = String::from_utf8(git(&["ls-tree", "--name-only", "HEAD"])).unwrap();
    assert_eq!(files, "normal-edit\nsource\n");
    assert_eq!(
        fs::read_to_string(inputs.join("data.csv")).unwrap(),
        "selected input edit"
    );
}

#[tokio::test]
async fn retained_checkpoint_resolution_restores_from_an_owner_without_a_current_catalog() {
    let fixture = Fixture::new();
    fixture
        .store
        .prepared_root(&crate::native_v2_runner::test_support::admitted())
        .await
        .assert_value();
    let checkpoint = fixture.input_checkpoint("writer").await;
    let missing = fixture
        ._root
        .path()
        .join("failed-before-checkpoint-preparation");
    let repository = fixture._root.path().join("repository");
    for selection in [
        CheckpointRestoreSelection::Root,
        CheckpointRestoreSelection::Checkpoint {
            checkpoint_id: checkpoint.checkpoint_id.clone(),
        },
    ] {
        let selected = resolve_restore(
            CheckpointRestore {
                directory: missing.clone(),
                restore_workspace: true,
                selection,
            },
            &repository,
        )
        .assert_value();
        assert_eq!(selected.directory, fixture.directory);
        fs::write(fixture.workspace.join("source"), "current edit").assert_value();
        restore(&selected, &fixture.workspace).await.assert_value();
        assert_eq!(fixture.source(), "initial");
        assert!(
            !missing.exists(),
            "resolution does not invent successor metadata"
        );
    }
    // A successor's catalog is private storage. An ordinary directory can have another owner on
    // Windows, which `write_atomic` refuses.
    crate::execution::platform::private_directory(&missing).assert_value();
    let mut storage: serde_json::Value =
        catalog::read(&fixture.directory.join("storage.json")).assert_value();
    storage["repository"] = json!(fixture._root.path().join("foreign-repository"));
    catalog::write_atomic(&missing.join("storage.json"), &storage).assert_value();
    let source = catalog::point_path(&fixture.directory, &checkpoint.checkpoint_id);
    fs::create_dir(missing.join("points")).assert_value();
    fs::copy(
        &source,
        catalog::point_path(&missing, &checkpoint.checkpoint_id),
    )
    .assert_value();
    assert!(
        resolve_restore(
            CheckpointRestore {
                directory: missing,
                restore_workspace: false,
                selection: CheckpointRestoreSelection::Checkpoint {
                    checkpoint_id: checkpoint.checkpoint_id
                },
            },
            &repository
        )
        .is_err(),
        "a conflicting current catalog cannot select another repository"
    );
}
