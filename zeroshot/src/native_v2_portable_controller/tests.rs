use openengine_cluster_testkit::fixture::run_size;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use openengine_cluster_client::ClusterClient;
use openengine_cluster_protocol::{
    IdempotencyKey, RunId, RunStatus, RunStatusParams, RunSubmitParams, Sha256Digest,
    TerminalResult,
};
use openengine_cluster_testkit::assertions::{AssertError, AssertValue};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::*;
use super::controller::PortableCheckpointCleanup;
use crate::native_v2_candidate::test_support::{full_graph, success_node};
use crate::native_v2_platform::CapsuleCleanup;
use crate::native_v2_contract::{
    RunSubmission, RunTitle, SourceBranchId, SourceRepositoryId, SourceRevisionId, ResolvedSource,
};
use crate::native_v2_runner::{NodeHandle, NodeRunRequest, NodeRunnerError};
use crate::native_v2_supervisor::RunRuntimeExit;
use crate::v2_run_ledger::{CreateRun, CreateRunOutcome, RunLedger};

#[path = "tests/delivery_cleanup.rs"]
mod delivery_cleanup;
#[path = "tests/primary_restart.rs"]
mod primary_restart;

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(1);
// Coverage runs these fixtures with the real Restic sidecar.
const CHECKPOINT_RUN_TIMEOUT: Duration = Duration::from_secs(30);

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "zeroshot-portable-{label}-{}-{}",
            std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        ));
        crate::execution::platform::create_private_directory(&path)
            .assert_value_with("create private portable test directory");
        Self(path)
    }

    fn child(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn checkpoint_cleanup_fixture(
    root: &TestDirectory,
) -> (PathBuf, PathBuf, PortableCheckpointCleanup) {
    let directory = root.child("catalog");
    let repository = root.child("repository");
    std::fs::create_dir(&directory).assert_value();
    std::fs::create_dir(&repository).assert_value();
    let cleanup = PortableCheckpointCleanup {
        managed_workspace: None,

        stopping: None,
        inner: Arc::new(super::engine::ConfirmedCleanup),
        directory: directory.clone(),
        repository: repository.clone(),
    };
    (directory, repository, cleanup)
}

pub(super) struct NeverDispatched;

#[async_trait]
impl NodeRunner for NeverDispatched {
    async fn start(&self, _request: NodeRunRequest) -> Result<NodeHandle, NodeRunnerError> {
        Ok(None::<NodeHandle>.assert_value_with("terminal-only graph must not dispatch a node"))
    }

    async fn close_run(&self, _run_id: &RunId) {}
}

#[tokio::test]
async fn runtime_cleanup_preserves_checkpoint_bytes_until_terminal_policy_runs() {
    for exit in [
        RunRuntimeExit::Completed,
        RunRuntimeExit::Failed,
        RunRuntimeExit::ForceStopped,
        RunRuntimeExit::RuntimeLost,
    ] {
        let root = TestDirectory::new("checkpoint-retention");
        let (directory, repository, cleanup) = checkpoint_cleanup_fixture(&root);
        std::fs::create_dir_all(directory.join("staging/incomplete")).assert_value();
        std::fs::write(directory.join("point"), "catalog").assert_value();
        std::fs::write(directory.join("staging/incomplete/tree"), "temporary").assert_value();
        std::fs::write(repository.join("pack"), "bytes").assert_value();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                directory.join("staging/incomplete"),
                std::fs::Permissions::from_mode(0o555),
            )
            .assert_value();
        }
        for _ in 0..2 {
            cleanup.destroy_or_confirm_absent(exit).await.assert_value();
        }

        let retained = matches!(
            exit,
            RunRuntimeExit::Completed | RunRuntimeExit::Failed | RunRuntimeExit::RuntimeLost
        );
        assert_eq!(directory.exists(), retained);
        assert_eq!(repository.exists(), retained);
        assert!(!directory.join("staging").exists());
    }
}

#[tokio::test]
async fn checkpoint_scratch_gc_failure_does_not_reject_confirmed_runtime_cleanup() {
    let root = TestDirectory::new("checkpoint-gc-failure");
    let (directory, _repository, cleanup) = checkpoint_cleanup_fixture(&root);
    // A non-directory staging path cannot be collected, but contains no live provider work.
    std::fs::write(directory.join("staging"), "uncollectable scratch").assert_value();

    cleanup
        .destroy_or_confirm_absent(RunRuntimeExit::Completed)
        .await
        .assert_value();
    assert_eq!(
        std::fs::read_to_string(directory.join("staging")).assert_value(),
        "uncollectable scratch"
    );
}

pub(super) fn submission(key: &str) -> RunSubmission {
    RunSubmission {
        profile_name: None,
        environment_name: None,
        workspace: None,
        context_sources: Vec::new(),
        environment: None,
        title: RunTitle::new("Portable controller test").assert_value_with("title"),
        graph: full_graph(vec![success_node()]),
        initial_input: Value::Null,
        runtime: crate::native_v2_candidate::test_support::codex_runtime(
            run_size("host"),
            BTreeMap::new(),
        ),
        source: Some(ResolvedSource {
            comparison: None,
            remote: None,

            repository: SourceRepositoryId::new("open-engine/zeroshot")
                .assert_value_with("repository"),
            branch: SourceBranchId::new("main").assert_value_with("branch"),
            revision: SourceRevisionId::new("0123456789abcdef0123456789abcdef01234567")
                .assert_value_with("revision"),
        }),
        submission_key: IdempotencyKey::new(key).assert_value_with("submission key"),
    }
}

pub(super) fn bootstrap(
    run_id: RunId,
    submission: RunSubmission,
    workspace: PathBuf,
    storage: PathBuf,
) -> PortableControllerBootstrap {
    let environment = RunEnvironment::exact(
        &submission.runtime,
        submission.environment.as_ref(),
        BTreeMap::new(),
    )
    .assert_value_with("exact empty environment");
    PortableControllerBootstrap {
        public_run_id: None,
        original_input: None,
        predecessor: None,
        request_resolution: None,
        delivery_receipt: None,
        local_branch: None,
        memory_storage: None,
        git_credentials: None,

        checkpoint: None,
        preparation_timeout: super::DEFAULT_PREPARATION_TIMEOUT,
        wait_in_place_threshold: None,
        delivery_run_id: run_id.clone(),
        adopt_existing_delivery: false,
        run_id,
        submission,
        environment,
        native_environment: BTreeMap::new(),
        github_token: None,
        github_token_file: None,
        delivery_validator: None,
        workspace,
        workspace_lease: storage.join("workspace.lock"),
        checkpoint_repository: storage.join("checkpoint-repository"),
        storage,
        delivery_policy: DeliveryPolicy::Optional,
    }
}

async fn wait_terminal(
    client: &ClusterClient<&PortableControllerTransport>,
    run_id: &RunId,
) -> TerminalResult {
    tokio::time::timeout(CHECKPOINT_RUN_TIMEOUT, async {
        loop {
            let status = client
                .run_status(RunStatusParams::new(run_id.clone()))
                .await
                .assert_value_with("portable status");
            if let RunStatus::Finished {
                terminal_result, ..
            } = status.status
            {
                return terminal_result;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .assert_value_with("portable run became terminal")
}

async fn wait_absent(path: &std::path::Path) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while path.exists() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .assert_value_with("post-terminal checkpoint cleanup completed");
}

#[tokio::test]
async fn one_run_server_is_ready_reconnectable_and_rejects_external_submission() {
    let root = TestDirectory::new("server");
    let workspace = root.child("workspace");
    let storage = root.child("state");
    std::fs::create_dir(&workspace).assert_value_with("workspace");
    std::fs::write(workspace.join("user.txt"), "keep local workspace").assert_value();
    let run_id = RunId::new("run-portable-server");
    let mut submitted = submission("portable-server");
    submitted.runtime.size = None;
    let mut prepared = bootstrap(
        run_id.clone(),
        submitted.clone(),
        workspace,
        storage.clone(),
    );
    prepared.delivery_run_id = RunId::new("independent-delivery");
    let controller = Arc::new(
        PortableRunController::start(prepared, |_| {
            Ok::<_, std::convert::Infallible>(PortableRuntime::new(Arc::new(NeverDispatched)))
        })
        .await
        .assert_value_with("start portable controller"),
    );
    let ledger = SqliteRunLedger::open(controller.paths().ledger()).assert_value();
    let stored = ledger.get(&run_id).await.assert_value().assert_value();
    assert_eq!(stored.admitted.runtime.size(), Some(&run_size("host")));
    assert_eq!(stored.admitted.public_run_id.as_ref(), Some(&run_id));
    assert_eq!(stored.snapshot.public_run_id.as_ref(), Some(&run_id));
    assert_eq!(
        stored.submission_digest,
        crate::native_v2_platform::submission_digest(&submitted).assert_value()
    );
    #[cfg(unix)]
    if std::os::unix::net::SocketAddr::from_pathname(storage.join("controller.sock")).is_ok() {
        assert_eq!(controller.paths().socket(), storage.join("controller.sock"));
    }
    #[cfg(windows)]
    assert!(
        controller
            .paths()
            .socket()
            .to_str()
            .unwrap()
            .starts_with(r"\\.\pipe\zeroshot-")
    );
    assert_eq!(
        controller.paths().ready(),
        storage.join("controller.ready.json")
    );
    assert_eq!(controller.paths().lease(), storage.join("controller.lock"));
    assert_eq!(
        controller.paths().acp_turn_lease(),
        storage.join("acp-turn.lock")
    );
    assert_eq!(controller.paths().ledger(), storage.join("runs.sqlite3"));

    let server = controller
        .clone()
        .bind()
        .await
        .assert_value_with("bind controller");
    let server_task = tokio::spawn(server.serve());
    let ready = wait_ready(controller.paths(), &run_id, Duration::from_secs(1))
        .await
        .assert_value_with("controller readiness");
    assert_eq!(ready.run_id, run_id);

    {
        let first_transport = connect_transport(controller.paths())
            .await
            .assert_value_with("first connection");
        let first_client = ClusterClient::new(first_transport.as_ref());
        assert!(matches!(
            wait_terminal(&first_client, &run_id).await,
            TerminalResult::Succeeded { .. }
        ));
    }

    let checkpoint_repository = storage.join("checkpoint-repository");
    wait_absent(&checkpoint_repository).await;
    assert!(!storage.join("checkpoints").exists());
    assert!(!checkpoint_repository.exists());
    assert_eq!(
        std::fs::read_to_string(root.child("workspace").join("user.txt")).assert_value(),
        "keep local workspace"
    );

    let second_transport = connect_transport(controller.paths())
        .await
        .assert_value_with("reconnect");
    let second_client = ClusterClient::new(second_transport.as_ref());
    let error = second_client
        .run_submit(RunSubmitParams {
            run_id: RunId::new("run-caller-chosen"),
            submission: submitted,
        })
        .await
        .assert_error_with("external submission must be rejected");
    let error = match error {
        openengine_cluster_client::ClientError::Rpc(error) => Some(error),
        _ => None,
    }
    .assert_value_with("submission rejection was an RPC error");
    assert_eq!(
        error.data.assert_value_with("domain error data").code,
        openengine_cluster_protocol::RUN_CONFLICT
    );

    server_task.abort();
}

#[tokio::test]
async fn one_controller_exclusively_owns_a_workspace() {
    let root = TestDirectory::new("workspace-lease");
    let workspace = root.child("workspace");
    std::fs::create_dir(&workspace).assert_value_with("workspace");
    let shared_lease = root.child("workspace.lock");
    let mut first = bootstrap(
        RunId::new("run-workspace-first"),
        submission("workspace-first"),
        workspace.clone(),
        root.child("first-state"),
    );
    first.workspace_lease = shared_lease.clone();
    let first = PortableRunController::start(first, |_| {
        Ok::<_, std::convert::Infallible>(PortableRuntime::new(Arc::new(NeverDispatched)))
    })
    .await
    .assert_value_with("first workspace owner");

    let mut second = bootstrap(
        RunId::new("run-workspace-second"),
        submission("workspace-second"),
        workspace,
        root.child("second-state"),
    );
    second.workspace_lease = shared_lease;
    assert!(matches!(
        PortableRunController::start(second, |_| {
            Ok::<_, std::convert::Infallible>(PortableRuntime::new(Arc::new(NeverDispatched)))
        })
        .await,
        Err(PortableControllerError::Lease(ControllerLeaseError::WorkspaceHeld { owner }))
            if owner == "run run-workspace-first"
    ));
    drop(first);
}

#[tokio::test]
async fn observer_reconciles_process_loss_without_constructing_or_dispatching_a_runtime() {
    let root = TestDirectory::new("observer");
    let storage = root.child("state");
    crate::execution::platform::create_private_directory(&storage)
        .assert_value_with("private state directory");
    let paths = PortableControllerPaths::new(storage);
    let run_id = RunId::new("run-portable-lost");
    let submitted = submission("portable-lost");
    let admitted = NativeV2Admission
        .admit_with_policy(submitted.clone(), DeliveryPolicy::Optional)
        .await
        .assert_value_with("admit durable run");
    let submission_digest = Sha256Digest::new(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&submitted).assert_value_with("encode submission"))
    ))
    .assert_value_with("submission digest");
    let ledger = SqliteRunLedger::open(paths.ledger()).assert_value_with("open durable ledger");
    let created = ledger
        .create_or_get(CreateRun {
            run_id: run_id.clone(),
            submission_key: submitted.submission_key.clone(),
            submission_digest,
            admitted,
        })
        .await
        .assert_value_with("seed nonterminal run");
    assert!(matches!(created, CreateRunOutcome::Created(_)));
    drop(ledger);
    std::fs::create_dir_all(paths.storage().join("checkpoints/staging/incomplete"))
        .assert_value_with("create interrupted checkpoint stage");
    std::fs::write(
        paths
            .storage()
            .join("checkpoints/staging/incomplete/workspace"),
        "temporary full copy",
    )
    .assert_value_with("write interrupted checkpoint stage");

    let controller = Arc::new(
        PortableRunController::open_observer(paths.clone(), run_id.clone())
            .await
            .assert_value_with("open dead controller observer"),
    );
    assert!(!paths.storage().join("checkpoints/staging").exists());
    assert!(matches!(
        ControllerLease::acquire(paths.lease()),
        Err(ControllerLeaseError::Held)
    ));
    let status = controller
        .inner
        .status(RunStatusParams::new(run_id.clone()))
        .await
        .assert_value_with("durable lost status");
    assert_eq!(
        status.status,
        RunStatus::Finished {
            terminal_result: TerminalResult::Failed {
                context: None,
                reason: openengine_cluster_protocol::EnumLabel::new("runtime_lost")
                    .assert_value_with("runtime-lost label"),
            },
            metadata: Default::default(),
        }
    );
    controller
        .wait_terminal()
        .await
        .assert_value_with("durable terminal truth is immediately observable");
    assert_eq!(controller.run_id(), &run_id);

    let server = controller
        .clone()
        .bind()
        .await
        .assert_value_with("bind observer");
    let server_task = tokio::spawn(server.serve());
    wait_ready(&paths, &run_id, Duration::from_secs(1))
        .await
        .assert_value_with("observer readiness");
    let transport = connect_transport(&paths)
        .await
        .assert_value_with("observer connection");
    let client = ClusterClient::new(transport.as_ref());
    assert!(matches!(
        wait_terminal(&client, &run_id).await,
        TerminalResult::Failed { reason, .. } if reason.as_str() == "runtime_lost"
    ));
    server_task.abort();
    assert!(server_task.await.assert_error().is_cancelled());
    drop(transport);
    drop(controller);
}

#[test]
fn bootstrap_is_private_bounded_consumed_and_exact() {
    let root = TestDirectory::new("bootstrap");
    let workspace = root.child("workspace");
    let storage = root.child("state");
    std::fs::create_dir(&workspace).assert_value_with("workspace");
    let path = root.child("controller.bootstrap.json");
    let run_id = RunId::new("run-portable-bootstrap");
    let mut bootstrap = bootstrap(
        run_id.clone(),
        submission("portable-bootstrap"),
        workspace,
        storage,
    );
    bootstrap.native_environment = BTreeMap::from([
        ("PATH".to_owned(), "/native/bin".to_owned()),
        (
            "INTERNAL_GATEWAY_KEY".to_owned(),
            "private-value".to_owned(),
        ),
    ]);
    bootstrap.delivery_receipt = Some(serde_json::json!({
        "version":"v1", "mode":"pr", "outcome":"opened",
        "repository":"open-engine/zeroshot", "targetBranch":"main",
        "headRevision":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", "pullRequestId":"17"
    }));
    assert!(!format!("{bootstrap:?}").contains("private-value"));
    bootstrap.wait_in_place_threshold = Some(Duration::from_secs(3600));
    write_bootstrap_file(&path, &bootstrap).assert_value_with("write bootstrap");
    let loaded = load_bootstrap_file(&path).assert_value_with("load bootstrap");
    assert_eq!(loaded.run_id, run_id);
    assert_eq!(loaded.native_environment, bootstrap.native_environment);
    assert_eq!(loaded.delivery_receipt, bootstrap.delivery_receipt);
    assert_eq!(
        loaded.wait_in_place_threshold,
        bootstrap.wait_in_place_threshold
    );
    assert!(!path.exists(), "bootstrap must be consumed exactly once");
}

#[test]
fn bootstrap_wait_threshold_rejects_out_of_bounds_values() {
    let root = TestDirectory::new("bootstrap-wait");
    let workspace = root.child("workspace");
    std::fs::create_dir(&workspace).assert_value();
    let path = root.child("bootstrap.json");
    let mut prepared = bootstrap(
        RunId::new("bootstrap-wait"),
        submission("bootstrap-wait"),
        workspace,
        root.child("state"),
    );
    for ms in [0, crate::native_v2_wait::MAX_WAIT_MILLIS + 1] {
        prepared.wait_in_place_threshold = Some(Duration::from_millis(ms));
        assert!(write_bootstrap_file(&path, &prepared).is_err());
        assert!(!path.exists());
        prepared.wait_in_place_threshold = None;
        write_bootstrap_file(&path, &prepared).assert_value();
        let mut value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).assert_value()).assert_value();
        value["waitInPlaceThresholdMs"] = serde_json::json!(ms);
        std::fs::write(&path, serde_json::to_vec(&value).assert_value()).assert_value();
        assert!(load_bootstrap_file(&path).is_err());
    }
}

#[test]
fn token_file_bootstrap_keeps_credentials_out_of_submission_and_consumes_private_path() {
    let root = TestDirectory::new("token-file-bootstrap");
    let workspace = root.child("checkout");
    std::fs::create_dir(&workspace).unwrap();
    let directories = [root.0.canonicalize().unwrap()];
    #[cfg(unix)]
    let directories = {
        let alias = root.child("alias");
        std::os::unix::fs::symlink(&directories[0], &alias).unwrap();
        [directories[0].clone(), alias]
    };
    for directory in directories {
        let mut prepared = bootstrap(
            RunId::new("token-file-bootstrap"),
            submission("token-file-bootstrap"),
            workspace.clone(),
            root.child("state"),
        );
        let token_path = directory.canonicalize().unwrap().join("private-token");
        prepared.github_token_file = Some(
            crate::native_v2_delivery::TrustedGitHubTokenFile::new(
                directory.join("private-token"),
                &workspace,
            )
            .unwrap(),
        );
        #[cfg(unix)]
        let validator_path = {
            let executable = directory.join("private-validator");
            openengine_cluster_testkit::fixture::write_executable(
                &executable,
                "#!/bin/sh\nexit 0\n",
                0o700,
            )
            .unwrap();
            prepared.delivery_validator = Some(
                crate::native_v2_delivery::validation::TrustedDeliveryValidator::new(
                    executable.clone(),
                    &workspace,
                )
                .unwrap(),
            );
            executable.canonicalize().unwrap()
        };
        let path = root.child("bootstrap.json");
        write_bootstrap_file(&path, &prepared).unwrap();
        let document: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(document["githubTokenFile"], token_path.to_str().unwrap());
        let submission = serde_json::to_string(&document["submission"]).unwrap();
        assert!(!submission.contains("githubTokenFile"));
        assert!(!submission.contains(token_path.to_str().unwrap()));
        assert!(!format!("{prepared:?}").contains(token_path.to_str().unwrap()));
        #[cfg(unix)]
        {
            assert_eq!(
                document["deliveryValidator"],
                validator_path.to_str().unwrap()
            );
            assert!(!submission.contains(validator_path.to_str().unwrap()));
            assert!(!format!("{prepared:?}").contains(validator_path.to_str().unwrap()));
        }
        let restored = load_bootstrap_file(&path).unwrap();
        assert_eq!(restored.github_token_file.unwrap().path(), token_path);
        #[cfg(unix)]
        assert_eq!(restored.delivery_validator.unwrap().path(), validator_path);
        assert!(restored.native_environment.is_empty());
        assert!(!path.exists());
    }
}

#[tokio::test]
async fn controller_entry_reports_why_a_loaded_bootstrap_could_not_start() {
    let root = TestDirectory::new("startup-failure");
    let storage = root.child("state");
    crate::execution::platform::create_private_directory(&storage)
        .assert_value_with("create run storage");
    // The workspace is absent, so the controller fails after consuming its bootstrap.
    let mut prepared = bootstrap(
        RunId::new("startup-failure"),
        submission("startup-failure"),
        root.child("missing-workspace"),
        storage.clone(),
    );
    prepared.github_token = Some("startup-secret-token".to_owned());
    let path = storage.join("controller.bootstrap.json");
    write_bootstrap_file(&path, &prepared).assert_value_with("write bootstrap");

    let error = run_controller_process(&path).await.assert_error();

    assert!(!path.exists(), "bootstrap must be consumed");
    let report = take_startup_failure(&PortableControllerPaths::new(&storage))
        .assert_value_with("startup failure report");
    assert!(
        report.starts_with(&error.to_string()),
        "report {report:?} must name {error}"
    );
    assert!(!report.contains("startup-secret-token"));
}

#[cfg(feature = "contributed-harnesses")]
#[tokio::test]
async fn local_portable_controller_admits_contributed_runtime_without_native_processes() {
    let root = TestDirectory::new("contributed-runtime");
    let workspace = root.child("workspace");
    std::fs::create_dir(&workspace).assert_value();
    let mut request = submission("local-contributed-runtime");
    request.runtime.harness =
        openengine_cluster_protocol::HarnessId::new("opencode").assert_value();
    request.runtime.provider =
        openengine_cluster_protocol::ProviderId::new("openai").assert_value();
    let run_id = RunId::new("local-contributed-runtime");
    let controller = PortableRunController::start(
        bootstrap(run_id.clone(), request, workspace, root.child("state")),
        |_| Ok::<_, std::convert::Infallible>(PortableRuntime::new(Arc::new(NeverDispatched))),
    )
    .await
    .assert_value();
    tokio::time::timeout(CHECKPOINT_RUN_TIMEOUT, async {
        loop {
            let status = controller
                .inner
                .status(RunStatusParams::new(run_id.clone()))
                .await
                .assert_value();
            if let RunStatus::Finished {
                terminal_result, ..
            } = status.status
            {
                assert!(matches!(terminal_result, TerminalResult::Succeeded { .. }));
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .assert_value();
}

#[tokio::test]
async fn managed_cleanup_distinguishes_explicit_stop_from_recoverable_shutdown() {
    for shutdown in [false, true] {
        for exit in [
            RunRuntimeExit::Completed,
            RunRuntimeExit::Failed,
            RunRuntimeExit::ForceStopped,
            RunRuntimeExit::RuntimeLost,
        ] {
            let root = TestDirectory::new("managed-cleanup");
            let (_, _, mut cleanup) = checkpoint_cleanup_fixture(&root);
            let workspace = root.child("managed");
            std::fs::create_dir(&workspace).assert_value();
            std::fs::write(workspace.join("edit"), b"retain").assert_value();
            let (_sender, receiver) = tokio::sync::watch::channel(shutdown);
            cleanup.stopping = Some(receiver);
            cleanup.managed_workspace = Some(workspace.clone());
            cleanup.destroy_or_confirm_absent(exit).await.assert_value();
            assert_eq!(
                workspace.exists(),
                !matches!(exit, RunRuntimeExit::Completed)
                    && (shutdown || !matches!(exit, RunRuntimeExit::ForceStopped))
            );
        }
    }
}
