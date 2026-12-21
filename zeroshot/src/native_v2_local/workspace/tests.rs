use std::path::{Path, PathBuf};

use openengine_cluster_testkit::assertions::AssertValue;

use super::{
    canonical_future_path, read_worktree_owner, resolve_existing_component, resolve_workspace,
    validate_workspace_state,
};
use crate::native_v2_local::LocalCompositionError;

struct Fixture {
    root: tempfile::TempDir,
    workspace: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().assert_value();
        let workspace = root.path().join("work");
        std::fs::create_dir(&workspace).assert_value();
        Self { root, workspace }
    }

    fn state(&self) -> PathBuf {
        self.root.path().join("state/new")
    }
}

#[test]
fn worktree_records_preserve_nul_framing_across_fragmented_reads() {
    let fixture = Fixture::new();
    let current = std::fs::canonicalize(&fixture.workspace).assert_value();
    let owner = fixture.root.path().join("missing owner\nwith newline");
    let listing = format!(
        "worktree {}\0branch refs/heads/run\0\0worktree {}\0HEAD abc\0branch refs/heads/run\0locked reason with spaces\n\0\0",
        current.display(),
        owner.display(),
    );
    let mut reader = std::io::BufReader::with_capacity(1, listing.as_bytes());
    assert_eq!(
        read_worktree_owner(&mut reader, &current, "run").assert_value(),
        Some(owner)
    );
}

#[test]
fn worktree_records_reject_incomplete_framing_and_read_failures_after_a_match() {
    use std::io::{self, BufReader, Read};
    struct FailedRead;
    impl Read for FailedRead {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("fixture read failure"))
        }
    }
    let current = Path::new("/current");
    for listing in [
        b"worktree /other".as_slice(),
        b"worktree /other\0branch refs/heads/run\0",
        b"worktree /other\0worktree /next\0\0",
    ] {
        assert!(matches!(
            read_worktree_owner(&mut BufReader::new(listing), current, "run"),
            Err(LocalCompositionError::ResolvedSource)
        ));
    }
    let listing = b"worktree /other\0branch refs/heads/run\0\0";
    let mut reader = BufReader::with_capacity(1, listing.as_slice().chain(FailedRead));
    assert!(matches!(
        read_worktree_owner(&mut reader, current, "run"),
        Err(LocalCompositionError::Workspace)
    ));
}

#[test]
fn plain_directory_needs_no_git_executable() {
    let fixture = Fixture::new();
    assert_eq!(
        resolve_workspace(&fixture.workspace, Path::new("/unavailable/git")).assert_value(),
        std::fs::canonicalize(&fixture.workspace).assert_value()
    );
    assert!(!fixture.workspace.join(".git").exists());
}

#[test]
fn rejects_a_file_as_the_working_folder() {
    let fixture = Fixture::new();
    let file = fixture.workspace.join("file");
    std::fs::write(&file, "data").assert_value();
    assert!(matches!(
        resolve_workspace(&file, Path::new("/unavailable/git")),
        Err(LocalCompositionError::Workspace)
    ));
}

#[test]
fn disjoint_missing_state_remains_missing_after_preflight() {
    let fixture = Fixture::new();
    validate_workspace_state(&fixture.workspace, &fixture.state()).assert_value();
    assert!(!fixture.state().exists());
}

#[test]
fn concurrent_state_creation_does_not_fail_path_resolution() {
    let fixture = Fixture::new();
    let root = std::fs::canonicalize(fixture.root.path()).assert_value();
    for suffix in ["state", "state/runs", "state/runs/runtime"] {
        for attempt in 0..256 {
            let state = root.join(attempt.to_string()).join(suffix);
            let barrier = std::sync::Barrier::new(2);
            let resolved = std::thread::scope(|scope| {
                let creator = scope.spawn(|| {
                    barrier.wait();
                    std::fs::create_dir_all(&state).assert_value();
                });
                barrier.wait();
                let resolved = resolve_existing_component(state.clone());
                creator.join().assert_value();
                resolved
            });
            assert_eq!(
                resolved.expect("resolve concurrently created state directory"),
                state,
                "{suffix}, {attempt}"
            );
            validate_workspace_state(&fixture.workspace, &state).assert_value();
            std::fs::remove_dir_all(root.join(attempt.to_string())).assert_value();
        }
    }
}

#[test]
fn state_equal_to_workspace_is_rejected() {
    let fixture = Fixture::new();
    assert_overlap(&fixture.workspace, &fixture.workspace);
}

#[test]
fn state_inside_workspace_is_rejected_without_creating_it() {
    let fixture = Fixture::new();
    let state = fixture.workspace.join("missing/state");
    assert_overlap(&fixture.workspace, &state);
    assert!(!fixture.workspace.join("missing").exists());
}

#[test]
fn workspace_inside_state_is_rejected() {
    let fixture = Fixture::new();
    assert_overlap(&fixture.workspace, fixture.root.path());
}

#[test]
fn parent_components_in_missing_paths_do_not_hide_overlap() {
    let fixture = Fixture::new();
    assert_overlap(
        &fixture.workspace,
        &fixture.workspace.join("missing/../state"),
    );
    assert_eq!(
        canonical_future_path(&fixture.workspace.join("missing/../../state")).assert_value(),
        std::fs::canonicalize(fixture.root.path())
            .assert_value()
            .join("state")
    );
}

#[cfg(unix)]
#[test]
fn symlink_state_prefix_is_resolved_before_a_missing_leaf() {
    let fixture = Fixture::new();
    let alias = fixture.root.path().join("alias");
    std::os::unix::fs::symlink(&fixture.workspace, &alias).assert_value();
    assert_overlap(&fixture.workspace, &alias.join("missing/state"));
}

#[cfg(unix)]
#[test]
fn parent_component_follows_the_resolved_symlink_target() {
    let fixture = Fixture::new();
    let nested = fixture.workspace.join("nested");
    std::fs::create_dir(&nested).assert_value();
    let alias = fixture.root.path().join("alias");
    std::os::unix::fs::symlink(&nested, &alias).assert_value();
    assert_overlap(&fixture.workspace, &alias.join("../state"));
}

#[cfg(unix)]
#[test]
fn dangling_state_symlink_fails_closed() {
    let fixture = Fixture::new();
    let alias = fixture.root.path().join("alias");
    std::os::unix::fs::symlink(fixture.root.path().join("missing"), &alias).assert_value();
    assert!(validate_workspace_state(&fixture.workspace, &alias.join("state")).is_err());
    assert!(!fixture.root.path().join("missing").exists());
}

fn assert_overlap(workspace: &Path, state: &Path) {
    assert!(matches!(
        validate_workspace_state(workspace, state),
        Err(LocalCompositionError::WorkspaceStateOverlap { .. })
    ));
}
