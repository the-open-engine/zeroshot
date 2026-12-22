// Retaining a workspace allocates a capsule, and hosted worker containment exists only on Linux.
#![cfg(target_os = "linux")]

use super::*;
use crate::native_v2_platform::RetainedWorkspaceReservation;
fn read_recovery(path: &Path) -> Option<HostedRecoveryDocument> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

#[tokio::test]
async fn interrupted_retained_restore_requires_the_same_pinned_restore_after_restart() {
    let (mut fixture, failed, prefix) = interrupted_restore().await;
    let workspace = fixture.allocator.run_path(&failed).join("workspace");
    let aside = fixture.root.child("saved-objects");
    let document = read_recovery(&recovery_path(fixture.root.path(), &failed)).assert_value();
    assert!(document.recoverable);
    let pin = document
        .pending_restore
        .as_ref()
        .assert_value()
        .snapshot
        .clone();
    fixture.restart_allocator();
    let retry = RunId::new("restore-retry");
    assert_other_recovery_refused(&fixture, &failed, &retry).await;
    // Repointed metadata must not authorize a different immutable snapshot.
    let path = recovery_path(fixture.root.path(), &failed);
    let mut changed = read_recovery(&path).assert_value();
    changed.pending_restore.as_mut().assert_value().snapshot =
        uuid::Uuid::now_v7().to_string().try_into().assert_value();
    write_recovery(&path, &changed).assert_value();
    assert!(
        fixture
            .allocator
            .reserve_retained_workspace(RetainedWorkspaceReservation {
                source_run_id: &failed,
                run_id: &retry,
                selection: &CheckpointRestoreSelection::Root,
                restore_workspace: true,
            })
            .await
            .is_err()
    );
    write_recovery(&path, &document).assert_value();
    fs::remove_file(workspace.join(".git/objects").join(&prefix)).assert_value();
    fs::rename(&aside, workspace.join(".git/objects").join(prefix)).assert_value();
    fixture
        .allocator
        .reserve_retained_workspace(RetainedWorkspaceReservation {
            source_run_id: &failed,
            run_id: &retry,
            selection: &CheckpointRestoreSelection::Root,
            restore_workspace: true,
        })
        .await
        .assert_value();
    assert_eq!(
        read_recovery(&recovery_path(fixture.root.path(), &retry))
            .assert_value()
            .pending_restore
            .assert_value()
            .snapshot,
        pin
    );
    let mut request = fixture.retained_request(&failed, &retry, CheckpointRestoreSelection::Root);
    request.restore_workspace = true;
    let capsule = fixture
        .allocator
        .allocate_from_retained(request)
        .await
        .assert_value();
    assert!(
        read_recovery(&recovery_path(fixture.root.path(), &retry))
            .assert_value()
            .pending_restore
            .is_none()
    );
    let restored = fixture.allocator.run_path(&retry).join("workspace");
    assert!(!restored.join("untracked.txt").exists());
    let fsck = Command::new("/usr/bin/git")
        .arg("-C")
        .arg(&restored)
        .args(["fsck", "--no-dangling"])
        .output()
        .assert_value();
    assert!(fsck.status.success(), "{fsck:?}");
    finish_checkpoints(&capsule).await;
    capsule
        .cleanup
        .destroy_or_confirm_absent(RunRuntimeExit::Failed)
        .await
        .assert_value();
    fixture.allocator.reconcile_test_recovery();
    assert!(
        read_recovery(&recovery_path(fixture.root.path(), &retry))
            .assert_value()
            .pending_restore
            .is_none(),
        "reconciliation must not restore the predecessor's cleared marker"
    );
    assert_keep_after_repair(&fixture, &retry).await;
}

#[tokio::test]
async fn missing_mcp_binding_refuses_resume_before_acceptance_or_workspace_handoff() {
    use crate::v2_run_ledger::{CreateRun, fake::FakeRunLedger};
    use openengine_cluster_protocol::{
        NodeRuntimeBinding, RunResumeParams, RunResumeRuntime, WorkerErrorCode, WorkerOutcome,
    };

    let fixture = CheckoutFixture::new("").await;
    let workspace = fixture.retain_untracked_workspace().await;
    let source = &fixture.run_id;
    let successor = RunId::new("missing-mcp");
    let mut replacement = fixture.admitted.clone();
    let NodeRuntimeBinding::Agent { mcp, .. } = replacement
        .runtime
        .nodes
        .get_mut(&NodeName::new("work").assert_value())
        .assert_value()
    else {
        panic!("expected work agent");
    };
    *mcp = serde_json::from_value(json!({"board":["read_card"]})).assert_value();

    // An allocation without a prior reservation must also check before moving the source.
    let mut request =
        fixture.retained_request(source, &successor, CheckpointRestoreSelection::Root);
    request.admitted = &replacement;
    request.restore_workspace = true;
    assert!(matches!(
        fixture.allocator.allocate_from_retained(request).await,
        Err(RetainedAllocationUnavailable::Settled(
            CapsuleAllocationUnavailable::Runtime
        ))
    ));
    let ledger = Arc::new(FakeRunLedger::new());
    let submission = submission(
        runtime(BTreeSet::new()),
        &fixture._repository.main_revision,
        "checkout-recovery",
    );
    ledger
        .create_or_get(CreateRun {
            run_id: source.clone(),
            submission_digest: submission_digest(&submission).assert_value(),
            submission_key: submission.submission_key,
            admitted: fixture.admitted,
        })
        .await
        .assert_value();
    let failed = ledger.get(source).await.assert_value().assert_value();
    let failure = crate::native_v2_supervisor::logging::terminal_failure_events(
        &failed.snapshot,
        "worker_failed",
        WorkerOutcome::declared_failure(WorkerErrorCode::Crash),
    )
    .assert_value();
    ledger.append(source, failure).await.assert_value();
    let allocator = Arc::new(fixture.allocator);
    let controller = NativeV2PlatformController::new_with_delivery_policy(
        ledger.clone(),
        allocator.clone(),
        DeliveryPolicy::Optional,
    )
    .await
    .assert_value();
    let error = controller
        .resume(RunResumeParams {
            part_id: source.clone(),
            successor_run_id: successor.clone(),
            runtime: Some(RunResumeRuntime::Exact {
                runtime: replacement.runtime,
            }),
            ..RunResumeParams::new(source.clone())
        })
        .await
        .err()
        .assert_value();
    assert!(
        matches!(
            &error, NativeV2PlatformError::InvalidRequest(message)
            if message.contains("MCP") && message.contains("work") && message.contains("board")
        ),
        "{error:?}"
    );
    assert!(ledger.get(&successor).await.assert_value().is_none());
    let recovery = allocator.workspace_recovery(source).await;
    assert!(recovery.recoverable);
    assert!(recovery.successor_run_id.is_none());
    assert!(!allocator.run_path(&successor).exists());
    assert_eq!(
        fs::read_to_string(workspace.join("untracked.txt")).assert_value(),
        "resume me\n"
    );
}

#[tokio::test]
async fn root_file_discard_without_a_prepared_root_is_refused_before_the_workspace_is_claimed() {
    let fixture = CheckoutFixture::new("").await;
    let workspace = fixture.retain_untracked_workspace().await;
    // A run retained by a release that did not capture the prepared root has no root snapshot.
    fs::remove_file(checkpoint_directory(fixture.root.path(), &fixture.run_id).join("root.json"))
        .assert_value();
    let successor = RunId::new("root-discard");
    assert!(
        fixture
            .allocator
            .reserve_retained_workspace(RetainedWorkspaceReservation {
                source_run_id: &fixture.run_id,
                run_id: &successor,
                selection: &CheckpointRestoreSelection::Latest,
                restore_workspace: true,
            })
            .await
            .is_err()
    );
    let mut request = fixture.retained_request(
        &fixture.run_id,
        &successor,
        CheckpointRestoreSelection::Latest,
    );
    request.restore_workspace = true;
    assert!(
        fixture
            .allocator
            .allocate_from_retained(request)
            .await
            .is_err()
    );
    let recovery = fixture.allocator.workspace_recovery(&fixture.run_id).await;
    assert!(
        recovery.recoverable,
        "the refusal must not claim the source"
    );
    assert!(recovery.successor_run_id.is_none());
    assert_eq!(
        fs::read_to_string(workspace.join("untracked.txt")).assert_value(),
        "resume me\n"
    );
    assert!(!fixture.allocator.run_path(&successor).exists());
    // Keeping the current files installs no snapshot and stays available.
    fixture
        .allocator
        .reserve_retained_workspace(RetainedWorkspaceReservation {
            source_run_id: &fixture.run_id,
            run_id: &successor,
            selection: &CheckpointRestoreSelection::Latest,
            restore_workspace: false,
        })
        .await
        .assert_value();
    fixture.assert_claimed_by(&successor).await;
}

async fn interrupted_restore() -> (CheckoutFixture, RunId, std::ffi::OsString) {
    let fixture = CheckoutFixture::new("").await;
    let workspace = fixture.retain_untracked_workspace().await;
    // Stop publication after the working tree has already been replaced.
    let objects = workspace.join(".git/objects");
    let prefix = fs::read_dir(&objects)
        .assert_value()
        .map(|entry| entry.assert_value().file_name())
        .find(|name| name.len() == 2)
        .assert_value();
    let aside = fixture.root.child("saved-objects");
    fs::rename(objects.join(&prefix), &aside).assert_value();
    fs::write(objects.join(&prefix), "not a directory").assert_value();
    let failed = RunId::new("partial-restore");
    let mut request =
        fixture.retained_request(&fixture.run_id, &failed, CheckpointRestoreSelection::Root);
    request.restore_workspace = true;
    assert!(matches!(
        fixture.allocator.allocate_from_retained(request).await,
        Err(RetainedAllocationUnavailable::Settled(
            CapsuleAllocationUnavailable::Runtime
        ))
    ));
    fixture.assert_claimed_by(&failed).await;
    let workspace = fixture.allocator.run_path(&failed).join("workspace");
    assert!(
        !workspace.join("untracked.txt").exists(),
        "replacement must have started"
    );
    (fixture, failed, prefix)
}

async fn assert_other_recovery_refused(fixture: &CheckoutFixture, failed: &RunId, retry: &RunId) {
    let workspace = fixture.allocator.run_path(failed).join("workspace");
    for (selection, discard) in [
        (CheckpointRestoreSelection::Latest, false),
        (CheckpointRestoreSelection::Root, false),
        (CheckpointRestoreSelection::Continue, false),
        (
            CheckpointRestoreSelection::Checkpoint {
                checkpoint_id: CheckpointId::new("other-point").assert_value(),
            },
            true,
        ),
    ] {
        assert!(
            fixture
                .allocator
                .reserve_retained_workspace(RetainedWorkspaceReservation {
                    source_run_id: failed,
                    run_id: retry,
                    selection: &selection,
                    restore_workspace: discard,
                })
                .await
                .is_err()
        );
        let mut request = fixture.retained_request(failed, retry, selection);
        request.restore_workspace = discard;
        assert!(
            fixture
                .allocator
                .allocate_from_retained(request)
                .await
                .is_err()
        );
        assert!(workspace.exists());
        assert!(
            fixture
                .allocator
                .workspace_recovery(failed)
                .await
                .successor_run_id
                .is_none()
        );
    }
}

async fn assert_keep_after_repair(fixture: &CheckoutFixture, retry: &RunId) {
    // Once repaired, keeping the current workspace is available again.
    let final_id = RunId::new("keep-after-repair");
    let request = fixture.retained_request(retry, &final_id, CheckpointRestoreSelection::Latest);
    let capsule = fixture
        .allocator
        .allocate_from_retained(request)
        .await
        .assert_value();
    finish_checkpoints(&capsule).await;
    capsule
        .cleanup
        .destroy_or_confirm_absent(RunRuntimeExit::Completed)
        .await
        .assert_value();
}
