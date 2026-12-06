#![cfg(target_os = "linux")]
use super::*;
use openengine_cluster_protocol::{
    FileAddress, FilePath, FileScope, FileSelection, IdempotencyKey, RunWorkspace,
    WorkspacePlacement,
};
use crate::native_v2_files::{FileAccess, FileReplaceRequest, FreezeWorkspace, WorkspaceFiles};

async fn fixture(storage: Option<Arc<dyn HostedWorkspaceStorage>>) -> CheckoutFixture {
    let mut fixture = CheckoutFixture::with_workspace_storage("exit 97", storage).await;
    fixture.admitted.source = None;
    fixture.admitted.workspace = Some(RunWorkspace {
        placement: WorkspacePlacement::Managed,
        local_directory: None,
        seeds: vec![],
        copy_root: false,
    });
    fixture
}

pub(super) fn rebuild(fixture: &mut CheckoutFixture) {
    fixture.allocator =
        ProductionCapsuleAllocator::new(fixture.config.clone(), fixture.diagnostics.clone())
            .assert_value()
            .with_test_filesystem_and_source(
                fixture._repository.remote.clone(),
                portable_filesystem,
            );
}

fn freeze_workspace(files: &WorkspaceFiles, fixture: &CheckoutFixture) {
    files
        .freeze(FreezeWorkspace {
            run_id: &fixture.run_id,
            submission_key: &IdempotencyKey::new("workspace-admission").assert_value(),
            workspace: fixture.admitted.workspace.as_ref().unwrap(),
            local_root: None,
        })
        .assert_value();
}

fn upload(files: &WorkspaceFiles, selection: &FileSelection, source: &Path, operation: &str) {
    let mut bytes = Vec::new();
    crate::native_v2_files::pack(source, &mut bytes).assert_value();
    files
        .host
        .replace(
            &FileAccess {
                target: &files.target,
                identity: &files.identity,
            },
            &FileReplaceRequest {
                address: selection.address.clone(),
                operation: IdempotencyKey::new(operation).assert_value(),
            },
            &mut std::io::Cursor::new(bytes),
        )
        .assert_value();
}

#[tokio::test]
async fn direct_workspace_seeds_precede_startup_and_selected_checkpoint_survives_allocator_restart()
{
    for exit in [RunRuntimeExit::Completed, RunRuntimeExit::ForceStopped] {
        exercise_workspace_recovery(false, exit).await;
    }
}

#[tokio::test]
async fn root_direct_workspace_startup_observes_seeds_before_selected_checkpoint_recovery() {
    if unsafe { libc::geteuid() } == 0 {
        exercise_workspace_recovery(true, RunRuntimeExit::Completed).await;
    }
}

async fn exercise_workspace_recovery(startup: bool, exit: RunRuntimeExit) {
    let mut fixture = fixture(None).await;
    let mut files =
        crate::native_v2_cli::files::workspace_files(&fixture.root.child("library-state"))
            .assert_value();
    files.directory = fixture.config.storage_root.join("workspace-inputs");
    let source = fixture.root.child("source-folder");
    fs::create_dir_all(source.join("empty")).assert_value();
    fs::write(source.join("data"), b"original seed").assert_value();
    let selection = FileSelection {
        address: FileAddress {
            scope: FileScope::User,
            path: FilePath::new("library/nested").assert_value(),
        },
        member: FilePath::new("").assert_value(),
    };
    upload(&files, &selection, &source, "first");
    fixture
        .admitted
        .workspace
        .as_mut()
        .unwrap()
        .seeds
        .push(selection.clone());
    freeze_workspace(&files, &fixture);
    let frozen = files
        .freeze_file_inputs(crate::native_v2_files::inputs::InputAdmission {
            run_id: &fixture.run_id,
            owner: &fixture.run_id,
            key: &IdempotencyKey::new("explicit-input").assert_value(),
            schema: &openengine_cluster_protocol::PayloadType::Filepath,
            value: &json!(source.join("data")),
            local_root: Some(&source),
        })
        .assert_value();
    let input = PathBuf::from(frozen.value.as_str().unwrap());
    fixture.admitted.environment = Some(
        serde_json::from_value(if startup {
            json!({"startup":"test ! -d .git; test -d nested/empty; test -n \"$ZEROSHOT_INPUTS\"; find \"$ZEROSHOT_INPUTS\" -type f -exec cat {} \\; > explicit-input.txt; pwd > startup-path"})
        } else {
            json!({})
        })
        .assert_value(),
    );
    Arc::make_mut(&mut fixture.config).workspace_files = Some(files.clone());
    rebuild(&mut fixture);
    let capsule = fixture
        .allocator
        .allocate(
            crate::native_v2_candidate::test_support::allocation_request(
                &fixture.run_id,
                &fixture.admitted,
                None,
            ),
        )
        .await
        .unwrap_or_else(|error| {
            panic!(
                "{error:?}: {:?}",
                fixture.diagnostics.snapshot(&fixture.run_id)
            )
        });
    let workspace = fixture
        .allocator
        .run_path(&fixture.run_id)
        .join("workspace");
    assert_eq!(
        fs::read(workspace.join("nested/data")).assert_value(),
        b"original seed"
    );
    if startup {
        assert_eq!(
            fs::read_to_string(workspace.join("startup-path"))
                .assert_value()
                .trim(),
            workspace.to_str().unwrap()
        );
    }
    assert!(!workspace.join(".git").exists());
    assert_eq!(fs::read(&input).assert_value(), b"original seed");
    if startup {
        assert_eq!(
            fs::read(workspace.join("explicit-input.txt")).assert_value(),
            b"original seed"
        );
    }
    fs::write(&input, b"selected explicit input").assert_value();
    fs::write(workspace.join("nested/data"), b"checkpoint edit").assert_value();
    capture_checkpoint(&capsule).await;
    let selected = fixture.checkpoints(&fixture.run_id).await.checkpoints[0]
        .checkpoint_id
        .clone();
    fs::write(workspace.join("nested/data"), b"later run edit").assert_value();
    fs::write(&input, b"later explicit edit").assert_value();
    fs::write(source.join("data"), b"new library bytes").assert_value();
    upload(&files, &selection, &source, "replacement");
    fs::remove_dir_all(&source).assert_value();
    finish_checkpoints(&capsule).await;
    capsule
        .cleanup
        .destroy_or_confirm_absent(RunRuntimeExit::Failed)
        .await
        .assert_value();
    #[cfg(unix)]
    if unsafe { libc::geteuid() } == 0 {
        use std::os::unix::fs::MetadataExt;
        let metadata = fs::metadata(input.parent().unwrap()).assert_value();
        assert_eq!(
            metadata.uid(),
            0,
            "retained input roots return to the controller"
        );
        assert_eq!(metadata.mode() & 0o777, 0o700);
    }
    rebuild(&mut fixture);
    let successor = RunId::new("workspace-successor");
    let restored = fixture
        .allocator
        .allocate_from_retained(fixture.retained_request(
            &fixture.run_id,
            &successor,
            CheckpointRestoreSelection::Checkpoint {
                checkpoint_id: selected,
            },
        ))
        .await
        .assert_value();
    let workspace = fixture.allocator.run_path(&successor).join("workspace");
    assert_eq!(
        fs::read(workspace.join("nested/data")).assert_value(),
        b"checkpoint edit"
    );
    assert!(!workspace.join(".git").exists());
    assert_eq!(fs::read(&input).assert_value(), b"selected explicit input");
    assert_eq!(
        fs::read(fixture.root.child("git-script.attempts")).assert_value(),
        b""
    );
    restored
        .cleanup
        .destroy_or_confirm_absent(exit)
        .await
        .assert_value();
    assert!(
        !input.exists(),
        "final recovery closure releases explicit inputs"
    );
    let destination = fixture.root.child("released-input-probe");
    fs::create_dir(&destination).assert_value();
    assert!(files.materialize(&fixture.run_id, &destination).is_err());
    files
        .host
        .remove(
            &FileAccess {
                target: &files.target,
                identity: &files.identity,
            },
            &selection.address,
        )
        .assert_value();
    assert_eq!(
        fs::read_dir(fixture.root.child("library-state/files/objects"))
            .assert_value()
            .count(),
        0
    );
}

struct SourceFreeStorage;

#[async_trait::async_trait]
impl HostedWorkspaceStorage for SourceFreeStorage {
    async fn retain_delivery_state(
        &self,
        _: &RunId,
        _: &crate::native_v2_contract::DeliveryCheckpoint,
    ) -> Result<(), crate::native_v2_supervisor::checkpoints::CheckpointError> {
        Ok(())
    }
    async fn prepare(
        &self,
        request: HostedWorkspaceRequest<'_>,
    ) -> Result<HostedWorkspace, crate::native_v2_supervisor::checkpoints::CheckpointError> {
        assert!(!request.workspace.join(".git").exists());
        assert!(!request.workspace_checkpoints);
        fs::write(
            request.workspace.join("adapter-file"),
            b"hosted adapter without source",
        )?;
        Ok(HostedWorkspace {
            history_through: None,
            workspace_prepared: false,
            resumed_from: None,
            vector_seed: vec![],
            comment_publications: None,
            checkpoints: Arc::new(
                crate::native_v2_supervisor::checkpoints::DeliveryCheckpointStore::new(
                    request.checkpoint_directory.join("metadata"),
                ),
            ),
            execution_seed: vec![],
            request_continuation: None,
            delivery_run_id: Some(RunId::new("logical-delivery-owner")),
        })
    }
}

#[tokio::test]
async fn hosted_file_inputs_follow_the_physical_capsule_with_a_restored_delivery_identity() {
    let mut fixture = fixture(Some(Arc::new(SourceFreeStorage))).await;
    let files =
        crate::native_v2_cli::files::workspace_files(&fixture.root.child("library")).assert_value();
    freeze_workspace(&files, &fixture);
    let source = fixture.root.write("input-file", "accepted file");
    let value = json!(source);
    let accepted = files
        .freeze_file_inputs(crate::native_v2_files::inputs::InputAdmission {
            run_id: &fixture.run_id,
            owner: &fixture.run_id,
            key: &IdempotencyKey::new("initial").assert_value(),
            schema: &openengine_cluster_protocol::PayloadType::Filepath,
            value: &value,
            local_root: Some(fixture.root.path()),
        })
        .assert_value();
    Arc::make_mut(&mut fixture.config).workspace_files = Some(files.clone());
    fixture.admitted.runtime.workspace_checkpoints = false;
    fixture.admitted.environment = Some(serde_json::from_value(json!({})).assert_value());
    Arc::make_mut(&mut fixture.config).workspace_checkpoint_opt_out = true;
    rebuild(&mut fixture);
    let capsule = fixture
        .allocator
        .allocate(
            crate::native_v2_candidate::test_support::allocation_request(
                &fixture.run_id,
                &fixture.admitted,
                None,
            ),
        )
        .await
        .assert_value();
    let workspace = fixture
        .allocator
        .run_path(&fixture.run_id)
        .join("workspace");
    assert_eq!(
        fs::read(workspace.join("adapter-file")).assert_value(),
        b"hosted adapter without source"
    );
    assert_eq!(
        fs::read(fixture.root.child("git-script.attempts")).assert_value(),
        b""
    );
    assert_eq!(
        fs::read(accepted.value.as_str().unwrap()).unwrap(),
        b"accepted file"
    );
    check_refused_live_file(&fixture, capsule.cleanup.as_ref(), &value).await;
    assert_eq!(
        fs::read(accepted.value.as_str().unwrap()).unwrap(),
        b"accepted file"
    );
    assert!(
        files
            .file_input_roots(&RunId::new("logical-delivery-owner"))
            .unwrap()
            .is_empty()
    );
    assert!(
        fixture
            .checkpoints(&fixture.run_id)
            .await
            .checkpoints
            .is_empty()
    );
    capsule
        .cleanup
        .destroy_or_confirm_absent(RunRuntimeExit::Completed)
        .await
        .assert_value();
}

async fn check_refused_live_file(
    fixture: &CheckoutFixture,
    cleanup: &dyn crate::native_v2_platform::CapsuleCleanup,
    value: &serde_json::Value,
) {
    let live = fixture
        .allocator
        .accept_answer_files(crate::native_v2_files::inputs::InputAdmission {
            run_id: &RunId::new("live-answer"),
            owner: &fixture.run_id,
            key: &IdempotencyKey::new("live-key").assert_value(),
            schema: &openengine_cluster_protocol::PayloadType::Filepath,
            value,
            local_root: Some(fixture.root.path()),
        })
        .await
        .assert_value();
    let roots = fixture
        .allocator
        .materialize_answer_files(&fixture.run_id)
        .await
        .assert_value();
    let live_path = Path::new(live.value.as_str().unwrap());
    assert!(roots.iter().any(|root| live_path.starts_with(root)));
    assert_eq!(fs::read(live_path).unwrap(), b"accepted file");
    let live_root = live_path.parent().unwrap();
    let moved = fixture.root.child("missing-live-answer");
    fs::rename(live_root, &moved).unwrap();
    assert!(
        fixture
            .allocator
            .materialize_answer_files(&fixture.run_id)
            .await
            .is_err()
    );
    fixture
        .allocator
        .release_live_answer(&fixture.run_id, live.claim.as_ref().unwrap())
        .await;
    assert!(
        cleanup
            .destroy_or_confirm_absent(RunRuntimeExit::Completed)
            .await
            .is_err()
    );
    fs::rename(moved, live_root).unwrap();
    fixture
        .allocator
        .release_live_answer(&fixture.run_id, live.claim.as_ref().unwrap())
        .await;
    assert!(!live_path.exists());
}

type PreparedRootSnapshot = (Vec<u8>, Vec<u8>, serde_json::Value);

#[derive(Default)]
struct PreparedRootStorage {
    input: std::sync::Mutex<PathBuf>,
    saved: Arc<std::sync::Mutex<Option<PreparedRootSnapshot>>>,
    captures: Arc<std::sync::atomic::AtomicUsize>,
}
struct PreparedRootStore {
    storage: Arc<PreparedRootStorage>,
    workspace: PathBuf,
    input: PathBuf,
}
#[async_trait::async_trait]
impl crate::native_v2_supervisor::checkpoints::RunCheckpointStore for PreparedRootStore {
    async fn prepared_root(
        &self,
        admitted: &native_v2_contract::AdmittedRun,
    ) -> Result<(), crate::native_v2_supervisor::checkpoints::CheckpointError> {
        let bytes = (
            fs::read(self.workspace.join("prepared"))?,
            fs::read(&self.input)?,
            serde_json::to_value(admitted).unwrap(),
        );
        let mut saved = self.storage.saved.lock().unwrap();
        assert!(
            saved.is_none(),
            "C0 must not be recaptured over prepared bytes"
        );
        *saved = Some(bytes);
        self.storage
            .captures
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
    async fn retain_delivery_state(
        &self,
        _: &native_v2_contract::DeliveryCheckpoint,
    ) -> Result<(), crate::native_v2_supervisor::checkpoints::CheckpointError> {
        Ok(())
    }
    async fn delivery_state(
        &self,
    ) -> Result<
        Option<native_v2_contract::DeliveryCheckpoint>,
        crate::native_v2_supervisor::checkpoints::CheckpointError,
    > {
        Ok(None)
    }
    async fn enter(
        &self,
        _: &ExecutionBoundary,
        _: &[crate::full_v1_reducer::DurableExecution],
    ) -> Result<(), crate::native_v2_supervisor::checkpoints::CheckpointError> {
        Ok(())
    }
    async fn finish(
        &self,
        _: &[crate::full_v1_reducer::DurableExecution],
    ) -> Result<(), crate::native_v2_supervisor::checkpoints::CheckpointError> {
        Ok(())
    }
}
#[async_trait::async_trait]
impl HostedWorkspaceStorage for Arc<PreparedRootStorage> {
    async fn retain_delivery_state(
        &self,
        _: &RunId,
        _: &native_v2_contract::DeliveryCheckpoint,
    ) -> Result<(), crate::native_v2_supervisor::checkpoints::CheckpointError> {
        Ok(())
    }
    async fn prepare(
        &self,
        request: HostedWorkspaceRequest<'_>,
    ) -> Result<HostedWorkspace, crate::native_v2_supervisor::checkpoints::CheckpointError> {
        let input = self.input.lock().unwrap().clone();
        let restored = self.saved.lock().unwrap().clone();
        if let Some((workspace, bytes, _)) = &restored {
            fs::write(request.workspace.join("prepared"), workspace)?;
            fs::create_dir_all(input.parent().unwrap())?;
            fs::write(&input, bytes)?;
        }
        Ok(HostedWorkspace {
            history_through: None,
            workspace_prepared: restored.is_some(),
            resumed_from: None,
            vector_seed: vec![],
            comment_publications: None,
            execution_seed: vec![],
            request_continuation: None,
            delivery_run_id: None,
            checkpoints: Arc::new(PreparedRootStore {
                storage: self.clone(),
                workspace: request.workspace.to_owned(),
                input,
            }),
        })
    }
}

#[tokio::test]
async fn root_c0_captures_mutating_startup_once_and_runs_it_again_over_restored_bytes() {
    if unsafe { libc::geteuid() } == 0 {
        exercise_prepared_root(false).await;
    }
}

#[tokio::test]
async fn c0_restore_keeps_prepared_bytes_and_inputs_without_a_second_capture() {
    // A fixture host restores C0. Unprivileged hosts cannot run hooks, so this restore has none,
    // which still exercises the engine's restore path on every host.
    exercise_prepared_root(true).await;
}

async fn exercise_prepared_root(restored: bool) {
    let storage = Arc::new(PreparedRootStorage::default());
    let mut fixture = fixture(Some(Arc::new(storage.clone()))).await;
    let mut files =
        crate::native_v2_cli::files::workspace_files(&fixture.root.child("root-library")).unwrap();
    files.directory = fixture.config.storage_root.join("workspace-inputs");
    freeze_workspace(&files, &fixture);
    let source = fixture.root.write("payload", "original-input");
    let frozen = files
        .freeze_file_inputs(crate::native_v2_files::inputs::InputAdmission {
            run_id: &fixture.run_id,
            owner: &fixture.run_id,
            key: &IdempotencyKey::new("root-input").unwrap(),
            schema: &openengine_cluster_protocol::PayloadType::Filepath,
            value: &json!(source),
            local_root: Some(fixture.root.path()),
        })
        .unwrap();
    let input = PathBuf::from(frozen.value.as_str().unwrap());
    fixture.admitted.initial_input = frozen.value.clone();
    fixture.admitted.graph.initial_input = openengine_cluster_protocol::PayloadType::Filepath;
    *storage.input.lock().unwrap() = input.clone();
    fixture.admitted.environment = (!restored).then(|| serde_json::from_value(json!({
        "startup":"printf startup >> prepared; find \"$ZEROSHOT_INPUTS\" -type f -exec sh -c 'printf prepared >> \"$1\"' sh {} \\;"
    })).unwrap());
    Arc::make_mut(&mut fixture.config).workspace_files = Some(files);
    rebuild(&mut fixture);
    let initial = serde_json::to_value(&fixture.admitted).unwrap();
    if restored {
        *storage.saved.lock().unwrap() = Some((
            b"startup".to_vec(),
            b"original-inputprepared".to_vec(),
            initial.clone(),
        ));
        storage
            .captures
            .store(1, std::sync::atomic::Ordering::SeqCst);
    }
    let capsule = fixture.allocate().await.unwrap_or_else(|error| {
        panic!(
            "{error:?}: {:?}",
            fixture.diagnostics.snapshot(&fixture.run_id)
        )
    });
    let workspace = fixture
        .allocator
        .run_path(&fixture.run_id)
        .join("workspace");
    assert_eq!(fs::read(workspace.join("prepared")).unwrap(), b"startup");
    assert_eq!(fs::read(&input).unwrap(), b"original-inputprepared");
    // Startup runs on every attempt, also over the restored prepared bytes.
    let (again, inputs_again): (&[u8], &[u8]) = if restored {
        (b"startup", b"original-inputprepared")
    } else {
        (b"startupstartup", b"original-inputpreparedprepared")
    };
    fs::write(workspace.join("prepared"), "worker-edited").unwrap();
    fs::write(&input, "worker-edited-input").unwrap();
    capsule
        .cleanup
        .destroy_or_confirm_absent(RunRuntimeExit::Suspended)
        .await
        .unwrap();
    drop(capsule);
    // One allocator admits each physical execution once. Model a host reopening the saved root.
    rebuild(&mut fixture);
    let capsule = fixture.allocate().await.unwrap();
    assert_eq!(fs::read(workspace.join("prepared")).unwrap(), again);
    assert_eq!(fs::read(&input).unwrap(), inputs_again);
    assert_eq!(storage.saved.lock().unwrap().as_ref().unwrap().2, initial);
    assert_eq!(
        storage.captures.load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    capsule
        .cleanup
        .destroy_or_confirm_absent(RunRuntimeExit::Completed)
        .await
        .unwrap();
}
