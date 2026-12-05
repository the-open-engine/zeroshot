use openengine_cluster_testkit::fixture::run_size;
use openengine_cluster_testkit::assertions::AssertValue;

use super::*;
use super::lifecycle::retained_delivery_run_id;
use crate::harnesses::{HarnessBuildContext, HarnessHost};
use crate::native_v2_candidate::test_support::TestDirectory;
use crate::native_v2_contract::RuntimeLane;

fn assert_contained_lane(
    context: &HarnessBuildContext,
    filesystem: &CapsuleFilesystem,
    root: &TestDirectory,
) {
    assert_eq!(context.workspace, filesystem.workspace);
    assert_eq!(context.runtime_home, filesystem.runtime_home);
    assert!(matches!(context.host, HarnessHost::Contained { .. }));
    assert_eq!(
        context.base_environment.get("ZEROSHOT_TOOLS"),
        Some(&root.child("tools").to_string_lossy().into_owned())
    );
    assert!(
        context
            .search_path
            .starts_with(&format!("{}:", root.child("tools/bin").display()))
    );
}

fn recovery_document(run_id: &RunId) -> HostedRecoveryDocument {
    HostedRecoveryDocument {
        recoverable: true,
        run_id: Some(run_id.clone()),
        delivery_run_id: Some(run_id.clone()),
        resumed_from: None,
        successor_run_id: None,
        pending_restore: None,
    }
}

fn retained_workspace(root: &Path) {
    std::fs::create_dir_all(root.join("workspace")).assert_value();
    std::fs::create_dir_all(root.join("runtime")).assert_value();
    std::fs::write(root.join("workspace/candidate"), b"retained").assert_value();
    std::fs::write(root.join("runtime/private"), b"discard").assert_value();
}

fn cleanup_request<'a>(
    paths: (&'a Path, &'a Path, &'a Path, &'a Path),
    identities: (&'a RunId, &'a RunId),
    recovery_eligible: bool,
    exit: RunRuntimeExit,
) -> CleanupRunRequest<'a> {
    CleanupRunRequest {
        run_root: paths.0,
        checkpoint_directory: paths.1,
        checkpoint_repository: paths.2,
        recovery_path: paths.3,
        run_id: identities.0,
        delivery_run_id: identities.1,
        recovery_eligible,
        defer_completed_checkpoint_gc: false,
        exit,
    }
}

fn test_allocator(root: &Path) -> ProductionCapsuleAllocator {
    let mut config = crate::native_v2_hosting::tests::fixtures::capsule_config(root.to_path_buf());
    config.git_program = PathBuf::from("/usr/bin/false");
    config.process_pool = HostedProcessPool::new(8_000_000, 8_000_000, 8_001_000).assert_value();
    crate::native_v2_hosting::tests::fixtures::capsule_allocator(config).assert_value()
}

#[test]
fn hosting_source_contract_cleanup_retains_only_failed_candidate_workspaces() {
    let root = TestDirectory::new("host-cleanup-decisions");
    let run_id = RunId::new("cleanup-run");
    let delivery_run_id = RunId::new("delivery-run");
    let run_root = root.child("run");
    let checkpoints = checkpoint_directory(root.path(), &run_id);
    let checkpoint_repository = checkpoint_repository(root.path(), &delivery_run_id);
    let recovery = root.child("recovery.json");
    let paths = (
        run_root.as_path(),
        checkpoints.as_path(),
        checkpoint_repository.as_path(),
        recovery.as_path(),
    );
    let identities = (&run_id, &delivery_run_id);

    assert!(matches!(
        failed_run_directory_state(&run_root).assert_value(),
        FailedRunDirectoryState::Absent
    ));
    cleanup_run_directory(cleanup_request(
        paths,
        identities,
        true,
        RunRuntimeExit::Failed,
    ))
    .assert_value();
    assert!(!confirmed_retained_workspace(&run_root, &recovery, &run_id).assert_value());

    std::fs::create_dir(&run_root).assert_value();
    std::fs::write(run_root.join("bootstrap"), b"disposable").assert_value();
    assert!(matches!(
        failed_run_directory_state(&run_root).assert_value(),
        FailedRunDirectoryState::Disposable
    ));
    cleanup_run_directory(cleanup_request(
        paths,
        identities,
        true,
        RunRuntimeExit::RuntimeLost,
    ))
    .assert_value();
    assert!(!run_root.exists());

    retained_workspace(&run_root);
    assert!(matches!(
        failed_run_directory_state(&run_root).assert_value(),
        FailedRunDirectoryState::Retained
    ));
    cleanup_run_directory(cleanup_request(
        paths,
        identities,
        true,
        RunRuntimeExit::Failed,
    ))
    .assert_value();
    assert!(run_root.join("workspace/candidate").is_file());
    assert!(!run_root.join("runtime").exists());
    let document = read_recovery(&recovery).assert_value();
    assert!(document.recoverable);
    assert_eq!(document.run_id, Some(run_id.clone()));
    assert_eq!(document.delivery_run_id, Some(delivery_run_id.clone()));
    assert!(confirmed_retained_workspace(&run_root, &recovery, &run_id).assert_value());

    cleanup_run_directory(cleanup_request(
        paths,
        identities,
        false,
        RunRuntimeExit::Failed,
    ))
    .assert_value();
    assert!(!run_root.exists());
    std::fs::write(&run_root, b"not a directory").assert_value();
    assert!(failed_run_directory_state(&run_root).is_err());
    assert!(remove_run_directory(&run_root).is_err());
}

#[test]
fn failed_hosted_recovery_ignores_scratch_failure_but_requires_runtime_cleanup() {
    let root = TestDirectory::new("host-checkpoint-scratch-cleanup");
    let run_id = RunId::new("failed-run");
    let run_root = run_directory(root.path(), &run_id);
    let checkpoints = checkpoint_directory(root.path(), &run_id);
    let repository = checkpoint_repository(root.path(), &run_id);
    let recovery = recovery_path(root.path(), &run_id);
    retained_workspace(&run_root);
    std::fs::create_dir_all(&checkpoints).assert_value();
    // A non-directory scratch path is rejected by the disposable-tree remover.
    std::fs::write(checkpoints.join("staging"), b"uncollectable scratch").assert_value();
    std::fs::remove_dir_all(run_root.join("runtime")).assert_value();
    std::fs::write(run_root.join("runtime"), b"uncollectable runtime").assert_value();

    assert!(
        cleanup_run_directory(cleanup_request(
            (&run_root, &checkpoints, &repository, &recovery),
            (&run_id, &run_id),
            true,
            RunRuntimeExit::Failed,
        ))
        .is_err()
    );
    assert!(!recovery.exists());

    std::fs::remove_file(run_root.join("runtime")).assert_value();
    std::fs::create_dir(run_root.join("runtime")).assert_value();

    cleanup_run_directory(cleanup_request(
        (&run_root, &checkpoints, &repository, &recovery),
        (&run_id, &run_id),
        true,
        RunRuntimeExit::Failed,
    ))
    .assert_value();

    assert!(run_root.join("workspace/candidate").is_file());
    assert!(!run_root.join("runtime").exists());
    assert!(checkpoints.join("staging").is_file());
    assert!(confirmed_retained_workspace(&run_root, &recovery, &run_id).assert_value());
}

#[test]
fn hosting_source_contract_interrupted_handoffs_reconcile_exact_lineage() {
    let root = TestDirectory::new("host-handoff-reconcile");
    reconcile_retained_allocations(root.path()).assert_value();

    let source_id = RunId::new("source-run");
    let successor_id = RunId::new("successor-run");
    let source_root = run_directory(root.path(), &source_id);
    let source_path = recovery_path(root.path(), &source_id);
    let successor_path = recovery_path(root.path(), &successor_id);
    retained_workspace(&source_root);
    let mut source = recovery_document(&source_id);
    source.successor_run_id = Some(successor_id.clone());
    write_recovery(&source_path, &source).assert_value();
    write_recovery(&successor_path, &recovery_document(&successor_id)).assert_value();

    reconcile_retained_document(root.path(), &source_path).assert_value();
    let rolled_back = read_recovery(&source_path).assert_value();
    assert!(rolled_back.recoverable);
    assert_eq!(rolled_back.successor_run_id, None);
    assert!(!successor_path.exists());

    std::fs::remove_dir_all(&source_root).assert_value();
    let delivery_id = RunId::new("delivery-root");
    source.delivery_run_id = Some(delivery_id.clone());
    source.successor_run_id = Some(successor_id.clone());
    write_recovery(&source_path, &source).assert_value();
    std::fs::create_dir_all(run_directory(root.path(), &successor_id)).assert_value();
    reconcile_retained_document(root.path(), &source_path).assert_value();
    let completed = read_recovery(&successor_path).assert_value();
    assert_eq!(completed.run_id, Some(successor_id.clone()));
    assert_eq!(completed.delivery_run_id, Some(delivery_id));
    assert_eq!(completed.resumed_from, Some(source_id.clone()));

    let mut mismatched = completed;
    mismatched.resumed_from = Some(RunId::new("another-source"));
    write_recovery(&successor_path, &mismatched).assert_value();
    assert!(reconcile_retained_document(root.path(), &source_path).is_err());

    std::fs::create_dir_all(&source_root).assert_value();
    assert!(reconcile_retained_document(root.path(), &source_path).is_err());
}

#[test]
fn hosting_source_contract_recovery_lineage_and_private_paths_are_bounded() {
    let root = TestDirectory::new("host-recovery-lineage");
    let original = RunId::new("original-run");
    let successor = RunId::new("successor-run");
    let delivery = RunId::new("delivery-run");
    let original_path = recovery_path(root.path(), &original);
    let mut original_document = recovery_document(&original);
    original_document.delivery_run_id = Some(delivery.clone());
    write_recovery(&original_path, &original_document).assert_value();
    let mut successor_document = recovery_document(&successor);
    successor_document.delivery_run_id = None;
    successor_document.resumed_from = Some(original.clone());
    assert_eq!(
        retained_delivery_run_id(root.path(), &successor, &successor_document),
        Some(delivery)
    );

    let missing = RunId::new("missing-predecessor");
    successor_document.resumed_from = Some(missing.clone());
    assert_eq!(
        retained_delivery_run_id(root.path(), &successor, &successor_document),
        Some(missing)
    );
    successor_document.resumed_from = Some(successor.clone());
    write_recovery(
        recovery_path(root.path(), &successor).as_path(),
        &successor_document,
    )
    .assert_value();
    assert_eq!(
        retained_delivery_run_id(root.path(), &successor, &successor_document),
        None
    );

    assert_eq!(
        run_directory(root.path(), &original),
        run_directory(root.path(), &original)
    );
    assert_ne!(
        run_directory(root.path(), &original),
        run_directory(root.path(), &successor)
    );
    assert_ne!(
        run_directory(root.path(), &original),
        controller_lock_path(root.path(), &original)
    );
    let disposable = root.child("disposable");
    std::fs::create_dir(&disposable).assert_value();
    remove_run_directory(&disposable).assert_value();
    remove_run_directory(&disposable).assert_value();
}

#[test]
fn recovery_confirmation_requires_matching_durable_identity_and_retained_shape() {
    let root = TestDirectory::new("host-recovery-confirmation");
    let run_id = RunId::new("confirmed-run");
    let other_id = RunId::new("different-run");
    let run_root = run_directory(root.path(), &run_id);
    let recovery = recovery_path(root.path(), &run_id);
    retained_workspace(&run_root);

    for document in [
        HostedRecoveryDocument {
            recoverable: false,
            ..recovery_document(&run_id)
        },
        HostedRecoveryDocument {
            run_id: Some(other_id),
            ..recovery_document(&run_id)
        },
    ] {
        write_recovery(&recovery, &document).assert_value();
        assert!(
            !confirmed_retained_workspace(&run_root, &recovery, &run_id).assert_value(),
            "unowned recovery metadata must never certify retained work"
        );
    }

    std::fs::write(&recovery, b"not-json").assert_value();
    assert!(!confirmed_retained_workspace(&run_root, &recovery, &run_id).assert_value());
    write_recovery(&recovery, &recovery_document(&run_id)).assert_value();
    std::fs::remove_dir_all(run_root.join("workspace")).assert_value();
    assert!(!confirmed_retained_workspace(&run_root, &recovery, &run_id).assert_value());
}

#[test]
fn retained_claim_rollback_restores_source_and_removes_successor_atomically() {
    let root = TestDirectory::new("host-retained-claim-rollback");
    let source_id = RunId::new("source-run");
    let successor_id = RunId::new("successor-run");
    let paths = RetainedAllocationPaths::new(root.path(), &source_id, &successor_id);
    let original = recovery_document(&source_id);
    let mut interrupted = original.clone();
    interrupted.recoverable = false;
    interrupted.successor_run_id = Some(successor_id.clone());
    write_recovery(&paths.source_recovery, &interrupted).assert_value();
    write_recovery(
        &paths.run_recovery,
        &HostedRecoveryDocument {
            recoverable: false,
            run_id: Some(successor_id.clone()),
            delivery_run_id: Some(source_id.clone()),
            resumed_from: Some(source_id.clone()),
            successor_run_id: None,
            pending_restore: None,
        },
    )
    .assert_value();

    rollback_retained_claim(&paths, &original).assert_value();
    let restored = read_recovery(&paths.source_recovery).assert_value();
    assert!(restored.recoverable);
    assert_eq!(restored.run_id, Some(source_id.clone()));
    assert_eq!(restored.successor_run_id, None);
    assert!(!paths.run_recovery.exists());

    write_recovery(&paths.source_recovery, &interrupted).assert_value();
    write_recovery(&paths.run_recovery, &recovery_document(&successor_id)).assert_value();
    assert!(matches!(
        retained_claim_failure(&paths, &original),
        RetainedAllocationUnavailable::Settled(CapsuleAllocationUnavailable::Runtime)
    ));
    assert!(!paths.run_recovery.exists());
}

#[test]
fn recovery_scans_ignore_incomplete_documents_but_report_unreadable_storage() {
    let root = TestDirectory::new("host-recovery-scan-boundaries");
    let source_id = RunId::new("source-run");
    let source_path = recovery_path(root.path(), &source_id);

    std::fs::create_dir_all(source_path.parent().assert_value()).assert_value();
    std::fs::write(&source_path, b"not-json").assert_value();
    reconcile_retained_document(root.path(), &source_path).assert_value();

    write_recovery(
        &source_path,
        &HostedRecoveryDocument {
            recoverable: false,
            run_id: Some(source_id.clone()),
            delivery_run_id: None,
            resumed_from: None,
            successor_run_id: Some(RunId::new("successor-run")),
            pending_restore: None,
        },
    )
    .assert_value();
    reconcile_retained_document(root.path(), &source_path).assert_value();
    assert_eq!(
        retained_delivery_run_id(root.path(), &source_id, &HostedRecoveryDocument::default()),
        Some(source_id)
    );

    std::fs::remove_file(&source_path).assert_value();
    std::fs::create_dir(&source_path).assert_value();
    assert!(remove_recovery_file(&source_path).is_err());

    let blocked = TestDirectory::new("host-recovery-scan-unreadable");
    std::fs::write(blocked.child(RECOVERY_DIRECTORY), b"not a directory").assert_value();
    assert!(reconcile_retained_allocations(blocked.path()).is_err());
}

#[tokio::test]
async fn retained_claims_are_atomic_single_successor_transitions() {
    let root = TestDirectory::new("host-retained-claim-transition");
    let allocator = test_allocator(root.path());
    let source_id = RunId::new("source-run");
    let successor_id = RunId::new("successor-run");
    let paths = RetainedAllocationPaths::new(root.path(), &source_id, &successor_id);
    retained_workspace(&paths.source_root);
    write_recovery(&paths.source_recovery, &recovery_document(&source_id)).assert_value();

    let claim = allocator
        .claim_retained_allocation(&source_id, &successor_id, &paths)
        .assert_value();
    assert_eq!(claim.delivery_run_id, source_id);
    assert!(claim.original_source.recoverable);
    let source = read_recovery(&paths.source_recovery).assert_value();
    assert!(!source.recoverable);
    assert_eq!(source.successor_run_id, Some(successor_id.clone()));
    let successor = read_recovery(&paths.run_recovery).assert_value();
    assert_eq!(successor.run_id, Some(successor_id.clone()));
    assert_eq!(successor.resumed_from, Some(source_id.clone()));

    assert!(
        allocator
            .claim_retained_allocation(&source_id, &successor_id, &paths)
            .is_err(),
        "an already-claimed workspace must not acquire a second successor"
    );

    let missing = RetainedAllocationPaths::new(
        root.path(),
        &RunId::new("missing-source"),
        &RunId::new("missing-successor"),
    );
    assert!(
        allocator
            .claim_retained_allocation(
                &RunId::new("missing-source"),
                &RunId::new("missing-successor"),
                &missing,
            )
            .is_err()
    );
}

#[test]
fn retained_claim_write_failure_restores_source_and_reports_unconfirmed_cleanup() {
    let root = TestDirectory::new("host-retained-claim-write-failure");
    let allocator = test_allocator(root.path());
    let source_id = RunId::new("source-run");
    let successor_id = RunId::new("successor-run");
    let source_root = run_directory(root.path(), &source_id);
    retained_workspace(&source_root);
    let source_recovery = recovery_path(root.path(), &source_id);
    write_recovery(&source_recovery, &recovery_document(&source_id)).assert_value();
    let blocked_successor = root.child("blocked-successor.json");
    std::fs::create_dir(&blocked_successor).assert_value();
    let paths = RetainedAllocationPaths {
        source_root,
        run_root: run_directory(root.path(), &successor_id),
        source_recovery: source_recovery.clone(),
        run_recovery: blocked_successor,
    };

    assert!(matches!(
        allocator.claim_retained_allocation(&source_id, &successor_id, &paths),
        Err(RetainedAllocationUnavailable::CleanupUnconfirmed(_))
    ));
    let restored = read_recovery(&source_recovery).assert_value();
    assert!(restored.recoverable);
    assert_eq!(restored.successor_run_id, None);
}

#[tokio::test]
async fn controller_claim_lock_rejects_a_concurrent_owner() {
    let root = TestDirectory::new("host-controller-claim-lock");
    let allocator = test_allocator(root.path());
    let run_id = RunId::new("claim-run");

    let first = allocator.claim_controller(&run_id).await.assert_value();
    assert!(allocator.claim_controller(&run_id).await.is_err());
    drop(first);
}

#[test]
fn hosted_copilot_harness_and_invalid_filesystem_layout_preserve_capsule_boundaries() {
    let root = TestDirectory::new("host-copilot-harness");
    let allocator = test_allocator(root.path());
    let mut admitted = crate::native_v2_runner::test_support::admitted();
    let nodes = admitted.runtime.nodes().clone();
    admitted.runtime = crate::native_v2_contract::RuntimePlan::new(
        RuntimeLane::new("copilot", "github").assert_value(),
        run_size("medium"),
        nodes,
    );
    let filesystem = CapsuleFilesystem {
        workspace: root.child("workspace"),
        runtime_home: root.child("runtime"),
    };
    let process_pool = allocator.config.process_pool;

    let lanes = allocator
        .lanes(&admitted, &filesystem, process_pool)
        .assert_value();
    let [lane] = lanes.as_slice() else {
        panic!("Copilot admission must select exactly one harness configuration");
    };
    assert_eq!(lane.lane().harness_name(), "copilot");
    let config = &lane.context;
    assert_eq!(config.executable, PathBuf::from("/usr/bin/false"));
    assert_contained_lane(config, &filesystem, &root);

    assert!(production_filesystem(root.path(), root.path(), process_pool).is_err());
}

#[test]
fn hosted_lanes_build_one_configuration_per_effective_lane_from_shared_capsule_inputs() {
    let root = TestDirectory::new("host-mixed-lanes");
    let allocator = test_allocator(root.path());
    let mut admitted = crate::native_v2_runner::test_support::admitted();
    let claude_anthropic = RuntimeLane::new(
        "claude",
        (crate::native_v2_contract::ClaudeProvider::Anthropic).name(),
    )
    .expect("valid built-in lane");
    for (node, node_lane) in [
        ("verify", claude_anthropic.clone()),
        ("left", claude_anthropic),
        (
            "right",
            RuntimeLane::new(
                "copilot",
                (crate::native_v2_contract::CopilotProvider::Github).name(),
            )
            .expect("valid built-in lane"),
        ),
    ] {
        let name = openengine_cluster_protocol::NodeName::new(node).assert_value();
        let Some(crate::native_v2_contract::NodeRuntimeBinding::Agent { lane, .. }) =
            admitted.runtime.nodes_mut().get_mut(&name)
        else {
            panic!("the runner fixture binds {node} to an agent");
        };
        *lane = Some(node_lane);
    }
    let filesystem = CapsuleFilesystem {
        workspace: root.child("workspace"),
        runtime_home: root.child("runtime"),
    };

    let lanes = allocator
        .lanes(&admitted, &filesystem, allocator.config.process_pool)
        .assert_value();
    assert_eq!(lanes.len(), 3);
    for (harness, provider) in [
        ("codex", "openai"),
        ("claude", "anthropic"),
        ("copilot", "github"),
    ] {
        let lane = lanes
            .iter()
            .find(|config| config.lane().harness_name() == harness)
            .assert_value();
        let context = &lane.context;
        assert_eq!(lane.lane().provider_name(), provider);
        assert_contained_lane(context, &filesystem, &root);
    }
}

#[test]
fn hosted_pi_harness_builds_the_contained_lane_from_the_capsule() {
    let root = TestDirectory::new("host-pi-harness");
    let allocator = test_allocator(root.path());
    let mut admitted = crate::native_v2_runner::test_support::admitted();
    let nodes = admitted.runtime.nodes().clone();
    admitted.runtime = crate::native_v2_contract::RuntimePlan::new(
        RuntimeLane::new("pi", "anthropic").assert_value(),
        run_size("medium"),
        nodes,
    );
    let filesystem = CapsuleFilesystem {
        workspace: root.child("workspace"),
        runtime_home: root.child("runtime"),
    };
    let lanes = allocator
        .lanes(&admitted, &filesystem, allocator.config.process_pool)
        .assert_value();
    let [lane] = lanes.as_slice() else {
        panic!("Pi admission must select exactly one harness configuration");
    };
    assert_eq!(lane.lane().harness_name(), "pi");
    assert_eq!(lane.lane().provider_name(), "anthropic");
    let context = &lane.context;
    assert_eq!(context.executable, PathBuf::from("/usr/bin/false"));
    assert_contained_lane(context, &filesystem, &root);
}

#[cfg(unix)]
#[tokio::test]
async fn environment_hooks_prepare_private_homes_without_starting_scripts() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    use crate::native_v2_candidate::test_support::admit;

    let uid = unsafe { libc::geteuid() };
    let gid = unsafe { libc::getegid() };
    if uid == 0 {
        return;
    }
    let pool = HostedProcessPool::new(uid, gid, uid.saturating_add(1_000)).assert_value();
    let root = TestDirectory::new("host-environment-hooks");
    let run_root = root.child("run");
    std::fs::create_dir(&run_root).assert_value();
    std::fs::set_permissions(&run_root, std::fs::Permissions::from_mode(0o700)).assert_value();
    let runtime_home = root.child("runtime");
    std::fs::create_dir(&runtime_home).assert_value();
    std::fs::set_permissions(&runtime_home, std::fs::Permissions::from_mode(0o700)).assert_value();
    let workspace = root.child("workspace");
    std::fs::create_dir(&workspace).assert_value();

    let run_id = RunId::new("environment-hook-run");
    let mut admitted = admit(
        serde_json::from_value(serde_json::json!({
            "title":"Environment hook fixture",
            "graph":crate::native_v2_candidate::test_support::full_graph(vec![
                serde_json::json!({
                    "kind":"step","name":"work","worker":"agent.work@1",
                    "instructions":"This node must never start.",
                    "input":{"kind":"null"},"output":{"kind":"null"},
                    "inputBindings":[],"writeBindings":[],"attempts":1
                }),
                crate::native_v2_candidate::test_support::success_node()
            ]),
            "initialInput":null,
            "runtime":{
                "harness":"codex","provider":"openai","size":"small",
                "nodes":{"work":{
                    "kind":"agent","model":"environment-hook-model","sessionScope":"execution",
                    "connections":{}
                }}
            },
            "source":{
                "repository":"acme/project","branch":"main",
                "revision":"2222222222222222222222222222222222222222"
            },
            "submissionKey":"environment-hook-fixture"
        }))
        .assert_value(),
    )
    .await;
    admitted.environment = Some(openengine_cluster_protocol::RuntimeEnvironment {
        context_repositories: Vec::new(),
        setup: None,
        startup: None,
        teardown: None,
        variables: BTreeMap::new(),
        connections: Default::default(),
    });
    let preparation = CapsulePreparation::quiet(&admitted.runtime).assert_value();
    let request = CapsuleBuildRequest {
        restore_workspace: false,
        run_id: &run_id,
        delivery_run_id: &run_id,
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
        workspace: workspace.clone(),
        runtime_home: runtime_home.clone(),
    };
    let (loss_sender, _) = watch::channel(false);
    let state = ProductionCapsuleState {
        environment: EnvironmentProcesses::default(),
        endpoint: OnceLock::new(),
        run_root: run_root.clone(),
        checkpoint_directory: root.child("checkpoints"),
        checkpoint_repository: root.child("checkpoint-repository"),
        run_root_identity: OnceLock::new(),
        recovery_path: root.child("recovery.json"),
        delivery_run_id: run_id.clone(),
        file_input_owner: run_id.clone(),
        restored_delivery_run_id: OnceLock::new(),
        conversation_restore: OnceLock::new(),
        file_inputs: Default::default(),
        inherited_retained_workspace: false,
        host_owned_workspace: false,
        process_pool: Mutex::new(None),
        portable_processes: false,
        _loss_sender: loss_sender,
        cleanup_turn: Mutex::new(false),
    };
    let allocator = test_allocator(root.path());
    allocator
        .run_environment_hook(
            &request,
            &filesystem,
            HookContext {
                state: &state,
                process_pool: pool,
                phase: HookPhase::Setup,
            },
        )
        .await
        .assert_value();
    let setup_home = runtime_home.join("setup-home");
    let metadata = std::fs::metadata(&setup_home).assert_value();
    assert!(metadata.is_dir());
    assert_eq!(metadata.uid(), uid);
    assert_eq!(metadata.mode() & 0o777, 0o700);
    allocator
        .run_environment_hook(
            &request,
            &filesystem,
            HookContext {
                state: &state,
                process_pool: pool,
                phase: HookPhase::Startup,
            },
        )
        .await
        .assert_value();
    assert!(
        !std::fs::read_dir(&workspace)
            .assert_value()
            .next()
            .is_some()
    );
}

#[test]
fn context_environment_and_private_guidance_reach_every_core_harness() {
    let root = TestDirectory::new("context-harnesses");
    let allocator = test_allocator(root.path());
    let filesystem = CapsuleFilesystem {
        workspace: root.child("workspace"),
        runtime_home: root.child("runtime"),
    };
    for (harness, provider) in [
        ("codex", "openai"),
        ("claude", "anthropic"),
        ("copilot", "github"),
        ("pi", "anthropic"),
        ("antigravity", "google"),
    ] {
        let mut admitted = crate::native_v2_runner::test_support::admitted();
        admitted.runtime.harness =
            openengine_cluster_protocol::HarnessId::new(harness).assert_value();
        admitted.runtime.provider =
            openengine_cluster_protocol::ProviderId::new(provider).assert_value();
        let absent = allocator
            .lanes(&admitted, &filesystem, allocator.config.process_pool)
            .assert_value();
        assert!(absent.iter().all(|lane| {
            !lane
                .context
                .base_environment
                .contains_key("ZEROSHOT_CONTEXT")
        }));
        assert!(context::agent_context(&admitted, root.path(), None).is_none());
        admitted.context_sources = vec![openengine_cluster_testkit::native_v2_source_fixture()];
        let authored = admitted.graph.clone();
        let lanes = allocator
            .lanes(&admitted, &filesystem, allocator.config.process_pool)
            .assert_value();
        let guidance = context::agent_context(&admitted, root.path(), None)
            .assert_value()
            .context();
        for lane in lanes {
            assert_eq!(
                lane.context.base_environment["ZEROSHOT_CONTEXT"],
                root.child("context").display().to_string()
            );
            // Claude/Pi use the minimal environment boundary; Codex/Copilot carry the same map.
            crate::native_v2_capsule::HarnessProcessEnvironment::new(lane.context.base_environment)
                .assert_value();
        }
        for required in [
            "read-only",
            "$TMPDIR",
            "outside the workspace",
            "cannot",
            admitted.context_sources[0].repository.as_str(),
            admitted.context_sources[0].revision.as_str(),
        ] {
            assert!(
                guidance
                    .to_ascii_lowercase()
                    .contains(&required.to_ascii_lowercase()),
                "{harness}: {guidance}"
            );
        }
        assert_eq!(admitted.graph, authored);
    }
}

#[tokio::test]
async fn retained_checkpoint_owner_survives_a_successor_without_storage_metadata() {
    let root = TestDirectory::new("early-preparation-checkpoint-owner");
    let allocator = test_allocator(root.path());
    let owner = RunId::new("checkpoint-owner");
    let current = RunId::new("failed-successor");
    let mut document = recovery_document(&current);
    document.delivery_run_id = Some(owner.clone());
    document.resumed_from = Some(owner.clone());
    write_recovery(&recovery_path(root.path(), &current), &document).assert_value();
    let directory = checkpoint_directory(root.path(), &owner);
    let workspace = root.child("workspace");
    std::fs::create_dir(&workspace).assert_value();
    std::fs::write(workspace.join("source"), "prepared").assert_value();
    let store = ResticCheckpointStore::with_program(checkpoints::ResticCheckpointStoreTestConfig {
        directory: directory.clone(),
        repository: checkpoint_repository(root.path(), &owner),
        workspace,
        writers: BTreeSet::from(["writer".parse().assert_value()]),
        program: checkpoints::restic::ResticProgram::fake(root.path()).assert_value(),
    });
    store
        .prepared_root(&crate::native_v2_runner::test_support::admitted())
        .await
        .assert_value();
    store
        .enter_settled(checkpoints::SettledCheckpoint {
            run_id: &owner,
            through_cursor: &openengine_cluster_protocol::Cursor::new("v2:1"),
            boundary: &crate::full_v1_reducer::ExecutionBoundary {
                node: "writer".parse().assert_value(),
                map_indices: Vec::new(),
                loop_iterations: Vec::new(),
                attempt: 0,
            },
            history: &[],
        })
        .await
        .assert_value();
    let listed = checkpoints::list(
        &directory,
        RunCheckpointsParams {
            run_id: owner.clone(),
            part_id: None,
            after: None,
            limit: None,
        },
    )
    .assert_value();
    let point = &listed.checkpoints[0].checkpoint_id;
    assert_eq!(
        allocator
            .checkpoint_history_through(&current, point)
            .await
            .assert_value()
            .as_str(),
        "checkpoint-owner@v2:1"
    );
    for selection in [
        CheckpointRestoreSelection::Root,
        CheckpointRestoreSelection::Checkpoint {
            checkpoint_id: point.clone(),
        },
    ] {
        let selected = allocator
            .resolve_retained_restore(&current, true, selection.clone())
            .assert_value();
        assert_eq!(selected.directory, directory);
        allocator
            .validate_retained_selection(&current, (&selection, true))
            .assert_value();
    }
    assert!(
        !checkpoint_directory(root.path(), &current)
            .join("storage.json")
            .exists()
    );
}
