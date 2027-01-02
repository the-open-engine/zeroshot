#![cfg(unix)]

use openengine_cluster_testkit::fixture::run_size;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
#[cfg(target_os = "linux")]
use std::os::unix::process::CommandExt as _;
#[cfg(target_os = "linux")]
use std::path::Path;
#[cfg(target_os = "linux")]
use std::process::{Command, Stdio};
use std::time::Duration;

use openengine_cluster_protocol::{
    ConnectionKey, DiagnosticSeverity, GraphDiagnostic, GraphDiagnosticCode, RunId, RuntimePlan,
    StaticConnectionValues,
};
#[cfg(target_os = "linux")]
use openengine_cluster_protocol::{NodeName, WorkerRef};
use openengine_cluster_server::admission::VerificationError;
use serde_json::{Value, json};

use super::*;
use crate::native_v2_candidate::test_support::{TestDirectory, environment_name};
#[cfg(target_os = "linux")]
use crate::native_v2_candidate::test_support::admit;
use crate::native_v2_platform::CapsuleAllocator;
#[cfg(target_os = "linux")]
use crate::native_v2_contract::{self, ExecutionRef, NodeInvocation};
#[cfg(target_os = "linux")]
use crate::native_v2_runner::{NodeRunRequest, ResolvedEnvironment};
use crate::native_v2_portable_controller::WorkspaceIdentity;
use crate::native_v2_supervisor::{RunEnvironment, RunEnvironmentError, RunRuntimeExit};
use crate::native_v2_target_authority::TargetAuthorityErrorKind;

use super::allocator::{ProductionCapsuleAllocator, monitor_workspace_identity};
#[cfg(target_os = "linux")]
use super::allocator::production_filesystem;
#[cfg(target_os = "linux")]
use super::repository::{RepositoryInstall, install_repository, path_source};

mod checkout;
#[cfg(target_os = "linux")]
mod delivery_validation;
pub(super) mod fixtures;
mod harnesses;
mod registered_files;
mod scripts;

use fixtures::*;

#[tokio::test]
async fn named_resource_lookup_preserves_checkout_access_to_storage() {
    use openengine_cluster_server::identity::{
        ConnectionIdentity, ConnectionIdentityConfig, PrincipalId, TenantId,
    };
    let root = TestDirectory::new("hosted-resource-connections");
    let storage = prepare_storage_root(root.path()).assert_value();
    let factory = ProductionTargetControllerFactory::new(capsule_config(storage.clone()));
    let identity = ConnectionIdentity::new(ConnectionIdentityConfig {
        principal: PrincipalId::new("operator"),
        tenant: TenantId::new("target"),
        issued_at_ms: None,
        expires_at_ms: u64::MAX,
        binding_attributes: Default::default(),
    });
    let request = serde_json::from_value(json!({"url":"https://github.com/test/repo/issues/1", "connection":"missing", "input":{"kind":"string"}})).assert_value();
    let error = factory
        .resolve_resource(&identity, request)
        .await
        .assert_error_with("missing connection");
    assert!(
        error
            .message()
            .contains("resource connection is unavailable")
    );
    for (directory, mode) in [
        (&storage, 0o711),
        (&storage.join("resource-connections"), 0o700),
    ] {
        assert_eq!(
            fs::metadata(directory).assert_value().permissions().mode() & 0o777,
            mode
        );
    }
}

#[test]
fn contained_submissions_reject_source_absence_before_materializing_provider_access() {
    let mut request = submission(runtime(BTreeSet::new()), &"a".repeat(40), "local-folder");
    request.source = None;
    let original_runtime = request.runtime.clone();
    let error = prepare_contained_submission(
        &mut request,
        false,
        &crate::harnesses::HarnessRegistry::core(),
    )
    .assert_error_with("contained runs need reproducible Git provenance");
    assert_eq!(error.kind(), TargetAuthorityErrorKind::Invalid);
    assert!(error.message().contains("resolved Git source"));
    assert_eq!(request.runtime, original_runtime);
}

#[test]
fn contained_provider_access_preserves_mixed_lanes_and_authored_oauth() {
    for (reviewer_connections, reviewer_requirements) in [
        (json!({}), json!({"anthropic": ["ANTHROPIC_API_KEY"]})),
        (
            json!({"claude-subscription": ["CLAUDE_CODE_OAUTH_TOKEN"]}),
            json!({"claude-subscription": ["CLAUDE_CODE_OAUTH_TOKEN"]}),
        ),
    ] {
        let original = json!({
            "harness": "codex",
            "provider": "openai",
            "size": "medium",
            "nodes": {
                "worker": {
                    "kind": "agent",
                    "model": "anthropic/opaque-model:next"
                },
                "reviewer": {
                    "kind": "agent",
                    "lane": {"harness": "claude", "provider": "anthropic"},
                    "model": "openai/private-review-model",
                    "connections": reviewer_connections
                },
                "router": {
                    "kind": "agent",
                    "lane": {"harness": "claude", "provider": "openrouter"},
                    "model": "vendor:opaque/model"
                }
            }
        });
        let mut runtime: RuntimePlan = serde_json::from_value(original).assert_value();
        let mut expected = serde_json::to_value(&runtime).assert_value();
        expected["nodes"]["worker"]["connections"] = json!({"openai": ["OPENAI_API_KEY"]});
        expected["nodes"]["reviewer"]["connections"] = reviewer_requirements.clone();
        expected["nodes"]["router"]["connections"] = json!({"openrouter": ["OPENROUTER_API_KEY"]});

        materialize_contained_provider_access(&mut runtime).assert_value();
        assert_eq!(serde_json::to_value(&runtime).assert_value(), expected);
        let mut expected_union = json!({
            "openai": ["OPENAI_API_KEY"],
            "openrouter": ["OPENROUTER_API_KEY"]
        });
        expected_union
            .as_object_mut()
            .assert_value()
            .extend(reviewer_requirements.as_object().assert_value().clone());
        assert_eq!(
            serde_json::to_value(runtime.connection_requirements()).assert_value(),
            expected_union
        );
        let materialized = runtime.clone();
        materialize_contained_provider_access(&mut runtime).assert_value();
        assert_eq!(runtime, materialized);
    }
}

#[test]
fn uniform_resume_keeps_postmortem_provider_separate() {
    for enabled in [true, false] {
        let mut config = serde_json::from_value(json!({"kind":"uniform","runtime":{
            "harness":"codex", "provider":"openai", "model":"worker",
            "globalAgents":{"postmortem":{"enabled":enabled, "runtime":{
                "kind":"agent","lane":{"harness":"claude","provider":"anthropic"},
                "model":"independent","connections":{"review":["READ_TOKEN"]}
            }}}
        }}))
        .assert_value();
        prepare_contained_resume_runtime(
            &mut config,
            true,
            &crate::harnesses::HarnessRegistry::core(),
        )
        .assert_value();
        let materialized = serde_json::to_value(&config).assert_value();
        assert_eq!(
            materialized["runtime"]["connections"],
            json!({"openai":["OPENAI_API_KEY"]})
        );
        let mut expected = json!({"openai":["OPENAI_API_KEY"]});
        if enabled {
            expected["review"] = json!(["READ_TOKEN"]);
            expected["anthropic"] = json!(["ANTHROPIC_API_KEY"]);
        }
        assert_eq!(
            serde_json::to_value(crate::native_v2_runtime_config::requirements(&config))
                .assert_value(),
            expected
        );
    }
}

#[test]
fn explicit_postmortem_alone_requires_its_provider_before_execution() {
    let mut runtime: RuntimePlan = serde_json::from_value(json!({
        "harness": "codex", "provider": "openai", "size": "medium",
        "nodes": {"worker":{"kind":"script", "command":["true"]}},
        "globalAgents":{"postmortem":{"runtime":{"kind":"agent","model":"independent"}}}
    }))
    .assert_value();
    let nodes = runtime.nodes().clone();
    let mut disabled = runtime.clone();
    disabled.global_agents_mut().postmortem.enabled = false;
    materialize_contained_provider_access(&mut disabled).assert_value();
    assert!(disabled.connection_requirements().is_empty());
    materialize_contained_provider_access(&mut runtime).assert_value();
    assert_eq!(runtime.nodes(), &nodes);
    assert_eq!(
        serde_json::to_value(runtime.connection_requirements()).assert_value(),
        json!({"openai":["OPENAI_API_KEY"]})
    );
    assert!(matches!(
        RunEnvironment::from_available(&runtime, None, &BTreeMap::new()),
        Err(RunEnvironmentError::MissingField(_, _))
    ));
    RunEnvironment::from_available(
        &runtime,
        None,
        &BTreeMap::from([(
            environment_name("OPENAI_API_KEY"),
            "postmortem-only".to_owned(),
        )]),
    )
    .assert_value();
}

#[test]
fn registered_policy_rejects_stale_requests() {
    use clap::Parser;
    #[derive(Parser)]
    struct Flags {
        #[arg(long)]
        connect: bool,
        #[command(flatten)]
        policy: crate::native_v2_cli::TargetPolicy,
    }
    let policy = Flags::try_parse_from([
        "serve",
        "--connect",
        "--hide-connection",
        "github",
        "--disable-capability",
        "checkpoints,upstream-proxy",
    ])
    .assert_value()
    .policy;
    let root = TestDirectory::new("registration-discovery");
    let storage = prepare_storage_root(root.path()).assert_value();
    let factory = ProductionTargetControllerFactory::new(capsule_config(storage)).registered(true);
    assert!(factory.managed_mcp().is_some());
    let restricted = factory.with_target_policy(policy.clone());
    assert!(restricted.managed_mcp().is_none());
    let mut request = fixtures::target_request(submission(
        runtime(BTreeSet::new()),
        &"a".repeat(40),
        "registered",
    ));
    request.submission.runtime.workspace_checkpoints = false;
    policy.validate(&request).assert_value();
    request.checkout_connection = Some(ConnectionKey::new("github").assert_value());
    assert!(policy.validate(&request).is_err());
    request.checkout_connection = None;
    request.submission.runtime.workspace_checkpoints = true;
    assert!(policy.validate(&request).is_err());
}

#[test]
fn run_environment_is_exact_and_request_debug_is_redacted() {
    let declared = environment_name("OPENAI_API_KEY");
    let unused = environment_name("UNUSED_SECRET");
    let runtime = runtime(BTreeSet::from([declared.clone()]));
    let available = BTreeMap::from([
        (declared.clone(), "openai-secret".to_owned()),
        (unused, "unused-secret".to_owned()),
    ]);
    let selected = RunEnvironment::from_available(&runtime, None, &available)
        .assert_value_with("select declared environment");
    let supplied = BTreeMap::from([(
        ConnectionKey::new("provider").assert_value_with("connection key"),
        StaticConnectionValues::new(available.clone()).assert_value_with("connection values"),
    )]);
    assert!(matches!(
        RunEnvironment::exact(&runtime, None, supplied.clone()),
        Err(RunEnvironmentError::UndeclaredField(_, _))
    ));
    let selected_debug = format!("{selected:?}");
    assert!(!selected_debug.contains("openai-secret"));
    assert!(!selected_debug.contains("unused-secret"));

    let request = crate::native_v2_target_authority::TargetRunRequest {
        checkout_connection: None,
        upstream_proxy: None,
        github_token_checkout_only: false,
        requests: None,
        run_id: RunId::new("018f5e78-7f95-7c22-8d98-3f15af20c991"),
        submission: submission(
            runtime,
            "0123456789abcdef0123456789abcdef01234567",
            "redacted-request",
        ),
        connections: supplied,
        connection_resolver: None,
        git_credentials: None,
        github_token: Some("github-secret".to_owned()),
        commit_identity: None,
        commit_co_author: None,
    };
    let debug = format!("{request:?}");
    assert!(debug.contains("OPENAI_API_KEY"));
    assert!(debug.contains("UNUSED_SECRET"));
    assert!(!debug.contains("openai-secret"));
    assert!(!debug.contains("unused-secret"));
    assert!(!debug.contains("github-secret"));
}

#[test]
fn graph_rejection_projects_its_first_safe_diagnostic() {
    let projected = project_platform_error(NativeV2PlatformError::Admission(
        crate::native_v2_admission::NativeV2AdmissionError::GraphVerification(
            VerificationError::Rejected {
                diagnostics: vec![GraphDiagnostic {
                    severity: DiagnosticSeverity::Error,
                    code: GraphDiagnosticCode::UndefinedRead,
                    message: "required payload target issueNumber is not defined by a binding"
                        .to_owned(),
                    path: Vec::new(),
                    related_nodes: Vec::new(),
                }],
            },
        ),
    ));

    assert_eq!(projected.kind(), TargetAuthorityErrorKind::Invalid);
    assert_eq!(
        projected.message(),
        "graph verification rejected the graph: required payload target issueNumber is not defined by a binding"
    );
}

#[test]
fn platform_failures_map_to_stable_target_error_classes() {
    let cases = [
        (
            NativeV2PlatformError::SubmissionIdentity,
            TargetAuthorityErrorKind::Invalid,
        ),
        (
            NativeV2PlatformError::Ledger(RunLedgerError::AdmittedRunTooLarge {
                submission_bytes: 3_001_000,
                input_bytes: 3_000_011,
            }),
            TargetAuthorityErrorKind::Invalid,
        ),
        (
            NativeV2PlatformError::Ledger(RunLedgerError::SubmissionConflict {
                existing_run_id: RunId::new("existing-run"),
            }),
            TargetAuthorityErrorKind::Conflict,
        ),
        (
            NativeV2PlatformError::Ledger(RunLedgerError::RunIdConflict),
            TargetAuthorityErrorKind::Conflict,
        ),
        (
            NativeV2PlatformError::Ledger(RunLedgerError::Storage),
            TargetAuthorityErrorKind::Unavailable,
        ),
        (
            NativeV2PlatformError::ResumeCredentials,
            TargetAuthorityErrorKind::Unavailable,
        ),
    ];
    for (source, expected) in cases {
        let message = source.to_string();
        let projected = project_platform_error(source);
        assert_eq!(projected.kind(), expected);
        assert_eq!(projected.message(), message);
    }
}

#[tokio::test]
async fn production_storage_and_factory_reject_non_directory_roots_before_controller_effects() {
    let root = TestDirectory::new("hosting-invalid-storage-root");
    let storage = root.child("storage-file");
    fs::write(&storage, "not a directory").assert_value();
    assert_eq!(
        prepare_storage_root(&storage),
        Err(ProductionHostingError::Storage)
    );

    let factory = ProductionTargetControllerFactory::new(hosting_config(storage.clone()));
    assert!(factory.supports_workspace_recovery());
    let error = TargetControllerFactory::create(&factory)
        .await
        .assert_error();
    assert_eq!(error.kind(), TargetAuthorityErrorKind::Unavailable);
    assert_eq!(error.message(), ProductionHostingError::Storage.to_string());

    let storage = root.child("storage-with-invalid-runs");
    fs::create_dir(&storage).assert_value();
    fs::write(storage.join("runs"), "not a directory").assert_value();
    assert_eq!(
        prepare_storage_root(&storage),
        Err(ProductionHostingError::Storage)
    );
}

#[test]
fn capsule_configuration_requires_every_executable_boundary() {
    let root = TestDirectory::new("hosting-invalid-capsule-config");
    for missing in ["copilot", "codex", "claude", "antigravity", "git"] {
        let mut config = capsule_config(root.path().join(missing));
        match missing {
            "copilot" => config.copilot_executable = PathBuf::new(),
            "antigravity" => config.antigravity_executable = PathBuf::new(),
            "codex" => config.codex_executable = PathBuf::new(),
            "claude" => config.claude_executable.clear(),
            "git" => config.git_program = PathBuf::new(),
            _ => unreachable!(),
        }
        assert!(matches!(
            capsule_allocator(config),
            Err(ProductionHostingError::CapsuleConfiguration)
        ));
    }
    let mut config = capsule_config(root.path().join("native-forge"));
    config.gh_program.clear();
    assert!(capsule_allocator(config).is_ok());
}

#[test]
fn production_factory_installs_the_host_owned_diagnostic_output() {
    let root = TestDirectory::new("hosting-diagnostic-output");
    let (output, mut receiver) = OperatorDiagnosticOutput::channel();
    let mut config = hosting_config(root.path().to_owned());
    config.operator_diagnostic_output = Some(output);
    let factory = ProductionTargetControllerFactory::new(config);
    let run_id = RunId::new("factory-diagnostic");
    repository::RepositoryInstallError::Deadline
        .record_diagnostic(&run_id, &factory.operator_diagnostics);
    let snapshot = factory.operator_diagnostics.snapshot(&run_id);
    assert_eq!(receiver.try_recv().assert_value(), snapshot.diagnostics[0]);
    assert_eq!(snapshot.diagnostics[0].code, "git_checkout_failed");
}

#[test]
fn production_config_debug_exposes_capabilities_without_environment_or_pool_details() {
    let root = TestDirectory::new("hosting-config-debug");
    let config = hosting_config(root.path().to_owned());
    let debug = format!("{config:?}");
    let root_text = root.path().to_string_lossy().into_owned();
    for expected in [root_text.as_str(), "/usr/bin/false", "/usr/bin/git"] {
        assert!(debug.contains(expected), "{debug}");
    }
    assert!(!debug.contains("executable_search_path"));
    assert!(!debug.contains("process_pool"));
}

#[tokio::test]
async fn sqlite_controllers_share_one_durable_namespace_without_a_target_wide_claim() {
    let root = TestDirectory::new("hosting-controller");
    let first = ProductionTargetControllerFactory::new(hosting_config(root.path().to_owned()));
    let second = first.clone();

    let first_controller = first
        .create_controller()
        .await
        .assert_value_with("first controller");
    let second_controller = second
        .create_controller()
        .await
        .assert_value_with("second controller");
    assert!(first_controller.list().await.assert_value().is_empty());
    assert!(second_controller.list().await.assert_value().is_empty());
    assert!(root.path().join("runs.sqlite3").is_file());
}

#[tokio::test]
async fn production_controller_normalizes_an_existing_ledger_without_migration() {
    let root = TestDirectory::new("hosting-ledger-permissions");
    let ledger_path = root.path().join("runs.sqlite3");
    drop(SqliteRunLedger::open(&ledger_path).assert_value_with("create existing ledger"));
    fs::set_permissions(&ledger_path, fs::Permissions::from_mode(0o644)).assert_value();

    ProductionTargetControllerFactory::new(hosting_config(root.path().to_owned()))
        .create_controller()
        .await
        .assert_value_with("open existing production ledger");

    assert_eq!(
        fs::metadata(ledger_path)
            .assert_value()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}

#[test]
fn production_ledger_normalizes_existing_sqlite_sidecars() {
    let root = TestDirectory::new("hosting-ledger-sidecars");
    let ledger_path = root.path().join("runs.sqlite3");
    for path in [
        ledger_path.clone(),
        root.path().join("runs.sqlite3-wal"),
        root.path().join("runs.sqlite3-shm"),
        root.path().join("runs.sqlite3-journal"),
    ] {
        fs::write(&path, "existing").assert_value();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).assert_value();
    }

    prepare_production_ledger(&ledger_path).assert_value();

    for path in [
        ledger_path,
        root.path().join("runs.sqlite3-wal"),
        root.path().join("runs.sqlite3-shm"),
        root.path().join("runs.sqlite3-journal"),
    ] {
        assert_eq!(
            fs::metadata(path).assert_value().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[test]
fn production_ledger_rejects_symlinks_and_foreign_owners() {
    use std::os::unix::fs::{MetadataExt as _, chown, symlink};

    let root = TestDirectory::new("hosting-ledger-validation");
    let target = root.path().join("target");
    fs::write(&target, "target").assert_value();
    let ledger_path = root.path().join("runs.sqlite3");
    symlink(&target, &ledger_path).assert_value();
    assert_eq!(
        prepare_production_ledger(&ledger_path),
        Err(ProductionHostingError::Ledger)
    );

    fs::remove_file(&ledger_path).assert_value();
    fs::write(&ledger_path, "ledger").assert_value();
    if unsafe { libc::geteuid() } == 0 {
        chown(&ledger_path, Some(31_002), Some(31_002)).assert_value();
        assert_ne!(fs::metadata(&ledger_path).assert_value().uid(), 0);
        assert_eq!(
            prepare_production_ledger(&ledger_path),
            Err(ProductionHostingError::Ledger)
        );
    }
}

#[test]
fn production_storage_rejects_a_symlinked_profile_store() {
    use std::os::unix::fs::symlink;

    let root = TestDirectory::new("hosting-profile-store-validation");
    let target = root.path().join("target");
    fs::write(&target, "{}").assert_value();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).assert_value();
    symlink(&target, root.path().join("profiles.json")).assert_value();
    assert_eq!(
        prepare_storage_root(root.path()),
        Err(ProductionHostingError::Storage)
    );
    assert_eq!(
        fs::metadata(&target).assert_value().permissions().mode() & 0o777,
        0o644
    );
}

#[test]
#[cfg(target_os = "linux")]
fn root_hosted_worker_cannot_read_the_ledger_or_another_candidate() {
    use crate::execution::process::{HostedProcessPool, HostedProcessScope};
    use crate::native_v2_capsule::{CapsuleFilesystemSpec, prepare_capsule_filesystem};

    if unsafe { libc::geteuid() } != 0 {
        eprintln!("root-only cross-UID hosted boundary test skipped");
        return;
    }
    let root = TestDirectory::new("hosting-cross-run-boundary");
    // A profile store written by an earlier target is repaired before runs can traverse the root.
    let profiles_path = root.path().join("profiles.json");
    let profiles_lock_path = root.path().join("profiles.lock");
    for path in [&profiles_path, &profiles_lock_path] {
        fs::write(path, "{}").assert_value();
        fs::set_permissions(path, fs::Permissions::from_mode(0o644)).assert_value();
    }
    let storage = prepare_storage_root(root.path()).assert_value();
    let ledger_path = storage.join("runs.sqlite3");
    fs::write(&ledger_path, "private ledger").assert_value();
    prepare_production_ledger(&ledger_path).assert_value();

    let first_root = storage.join("runs/first");
    let second_root = storage.join("runs/second");
    for run_root in [&first_root, &second_root] {
        fs::create_dir(run_root).assert_value();
        fs::set_permissions(run_root, fs::Permissions::from_mode(0o711)).assert_value();
    }
    let first_pool = HostedProcessPool::new(31_002, 31_002, 32_000).assert_value();
    let second_pool = HostedProcessPool::new(31_003, 31_003, 33_000).assert_value();
    let first = prepare_capsule_filesystem(CapsuleFilesystemSpec {
        workspace: &first_root.join("workspace"),
        runtime_home: &first_root.join("runtime"),
        process_pool: first_pool,
    })
    .assert_value();
    let second = prepare_capsule_filesystem(CapsuleFilesystemSpec {
        workspace: &second_root.join("workspace"),
        runtime_home: &second_root.join("runtime"),
        process_pool: second_pool,
    })
    .assert_value();
    fs::write(second.workspace.join("secret"), "other candidate").assert_value();
    let writer = first_pool
        .identity(HostedProcessScope::Writer)
        .assert_value();

    // `set -e` ignores negated commands, so each denied read must fail the script explicitly.
    let status = Command::new("/bin/sh")
        .arg("-c")
        .arg(
            "set -eu; cd \"$OWN\"; printf own > worker.txt; test \"$(cat worker.txt)\" = own; \
             for denied in \"$LEDGER\" \"$PROFILES\" \"$PROFILES_LOCK\" \"$OTHER/secret\"; do \
             if cat \"$denied\" >/dev/null 2>&1; then exit 1; fi; done",
        )
        .env_clear()
        .env("OWN", &first.workspace)
        .env("LEDGER", &ledger_path)
        .env("PROFILES", &profiles_path)
        .env("PROFILES_LOCK", &profiles_lock_path)
        .env("OTHER", &second.workspace)
        .uid(writer.uid())
        .gid(writer.gid())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .assert_value();
    assert!(status.success());
}

#[tokio::test]
async fn invalid_submission_fails_before_run_allocation() {
    let root = TestDirectory::new("hosting-invalid-intent");
    let mut config = hosting_config(root.path().to_owned());
    config.git_program = root.path().join("git-must-not-run");
    let factory = ProductionTargetControllerFactory::new(config);
    let controller = factory
        .create_controller()
        .await
        .assert_value_with("controller");
    let mut sourceful = submission(
        runtime(BTreeSet::new()),
        "0123456789abcdef0123456789abcdef01234567",
        "invalid-before-effects",
    );
    sourceful.runtime = RuntimePlan::new(
        openengine_cluster_protocol::RuntimeLane::new(
            "codex",
            (crate::native_v2_contract::CodexProvider::OpenAi).name(),
        )
        .assert_value(),
        run_size("small"),
        BTreeMap::new(),
    );

    let error = factory
        .submit(&controller, fixtures::target_request(sourceful))
        .await
        .assert_error_with("invalid runtime must fail admission");

    assert_eq!(error.kind(), TargetAuthorityErrorKind::Invalid);
    assert_eq!(
        fs::read_dir(root.path().join("runs"))
            .assert_value_with("runs directory")
            .count(),
        0
    );
}

#[tokio::test]
async fn delivery_metadata_rejection_precedes_hosted_allocation_and_execution() {
    use crate::native_v2_admission::tests::delivery_metadata::*;
    use crate::native_v2_delivery::DeliveryMode;
    let root = TestDirectory::new("hosted-delivery-metadata");
    let mut config = hosting_config(root.path().to_owned());
    config.git_program = root.child("git-must-not-run");
    let started = root.child("agent-started");
    let agent = root.child("agent");
    openengine_cluster_testkit::fixture::write_executable(
        &agent,
        format!("#!/bin/sh\ntouch '{}'\n", started.display()),
        0o700,
    )
    .assert_value();
    config.codex_executable = agent;
    let factory = ProductionTargetControllerFactory::new(config);
    let controller = factory.create_controller().await.assert_value();
    for mode in [DeliveryMode::PullRequestV2, DeliveryMode::MergeV3] {
        for (label, patch) in invalid_metadata() {
            let mut request = submission(runtime(BTreeSet::new()), &"a".repeat(40), label);
            request.graph = metadata_graph(mode);
            *request.runtime.nodes_mut() = metadata_nodes();
            request.initial_input = manifest();
            request
                .initial_input
                .as_object_mut()
                .assert_value()
                .extend(patch.as_object().assert_value().clone());
            let error = factory
                .submit(
                    &controller,
                    crate::native_v2_target_authority::TargetRunRequest {
                        checkout_connection: None,
                        upstream_proxy: None,
                        github_token_checkout_only: false,
                        requests: None,
                        run_id: RunId::new("hosted-delivery-metadata"),
                        submission: request,
                        connections: serde_json::from_value(json!({
                            "openai":{"OPENAI_API_KEY":"test-provider"},
                            "github":{"GH_TOKEN":"test-forge"}
                        }))
                        .assert_value(),
                        connection_resolver: None,
                        git_credentials: None,
                        github_token: None,
                        commit_identity: None,
                        commit_co_author: None,
                    },
                )
                .await
                .assert_error();
            assert_eq!(
                error.kind(),
                TargetAuthorityErrorKind::Invalid,
                "{label}: {error:?}"
            );
            assert!(
                error.message().contains("invalid metadata")
                    || error.message().contains("initial input"),
                "{label}: {error:?}"
            );
            for expected in expected_diagnostic(label) {
                assert!(error.message().contains(expected), "{label}: {error:?}");
            }
            assert!(controller.list().await.assert_value().is_empty());
            assert_eq!(fs::read_dir(root.child("runs")).assert_value().count(), 0);
            assert!(!started.exists());
        }
    }
}

#[tokio::test]
async fn invalid_run_environment_fails_before_allocation() {
    let root = TestDirectory::new("hosting-invalid-environment");
    let mut config = hosting_config(root.path().to_owned());
    config.git_program = root.path().join("git-must-not-run");
    let factory = ProductionTargetControllerFactory::new(config);
    let controller = factory
        .create_controller()
        .await
        .assert_value_with("controller");
    let declared = environment_name("NODE_TOKEN");
    let sourceful = submission(
        runtime(BTreeSet::from([declared])),
        "0123456789abcdef0123456789abcdef01234567",
        "invalid-environment-before-effects",
    );

    let error = factory
        .submit(
            &controller,
            crate::native_v2_target_authority::TargetRunRequest {
                checkout_connection: None,
                upstream_proxy: None,
                github_token_checkout_only: false,
                requests: None,
                run_id: RunId::new("018f5e78-7f96-7c22-8d98-3f15af20c991"),
                submission: sourceful,
                connections: BTreeMap::new(),
                connection_resolver: None,
                git_credentials: None,
                github_token: None,
                commit_identity: None,
                commit_co_author: None,
            },
        )
        .await
        .assert_error_with("missing environment must fail before source resolution");

    assert_eq!(error.kind(), TargetAuthorityErrorKind::Invalid);
    assert_eq!(
        fs::read_dir(root.path().join("runs"))
            .assert_value_with("runs directory")
            .count(),
        0
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn repository_resolution_and_installation_preserve_the_exact_revision() {
    let repository = RepositoryFixture::new();
    let root = TestDirectory::new("hosting-installs");
    let pool = test_process_pool();
    let source = path_source(&repository.remote);
    let feature = openengine_cluster_protocol::ResolvedSource {
        comparison: None,
        remote: None,
        repository: openengine_cluster_protocol::SourceRepositoryId::new("acme/project")
            .assert_value_with("repository"),
        branch: openengine_cluster_protocol::SourceBranchId::new("feature")
            .assert_value_with("branch"),
        revision: openengine_cluster_protocol::SourceRevisionId::new(&repository.feature_revision)
            .assert_value_with("revision"),
    };

    repository.move_feature_to(&repository.main_revision);
    let workspace = root.path().join("workspace");
    writable_directory(&workspace);
    let installed = install_repository(RepositoryInstall {
        proxy: Default::default(),
        checkout_references: &[],
        git_credentials: None,
        private_directory: root.path(),
        git_program: Path::new("/usr/bin/git"),
        source: &source,
        resolved: &feature,
        workspace: &workspace,
        process_pool: pool,
        github_token: None,
    })
    .await
    .unwrap_or_else(|error| panic!("install exact resolved revision: {error:?}"));
    assert_eq!(installed.target_branch, "feature");
    assert_eq!(installed.base_revision, repository.feature_revision);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn allocator_uses_one_workspace_then_cleans_without_replacement() {
    let repository = RepositoryFixture::new();
    let root = TestDirectory::new("hosting-allocator");
    prepare_storage_root(root.path()).assert_value_with("storage root");
    let runtime = runtime(BTreeSet::new());
    let admitted = admit(submission(
        runtime.clone(),
        repository.main_revision.as_str(),
        "hosting-allocation",
    ))
    .await;
    let allocator = capsule_allocator(capsule_config(root.path().to_owned()))
        .assert_value_with("allocator")
        .with_test_filesystem_and_source(repository.remote, portable_filesystem);
    let run_id = RunId::new("run-hosting-one");
    let run_path = allocator.run_path(&run_id);

    assert_eq!(
        fs::metadata(root.path())
            .assert_value_with("storage root metadata")
            .permissions()
            .mode()
            & 0o777,
        0o711
    );
    assert_eq!(
        fs::metadata(root.path().join("runs"))
            .assert_value_with("runs directory metadata")
            .permissions()
            .mode()
            & 0o777,
        0o711
    );

    let capsule = allocator
        .allocate(
            crate::native_v2_candidate::test_support::allocation_request(&run_id, &admitted, None),
        )
        .await
        .assert_value_with("allocate capsule");
    assert_eq!(
        fs::metadata(&run_path)
            .assert_value_with("run root metadata")
            .permissions()
            .mode()
            & 0o777,
        0o711
    );
    assert!(run_path.join("workspace/.git").is_dir());
    assert!(run_path.join("runtime").is_dir());
    assert!(
        allocator
            .allocate(
                crate::native_v2_candidate::test_support::allocation_request(
                    &run_id, &admitted, None
                )
            )
            .await
            .is_err()
    );

    capsule
        .cleanup
        .destroy_or_confirm_absent(RunRuntimeExit::Completed)
        .await
        .assert_value_with("cleanup");
    assert!(!run_path.exists());
    allocator
        .destroy_or_confirm_absent(&run_id, RunRuntimeExit::RuntimeLost)
        .await
        .assert_value_with("confirm absent");
    assert!(
        allocator
            .allocate(
                crate::native_v2_candidate::test_support::allocation_request(
                    &run_id, &admitted, None
                )
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn hosted_workspace_replacement_signals_runtime_loss() {
    let root = TestDirectory::new("hosting-workspace-loss");
    let workspace = root.path().join("workspace");
    fs::create_dir(&workspace).assert_value_with("create workspace");
    let identity = WorkspaceIdentity::capture(&workspace).assert_value_with("workspace identity");
    let (loss_sender, mut loss) = tokio::sync::watch::channel(false);
    monitor_workspace_identity(workspace.clone(), identity, loss_sender);

    fs::remove_dir(&workspace).assert_value_with("remove workspace");
    fs::create_dir(&workspace).assert_value_with("replace workspace");

    tokio::time::timeout(Duration::from_secs(1), async {
        while !*loss.borrow_and_update() {
            loss.changed()
                .await
                .assert_value_with("workspace loss signal");
        }
    })
    .await
    .assert_value_with("workspace loss timeout");
}

#[cfg(target_os = "linux")]
const CLAUDE_HOME_SCRIPT: &str = r#"set -eu
if [ "$0" = --version ]; then printf '%s\n' '2.1.318 (Claude Code)'; exit 0; fi
cat >/dev/null
printf '%s' "$HOME" > observed-home
: > "$HOME/created-by-provider"
printf '%s%s\n' \
  '{"type":"stream_event","event":{"type":"content_block_delta",' \
  '"delta":{"type":"text_delta","text":"home-ready"}}}'
while [ ! -e release-provider ]; do sleep 0.01; done
exit 17
"#;

#[cfg(target_os = "linux")]
#[tokio::test]
async fn default_claude_environment_owns_private_session_home_until_completion() {
    let repository = RepositoryFixture::new();
    let root = TestDirectory::new("hosting-claude-environment");
    prepare_storage_root(root.path()).assert_value_with("storage root");
    let runtime = claude_runtime();
    let admitted = admit(submission(
        runtime,
        repository.main_revision.as_str(),
        "hosting-claude-environment",
    ))
    .await;
    let mut config = capsule_config(root.path().to_owned());
    config.claude_process_environment = ClaudeProcessEnvironment::default();
    config.claude_executable = "/bin/sh".to_owned();
    config.claude_prefix_arguments = vec!["-c".to_owned(), CLAUDE_HOME_SCRIPT.to_owned()];
    let allocator = capsule_allocator(config)
        .assert_value_with("allocator")
        .with_test_filesystem_and_source(repository.remote, portable_filesystem);
    let run_id = RunId::new("run-hosting-claude-environment");
    let run_path = allocator.run_path(&run_id);
    let capsule = allocator
        .allocate(
            crate::native_v2_candidate::test_support::allocation_request(&run_id, &admitted, None),
        )
        .await
        .assert_value_with("allocate Claude capsule");
    let node = NodeName::new("work").assert_value_with("node");
    let binding = admitted
        .runtime
        .nodes()
        .get(&node)
        .assert_value_with("admitted binding")
        .clone();
    let mut handle = capsule
        .runner
        .start(NodeRunRequest {
            delivery_state: None,
            dispatch: Default::default(),
            invocation: NodeInvocation {
                reference: ExecutionRef {
                    origin_run_id: None,
                    public_run_id: None,
                    run_id: run_id.clone(),
                    node,
                    node_instance: native_v2_contract::NodeInstanceId::new(1)
                        .assert_value_with("node instance"),
                    execution: native_v2_contract::ExecutionId::new(1)
                        .assert_value_with("execution"),
                },
                worker: WorkerRef::new("agent.work@1").assert_value_with("worker"),
                instructions: Some(
                    openengine_cluster_protocol::NodeInstructions::new("Exercise the hosted node.")
                        .assert_value_with("instructions"),
                ),
                input: Value::Null,
                binding: binding.clone(),
            },
            environment: ResolvedEnvironment::exact(&binding, BTreeMap::new())
                .assert_value_with("empty declared environment"),
        })
        .await
        .assert_value_with("start Claude node");
    let mut output = handle.take_initial_output().assert_value();
    assert_running_claude_home_if_root(&mut output, &run_path).await;
    let private_home = run_path.join("runtime/writer-execution-1");
    assert!(matches!(
        handle.completion().await,
        Err(crate::native_v2_runner::NodeRunnerError::Driver)
    ));
    assert!(!private_home.exists());
    assert!(!run_path.join("runtime/execution-1").exists());

    capsule
        .cleanup
        .destroy_or_confirm_absent(RunRuntimeExit::Completed)
        .await
        .assert_value_with("cleanup");
}

use openengine_cluster_testkit::assertions::{AssertError, AssertValue};

#[cfg(target_os = "linux")]
async fn assert_running_claude_home_if_root(
    output: &mut crate::native_v2_runner::DurableOutput,
    run_path: &Path,
) {
    // Hosted process containment requires Linux and a root supervisor.
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let ready = tokio::time::timeout(Duration::from_secs(3), output.recv_output())
        .await
        .assert_value_with("provider prepared HOME")
        .assert_value();
    assert_eq!(ready.text, "home-ready");
    let private_home = run_path.join("runtime/writer-execution-1");
    assert!(private_home.join("created-by-provider").is_file());
    assert_eq!(
        fs::metadata(&private_home)
            .assert_value()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(
        fs::read_to_string(run_path.join("workspace/observed-home")).assert_value(),
        private_home.to_string_lossy()
    );
    fs::write(run_path.join("workspace/release-provider"), "").assert_value();
}

#[test]
fn contained_submissions_accept_teardown() {
    let mut request = submission(runtime(BTreeSet::new()), &"a".repeat(40), "local-folder");
    request.environment =
        Some(serde_json::from_value(json!({"teardown": "echo cleanup"})).assert_value());
    prepare_contained_submission(
        &mut request,
        false,
        &crate::harnesses::HarnessRegistry::core(),
    )
    .assert_value();
}

#[test]
fn unsupported_contained_targets_refuse_workspace_checkpoint_opt_out() {
    let mut request = submission(runtime(BTreeSet::new()), &"a".repeat(40), "local-folder");
    request.runtime.workspace_checkpoints = false;
    let error = prepare_contained_submission(
        &mut request,
        false,
        &crate::harnesses::HarnessRegistry::core(),
    )
    .assert_error();
    assert_eq!(error.kind(), TargetAuthorityErrorKind::Invalid);
    assert!(
        error
            .message()
            .contains("does not support disabling workspace checkpoints")
    );
}

#[cfg(target_os = "linux")]
#[test]
fn root_standalone_profiles_share_ui_storage_scopes_defaults_and_native_submission() {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    // Native CI builds the UI CLI before its existing root_ library-test lane.
    let cli = std::env::current_exe()
        .assert_value()
        .parent()
        .assert_value()
        .parent()
        .assert_value()
        .join("zeroshot");
    assert!(
        cli.is_file(),
        "build the UI CLI before running root_profiles"
    );
    let repository = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .assert_value();
    let python = repository.join(".venv/bin/python");
    let python = if python.is_file() {
        python
    } else {
        "python3".into()
    };
    let root = TestDirectory::new("profiles");
    let output = Command::new(python)
        .env_clear()
        .envs(std::env::var_os("LLVM_PROFILE_FILE").map(|value| ("LLVM_PROFILE_FILE", value)))
        .env("PATH", std::env::var_os("PATH").assert_value())
        .env("ZEROSHOT_STATE_DIR", root.child("state"))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("ZEROSHOT_RESTIC", cli.with_file_name("restic"))
        .env("ZEROSHOT_PYTHON_NATIVE_BINARY", cli)
        .current_dir(root.path())
        .args([
            "-c",
            include_str!("../../tests/native_v2_cli_portable/standalone_profiles.py"),
        ])
        .arg(root.path())
        .arg(repository)
        .output()
        .assert_value();
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn root_steer_direct_composition_delivers_without_active_memory() {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    use crate::v2_run_ledger::{CreateRun, RunLedger};
    use openengine_cluster_protocol::{IdempotencyKey, RunSteerParams, RunVectorContent, Sha256Digest};
    let repository = RepositoryFixture::new();
    let root = TestDirectory::new("hosting-steer");
    prepare_storage_root(root.path()).assert_value();
    let mut submission = submission(
        claude_runtime(),
        repository.main_revision.as_str(),
        "hosting-steer",
    );
    submission.runtime.active_memory.repository = false;
    submission.runtime.active_memory.graph = false;
    let admitted = admit(submission).await;
    let cli = std::env::current_exe()
        .assert_value()
        .parent()
        .assert_value()
        .parent()
        .assert_value()
        .join("zeroshot");
    assert!(
        cli.is_file(),
        "build the candidate CLI before running root_steer"
    );
    let callback = root.child("steer-callback");
    fs::copy(&cli, &callback).assert_value();
    let script = format!(
        r#"import json, os, pathlib, select, shlex, subprocess, sys, time
if '--version' in sys.argv:
    print('2.1.318 (Claude Code)'); sys.exit(0)
def emit(record): print(json.dumps(record), flush=True)
def replay(line):
    record = json.loads(line); record['isReplay'] = True; emit(record)
# Like the real CLI with stream-json input: the prompt is one line and stdin stays open.
prompt = sys.stdin.readline()
emit({{'type':'system','subtype':'init','session_id':'steer-session'}})
replay(prompt)
settings = json.loads(sys.argv[sys.argv.index('--settings')+1])
command = shlex.split(settings['hooks']['PreToolUse'][0]['hooks'][0]['command'])
command[0] = {cli}
pathlib.Path('steer-held').touch()
while not pathlib.Path('steer-release').exists(): time.sleep(.01)
subprocess.run(command, input=json.dumps({{'hook_event_name':'PreToolUse','tool_name':'Read'}}), text=True, capture_output=True, check=True)
# The steer is a user message on stdin; the real CLI replays it once the conversation holds it.
message = sys.stdin.readline() if select.select([sys.stdin], [], [], 5)[0] else ''
pathlib.Path('steer-message').write_text(message)
if message: replay(message)
emit({{'type':'result','subtype':'success','is_error':False,'session_id':'steer-session','structured_output':{{'response':None}}}})
sys.stdin.read()
"#,
        cli = serde_json::to_string(&callback).assert_value()
    );
    let mut config = capsule_config(root.path().to_owned());
    config.claude_process_environment = ClaudeProcessEnvironment::default();
    config.claude_executable = "/usr/bin/python3".into();
    config.claude_prefix_arguments = vec!["-c".into(), script];
    let allocator = capsule_allocator(config)
        .assert_value()
        .with_test_filesystem_and_source(repository.remote, portable_filesystem);
    let run = RunId::new("root-steer");
    let capsule = allocator
        .allocate(
            crate::native_v2_candidate::test_support::allocation_request(&run, &admitted, None),
        )
        .await
        .assert_value();
    let ledger: Arc<dyn RunLedger> = Arc::new(crate::v2_run_ledger::fake::FakeRunLedger::new());
    ledger
        .create_or_get(CreateRun {
            run_id: run.clone(),
            submission_key: IdempotencyKey::new("root-steer").assert_value(),
            submission_digest: Sha256Digest::new("a".repeat(64)).assert_value(),
            admitted: admitted.clone(),
        })
        .await
        .assert_value();
    capsule
        .runner
        .delivery_hooks()
        .assert_value()
        .bind_ledger(run.clone(), ledger.clone());
    let binding = admitted.runtime.nodes()[&NodeName::new("work").assert_value()].clone();
    let request = crate::native_v2_candidate::test_support::NodeRequestFixture {
        run_id: run.as_str(),
        node: "work",
        node_instance: 1,
        execution: 1,
        worker: "agent.work@1",
        instructions: "Exercise the hosted node.",
        input: Value::Null,
        binding,
        environment: BTreeMap::new(),
    }
    .into_request();
    let mut handle = capsule.runner.start(request).await.assert_value();
    let mut output = handle.take_initial_output().assert_value();
    let workspace = allocator.run_path(&run).join("workspace");
    tokio::select! {
        ready = tokio::time::timeout(Duration::from_secs(10), async {
            while !workspace.join("steer-held").is_file() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }) => ready.assert_value_with("contained steer provider ready"),
        completion = handle.completion() => {
            let mut diagnostics = Vec::new();
            while let Ok(event) = output.recv().await {
                diagnostics.push(event);
            }
            panic!("contained steer provider exited before readiness: {completion:?}; {diagnostics:?}");
        }
    }
    crate::v2_run_ledger::steering::record(
        ledger.as_ref(),
        RunSteerParams {
            node: None,
            mode: Default::default(),
            part_id: None,
            run_id: run.clone(),
            text: "Steer the contained agent.".into(),
        },
    )
    .await
    .assert_value();
    fs::write(workspace.join("steer-release"), "").assert_value();
    let _ = tokio::time::timeout(Duration::from_secs(10), handle.completion())
        .await
        .assert_value();
    assert!(
        fs::read_to_string(workspace.join("steer-message"))
            .assert_value()
            .contains("Steer the contained agent.")
    );
    let vectors = crate::v2_run_ledger::steering::all(ledger.as_ref(), &run)
        .await
        .assert_value();
    assert_eq!(
        vectors
            .iter()
            .filter(|v| matches!(v.content, RunVectorContent::SteerReceipt { .. }))
            .count(),
        1
    );
    capsule
        .cleanup
        .destroy_or_confirm_absent(RunRuntimeExit::Completed)
        .await
        .assert_value();
}

#[test]
fn contained_chatgpt_resume_checks_both_runtime_forms_against_the_current_target() {
    use openengine_cluster_protocol::RunResumeRuntime;
    use crate::harnesses::HarnessRegistry;
    let config = json!({"options":{"auth":"chatgpt"}});
    let mut plan: RuntimePlan = serde_json::from_value(json!({
        "harness":"codex","provider":"openai","nodes":{
            "worker":{"kind":"agent","model":"model","harnessConfig":config}
        }
    }))
    .assert_value();
    assert!(materialize_contained_provider_access(&mut plan).is_err());
    let uniform = serde_json::from_value(json!({
        "harness":"codex","provider":"openai","model":"model","harnessConfig":config
    }))
    .assert_value();
    for mut replacement in [
        RunResumeRuntime::Exact { runtime: plan },
        RunResumeRuntime::Uniform { runtime: uniform },
    ] {
        assert!(
            prepare_contained_resume_runtime(&mut replacement, false, &HarnessRegistry::core())
                .is_err()
        );
        prepare_contained_resume_runtime(&mut replacement, false, &HarnessRegistry::direct(true))
            .assert_value();
        assert!(crate::native_v2_runtime_config::requirements(&replacement).is_empty());
    }
}
