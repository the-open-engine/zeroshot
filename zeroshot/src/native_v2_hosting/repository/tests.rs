use openengine_cluster_testkit::assertions::{AssertError, AssertValue};
use serde_json::Value;

use super::*;
use crate::native_v2_candidate::test_support::TestDirectory;

#[tokio::test]
async fn context_transport_retains_full_history_and_the_pin_after_branch_changes() {
    use crate::native_v2_candidate::test_support::{git, git_output};
    let root = TestDirectory::new("context-transport");
    let seed = root.child("seed");
    let remote = root.child("remote.git");
    git(
        root.path(),
        &["init", "--initial-branch=main", seed.to_str().unwrap()],
    );
    let commit = |message| {
        git(
            &seed,
            &[
                "-c",
                "user.name=Context",
                "-c",
                "user.email=context@example.invalid",
                "commit",
                "--allow-empty",
                "-m",
                message,
            ],
        );
    };
    commit("base");
    let base = git_output(&seed, &["rev-parse", "HEAD"]);
    commit("pinned");
    let pinned = git_output(&seed, &["rev-parse", "HEAD"]);
    git(
        root.path(),
        &[
            "clone",
            "--bare",
            seed.to_str().unwrap(),
            remote.to_str().unwrap(),
        ],
    );
    for index in 0..2 {
        let workspace = root.child(&format!("checkout-{index}"));
        std::fs::create_dir(&workspace).assert_value();
        let transport = GitTransport::new(
            GitTransportConfig {
                git_program: "/usr/bin/git".into(),
                workspace: workspace.clone(),
                home_directory: root.path().to_owned(),
                private_directory: root.path().to_owned(),
                identity: None,
                local_environment: None,
                deadline: Duration::from_secs(10),
            },
            remote.as_os_str(),
        );
        transport
            .checkout_context(&pinned, source_credential("context-secret", None))
            .await
            .assert_value();
        assert_eq!(git_output(&workspace, &["rev-parse", "HEAD"]), pinned);
        assert_eq!(
            git_output(&workspace, &["rev-list", "--count", "HEAD"]),
            "2"
        );
        assert!(!workspace.join(".git/shallow").exists());
        git(&remote, &["update-ref", "refs/heads/main", &base]);
    }
    for remote in [remote, root.child("missing.git")] {
        let workspace = root.child(&format!(
            "failure-{}",
            remote.file_name().unwrap().to_string_lossy()
        ));
        std::fs::create_dir(&workspace).assert_value();
        let transport = GitTransport::new(
            GitTransportConfig {
                git_program: "/usr/bin/git".into(),
                workspace,
                home_directory: root.path().to_owned(),
                private_directory: root.path().to_owned(),
                identity: None,
                local_environment: None,
                deadline: Duration::from_secs(10),
            },
            remote.as_os_str(),
        );
        assert!(
            transport
                .checkout_context(&"f".repeat(40), source_credential("context-secret", None))
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn fetch_waits_for_automatic_maintenance() {
    let root = TestDirectory::new("git-maintenance");
    let program = root.write_executable(
        "git-trace",
        "#!/bin/sh\nexport GIT_TRACE2_EVENT=\"$0.trace\"\nexec /usr/bin/git \"$@\"\n",
    );
    let git = git_process(&program, Instant::now() + GIT_TIMEOUT);
    let seed = root.child("seed");
    let workspace = root.child("workspace");
    git.run(None, &["init".into(), seed.as_os_str().to_owned()])
        .await
        .assert_value_with("initialize source");
    git.run(
        Some(&seed),
        &[
            "-c".into(),
            "user.name=Fixture".into(),
            "-c".into(),
            "user.email=fixture@example.invalid".into(),
            "commit".into(),
            "--allow-empty".into(),
            "-m".into(),
            "fixture".into(),
        ],
    )
    .await
    .assert_value_with("commit source");
    let revision = git
        .capture(&seed, &["rev-parse".into(), "HEAD".into()])
        .await
        .assert_value_with("resolve revision");
    git.run(
        None,
        &[
            "clone".into(),
            "--no-tags".into(),
            "--no-checkout".into(),
            seed.as_os_str().to_owned(),
            workspace.as_os_str().to_owned(),
        ],
    )
    .await
    .assert_value_with("clone source");
    force_automatic_gc(&program, &workspace).await;
    let fetched = git
        .capture_at(
            Some(&workspace),
            &[
                "fetch".into(),
                "--no-tags".into(),
                "origin".into(),
                revision.trim().into(),
            ],
        )
        .await
        .assert_value_with("fetch source exact revision");
    assert_completed_maintenance(
        &root.read("git-trace.trace"),
        fetched.diagnostic().stderr.as_str(),
        &workspace,
    );
    git.run(
        Some(&workspace),
        &["checkout".into(), "--detach".into(), revision.trim().into()],
    )
    .await
    .assert_value_with("checkout revision");
    assert_eq!(
        git.capture(&workspace, &["rev-parse".into(), "HEAD".into()])
            .await
            .assert_value_with("checkout revision"),
        revision
    );
}

async fn force_automatic_gc(program: &Path, workspace: &Path) {
    let git = git_process(program, Instant::now() + GIT_TIMEOUT);
    // Keep manual maintenance on GC; Git 2.56 otherwise defaults to geometric repacking.
    for (key, value) in [
        ("gc.auto", "1"),
        ("gc.autoDetach", "true"),
        ("maintenance.strategy", "incremental"),
    ] {
        git.run(
            Some(workspace),
            &["config".into(), key.into(), value.into()],
        )
        .await
        .assert_value();
    }
    // Git samples loose-object fanout 17. These SHA-1 blob preimages force real automatic GC.
    for number in [0, 405, 571, 767, 877, 1249, 1327, 1630, 1649, 1671] {
        let mut command = crate::native_v2_delivery::command::local_git_command(program, workspace);
        command.args(["hash-object", "-w", "--stdin"]);
        let payload = format!("synthetic loose object {number}");
        let output = crate::native_v2_delivery::command::capture_sensitive_with_input(
            &mut command,
            Duration::from_secs(5),
            &[],
            payload.as_bytes(),
        )
        .await
        .assert_value()
        .require_success()
        .assert_value();
        assert!(output.stdout().starts_with("17"));
    }
}

fn assert_completed_maintenance(trace: &str, stderr: &str, workspace: &Path) {
    let events: Vec<Value> = trace
        .lines()
        .map(|line| serde_json::from_str(line).assert_value_with("Git trace event"))
        .collect();
    let garbage_collectors: Vec<&Value> = events
        .iter()
        .filter(|event| event["event"] == "cmd_name" && event["name"] == "gc")
        .collect();
    assert!(
        !garbage_collectors.is_empty(),
        "fetch must exercise real automatic GC"
    );
    for collector in garbage_collectors {
        assert!(
            events.iter().any(|event| event["event"] == "exit"
                && event["sid"] == collector["sid"]
                && event["code"] == 0),
            "automatic GC must finish before fetch returns: {collector}"
        );
    }
    assert!(
        stderr.contains("Auto packing the repository for optimum performance."),
        "{stderr}"
    );
    assert!(!stderr.contains("in background"), "{stderr}");
    assert!(
        !workspace.join(".git/gc.pid").exists(),
        "GC must release its process lock"
    );
}

#[test]
fn checkout_cleanup_rejects_nonempty_or_replaced_staging() {
    let root = TestDirectory::new("checkout-staging-identity");
    let workspace = root.child("workspace");
    let external = root.child("external");
    std::fs::create_dir(&workspace).assert_value();
    std::fs::create_dir(&external).assert_value();
    std::fs::write(external.join("keep"), "user-owned").assert_value();
    let identity = pristine_workspace(&workspace).assert_value();
    std::fs::write(workspace.join("existing"), "installed files").assert_value();
    assert!(pristine_workspace(&workspace).is_err());
    assert_eq!(root.read("workspace/existing"), "installed files");

    std::fs::rename(&workspace, root.child("original")).assert_value();
    std::os::unix::fs::symlink(&external, &workspace).assert_value();
    assert!(reset_workspace(&workspace, &identity, Instant::now() + GIT_TIMEOUT).is_err());
    assert_eq!(root.read("external/keep"), "user-owned");
}

#[tokio::test]
async fn checkout_commands_share_one_deadline_and_retain_timeout_output() {
    let root = TestDirectory::new("checkout-total-deadline");
    root.write_executable(
        "sleep",
        "#!/bin/sh\nprintf '%s\\n' \"$@\" >> \"$0.calls\"\nPATH=/usr/bin:/bin\nexport PATH\nexec sleep \"$@\"\n",
    );
    let program = root.write_executable(
        "git-slow",
        "#!/bin/sh\nPATH=\"${0%/*}:/usr/bin:/bin\"\nexport PATH\nprintf 'checkout progress\n' >&2\nsleep 0.2\n",
    );
    let deadline = Instant::now() + Duration::from_secs(1);
    let git = git_process(&program, deadline);
    git.run(None, &[]).await.assert_value();
    tokio::time::sleep_until(deadline - Duration::from_millis(100)).await;
    let error = git.run(None, &[]).await.assert_error();
    assert_eq!(root.read("sleep.calls"), "0.2\n0.2\n");
    let RepositoryInstallError::Git(failure) = error else {
        panic!("expected captured Git timeout");
    };
    assert!(failure.stderr.contains("checkout progress"));
    assert!(failure.to_string().contains("timed out"));
    assert!(failure.stderr_truncated);
    let error = RepositoryInstallError::Recovery {
        failure: Box::new(RepositoryInstallError::Git(failure)),
        message: "staging directory was replaced".to_owned(),
    };
    let run_id = RunId::new("checkout-timeout-cleanup");
    let diagnostics = OperatorDiagnosticStore::default();
    error.record_diagnostic(&run_id, &diagnostics);
    let snapshot = diagnostics.snapshot(&run_id);
    assert!(snapshot.diagnostics[0].stderr.contains("checkout progress"));
    assert!(
        snapshot.diagnostics[0]
            .stderr
            .contains("staging directory was replaced")
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn cancelling_checkout_kills_git_and_its_helper_processes() {
    let root = TestDirectory::new("checkout-cancellation");
    let program = root.write_executable(
        "git-hanging",
        "#!/bin/sh\n/usr/bin/sleep 30 &\nchild=$!\n/usr/bin/printf '%s' \"$child\" > \"$0.pid\"\nwait\n",
    );
    let pid_path = root.child("git-hanging.pid");
    let capture = tokio::spawn(async move {
        git_process(&program, Instant::now() + GIT_TIMEOUT)
            .run(None, &[])
            .await
    });
    let pid: u32 = poll_until(|| std::fs::read_to_string(&pid_path).ok()?.parse().ok()).await;
    capture.abort();
    assert!(capture.await.assert_error().is_cancelled());
    poll_until(|| {
        let running = std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|stat| {
                stat.rsplit_once(") ")
                    .map(|(_, fields)| fields.starts_with('Z'))
            })
            .is_some_and(|zombie| !zombie);
        (!running).then_some(())
    })
    .await;
}

#[cfg(target_os = "linux")]
async fn poll_until<T>(mut read: impl FnMut() -> Option<T>) -> T {
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let Some(value) = read() {
                return value;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .assert_value_with("checkout process did not reach the expected state")
}

#[test]
fn cleanup_stops_at_the_original_deadline() {
    let root = TestDirectory::new("checkout-cleanup-deadline");
    let workspace = root.child("workspace");
    std::fs::create_dir(&workspace).assert_value();
    let identity = pristine_workspace(&workspace).assert_value();
    for index in 0..5000 {
        std::fs::write(workspace.join(index.to_string()), "partial checkout").assert_value();
    }
    let deadline = Instant::now() + Duration::from_millis(1);
    let error = reset_workspace(&workspace, &identity, deadline).assert_error();
    assert!(matches!(error, RepositoryInstallError::Deadline));
    assert!(
        std::fs::read_dir(&workspace)
            .assert_value()
            .next()
            .is_some()
    );
    assert!(identity.is_current(&workspace));
}

fn git_process(program: &Path, deadline: Instant) -> GitProcess<'_> {
    GitProcess {
        proxy: std::sync::LazyLock::force(&EMPTY_PROXY),
        program,
        token: None,
        identity: None,
        git_credentials: None,
        private_directory: Path::new("/tmp"),
        remote: OsStr::new("origin"),
        deadline,
    }
}

static EMPTY_PROXY: std::sync::LazyLock<std::collections::BTreeMap<String, String>> =
    std::sync::LazyLock::new(Default::default);
