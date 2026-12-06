//! Failed process cleanup retains both the workspace and its active identity lease.

use std::process::Stdio;

use openengine_cluster_testkit::assertions::AssertValue;

use super::*;
use crate::execution::process::HostedProcessIdentity;
use crate::execution::process::test_support::KillCapabilityGuard;
use crate::native_v2_candidate::test_support::TestDirectory;
use crate::native_v2_hosting::environment::tests::CapturedProgress;
use crate::native_v2_runner::{NodeHandle, NodeRunRequest, NodeRunner, NodeRunnerError};

struct IdleRunner;

#[async_trait]
impl NodeRunner for IdleRunner {
    async fn start(&self, _: NodeRunRequest) -> Result<NodeHandle, NodeRunnerError> {
        Err(NodeRunnerError::Driver)
    }

    async fn close_run(&self, _: &RunId) {}
}

fn writer(pool: HostedProcessPool) -> HostedProcessIdentity {
    pool.identity(HostedProcessScope::Writer).assert_value()
}

struct CleanupFixture {
    directory: TestDirectory,
    seed: HostedProcessPool,
    pools: ActiveRunProcessPools,
    state: Arc<ProductionCapsuleState>,
    active: Mutex<BTreeMap<RunId, Arc<ProductionCapsuleState>>>,
    run_id: RunId,
    identity: HostedProcessIdentity,
}

impl CleanupFixture {
    fn new() -> Self {
        let directory = TestDirectory::new("delivery-identity-lease-cleanup");
        let run_root = directory.child("run");
        std::fs::create_dir(&run_root).assert_value();
        std::fs::write(run_root.join("candidate"), "preserved work\n").assert_value();
        let seed = HostedProcessPool::new(128_002, 128_002, 129_000).assert_value();
        let pools = ActiveRunProcessPools::new(seed).assert_value();
        let lease = pools.acquire().assert_value();
        let identity = writer(lease.process_pool());
        identity.prepare_command_domain().assert_value();
        let (loss, _) = watch::channel(false);
        let run_id = RunId::new("delivery-lease-cleanup");
        let state = Arc::new(ProductionCapsuleState {
            environment: EnvironmentProcesses::default(),
            file_input_owner: run_id.clone(),
            restored_delivery_run_id: OnceLock::new(),
            conversation_restore: OnceLock::new(),
            file_inputs: Default::default(),
            endpoint: OnceLock::from(Arc::new(NativeCapsuleNodeEndpoint::new(Arc::new(
                IdleRunner,
            )))),
            run_root_identity: OnceLock::from(WorkspaceIdentity::capture(&run_root).assert_value()),
            run_root,
            checkpoint_directory: directory.child("checkpoints"),
            checkpoint_repository: directory.child("checkpoint-repository"),
            recovery_path: directory.child("recovery.json"),
            delivery_run_id: run_id.clone(),
            inherited_retained_workspace: false,
            host_owned_workspace: false,
            process_pool: Mutex::new(Some(lease)),
            portable_processes: false,
            _loss_sender: loss,
            cleanup_turn: Mutex::new(false),
        });
        let active = Mutex::new(BTreeMap::from([(run_id.clone(), state.clone())]));
        Self {
            directory,
            seed,
            pools,
            state,
            active,
            run_id,
            identity,
        }
    }

    fn helper(&self) -> tokio::process::Child {
        let mut command = tokio::process::Command::new("/usr/bin/sleep");
        command
            .arg("60")
            .env_clear()
            .env("GH_TOKEN", "test-only-delivery-lease-credential")
            .current_dir("/")
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        self.identity.configure_command(&mut command);
        command.spawn().assert_value()
    }

    fn input(&self) -> PathBuf {
        set_traversable_directory(self.directory.path()).assert_value();
        let root = self.directory.child("input-data");
        crate::execution::platform::private_directory(&root).assert_value();
        let file = root.join("data");
        std::fs::write(&file, "private input").assert_value();
        transfer_workspace_ownership(&root, self.identity.uid(), self.identity.gid())
            .assert_value();
        self.state.file_inputs.lock().assert_value().insert(root);
        file
    }
}

async fn input_access(identity: HostedProcessIdentity, input: &Path, script: &str) -> bool {
    let mut command = tokio::process::Command::new("/bin/sh");
    command
        .args(["-c", script, "input-access"])
        .arg(input)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .current_dir("/");
    identity.configure_command(&mut command);
    command.output().await.assert_value().status.success()
}

#[tokio::test(flavor = "current_thread")]
async fn root_retained_inputs_deny_a_recycled_writer_uid() {
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("root-only retained input ownership test skipped");
        return;
    }
    for exit in [
        RunRuntimeExit::Failed,
        RunRuntimeExit::Suspended,
        RunRuntimeExit::Completed,
    ] {
        let fixture = CleanupFixture::new();
        std::fs::create_dir(fixture.state.run_root.join("workspace")).assert_value();
        let input = fixture.input();
        assert!(input_access(fixture.identity, &input, "cat \"$1\"").await);
        assert!(input_access(fixture.identity, &input, "printf 'private input' > \"$1\"").await);
        if exit == RunRuntimeExit::Failed {
            let hidden = fixture.directory.child("temporarily-missing-inputs");
            std::fs::rename(input.parent().unwrap(), &hidden).assert_value();
            assert!(
                cleanup_state(&fixture.run_id, &fixture.state, &fixture.active, exit)
                    .await
                    .is_err()
            );
            assert!(fixture.state.process_pool.lock().await.is_some());
            std::fs::rename(&hidden, input.parent().unwrap()).assert_value();
        }
        cleanup_state(&fixture.run_id, &fixture.state, &fixture.active, exit)
            .await
            .assert_value();
        assert!(fixture.state.process_pool.lock().await.is_none());
        let lease = fixture.pools.acquire().assert_value();
        let recycled = writer(lease.process_pool());
        assert_eq!(recycled.uid(), fixture.identity.uid());
        recycled.prepare_command_domain().assert_value();
        assert!(!input_access(recycled, &input, "cat \"$1\"").await);
        assert!(!input_access(recycled, &input, "printf changed > \"$1\"").await);
        assert_eq!(std::fs::read(&input).assert_value(), b"private input");
        use std::os::unix::fs::MetadataExt;
        let metadata = std::fs::metadata(input.parent().unwrap()).assert_value();
        assert_eq!(metadata.uid(), 0);
        assert_eq!(metadata.mode() & 0o777, 0o700);
        assert_eq!(
            fixture.state.run_root.exists(),
            exit != RunRuntimeExit::Completed
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn root_failed_delivery_cleanup_retains_lease_until_processes_are_gone() {
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("root-only delivery identity lease test skipped");
        return;
    }
    let fixture = CleanupFixture::new();
    let mut helper = fixture.helper();
    let pid = helper.id().assert_value();
    let failure = {
        let _denied = KillCapabilityGuard::suspend();
        cleanup_state(
            &fixture.run_id,
            &fixture.state,
            &fixture.active,
            RunRuntimeExit::Completed,
        )
        .await
    };
    assert!(failure.is_err());
    assert_eq!(
        std::fs::read_to_string(fixture.state.run_root.join("candidate")).assert_value(),
        "preserved work\n"
    );
    assert!(fixture.active.lock().await.contains_key(&fixture.run_id));
    assert!(fixture.state.process_pool.lock().await.is_some());
    let another = fixture.pools.acquire().assert_value();
    assert_ne!(writer(another.process_pool()).uid(), fixture.identity.uid());

    // A restarted registry can select the numeric slot, but allocation must refuse its live UID
    // before passing a checkout credential to any process under that identity.
    let restarted = ActiveRunProcessPools::new(fixture.seed).assert_value();
    let reused = restarted.acquire().assert_value();
    let reused_identity = writer(reused.process_pool());
    assert_eq!(reused_identity.uid(), fixture.identity.uid());
    assert!(reused_identity.prepare_command_domain().is_err());
    assert!(std::path::Path::new(&format!("/proc/{pid}")).exists());
    drop(reused);

    cleanup_state(
        &fixture.run_id,
        &fixture.state,
        &fixture.active,
        RunRuntimeExit::Completed,
    )
    .await
    .assert_value();
    let _ = tokio::time::timeout(Duration::from_secs(2), helper.wait())
        .await
        .assert_value();
    assert!(!fixture.state.run_root.exists());
    assert!(!fixture.active.lock().await.contains_key(&fixture.run_id));
    assert!(fixture.state.process_pool.lock().await.is_none());
    let next = fixture.pools.acquire().assert_value();
    let next_identity = writer(next.process_pool());
    assert_eq!(next_identity.uid(), fixture.identity.uid());
    next_identity.prepare_command_domain().assert_value();
    assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
    assert!(fixture.directory.path().exists());
}

/// Startup leaves one service running; teardown records whether it can still reach it.
const SERVICE: &str = "setsid sh -c 'echo $$ > \"$MARKS/service\"; exec sleep 60' & \
    while [ ! -s \"$MARKS/service\" ]; do sleep 0.01; done";
const OBSERVE: &str =
    "kill -0 \"$(cat \"$MARKS/service\")\" && echo service-running >> \"$MARKS/teardown\"";

struct Prepared {
    marks: PathBuf,
    logs: Arc<CapturedProgress>,
    result: Result<(), CapsuleAllocationUnavailable>,
}

impl Prepared {
    fn teardown(&self) -> String {
        std::fs::read_to_string(self.marks.join("teardown")).unwrap_or_default()
    }
}

fn pid(path: &std::path::Path) -> i32 {
    std::fs::read_to_string(path)
        .assert_value()
        .trim()
        .parse()
        .assert_value()
}

fn alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

impl CleanupFixture {
    fn marks(&self) -> PathBuf {
        self.directory.child("marks")
    }

    /// Runs setup and then startup through the allocator, as one attempt's preparation does.
    async fn prepare(&self, setup: &str, startup: &str, teardown: &str) -> Prepared {
        use std::os::unix::fs::PermissionsExt;
        set_traversable_directory(self.directory.path()).assert_value();
        let marks = self.marks();
        let runtime_home = self.directory.child("runtime");
        for (directory, mode) in [(&marks, 0o777), (&runtime_home, 0o711)] {
            std::fs::create_dir(directory).assert_value();
            std::fs::set_permissions(directory, std::fs::Permissions::from_mode(mode))
                .assert_value();
        }
        let workspace = self.state.run_root.join("workspace");
        std::fs::create_dir(&workspace).assert_value();
        transfer_workspace_ownership(&workspace, self.identity.uid(), self.identity.gid())
            .assert_value();
        let mut admitted = crate::native_v2_runner::test_support::admitted();
        admitted.environment = Some(
            serde_json::from_value(serde_json::json!({
                "variables": {"MARKS": marks},
                "setup": setup,
                "startup": startup,
                "teardown": teardown,
            }))
            .assert_value(),
        );
        let logs = Arc::new(CapturedProgress::default());
        let mut preparation = CapsulePreparation::quiet(&admitted.runtime).assert_value();
        preparation.progress = logs.clone();
        let request = CapsuleBuildRequest {
            restore_workspace: false,
            run_id: &self.run_id,
            delivery_run_id: &self.run_id,
            adopt_existing_delivery: false,
            admitted: &admitted,
            github_token: None,
            git_credentials: None,
            commit_identity: None,
            commit_co_author: None,
            install_source: false,
            transfer_retained_workspace: false,
            preparation,
            retained_restore: None,
        };
        let filesystem = CapsuleFilesystem {
            workspace,
            runtime_home,
        };
        let allocator = crate::native_v2_hosting::tests::fixtures::capsule_allocator(
            crate::native_v2_hosting::tests::fixtures::capsule_config(
                self.directory.path().to_path_buf(),
            ),
        )
        .assert_value();
        let process_pool = self
            .state
            .process_pool
            .lock()
            .await
            .as_ref()
            .assert_value()
            .process_pool();
        let mut result = Ok(());
        for phase in [HookPhase::Setup, HookPhase::Startup] {
            if result.is_ok() {
                let context = HookContext {
                    state: &self.state,
                    process_pool,
                    phase,
                };
                result = allocator
                    .run_environment_hook(&request, &filesystem, context)
                    .await;
            }
        }
        Prepared {
            marks,
            logs,
            result,
        }
    }

    async fn cleanup(&self, exit: RunRuntimeExit) -> Result<(), CapsuleCleanupUnavailable> {
        cleanup_state(&self.run_id, &self.state, &self.active, exit).await
    }
}

#[tokio::test]
async fn root_teardown_reaches_startup_services_once_and_only_logs_its_failure() {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let fixture = CleanupFixture::new();
    let prepared = fixture
        .prepare("", SERVICE, &format!("{OBSERVE}; exit 9"))
        .await;
    prepared.result.assert_value();
    let service = pid(&prepared.marks.join("service"));
    assert!(alive(service));
    assert_eq!(prepared.teardown(), "");
    fixture
        .cleanup(RunRuntimeExit::Suspended)
        .await
        .assert_value();
    assert_eq!(prepared.teardown(), "service-running\n");
    assert!(!alive(service));
    fixture
        .cleanup(RunRuntimeExit::ForceStopped)
        .await
        .assert_value();
    assert_eq!(prepared.teardown(), "service-running\n");
    let logs = prepared.logs.0.lock().assert_value().join("\n");
    assert!(
        logs.contains("Environment teardown failed: exit status: 9"),
        "{logs}"
    );
}

#[tokio::test]
async fn root_teardown_starts_after_an_interrupted_startup_script_is_gone() {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let fixture = CleanupFixture::new();
    let started = fixture.marks().join("startup");
    let preparing = fixture.prepare(
        "",
        "echo $$ > \"$MARKS/startup.tmp\"; mv \"$MARKS/startup.tmp\" \"$MARKS/startup\"; \
         exec sleep 60",
        "if kill -0 \"$(cat \"$MARKS/startup\")\"; then echo running; else echo gone; fi \
         >> \"$MARKS/teardown\"",
    );
    // A force-stop or the preparation deadline drops allocation while startup still runs.
    let waiting = async {
        while !started.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::select! {
        _ = preparing => panic!("startup finished before allocation was dropped"),
        waited = tokio::time::timeout(Duration::from_secs(30), waiting) => waited.assert_value(),
    }
    let startup = pid(&started);
    assert!(alive(startup));
    fixture
        .cleanup(RunRuntimeExit::ForceStopped)
        .await
        .assert_value();
    assert!(!alive(startup));
    let teardown = std::fs::read_to_string(fixture.marks().join("teardown")).assert_value();
    assert_eq!(teardown, "gone\n");
}

#[tokio::test]
async fn root_force_stop_waits_for_the_teardown_of_a_suspension() {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let fixture = CleanupFixture::new();
    let prepared = fixture
        .prepare(
            "",
            "",
            "touch \"$MARKS/started\"; sleep 1; echo finished > \"$MARKS/teardown\"",
        )
        .await;
    prepared.result.assert_value();
    let force_stop = async {
        let started = async {
            while !prepared.marks.join("started").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(30), started)
            .await
            .assert_value();
        let result = fixture.cleanup(RunRuntimeExit::ForceStopped).await;
        (result, prepared.teardown())
    };
    let (suspended, (forced, seen_by_force_stop)) =
        tokio::join!(fixture.cleanup(RunRuntimeExit::Suspended), force_stop);
    suspended.assert_value();
    forced.assert_value();
    assert_eq!(seen_by_force_stop, "finished\n");
}

#[tokio::test]
async fn root_teardown_follows_a_failed_setup_as_the_environment_identity() {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let fixture = CleanupFixture::new();
    let prepared = fixture
        .prepare(
            "exit 3",
            SERVICE,
            "echo \"$(id -u) $ZEROSHOT_RUN_ID\" >> \"$MARKS/teardown\"",
        )
        .await;
    assert_eq!(
        prepared.result,
        Err(CapsuleAllocationUnavailable::EnvironmentSetup)
    );
    fixture.cleanup(RunRuntimeExit::Failed).await.assert_value();
    assert_eq!(
        prepared.teardown(),
        format!("{} {}\n", fixture.identity.uid(), fixture.run_id.as_str())
    );
}
