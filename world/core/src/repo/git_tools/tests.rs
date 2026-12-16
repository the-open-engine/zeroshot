use super::*;
#[cfg(unix)]
use std::{ffi::CString, os::unix::ffi::OsStrExt, os::unix::fs::OpenOptionsExt};

/// A FIFO's `open` waits for a writer: the same wait as a guarded folder or a hung mount.
#[cfg(unix)]
fn blocking_checkout() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join(".git");
    let name = CString::new(fifo.as_os_str().as_bytes()).unwrap();
    // SAFETY: creates one FIFO at a path this test owns.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    (dir, fifo)
}

#[cfg(unix)]
#[test]
fn a_checkout_whose_files_never_open_is_given_up_on_and_not_read_again_until_they_do() {
    let (dir, fifo) = blocking_checkout();
    let key = dir.path().to_string_lossy().into_owned();
    let deadline = Duration::from_millis(200);
    let started = Instant::now();
    assert_eq!(bounded_info(key.clone(), deadline), None);
    assert!(
        started.elapsed() < deadline * 5,
        "the caller waits only the deadline"
    );
    assert!(BLOCKED.lock().contains(&key));
    let again = Instant::now();
    assert_eq!(bounded_info(key.clone(), deadline), None);
    assert!(
        again.elapsed() < deadline,
        "a blocked checkout is skipped at once"
    );
    let released = Instant::now();
    while BLOCKED.lock().contains(&key) {
        assert!(
            released.elapsed() < Duration::from_secs(5),
            "the late read clears the block"
        );
        // A writer wakes the waiting reader. On macOS a reader that wakes after the writer has
        // closed waits again, so the writer stays open briefly and is retried.
        let writer = fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&fifo);
        thread::sleep(Duration::from_millis(20));
        drop(writer);
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn match_folder_ignores_foreign_repos_and_repo_root_name_collisions() {
    let names = ["ops", "crates", "web", "docs", "billing"].map(str::to_owned);
    assert_eq!(
        match_folder(
            Some("/Users/alice/repos/company/docs/repository-routing.md"),
            Some("/Users/alice/repos/zeroshot-world"),
            &names,
        ),
        None,
        "foreign repo absolute path must not match a same-named folder in the current repo"
    );
    assert_eq!(
        match_folder(
            Some("/Users/alice/repos/billing/output/pdf"),
            Some("/Users/alice/repos/billing"),
            &names,
        ),
        None,
        "repo directory name itself must not match a same-named tracked folder"
    );
    assert_eq!(
        match_folder(
            Some("cd /Users/alice/repos/.worktrees/wt/web && npm test"),
            Some("/Users/alice/repos/.worktrees/wt"),
            &names,
        )
        .as_deref(),
        Some("web"),
        "bare directory argument under checkout matches top-level folder without trailing slash"
    );
    assert_eq!(
        match_folder(
            Some("diff ./docs/a.md web/src/app.ts"),
            Some("/Users/alice/repos/zeroshot-world"),
            &names,
        )
        .as_deref(),
        Some("web"),
        "multiple relative folder mentions resolve to the latest mention"
    );
    assert_eq!(
        match_folder(
            Some("/var/folders/ab/repo/crates/lib.rs"),
            Some("/private/var/folders/ab/repo"),
            &names,
        )
        .as_deref(),
        Some("crates"),
        "macOS /private prefix alias still matches checkout root"
    );
    for bad in [
        "node /Users/alice/repos/zeroshot-world/web/dist/app.js",
        "cat web/node_modules/pkg/index.js",
        "/Users/alice/other/tmp/world/docs/a.md",
        "cat ../docs/routing.md",
        "pnpm --filter @web/client test",
        "git clone git@github.com:ops/infra.git",
    ] {
        assert_eq!(
            match_folder(Some(bad), Some("/tmp/world"), &names),
            None,
            "must reject false positive: {bad}"
        );
    }
}
