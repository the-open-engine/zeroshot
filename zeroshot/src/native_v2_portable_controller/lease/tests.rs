#[cfg(unix)]
use openengine_cluster_testkit::assertions::AssertError;
use openengine_cluster_testkit::assertions::AssertValue;

use super::*;

#[test]
fn recovery_claim_requires_the_existing_original_released_lease() {
    let root = tempfile::tempdir().assert_value();
    // The lease creates its own private state directory. Windows refuses to protect a directory
    // that an elevated token created with its default owner, as the temporary root can be.
    let path = root.path().join("state").join("controller.lock");
    let lease = ControllerLease::acquire(&path).assert_value();
    let identity = lease.identity();
    assert!(matches!(
        ControllerLease::acquire_existing(&path, identity),
        Err(ControllerLeaseError::Held)
    ));
    drop(lease);
    assert!(
        ControllerLease::acquire_existing(&path, identity)
            .assert_value()
            .is_intact()
    );
    std::fs::rename(&path, root.path().join("old.lock")).assert_value();
    assert!(ControllerLease::acquire_existing(&path, identity).is_err());
    assert!(!path.exists(), "recovery must not recreate a missing lease");
    let replacement = ControllerLease::acquire(&path).assert_value();
    drop(replacement);
    assert!(ControllerLease::acquire_existing(&path, identity).is_err());
}

#[cfg(unix)]
#[test]
fn coverage_contract_lease_rejects_unsafe_entries_and_detects_path_replacement() {
    assert!(matches!(
        ControllerLease::acquire(PathBuf::from("/")),
        Err(ControllerLeaseError::StateDirectory)
    ));

    let root = tempfile::tempdir().assert_value();
    let directory = root.path().join("directory");
    std::fs::create_dir(&directory).assert_value();
    assert!(matches!(
        ControllerLease::acquire(&directory),
        Err(ControllerLeaseError::InvalidPath)
    ));

    let target = root.path().join("target");
    std::fs::write(&target, b"target").assert_value();
    let symlink = root.path().join("symlink");
    std::os::unix::fs::symlink(&target, &symlink).assert_value();
    assert!(matches!(
        ControllerLease::acquire(&symlink),
        Err(ControllerLeaseError::InvalidPath)
    ));

    let path = root.path().join("controller.lock");
    let lease = ControllerLease::acquire(&path).assert_value();
    assert_eq!(lease.path(), path);
    assert!(format!("{lease:?}").contains("controller.lock"));
    assert!(lease.is_intact());
    assert!(matches!(
        ControllerLease::acquire(&path).assert_error(),
        ControllerLeaseError::Held
    ));

    std::fs::remove_file(&path).assert_value();
    assert!(!lease.is_intact());
    std::fs::write(&path, b"replacement").assert_value();
    assert!(!lease.is_intact());
}

fn workspace_fixture() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    let root = tempfile::tempdir().assert_value();
    let leases = root.path().join("leases");
    let parent = root.path().join("work");
    let child = parent.join("child");
    (root, leases, parent, child)
}

#[test]
fn workspace_owner_tracks_release_reacquisition_and_unattributed_holders() {
    let (_root, leases, workspace, _) = workspace_fixture();
    let path = workspace_lease_path(&leases, &workspace);
    let claim =
        |id: &str| ControllerLease::acquire_workspace_for_run(&path, &workspace, &RunId::new(id));
    let first = claim("first-run").assert_value();
    let first_identity = first.workspace_owner.as_ref().unwrap().identity;
    assert_eq!(workspace_owner(&path), Some(RunId::new("first-run")));
    let refusal = claim("refused-run").unwrap_err().to_string();
    for expected in ["run first-run", "--worktree", "wait for"] {
        assert!(refusal.contains(expected), "{refusal}");
    }
    drop(first);
    assert!(workspace_owner(&path).is_none());

    // A legacy/ACP holder must never inherit the preceding run's attribution.
    let unrecorded = ControllerLease::acquire_workspace(&path, &workspace).assert_value();
    assert!(workspace_owner(&path).is_none());
    assert!(
        claim("refused-run")
            .unwrap_err()
            .to_string()
            .contains("unknown run")
    );
    drop(unrecorded);

    let second = claim("second-run").assert_value();
    assert_ne!(
        second.workspace_owner.as_ref().unwrap().identity,
        first_identity
    );
    assert_eq!(workspace_owner(&path), Some(RunId::new("second-run")));
    assert!(second.is_intact());
}

#[test]
fn workspace_owner_rejects_unverified_or_ambiguous_records() {
    use std::io::Write;

    let (_root, leases, workspace, _) = workspace_fixture();
    let path = workspace_lease_path(&leases, &workspace);
    let lease = ControllerLease::acquire_workspace(&path, &workspace).assert_value();
    let publisher = ControllerLease::acquire(workspace_owner_lease_path(&path)).assert_value();
    let unrelated = ControllerLease::acquire(leases.join("unrelated.lock")).assert_value();
    let record = |id, identity| {
        serde_json::to_vec(&WorkspaceOwner {
            run_id: RunId::new(id),
            lease_identity: identity,
            publisher_identity: publisher.identity,
        })
        .unwrap()
    };
    assert!(workspace_owner(&path).is_none());
    for bytes in [
        b"not json".to_vec(),
        vec![b' '; 513],
        record("unrelated-run", unrelated.identity),
        serde_json::to_vec(&WorkspaceOwner {
            run_id: RunId::new("unrelated-publisher"),
            lease_identity: lease.identity,
            publisher_identity: unrelated.identity,
        })
        .unwrap(),
        record("unsafe\nrun", lease.identity),
        record("", lease.identity),
        record(&"x".repeat(129), lease.identity),
        // Duplicate fields are ambiguous even if each individual ID looks safe.
        format!(
            "{{\"run_id\":\"other\",{}",
            String::from_utf8(record("first", lease.identity))
                .unwrap()
                .trim_start_matches('{')
        )
        .into_bytes(),
    ] {
        let owner_path = workspace_owner_path(&path);
        let mut file = platform::private_file(&owner_path, FileAccess::CreateNew).assert_value();
        file.write_all(&bytes).assert_value();
        assert!(workspace_owner(&path).is_none());
        let refused =
            ControllerLease::acquire_workspace_for_run(&path, &workspace, &RunId::new("refused"))
                .unwrap_err()
                .to_string();
        assert!(refused.contains("unknown run"), "{refused}");
        drop(file);
        std::fs::remove_file(owner_path).assert_value();
    }
    assert!(lease.is_intact());
    assert!(unrelated.is_intact());
}

#[test]
fn concurrent_owner_readers_cannot_keep_a_retired_run_live() {
    let (_root, leases, workspace, _) = workspace_fixture();
    let path = workspace_lease_path(&leases, &workspace);
    let owner =
        ControllerLease::acquire_workspace_for_run(&path, &workspace, &RunId::new("retired"))
            .assert_value();
    let publisher_path = owner.workspace_owner.as_ref().unwrap().path.clone();
    std::thread::scope(|scope| {
        let readers: Vec<_> = (0..2)
            .map(|_| scope.spawn(|| workspace_owner(&path)))
            .collect();
        for reader in readers {
            assert_eq!(reader.join().unwrap(), Some(RunId::new("retired")));
        }
    });
    drop(owner);
    let unrecorded = ControllerLease::acquire_workspace(&path, &workspace).assert_value();
    assert!(workspace_owner(&path).is_none());

    for (probe_path, exclusive) in [(workspace_owner_path(&path), true), (publisher_path, false)] {
        // Pause another reader after its successful probe, before it unlocks. The old
        // exclusive record probe and current shared publisher probe must never prove liveness.
        let probe = platform::private_file(&probe_path, FileAccess::Read).assert_value();
        if exclusive {
            probe.try_lock_exclusive().assert_value();
        } else {
            FileExt::try_lock_shared(&probe).assert_value();
        }
        let observed =
            std::thread::scope(|scope| scope.spawn(|| workspace_owner(&path)).join().unwrap());
        FileExt::unlock(&probe).assert_value();
        assert!(
            observed.is_none(),
            "reader impersonated publisher: {observed:?}"
        );
    }
    assert!(unrecorded.is_intact());
}

#[test]
fn unavailable_workspace_owner_reporting_does_not_change_locking() {
    let (_root, leases, workspace, _) = workspace_fixture();
    platform::private_directory(&leases).assert_value();
    let path = workspace_lease_path(&leases, &workspace);
    std::fs::create_dir(workspace_owner_path(&path)).assert_value();
    let claim =
        || ControllerLease::acquire_workspace_for_run(&path, &workspace, &RunId::new("owner"));
    let lease = claim().assert_value();
    assert!(lease.workspace_owner.is_none());
    assert!(claim().unwrap_err().to_string().contains("unknown run"));
    assert!(lease.is_intact());
    drop(lease);
    assert!(claim().assert_value().is_intact());
}

#[test]
fn sibling_workspace_owners_remain_independent_and_parent_owner_is_unknown() {
    let (_root, leases, parent, child) = workspace_fixture();
    let sibling = parent.join("sibling");
    let claim = |workspace: &Path, id: &str| {
        ControllerLease::acquire_workspace_for_run(
            &workspace_lease_path(&leases, workspace),
            workspace,
            &RunId::new(id),
        )
    };
    let first = claim(&child, "child-run").assert_value();
    let second = claim(&sibling, "sibling-run").assert_value();
    assert_eq!(
        workspace_owner(&workspace_lease_path(&leases, &child)),
        Some(RunId::new("child-run"))
    );
    assert_eq!(
        workspace_owner(&workspace_lease_path(&leases, &sibling)),
        Some(RunId::new("sibling-run"))
    );
    assert!(
        claim(&parent, "parent")
            .unwrap_err()
            .to_string()
            .contains("unknown run")
    );
    assert!(first.is_intact());
    assert!(second.is_intact());
}

#[test]
fn overlapping_workspaces_are_excluded_in_either_order_and_siblings_remain_independent() {
    let (_root, leases, parent, child) = workspace_fixture();
    let sibling = parent.join("sibling");
    let claim = |workspace: &Path| {
        ControllerLease::acquire_workspace(&workspace_lease_path(&leases, workspace), workspace)
    };
    for (first, second) in [(&parent, &child), (&child, &parent)] {
        let owned = claim(first).assert_value();
        assert!(matches!(claim(second), Err(ControllerLeaseError::Held)));
        assert!(owned.is_intact());
        drop(owned);
        assert!(claim(second).assert_value().is_intact());
    }
    let child_lease = claim(&child).assert_value();
    let sibling_lease = claim(&sibling).assert_value();
    assert!(child_lease.is_intact());
    assert!(sibling_lease.is_intact());
    assert!(matches!(claim(&child), Err(ControllerLeaseError::Held)));
    assert!(matches!(claim(&parent), Err(ControllerLeaseError::Held)));
}

#[cfg(unix)]
struct ForkedLeaseChild(libc::pid_t);

#[cfg(unix)]
impl Drop for ForkedLeaseChild {
    fn drop(&mut self) {
        // SAFETY: this is our unreaped child, which only waits for a signal.
        unsafe { libc::kill(self.0, libc::SIGKILL) };
        loop {
            // SAFETY: waitpid writes no status and reaps only this owned child.
            let result = unsafe { libc::waitpid(self.0, std::ptr::null_mut(), 0) };
            if result >= 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                break;
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn released_workspace_locks_do_not_survive_in_a_forked_child() {
    let (_root, leases, parent, child) = workspace_fixture();
    let claim = |workspace: &Path| {
        ControllerLease::acquire_workspace(&workspace_lease_path(&leases, workspace), workspace)
    };
    let owned = ControllerLease::acquire_workspace_for_run(
        &workspace_lease_path(&leases, &child),
        &child,
        &RunId::new("forked-owner"),
    )
    .assert_value();
    // SAFETY: the child executes only async-signal-safe pause calls until its guard kills it.
    let pid = unsafe { libc::fork() };
    assert!(pid >= 0, "fork failed: {}", io::Error::last_os_error());
    if pid == 0 {
        loop {
            // SAFETY: pause neither allocates nor runs inherited Rust destructors.
            unsafe { libc::pause() };
        }
    }
    let _child = ForkedLeaseChild(pid);
    assert!(matches!(claim(&parent), Err(ControllerLeaseError::Held)));
    drop(owned);
    let reclaimed = claim(&child).assert_value();
    assert!(workspace_owner(&workspace_lease_path(&leases, &child)).is_none());
    assert!(reclaimed.is_intact());
    drop(reclaimed);
    assert!(claim(&parent).assert_value().is_intact());
}

#[test]
fn replacing_an_ancestor_lock_invalidates_the_workspace_lease() {
    let (_root, leases, parent, child) = workspace_fixture();
    let lease = ControllerLease::acquire_workspace(&workspace_lease_path(&leases, &child), &child)
        .assert_value();
    let ancestor_lock = workspace_lease_path(&leases, &parent);
    std::fs::remove_file(&ancestor_lock).assert_value();
    std::fs::write(&ancestor_lock, b"replacement").assert_value();
    assert!(!lease.is_intact());
}

#[cfg(windows)]
#[test]
fn windows_lock_probe_accepts_only_contention_errors() {
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_IO_PENDING, ERROR_LOCK_VIOLATION};
    assert!(lock_is_contended(&io::Error::from_raw_os_error(
        ERROR_LOCK_VIOLATION as i32
    )));
    assert!(lock_is_contended(&io::Error::from_raw_os_error(
        ERROR_IO_PENDING as i32
    )));
    assert!(!lock_is_contended(&io::Error::from_raw_os_error(
        ERROR_ACCESS_DENIED as i32
    )));
}
