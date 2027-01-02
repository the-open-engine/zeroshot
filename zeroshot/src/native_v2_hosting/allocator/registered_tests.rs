use super::*;
use openengine_cluster_testkit::assertions::AssertValue;

#[test]
fn registered_restart_cannot_reclaim_an_owned_workspace() {
    let root = tempfile::tempdir().assert_value();
    let root = root.path().canonicalize().assert_value();
    let runtime = root.join("runtime");
    let workspace = root.join("workspace");
    std::fs::create_dir_all(&runtime).assert_value();
    std::fs::create_dir_all(&workspace).assert_value();
    let lease = ControllerLease::acquire_workspace_for_run(
        &runtime.join("environment.lock"),
        &workspace,
        &RunId::new("owner"),
    )
    .assert_value();
    assert!(reclaim_lease(&root).is_err());
    assert!(lease.is_intact());
    drop(lease);
    let acquired = reclaim_lease(&root).assert_value().assert_value();
    assert!(acquired.is_intact());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn cancelled_checkout_keeps_the_slot_workspace_until_detached_helpers_are_reaped() {
    use crate::native_v2_delivery::transport::{GitTransport, GitTransportConfig, source_credential};
    use openengine_cluster_testkit::fixture::write_executable;
    use tokio::time::{sleep, timeout};

    struct Resume(i32);
    impl Drop for Resume {
        fn drop(&mut self) {
            // SAFETY: resume only the stopped supervisor of this fixture, including on panic.
            unsafe { libc::kill(self.0, libc::SIGCONT) };
        }
    }

    let temporary = tempfile::tempdir().assert_value();
    let root = temporary.path().canonicalize().assert_value();
    let paths = CapsuleBuildPaths {
        workspace: root.join("workspace"),
        runtime_home: root.join("runtime"),
    };
    std::fs::create_dir(&paths.workspace).assert_value();
    let owner = ControllerLease::acquire_workspace_for_run(
        &paths.runtime_home.join("environment.lock"),
        &paths.workspace,
        &RunId::new("checkout"),
    )
    .assert_value();
    let processes = ProcessLease::retain(&paths).assert_value();
    let program = root.join("git");
    write_executable(
        &program,
        r#"#!/bin/sh
echo "$PPID" > "$HOME/supervisor"
setsid /bin/sh -c 'echo $$ > "$HOME/helper"; exec sleep 30' &
wait
"#,
        0o700,
    )
    .assert_value();
    let transport = GitTransport::new(
        GitTransportConfig {
            git_program: program,
            workspace: paths.workspace,
            home_directory: paths.runtime_home.clone(),
            private_directory: paths.runtime_home.clone(),
            identity: None,
            local_environment: None,
            deadline: Duration::from_secs(10),
        },
        "https://forge.invalid/repo.git",
    );
    let args = ["fetch".into()];
    let mut checkout = Box::pin(transport.execute(
        &args,
        source_credential("", None),
        transport.config().deadline,
    ));
    let ready = async {
        loop {
            if let Ok(value) = std::fs::read_to_string(paths.runtime_home.join("helper"))
                && let Ok(pid) = value.trim().parse::<u32>()
            {
                return pid;
            }
            sleep(Duration::from_millis(10)).await;
        }
    };
    let helper = tokio::select! {
        _ = &mut checkout => panic!("Git exited before its helper started"),
        pid = timeout(Duration::from_secs(5), ready) => pid.assert_value(),
    };
    let supervisor = std::fs::read_to_string(paths.runtime_home.join("supervisor"))
        .assert_value()
        .trim()
        .parse::<i32>()
        .assert_value();
    assert!(supervisor > 1 && supervisor as u32 != std::process::id());
    // SAFETY: the fixture's blocked Git process identifies its own private subreaper.
    assert_eq!(unsafe { libc::kill(supervisor, libc::SIGSTOP) }, 0);
    let resume = Resume(supervisor);
    drop(checkout);
    assert!(
        timeout(Duration::from_millis(100), processes.wait_for_cleanup())
            .await
            .is_err()
    );
    drop(owner);
    assert!(
        reclaim_lease(&root).is_err(),
        "reclaimed during Git cleanup"
    );
    drop(resume);
    processes.wait_for_cleanup().await.assert_value();
    assert!(!Path::new(&format!("/proc/{helper}")).exists());
    assert!(
        reclaim_lease(&root)
            .assert_value()
            .assert_value()
            .is_intact()
    );
}
