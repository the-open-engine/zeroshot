use super::*;
use crate::native_v2_files::inputs::InputAdmission;
use crate::native_v2_platform::CapsuleAllocator;
use openengine_cluster_protocol::PayloadType;
use serde_json::json;

#[tokio::test]
async fn completed_run_reopens_without_recreating_released_inputs_or_its_workspace() {
    let root =
        tempfile::tempdir_in(std::env::temp_dir().canonicalize().assert_value()).assert_value();
    let state = private_directory(root.path(), "state");
    let runs = private_directory(&state, "runs");
    let run = RunId::new("completed-input-recovery");
    let storage = private_directory(&runs, run.as_str());
    let workspace = private_directory(root.path(), "workspace");
    std::fs::write(workspace.join("output"), "live output").assert_value();
    let original = root.path().join("original.csv");
    std::fs::write(&original, "accepted bytes").assert_value();
    let files = crate::native_v2_cli::files::workspace_files(&state).assert_value();
    let frozen = files
        .freeze_file_inputs(InputAdmission {
            run_id: &run,
            owner: &run,
            key: &IdempotencyKey::new("accepted-input").assert_value(),
            schema: &PayloadType::Filepath,
            value: &json!(original),
            local_root: Some(root.path()),
        })
        .assert_value();
    let accepted = PathBuf::from(frozen.value.as_str().assert_value());
    files.materialize_file_inputs(&run, true).assert_value();
    assert_eq!(std::fs::read(&accepted).assert_value(), b"accepted bytes");
    std::fs::write(&original, "later user bytes").assert_value();
    let mut submission = crate::native_v2_portable_controller::tests::submission(run.as_str());
    submission.graph.initial_input = PayloadType::Filepath;
    let openengine_cluster_protocol::GraphNode::Seq(root_group) = &mut submission.graph.root else {
        panic!("fixture requires a sequential root");
    };
    root_group.state = PayloadType::Filepath;
    submission.initial_input = frozen.value;
    submission.runtime.workspace_checkpoints = false;
    std::fs::write(
        storage.join("workspace-recovery.json"),
        serde_json::to_vec(&json!({
            "submission":submission, "workspace":workspace, "deliveryRunId":run,
        }))
        .assert_value(),
    )
    .assert_value();
    let bootstrap = || {
        crate::native_v2_portable_controller::tests::bootstrap(
            run.clone(),
            submission.clone(),
            workspace.clone(),
            storage.clone(),
        )
    };
    let controller = PortableRunController::start(bootstrap(), |_| {
        Ok::<_, std::convert::Infallible>(PortableRuntime::new(Arc::new(
            crate::native_v2_portable_controller::tests::NeverDispatched,
        )))
    })
    .await;
    let controller =
        controller.unwrap_or_else(|error| panic!("controller start failed: {error:?}"));
    controller.wait_terminal().await.assert_value();
    let ledger = SqliteRunLedger::open_read_only(controller.paths().ledger()).assert_value();
    let before = ledger.get(&run).await.assert_value().assert_value();
    assert!(matches!(
        before.snapshot.terminal,
        Some(TerminalResult::Succeeded { .. })
    ));
    assert!(!accepted.exists());
    assert!(files.file_input_roots(&run).assert_value().is_empty());
    drop(controller);
    #[cfg(unix)]
    let retained_workspace = {
        let moved = root.path().join("moved-workspace");
        std::fs::rename(&workspace, &moved).assert_value();
        moved
    };
    #[cfg(windows)]
    let workspace_identity = WorkspaceIdentity::capture(&workspace).assert_value();
    #[cfg(windows)]
    let retained_workspace = workspace.clone();

    let reopened = PortableRunController::reopen(bootstrap())
        .await
        .assert_value();
    reopened.wait_terminal().await.assert_value();
    let after = ledger.get(&run).await.assert_value().assert_value();
    assert_eq!(after.snapshot, before.snapshot);
    #[cfg(unix)]
    assert!(!workspace.exists());
    #[cfg(windows)]
    assert!(workspace_identity.is_current(&workspace));
    assert!(!accepted.exists());
    assert!(files.file_input_roots(&run).assert_value().is_empty());
    assert_eq!(std::fs::read(original).assert_value(), b"later user bytes");
    assert_eq!(
        std::fs::read(retained_workspace.join("output")).assert_value(),
        b"live output"
    );
}

#[tokio::test]
async fn reconstructed_stop_releases_inputs_only_after_workspace_ownership_is_available() {
    for managed in [false, true] {
        let root =
            tempfile::tempdir_in(std::env::temp_dir().canonicalize().assert_value()).assert_value();
        let state = private_directory(root.path(), "state");
        let runs = private_directory(&state, "runs");
        let run = RunId::new("reconstructed-stop-inputs");
        let storage = private_directory(&runs, run.as_str());
        let paths = PortableControllerPaths::new(storage.clone());
        let workspace = private_directory(root.path(), "workspace");
        let original = root.path().join("original.csv");
        std::fs::write(&original, "user input").assert_value();
        std::fs::write(workspace.join("output"), "live output").assert_value();
        let files = crate::native_v2_cli::files::workspace_files(&state).assert_value();
        let frozen = files
            .freeze_file_inputs(InputAdmission {
                run_id: &run,
                owner: &run,
                key: &IdempotencyKey::new("accepted-input").assert_value(),
                schema: &PayloadType::Filepath,
                value: &json!(original),
                local_root: Some(root.path()),
            })
            .assert_value();
        files.materialize_file_inputs(&run, true).assert_value();
        let accepted = PathBuf::from(frozen.value.as_str().assert_value());
        std::fs::write(storage.join("workspace-recovery.json"), serde_json::to_vec(&json!({
            "submission":crate::native_v2_portable_controller::tests::submission("reconstructed-stop-inputs"),
            "workspace":workspace, "deliveryRunId":run,
        })).assert_value()).assert_value();
        let lease = Arc::new(ControllerLease::acquire(paths.lease()).assert_value());
        let mut allocator =
            SingleRunAllocator::new(run.clone(), None, lease, storage.join("checkpoints"));
        allocator.managed_workspace = managed.then_some(workspace.clone());
        let (_, stopping) = watch::channel(true);
        allocator.stopping = Some(stopping);
        allocator
            .destroy_or_confirm_absent(&run, RunRuntimeExit::ForceStopped)
            .await
            .assert_value();
        assert!(
            accepted.exists(),
            "a preparation stop still permits recovery"
        );
        allocator.stopping = None;
        if managed {
            let lease_path =
                crate::native_v2_cli::local::local_workspace_lease_path(&state, &workspace)
                    .assert_value();
            let competing =
                ControllerLease::acquire_workspace(&lease_path, &workspace).assert_value();
            assert!(
                allocator
                    .destroy_or_confirm_absent(&run, RunRuntimeExit::ForceStopped)
                    .await
                    .is_err()
            );
            assert!(accepted.exists());
            assert!(workspace.join("output").exists());
            drop(competing);
        }
        allocator
            .destroy_or_confirm_absent(&run, RunRuntimeExit::ForceStopped)
            .await
            .assert_value();
        assert!(!accepted.exists());
        assert!(files.file_input_roots(&run).assert_value().is_empty());
        assert_eq!(std::fs::read(original).assert_value(), b"user input");
        assert_eq!(workspace.exists(), !managed);
        if !managed {
            assert_eq!(
                std::fs::read(workspace.join("output")).assert_value(),
                b"live output"
            );
        }
    }
}

fn successor_allocator(state: &Path, run: &RunId) -> (PortableControllerPaths, SingleRunAllocator) {
    let runs = private_directory(state, "runs");
    let paths = PortableControllerPaths::new(private_directory(&runs, run.as_str()));
    let lease = Arc::new(ControllerLease::acquire(paths.lease()).assert_value());
    let mut allocator = SingleRunAllocator::new(
        run.clone(),
        None,
        lease,
        paths.storage().join("checkpoints"),
    );
    allocator.input_owner = RunId::new("retained-lineage");
    (paths, allocator)
}

fn stage_evidence(
    files: &crate::native_v2_files::WorkspaceFiles,
    source: &Path,
) -> serde_json::Value {
    use crate::native_v2_files::{FileAccess, FilePin};
    let mut transfer = Vec::new();
    crate::native_v2_files::pack(source, &mut transfer).assert_value();
    let pin = files
        .host
        .stage_upload(
            &FileAccess {
                target: &files.target,
                identity: &files.identity,
            },
            &FilePin {
                run_id: RunId::new("upload"),
                operation: IdempotencyKey::new("stage").assert_value(),
            },
            &mut transfer.as_slice(),
        )
        .assert_value();
    json!(openengine_cluster_protocol::RunFileInput::Staged {
        run_id: pin.run_id,
        operation: pin.operation
    })
}

async fn accept_live_input(
    allocator: &SingleRunAllocator,
    part: &RunId,
    answer: &str,
    value: serde_json::Value,
) -> Result<crate::native_v2_files::inputs::FrozenFileInputs, String> {
    allocator
        .accept_answer_files(InputAdmission {
            run_id: &RunId::new(answer),
            owner: part,
            key: &IdempotencyKey::new(format!("claim-{answer}")).assert_value(),
            schema: &PayloadType::Filepath,
            value: &value,
            local_root: None,
        })
        .await
}

#[tokio::test]
async fn live_answer_rollback_preserves_the_other_lineage_inputs() {
    let root =
        tempfile::tempdir_in(std::env::temp_dir().canonicalize().assert_value()).assert_value();
    let part = RunId::new("physical-part");
    let state = private_directory(root.path(), "state");
    let (_, allocator) = successor_allocator(&state, &part);
    let files = crate::native_v2_cli::files::workspace_files(&state).assert_value();
    let source = root.path().join("evidence");
    std::fs::write(&source, b"first answer").assert_value();
    let first = accept_live_input(&allocator, &part, "earlier-answer", json!(source))
        .await
        .assert_value();
    let first_path = Path::new(first.value.as_str().assert_value());
    let first_roots = allocator
        .materialize_answer_files(&part)
        .await
        .assert_value();
    assert_eq!(
        first_roots,
        [first_path
            .parent()
            .assert_value()
            .canonicalize()
            .assert_value()]
    );
    assert_eq!(std::fs::read(first_path).assert_value(), b"first answer");
    std::fs::write(first_path, b"worker edit").assert_value();

    std::fs::write(&source, b"staged answer").assert_value();
    let staged = stage_evidence(&files, &source);
    std::fs::remove_file(&source).assert_value();
    assert!(
        accept_live_input(&allocator, &part, "missing-source", json!(source))
            .await
            .is_err()
    );
    let pending = accept_live_input(&allocator, &part, "uncommitted-answer", staged)
        .await
        .assert_value();
    let pending_path = Path::new(pending.value.as_str().assert_value());
    let mut roots = allocator
        .materialize_answer_files(&part)
        .await
        .assert_value();
    roots.sort();
    assert_eq!(roots.len(), 2);
    assert_eq!(
        files
            .file_input_authority_roots(&allocator.input_owner)
            .assert_value(),
        roots
    );
    assert!(roots.contains(&first_roots[0]));
    assert!(
        roots.contains(
            &pending_path
                .parent()
                .assert_value()
                .canonicalize()
                .assert_value()
        )
    );
    assert_eq!(std::fs::read(pending_path).assert_value(), b"staged answer");
    assert!(files.file_input_roots(&part).assert_value().is_empty());
    // A non-directory at the lineage location blocks materialization without losing worker edits.
    let location = first_roots[0].parent().assert_value();
    let retained = root.path().join("saved-input");
    std::fs::rename(location, &retained).assert_value();
    std::fs::write(location, b"unusable input location").assert_value();
    assert!(allocator.materialize_answer_files(&part).await.is_err());
    std::fs::remove_file(location).assert_value();
    std::fs::rename(retained, location).assert_value();
    let claim = pending.claim.as_ref().expect("new provisional input claim");
    allocator.release_live_answer(&part, claim).await;
    allocator.release_live_answer(&part, claim).await;
    assert!(!pending_path.exists());
    assert_eq!(
        allocator
            .materialize_answer_files(&part)
            .await
            .assert_value(),
        first_roots
    );
    assert_eq!(std::fs::read(first_path).assert_value(), b"worker edit");
}

#[tokio::test]
async fn parked_workspace_recovery_holds_the_original_workspace_lease() {
    use crate::native_v2_supervisor::checkpoints::RunCheckpointStore;
    let root =
        tempfile::tempdir_in(std::env::temp_dir().canonicalize().assert_value()).assert_value();
    let state = private_directory(root.path(), "state");
    let run = RunId::new("parked-part");
    let (paths, allocator) = successor_allocator(&state, &run);
    let workspace = private_directory(root.path(), "workspace");
    let submission = crate::native_v2_portable_controller::tests::submission(run.as_str());
    std::fs::write(paths.storage().join("workspace-recovery.json"),
        serde_json::to_vec(&json!({"submission":submission,"workspace":workspace,"deliveryRunId":allocator.input_owner})).assert_value()
    ).assert_value();
    let checkpoint = crate::native_v2_supervisor::checkpoints::fake_checkpoint_store(
        root.path(),
        allocator.checkpoint_directory.clone(),
        workspace.clone(),
        Default::default(),
    );
    checkpoint
        .enter(
            &crate::full_v1_reducer::ExecutionBoundary {
                node: openengine_cluster_protocol::NodeName::new("node").assert_value(),
                map_indices: vec![],
                loop_iterations: vec![],
                attempt: 1,
            },
            &[],
        )
        .await
        .assert_value();
    let mut admitted = crate::native_v2_runner::test_support::admitted();
    admitted.workspace = None;
    admitted.runtime.workspace_checkpoints = true;
    let ledger = SqliteRunLedger::open(paths.ledger()).assert_value();
    let created = ledger
        .create_or_get(CreateRun {
            run_id: run,
            submission_key: IdempotencyKey::new("parked").assert_value(),
            submission_digest: Sha256Digest::new("a".repeat(64)).assert_value(),
            admitted,
        })
        .await
        .assert_value();
    let stored = created.stored();
    let lease_path =
        crate::native_v2_cli::local::local_workspace_lease_path(&state, &workspace).assert_value();
    let acquire = || ControllerLease::acquire_workspace(&lease_path, &workspace);
    let competing = acquire().assert_value();
    assert!(allocator.recover_parked_checkpoints(stored).await.is_err());
    // In-place continuation already owns the live folder and requires no recovered snapshot lease.
    let mut in_place = stored.clone();
    in_place.admitted.workspace = Some(openengine_cluster_protocol::RunWorkspace {
        placement: openengine_cluster_protocol::WorkspacePlacement::InPlace,
        local_directory: Some(workspace.to_str().unwrap().to_owned()),
        seeds: vec![],
        copy_root: false,
    });
    assert!(
        allocator
            .recover_parked_checkpoints(&in_place)
            .await
            .assert_value()
            .unwrap()
            .workspace_claim
            .is_none()
    );
    drop(competing);
    let recovered = allocator
        .recover_parked_checkpoints(stored)
        .await
        .assert_value()
        .expect("reopened checkpoints");
    assert!(recovered.workspace_claim.is_some());
    assert!(acquire().is_err());
    drop(recovered);
    acquire().assert_value();
}
