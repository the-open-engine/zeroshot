use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use openengine_cluster_protocol::{NodeName, PositiveInteger, WorkerOutcome};
use zeroshot_engine::full_v1_reducer::{
    DurableExecution, DurableExecutionState, ExecutionBoundary, ExecutionId, HistoryPosition,
    NodeInstanceId, StructuralOccurrence,
};
use zeroshot_engine::native_v2_supervisor::checkpoints::{
    self as native_v2_checkpoints, CheckpointRestore, CheckpointRestoreSelection,
    ResticCheckpointStore, RunCheckpointStore, filesystem,
};
use zeroshot_engine::native_v2_runner::conversations::ConversationFiles;

use super::Fixture;

const SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

fn write(root: &Path, name: &str, bytes: &[u8]) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn tagged(root: &Path, name: &str) {
    write(root, &format!("{name}/CACHEDIR.TAG"), SIGNATURE);
    write(root, &format!("{name}/data"), b"regenerable bytes");
}

#[test]
fn checkpoint_cache_staging_omits_only_valid_tagged_subdirectories() {
    let fixture = Fixture::new();
    let workspace = &fixture.workspace;
    write(workspace, "CACHEDIR.TAG", SIGNATURE);
    tagged(workspace, "target");
    tagged(workspace, "nested/cache");
    write(
        workspace,
        "nested/cache/CACHEDIR.TAG",
        &[SIGNATURE, b"\n# cache\n"].concat(),
    );
    tagged(workspace, ".git/cache");
    tagged(workspace, ".git/info/cache");
    write(workspace, ".git/CACHEDIR.TAG", SIGNATURE);
    write(workspace, ".git/info/CACHEDIR.TAG", SIGNATURE);
    tagged(workspace, ".git-backup");
    for (directory, marker) in [
        ("empty", b"".as_slice()),
        ("truncated", &SIGNATURE[..42]),
        ("invalid", b"Signature: 8a477f597d28d172789f06886806bc54"),
    ] {
        write(workspace, &format!("{directory}/CACHEDIR.TAG"), marker);
        write(workspace, &format!("{directory}/data"), b"retained");
    }
    write(workspace, "wrong-name/CACHEDIR.TAG.bak", SIGNATURE);
    fs::create_dir_all(workspace.join("directory-marker/CACHEDIR.TAG")).unwrap();
    write(workspace, "node_modules/data", b"ignored dependency");
    write(workspace, ".env", b"ignored configuration");
    write(workspace, ".gitignore", b"node_modules/\n.env\n");

    let snapshots = fixture.root.path("snapshots");
    for round in 0..2 {
        let id = filesystem::capture(workspace, &snapshots, &()).unwrap();
        let tree = snapshots.join(id.as_str()).join("workspace");
        for omitted in ["target", "nested/cache", ".git-backup"] {
            assert!(
                !tree.join(omitted).exists(),
                "copied {omitted} in round {round}"
            );
            assert_eq!(
                fs::read(workspace.join(omitted).join("data")).unwrap(),
                b"regenerable bytes"
            );
        }
        for retained in [
            "CACHEDIR.TAG",
            ".git/CACHEDIR.TAG",
            ".git/cache/data",
            ".git/info/cache/data",
            "empty/data",
            "truncated/data",
            "invalid/data",
            "wrong-name/CACHEDIR.TAG.bak",
            "node_modules/data",
            ".env",
            "seed",
        ] {
            assert_eq!(
                fs::read(tree.join(retained)).unwrap(),
                fs::read(workspace.join(retained)).unwrap()
            );
        }
        assert!(tree.join("directory-marker/CACHEDIR.TAG").is_dir());
        // A pre-existing untagged Cargo target remains ordinary workspace data.
        if round == 0 {
            fs::remove_file(workspace.join("target/CACHEDIR.TAG")).unwrap();
            fs::rename(workspace.join("target"), workspace.join("untagged-target")).unwrap();
            tagged(workspace, "target");
        } else {
            assert_eq!(
                fs::read(tree.join("untagged-target/data")).unwrap(),
                b"regenerable bytes"
            );
        }
    }

    // Linked worktrees populate Git administration through generic copying.
    let linked = fixture.root.path("linked");
    super::success(
        &std::process::Command::new("git")
            .current_dir(workspace)
            .args(["worktree", "add", "--detach"])
            .arg(&linked)
            .arg("HEAD")
            .output()
            .unwrap(),
    );
    let id = filesystem::capture(&linked, &snapshots, &()).unwrap();
    assert_eq!(
        fs::read(
            snapshots
                .join(id.as_str())
                .join("workspace/.git/info/cache/data")
        )
        .unwrap(),
        b"regenerable bytes"
    );
}

#[test]
fn checkpoint_cache_retains_git_case_aliases_on_macos_and_windows() {
    for name in [".GIT", ".GiT"] {
        let fixture = Fixture::new();
        let workspace = &fixture.workspace;
        // Use an intermediate name so case-insensitive filesystems change the stored spelling.
        fs::rename(workspace.join(".git"), workspace.join("git-move")).unwrap();
        fs::rename(workspace.join("git-move"), workspace.join(name)).unwrap();
        tagged(workspace, &format!("{name}/info/cache"));
        let snapshots = fixture.root.path("snapshots");
        for tag_root in [false, true] {
            if tag_root {
                write(workspace, &format!("{name}/CACHEDIR.TAG"), SIGNATURE);
            }
            let id = filesystem::capture(workspace, &snapshots, &()).unwrap();
            let git = snapshots.join(id.as_str()).join("workspace").join(name);
            if cfg!(any(target_os = "macos", windows)) {
                assert_eq!(
                    fs::read(git.join("info/cache/data")).unwrap(),
                    b"regenerable bytes"
                );
                assert_eq!(
                    fs::read(git.join("info/cache/CACHEDIR.TAG")).unwrap(),
                    SIGNATURE
                );
                assert!(git.join("HEAD").is_file());
                if tag_root {
                    assert_eq!(fs::read(git.join("CACHEDIR.TAG")).unwrap(), SIGNATURE);
                }
            } else {
                // Elsewhere, differently cased names remain ordinary tagged directories.
                assert!(!git.join("info/cache").exists());
                assert_eq!(git.join("HEAD").exists(), !tag_root);
            }
            assert_eq!(
                fs::read(workspace.join(name).join("info/cache/data")).unwrap(),
                b"regenerable bytes"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn checkpoint_cache_symlinks_and_special_markers_keep_existing_copy_semantics() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let workspace = &fixture.workspace;
    tagged(workspace, "cache");
    symlink("cache", workspace.join("cache-link")).unwrap();
    write(workspace, "symlink-marker/data", b"retained");
    symlink(
        "../cache/CACHEDIR.TAG",
        workspace.join("symlink-marker/CACHEDIR.TAG"),
    )
    .unwrap();
    let snapshots = fixture.root.path("snapshots");
    let id = filesystem::capture(workspace, &snapshots, &()).unwrap();
    let tree = snapshots.join(id.as_str()).join("workspace");
    assert!(!tree.join("cache").exists());
    assert_eq!(
        fs::read_link(tree.join("cache-link")).unwrap(),
        Path::new("cache")
    );
    assert_eq!(
        fs::read_link(tree.join("symlink-marker/CACHEDIR.TAG")).unwrap(),
        Path::new("../cache/CACHEDIR.TAG")
    );
    assert_eq!(
        fs::read(tree.join("symlink-marker/data")).unwrap(),
        b"retained"
    );

    let fifo = workspace.join("cache/fifo");
    let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
    // A valid cache is omitted before traversing even unsupported children.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    filesystem::capture(workspace, &snapshots, &()).unwrap();
    fs::remove_file(&fifo).unwrap();
    fs::remove_file(workspace.join("cache/CACHEDIR.TAG")).unwrap();
    let marker =
        std::ffi::CString::new(workspace.join("cache/CACHEDIR.TAG").as_os_str().as_bytes())
            .unwrap();
    assert_eq!(unsafe { libc::mkfifo(marker.as_ptr(), 0o600) }, 0);
    let (sender, receiver) = std::sync::mpsc::channel();
    let workspace = workspace.clone();
    std::thread::spawn(move || {
        sender
            .send(filesystem::capture(&workspace, &snapshots, &()))
            .unwrap()
    });
    let error = receiver
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("FIFO marker probe blocked")
        .unwrap_err();
    assert!(
        error.to_string().contains("unsupported filesystem entry"),
        "{error}"
    );
}

#[test]
fn checkpoint_cache_legacy_tagged_snapshot_restores_exact_bytes() {
    let fixture = Fixture::new();
    write(&fixture.workspace, "target/data", b"legacy build bytes");
    let snapshots = fixture.root.path("snapshots");
    let id = filesystem::capture(&fixture.workspace, &snapshots, &()).unwrap();
    // Model a snapshot captured before cache omission was introduced.
    let tree = snapshots.join(id.as_str()).join("workspace");
    write(&tree, "CACHEDIR.TAG", SIGNATURE);
    write(&tree, "target/CACHEDIR.TAG", SIGNATURE);
    write(&fixture.workspace, "target/data", b"later bytes");
    write(&fixture.workspace, "target/ghost", b"stale");
    filesystem::restore(&snapshots, &id, &fixture.workspace).unwrap();
    assert_eq!(
        fs::read(fixture.workspace.join("target/data")).unwrap(),
        b"legacy build bytes"
    );
    assert_eq!(
        fs::read(fixture.workspace.join("target/CACHEDIR.TAG")).unwrap(),
        SIGNATURE
    );
    assert!(!fixture.workspace.join("target/ghost").exists());
}

#[test]
fn checkpoint_cache_archive_restore_preserves_inputs_and_conversations() {
    const CHILD: &str = "ZEROSHOT_CHECKPOINT_CACHE_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let restic = Path::new(env!("CARGO_BIN_EXE_zeroshot")).with_file_name(if cfg!(windows) {
            "restic.exe"
        } else {
            "restic"
        });
        super::success(&std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "checkpoint_cache_tests::checkpoint_cache_archive_restore_preserves_inputs_and_conversations", "--nocapture"])
            .env(CHILD, "1")
            .env("ZEROSHOT_RESTIC", restic)
            .output().unwrap());
        return;
    }
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(archive_restore());
}

async fn archive_restore() {
    let fixture = Fixture::new();
    let directory = fixture.root.path("checkpoints");
    let inputs = fixture.root.path("inputs");
    let conversations = fixture.root.path("conversations");
    for root in [&fixture.workspace, &inputs, &conversations] {
        write(root, "CACHEDIR.TAG", SIGNATURE);
        tagged(root, "cache");
    }
    let writer = NodeName::new("writer").unwrap();
    let store = ResticCheckpointStore::new(
        directory.clone(),
        fixture.root.path("repository"),
        fixture.workspace.clone(),
        BTreeSet::from([writer.clone()]),
    )
    .unwrap()
    .with_file_inputs(vec![inputs.clone()]);
    store
        .retain_conversations(Some(ConversationFiles::new(conversations.clone())))
        .await
        .unwrap();
    let boundary = ExecutionBoundary {
        node: writer.clone(),
        map_indices: vec![],
        loop_iterations: vec![],
        attempt: 1,
    };
    store.enter(&boundary, &[]).await.unwrap();
    let initial = fs::read(directory.join("latest.json")).unwrap();
    write(&fixture.workspace, "after-worker", b"subsequent checkpoint");
    tagged(&fixture.workspace, "later-cache");
    let history = vec![DurableExecution {
        origin_run_id: None,
        branch: None,
        delivery_state: None,
        dispatch_position: HistoryPosition::new(1).unwrap(),
        node_instance: NodeInstanceId::new(1).unwrap(),
        execution: ExecutionId::new(1).unwrap(),
        occurrence: StructuralOccurrence {
            node: writer,
            map_indices: vec![],
        },
        attempt: PositiveInteger::new(1).unwrap(),
        input: serde_json::Value::Null,
        state: DurableExecutionState::Settled {
            position: HistoryPosition::new(2).unwrap(),
            outcome: WorkerOutcome::Verified {
                output: serde_json::Value::Null,
                artifacts: vec![],
            },
        },
    }];
    store.finish(&history).await.unwrap();
    assert_ne!(fs::read(directory.join("latest.json")).unwrap(), initial);
    assert_eq!(
        fs::read(fixture.workspace.join("cache/data")).unwrap(),
        b"regenerable bytes"
    );
    write(&fixture.workspace, "cache/ghost", b"stale build output");
    write(&inputs, "cache/data", b"later input");
    write(&conversations, "cache/data", b"later conversation");
    let selection = CheckpointRestore {
        directory,
        restore_workspace: true,
        selection: CheckpointRestoreSelection::Continue,
    };
    native_v2_checkpoints::restore(&selection, &fixture.workspace)
        .await
        .unwrap();
    assert!(!fixture.workspace.join("cache").exists());
    assert!(!fixture.workspace.join("later-cache").exists());
    assert_eq!(
        fs::read(fixture.workspace.join("after-worker")).unwrap(),
        b"subsequent checkpoint"
    );
    assert_eq!(
        fs::read(fixture.workspace.join("CACHEDIR.TAG")).unwrap(),
        SIGNATURE
    );
    assert_eq!(
        fs::read(inputs.join("cache/data")).unwrap(),
        b"regenerable bytes"
    );
    let successor = store.with_conversation_restore(Some(selection));
    let restored = successor.restored_conversations().await.unwrap();
    assert_eq!(
        fs::read(restored.directory().join("cache/data")).unwrap(),
        b"regenerable bytes"
    );
    assert_eq!(
        fs::read(restored.directory().join("CACHEDIR.TAG")).unwrap(),
        SIGNATURE
    );
}
