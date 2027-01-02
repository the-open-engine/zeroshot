use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use openengine_cluster_protocol::{
    ConnectionKey, ConnectionScope, EnumLabel, EnvironmentVariableName, ExecutionRef,
    RunCheckpointsParams, RunDiscardWorkspaceParams, RunProfileName, RunProfileScope,
    RunResumeParams, StaticConnectionValues, TerminalResult,
};
use openengine_cluster_testkit::assertions::{AssertError, AssertValue};
use serde_json::json;

use super::*;
use super::super::local_contract_tests::{
    contract_status, contract_submission, create_contract_run, resume_params,
};
use crate::native_v2_candidate::test_support::{TestDirectory, full_graph, success_node};

fn run_id(value: &str) -> RunId {
    RunId::new(value)
}

fn local_backend(root: &Path) -> LocalCliBackend {
    LocalCliBackend::new(
        root.to_path_buf(),
        PathBuf::from("zeroshot"),
        root.to_path_buf(),
        PathBuf::from("git"),
    )
}

#[tokio::test]
async fn pagination_flags_are_rejected_before_opening_local_inventory() {
    let root = TestDirectory::new("pagination-local-refusal");
    let invalid_store = root.path().join("not-a-directory");
    std::fs::write(&invalid_store, "blocked").unwrap();
    let backend = local_backend(&invalid_store);
    for params in [
        HostedRunListPageParams {
            limit: Some(20),
            cursor: None,
        },
        HostedRunListPageParams {
            limit: None,
            cursor: Some("older".into()),
        },
    ] {
        let error = backend.run_list(None, params).await.unwrap_err();
        assert!(
            matches!(error, NativeV2CliError::Usage(message) if message.contains("hosted target"))
        );
    }
}

fn prepared_request(run_id: RunId) -> PreparedRunRequest {
    let intent = serde_json::from_value(json!({
        "title":"Local backend routing",
        "graph": full_graph(vec![success_node()]),
        "initialInput":null,
        "runtime":{"harness":"codex","provider":"openai","size":"host","nodes":{}},
        "submissionKey":"local-backend-routing"
    }))
    .assert_value();
    PreparedRunRequest {
        direct_credentials: None,
        environment_ref: None,
        requests: None,
        context_sources: Vec::new(),
        git_credentials: None,

        cwd: None,
        worktree: None,
        source_connection: None,

        run_id,
        intent,
        connections: BTreeMap::new(),
        github_token: None,
        source: None,
        profile: None,
    }
}

fn assert_named_target_rejected<T>(result: Result<T, NativeV2CliError>) {
    assert!(matches!(
        result,
        Err(NativeV2CliError::Local(message))
            if message == "local backend cannot serve a named target"
    ));
}

async fn exercise_named_profile_rejections(backend: &LocalCliBackend) {
    let profile_name = RunProfileName::new("local").assert_value();
    let request = prepared_request(run_id("0199f33f-3b44-7d21-9000-000000000001"));

    assert_named_target_rejected(
        backend
            .profile_list(
                Some("prod"),
                RunProfileListRequest {
                    scope: RunProfileScope::User,
                },
            )
            .await,
    );
    assert_named_target_rejected(
        backend
            .profile_show(
                Some("prod"),
                RunProfileSelector {
                    scope: RunProfileScope::User,
                    name: profile_name.clone(),
                },
            )
            .await,
    );
    assert_named_target_rejected(
        backend
            .profile_set(
                Some("prod"),
                RunProfileSetRequest {
                    name: profile_name.clone(),
                    scope: RunProfileScope::User,
                    graph: request.intent.graph.clone(),
                    runtime: request.intent.runtime.clone(),
                    set_default: true,
                },
            )
            .await,
    );
    assert_named_target_rejected(
        backend
            .profile_delete(
                Some("prod"),
                RunProfileSelector {
                    scope: RunProfileScope::User,
                    name: profile_name.clone(),
                },
            )
            .await,
    );
    assert_named_target_rejected(
        backend
            .profile_default(
                Some("prod"),
                RunProfileDefaultRequest {
                    scope: RunProfileScope::User,
                    name: Some(profile_name),
                },
            )
            .await,
    );
}

async fn exercise_named_run_rejections(backend: &LocalCliBackend) {
    let run_id = run_id("0199f33f-3b44-7d21-9000-000000000001");
    let successor = RunId::new("0199f33f-3b44-7d21-9000-000000000002");
    let request = prepared_request(run_id.clone());

    assert_named_target_rejected(backend.run_submit(Some("prod"), request).await);
    assert_named_target_rejected(
        backend
            .run_list(Some("prod"), HostedRunListPageParams::default())
            .await,
    );
    assert_named_target_rejected(
        backend
            .run_status(Some("prod"), RunStatusParams::new(run_id.clone()))
            .await,
    );
    assert_named_target_rejected(
        backend
            .run_watch(
                Some("prod"),
                RunWatchParams {
                    part_id: None,
                    run_id: run_id.clone(),
                    from_cursor: None,
                },
            )
            .await,
    );
    assert_named_target_rejected(
        backend
            .run_logs(
                Some("prod"),
                RunLogsParams {
                    no_follow: false,
                    tail: None,
                    through_cursor: None,
                    part_id: None,
                    run_id: run_id.clone(),
                    from_cursor: None,
                    execution: None,
                },
            )
            .await,
    );
    assert_named_target_rejected(
        backend
            .run_attach(
                Some("prod"),
                RunAttachParams {
                    part_id: None,
                    run_id: run_id.clone(),
                    execution: ExecutionRef::new("execution").assert_value(),
                },
            )
            .await,
    );
    assert_named_target_rejected(
        backend
            .run_force(Some("prod"), RunForceParams::new(run_id.clone()))
            .await,
    );
    assert_named_target_rejected(
        backend
            .run_checkpoints(
                Some("prod"),
                RunCheckpointsParams {
                    part_id: None,
                    run_id: run_id.clone(),
                    after: None,
                    limit: None,
                },
            )
            .await,
    );
    assert_named_target_rejected(
        backend
            .run_resume(
                Some("prod"),
                RunResumeParams {
                    if_revision: None,
                    public_answer: None,
                    answer_actor: None,
                    discard_workspace_changes: None,
                    runtime: None,
                    git_credentials: None,
                    commit_identity: None,
                    answer_vector_id: None,
                    commit_co_author: None,

                    part_id: run_id.clone(),
                    run_id: run_id.clone(),
                    successor_run_id: successor,
                    from: None,
                    connections: BTreeMap::new(),
                    connection_resolver: None,
                    github_token: None,
                },
                false,
            )
            .await,
    );
    assert_named_target_rejected(
        backend
            .run_discard_workspace(
                Some("prod"),
                RunDiscardWorkspaceParams {
                    part_id: None,
                    run_id,
                },
            )
            .await,
    );
}

async fn exercise_absent_local_run_failures(backend: &LocalCliBackend) {
    let run_id = run_id("0199f33f-3b44-7d21-9000-000000000031");
    assert!(
        backend
            .run_submit(None, prepared_request(run_id.clone()))
            .await
            .is_err()
    );
    assert!(matches!(
        backend
            .run_status(None, RunStatusParams::new(run_id.clone()),)
            .await,
        Err(NativeV2CliError::RunNotFound { .. })
    ));
    assert!(
        backend
            .run_watch(
                None,
                RunWatchParams {
                    part_id: None,
                    run_id: run_id.clone(),
                    from_cursor: None,
                },
            )
            .await
            .is_err()
    );
    assert!(
        backend
            .run_logs(
                None,
                RunLogsParams {
                    no_follow: false,
                    tail: None,
                    through_cursor: None,
                    part_id: None,
                    run_id: run_id.clone(),
                    from_cursor: None,
                    execution: None,
                },
            )
            .await
            .is_err()
    );
    assert!(
        backend
            .run_attach(
                None,
                RunAttachParams {
                    part_id: None,
                    run_id: run_id.clone(),
                    execution: ExecutionRef::new("execution").assert_value(),
                },
            )
            .await
            .is_err()
    );
    assert!(
        backend
            .run_force(None, RunForceParams::new(run_id.clone()),)
            .await
            .is_err()
    );
    assert!(
        backend
            .run_checkpoints(
                None,
                RunCheckpointsParams {
                    part_id: None,
                    run_id: run_id.clone(),
                    after: None,
                    limit: None,
                },
            )
            .await
            .is_err()
    );
    assert!(
        backend
            .run_resume(
                None,
                RunResumeParams {
                    if_revision: None,
                    public_answer: None,
                    answer_actor: None,
                    discard_workspace_changes: None,
                    part_id: run_id.clone(),
                    runtime: None,
                    git_credentials: None,
                    commit_identity: None,
                    answer_vector_id: None,
                    commit_co_author: None,

                    run_id,
                    successor_run_id: RunId::new("0199f33f-3b44-7d21-9000-000000000032",),
                    from: None,
                    connections: BTreeMap::new(),
                    connection_resolver: None,
                    github_token: None,
                },
                false,
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn local_backend_contract_delegates_storage_and_rejects_remote_routes() {
    let root = TestDirectory::new("local-backend-routing");
    let backend = local_backend(root.path());
    let key = ConnectionKey::new("openai").assert_value();
    let field = EnvironmentVariableName::new("OPENAI_API_KEY").assert_value();
    let values = StaticConnectionValues::new(BTreeMap::from([(
        field.clone(),
        "provider-secret".to_owned(),
    )]))
    .assert_value();
    let mutation = backend
        .connection_set(
            None,
            ConnectionSetRequest {
                key: key.clone(),
                scope: ConnectionScope::User,
                values,
            },
        )
        .await
        .assert_value();
    assert_eq!(mutation.connection.fields, [field]);
    assert_eq!(
        backend
            .connection_list(
                None,
                ConnectionListRequest {
                    scope: ConnectionScope::User,
                },
            )
            .await
            .assert_value()
            .connections,
        [mutation.connection]
    );
    assert!(
        backend
            .connection_delete(
                None,
                ConnectionDeleteRequest {
                    key,
                    scope: ConnectionScope::User,
                },
            )
            .await
            .assert_value()
            .deleted
    );
    assert!(
        backend
            .run_list(None, HostedRunListPageParams::default())
            .await
            .assert_value()
            .runs
            .is_empty()
    );
    assert!(matches!(
        backend
            .run_discard_workspace(
                None,
                RunDiscardWorkspaceParams {
                    part_id: None,
                    run_id: run_id("0199f33f-3b44-7d21-9000-000000000001"),
                },
            )
            .await,
        Err(NativeV2CliError::RunNotFound { .. })
    ));
    assert!(
        backend
            .target_add(TargetAdd {
                allow_offline: false,
                name: "prod".to_owned(),
                url: "https://target.example".to_owned(),
                direct: false,
            })
            .await
            .is_err()
    );
    assert!(backend.target_login("prod").await.is_err());

    exercise_named_profile_rejections(&backend).await;
    exercise_named_run_rejections(&backend).await;
    exercise_absent_local_run_failures(&backend).await;
}

#[tokio::test]
async fn local_resume_rejects_an_unusable_state_root_before_observing_the_run() {
    let root = tempfile::tempdir().assert_value();
    let blocked_state = root.path().join("not-a-directory");
    std::fs::write(&blocked_state, b"blocked").assert_value();
    let backend = LocalCliBackend::new(
        blocked_state,
        PathBuf::from("zeroshot"),
        root.path().to_path_buf(),
        PathBuf::from("git"),
    );

    let error = backend
        .resume_local(
            RunResumeParams {
                if_revision: None,
                public_answer: None,
                answer_actor: None,
                discard_workspace_changes: None,
                runtime: None,
                git_credentials: None,
                commit_identity: None,
                answer_vector_id: None,
                commit_co_author: None,

                part_id: run_id("0199f33f-3b44-7d21-9000-000000000042").clone(),
                run_id: run_id("0199f33f-3b44-7d21-9000-000000000042"),
                successor_run_id: run_id("0199f33f-3b44-7d21-9000-000000000043"),
                from: None,
                connections: BTreeMap::new(),
                connection_resolver: None,
                github_token: None,
            },
            false,
        )
        .await
        .unwrap_err();
    assert!(matches!(error, NativeV2CliError::Local(_)));
}

#[tokio::test]
async fn local_resume_rejects_a_commit_identity_or_co_author_before_touching_local_state() {
    use crate::native_v2_candidate::test_support::{bot_commit_identity, co_author_identity};
    let root = tempfile::tempdir().assert_value();
    let state = root.path().join("state");
    let backend = LocalCliBackend::new(
        state.clone(),
        PathBuf::from("zeroshot"),
        root.path().to_path_buf(),
        PathBuf::from("git"),
    );

    for (commit_identity, commit_co_author) in [
        (Some(bot_commit_identity()), None),
        (None, Some(co_author_identity())),
    ] {
        let error = backend
            .resume_local(
                RunResumeParams {
                    if_revision: None,
                    public_answer: None,
                    answer_actor: None,
                    discard_workspace_changes: None,
                    runtime: None,
                    part_id: run_id("0199f33f-3b44-7d21-9000-000000000044").clone(),
                    run_id: run_id("0199f33f-3b44-7d21-9000-000000000044"),
                    successor_run_id: run_id("0199f33f-3b44-7d21-9000-000000000045"),
                    from: None,
                    connections: BTreeMap::new(),
                    connection_resolver: None,
                    github_token: None,
                    git_credentials: None,
                    commit_identity,
                    answer_vector_id: None,
                    commit_co_author,
                },
                false,
            )
            .await
            .unwrap_err();
        assert!(
            matches!(&error, NativeV2CliError::Local(message) if message.contains("default delivery commit identity and credit no co-author")),
            "{error}"
        );
    }
    assert!(!state.exists());
}

#[tokio::test]
async fn local_resume_reconciles_a_failed_successor_start_for_retry() {
    let root = TestDirectory::new("lrr");
    let backend = LocalCliBackend::new(
        root.child("state"),
        root.child("missing-controller"),
        root.path().to_path_buf(),
        PathBuf::from("git"),
    )
    .with_ready_timeout(std::time::Duration::ZERO);
    let original = run_id("0199f33f-3b44-7d21-9000-000000000044");
    let successor = run_id("0199f33f-3b44-7d21-9000-000000000045");
    let submission = contract_submission("resume-reconcile");
    let ledger = create_contract_run(&backend, &original, &submission).await;
    ledger
        .append(
            &original,
            vec![
                crate::v2_run_ledger::RunEvent::RunStarted,
                crate::v2_run_ledger::RunEvent::Terminal {
                    result: TerminalResult::Failed {
                        context: None,
                        reason: EnumLabel::new("runtime_failed").assert_value(),
                    },
                },
            ],
        )
        .await
        .assert_value();
    let workspace = root.child("workspace");
    std::fs::create_dir(&workspace).assert_value();
    backend
        .write_recovery_document(
            &original,
            &LocalRecoveryDocument {
                original_input: None,
                delivery_receipt: None,
                local_branch: None,
                invoking_workspace: None,
                request_digest: None,
                workspace_revision: None,
                submission,
                workspace,
                resumed_from: None,
                delivery_run_id: Some(original.clone()),
                successor_run_id: None,
                workspace_checkpoints_discarded: false,
                pending_restore: None,
            },
        )
        .assert_value();

    let error = backend
        .resume_local(resume_params(&original, &successor), false)
        .await
        .assert_error();

    assert!(matches!(error, NativeV2CliError::Local(_)));
    let status = backend
        .status_local(RunStatusParams::new(original.clone()))
        .await
        .assert_value();
    let restored = backend
        .claimable_recovery_document(&status, true, false)
        .await
        .assert_value();
    assert_eq!(
        restored.delivery_run_id,
        Some(original),
        "failed successor startup must restore the original delivery lineage"
    );
}

#[tokio::test]
async fn local_resume_claimability_fails_closed_before_controller_effects() {
    let root = tempfile::tempdir().assert_value();
    let backend = local_backend(&root.path().join("state"));
    let original_run_id = run_id("0199f33f-3b44-7d21-9000-000000000052");
    let status = contract_status(
        &contract_submission("claimability"),
        original_run_id.clone(),
        true,
    );
    let unavailable = backend
        .claimable_recovery_document(&status, false, false)
        .await
        .assert_error()
        .to_string();
    assert!(
        unavailable.contains("recovery record") && unavailable.contains("is missing"),
        "{unavailable}"
    );

    backend.create_run_storage(&original_run_id).assert_value();
    let workspace = root.path().join("workspace");
    std::fs::create_dir(&workspace).assert_value();
    let mut recovery = LocalRecoveryDocument {
        original_input: None,
        delivery_receipt: None,
        local_branch: None,
        invoking_workspace: None,
        request_digest: None,
        workspace_revision: None,
        submission: contract_submission("backend-claimability"),
        workspace,
        resumed_from: None,
        delivery_run_id: Some(original_run_id.clone()),
        successor_run_id: Some(run_id("0199f33f-3b44-7d21-9000-000000000053")),
        workspace_checkpoints_discarded: false,
        pending_restore: None,
    };
    backend
        .write_recovery_document(&original_run_id, &recovery)
        .assert_value();
    let claimed = backend
        .claimable_recovery_document(&status, true, false)
        .await
        .assert_error()
        .to_string();
    assert!(claimed.contains("already claimed"));

    recovery.successor_run_id = None;
    backend
        .write_recovery_document(&original_run_id, &recovery)
        .assert_value();
    let available = backend
        .claimable_recovery_document(&status, true, false)
        .await
        .assert_value();
    assert_eq!(available.delivery_run_id, Some(original_run_id));

    let before = std::fs::read(backend.recovery_path(&status.run_id).assert_value()).assert_value();
    for (state, reason) in [
        (json!({"phase":"admitted"}), "has not started"),
        (
            json!({"phase":"running","activeExecutions":[]}),
            "still running",
        ),
        (
            json!({"phase":"stopping","activeExecutions":[]}),
            "still stopping",
        ),
        (
            json!({"phase":"finished","terminalResult":{"status":"succeeded","output":null}}),
            "succeeded",
        ),
        (
            json!({"phase":"suspended","reason":"wait","node":"approval","createdAt":1000,
            "wait":{"dueAt":openengine_cluster_protocol::MAX_SAFE_GENERATION}}),
            "wait is due at",
        ),
    ] {
        let mut ineligible = status.clone();
        ineligible.status = serde_json::from_value(state).assert_value();
        let projection = backend.workspace_recovery(&ineligible).await.assert_value();
        assert!(!projection.recoverable);
        let message = backend
            .claimable_recovery_document(&ineligible, false, false)
            .await
            .assert_error()
            .to_string();
        assert!(message.contains(reason), "{message}");
        assert_eq!(
            backend.workspace_recovery(&ineligible).await.assert_value(),
            projection
        );
    }
    std::fs::remove_dir(&recovery.workspace).assert_value();
    std::fs::write(&recovery.workspace, b"a file replaced the folder").assert_value();
    let message = backend
        .claimable_recovery_document(&status, false, false)
        .await
        .assert_error()
        .to_string();
    assert!(
        message.contains("is not a folder")
            && message.contains(&*recovery.workspace.to_string_lossy()),
        "{message}"
    );
    assert_eq!(
        std::fs::read(backend.recovery_path(&status.run_id).assert_value()).assert_value(),
        before
    );
    std::fs::remove_file(&recovery.workspace).assert_value();
    for (enabled, discarded) in [(false, false), (true, true)] {
        recovery.submission.runtime.workspace_checkpoints = enabled;
        recovery.workspace_checkpoints_discarded = discarded;
        backend
            .write_recovery_document(&status.run_id, &recovery)
            .assert_value();
        let message = backend
            .claimable_recovery_document(&status, false, false)
            .await
            .assert_error()
            .to_string();
        assert!(
            message.contains("no longer exists") && !message.contains("--from-checkpoint"),
            "{message}"
        );
    }
}

#[tokio::test]
async fn legacy_git_delivery_resume_without_branch_ownership_refuses_before_any_restore_or_launch()
{
    use crate::native_v2_candidate::test_support::{
        TestGitRepository, git, git_delivery_node, git_output,
    };
    use openengine_cluster_protocol::{CheckpointId, NodeName, NodeRuntimeBinding, RunResumeFrom};

    for detached in [false, true] {
        let repo = TestGitRepository::candidate();
        git(&repo.workspace, &["checkout", "-b", "feature/legacy"]);
        if detached {
            // Earlier restores installed a raw SHA without a checkout reflog entry.
            std::fs::write(repo.workspace.join(".git/HEAD"), format!("{}\n", repo.base))
                .assert_value();
        }
        let backend = LocalCliBackend::new(
            repo.root.child("state"),
            repo.root.child("must-not-launch"),
            repo.workspace.clone(),
            PathBuf::from("git"),
        );
        let original = run_id("0199f33f-3b44-7d21-9000-000000000061");
        let successor = run_id("0199f33f-3b44-7d21-9000-000000000062");
        let mut submission = contract_submission("legacy-delivery-branch");
        submission.graph = full_graph(vec![git_delivery_node(), success_node()]);
        submission.runtime.nodes_mut().insert(
            NodeName::new("deliver").assert_value(),
            NodeRuntimeBinding::GitDelivery {
                connections: Default::default(),
                pull_request_feedback: Default::default(),
            },
        );
        let ledger = create_contract_run(&backend, &original, &submission).await;
        ledger
            .append(
                &original,
                vec![
                    crate::v2_run_ledger::RunEvent::RunStarted,
                    crate::v2_run_ledger::RunEvent::Terminal {
                        result: TerminalResult::Failed {
                            context: None,
                            reason: EnumLabel::new("worker_failed").assert_value(),
                        },
                    },
                ],
            )
            .await
            .assert_value();
        let legacy = json!({"submission": submission, "workspace": repo.workspace});
        let recovery: LocalRecoveryDocument = serde_json::from_value(legacy).assert_value();
        assert!(recovery.local_branch.is_none());
        backend
            .write_recovery_document(&original, &recovery)
            .assert_value();
        let path = backend
            .paths(&original)
            .assert_value()
            .storage()
            .join(RECOVERY_FILE);
        let saved = std::fs::read(&path).assert_value();
        let head = std::fs::read(repo.workspace.join(".git/HEAD")).assert_value();
        let index = git_output(&repo.workspace, &["ls-files", "--stage"]);

        for (from, discard) in [
            (None, false),
            (Some(RunResumeFrom::Restart {}), false),
            (
                Some(RunResumeFrom::Checkpoint {
                    checkpoint_id: CheckpointId::new("entry-1").assert_value(),
                }),
                true,
            ),
        ] {
            let error = backend
                .resume_local(
                    RunResumeParams {
                        if_revision: None,
                        public_answer: None,
                        answer_actor: None,
                        discard_workspace_changes: None,
                        runtime: None,
                        part_id: original.clone(),
                        run_id: original.clone(),
                        successor_run_id: successor.clone(),
                        from,
                        connections: Default::default(),
                        connection_resolver: None,
                        github_token: None,
                        git_credentials: None,
                        commit_identity: None,
                        answer_vector_id: None,
                        commit_co_author: None,
                    },
                    discard,
                )
                .await
                .assert_error();
            assert!(matches!(error, NativeV2CliError::Usage(_)), "{error}");
            for expected in [
                "legacy local Git-delivery",
                "working branch",
                "git switch BRANCH",
                "new run",
                "--worktree",
            ] {
                assert!(error.to_string().contains(expected), "{error}");
            }
            assert!(!backend.run_storage(&successor).assert_value().exists());
            assert_eq!(std::fs::read(&path).assert_value(), saved);
            assert_eq!(
                std::fs::read(repo.workspace.join(".git/HEAD")).assert_value(),
                head
            );
            assert_eq!(git_output(&repo.workspace, &["ls-files", "--stage"]), index);
            assert_eq!(
                git_output(&repo.workspace, &["rev-parse", "feature/legacy"]),
                repo.base
            );
        }
    }
}

#[tokio::test]
async fn logical_vector_pages_seek_the_owning_range_and_reject_discarded_ids() {
    use openengine_cluster_protocol::RunVectorsParams;
    let root = TestDirectory::new("public-vector-seek");
    let backend = local_backend(root.path());
    let ids: Vec<_> = (0..3)
        .map(|_| RunId::new(uuid::Uuid::now_v7().to_string()))
        .collect();
    let mut ledgers = Vec::new();
    for (index, id) in ids.iter().enumerate() {
        let submission = contract_submission(id.as_str());
        ledgers.push(create_contract_run(&backend, id, &submission).await);
        let recovery = serde_json::from_value(json!({
            "submission":submission, "workspace":root.path(),
            "resumedFrom": index.checked_sub(1).map(|i| &ids[i]),
            "successorRunId":ids.get(index + 1),
        }))
        .assert_value();
        backend
            .write_recovery_document(id, &recovery)
            .assert_value();
    }
    let source = append_vectors(&ledgers[0], &ids[0], 3).await;
    for (index, next) in ids.iter().enumerate().skip(1) {
        crate::v2_run_ledger::vectors::inherit(
            &ledgers[index - 1],
            &ledgers[index],
            (&ids[index - 1], next),
            (
                None,
                Some(crate::native_v2_observability::lineage::part_cursor(
                    &ids[0],
                    &crate::v2_run_ledger::cursor_for(2),
                )),
            ),
        )
        .await
        .assert_value();
    }
    let own = append_vectors(&ledgers[2], &ids[2], 220).await;
    // Discovery must skip the root before the first page; inherited copies become
    // unreadable after that page, so subsequent public calls cannot replay them.
    poison_vector(
        &backend.paths(&ids[0]).assert_value().ledger(),
        &ids[0],
        &source[0],
    );
    assert!(matches!(backend.run_vectors(None, RunVectorsParams {
        run_id:ids[0].clone(), part_id:None, after:Some(source[2].clone()), limit:None,
    }).await, Err(NativeV2CliError::Remote { code, .. }) if code == openengine_cluster_protocol::NOT_FOUND));
    let mut after = Some(source[1].clone());
    let mut actual = Vec::new();
    loop {
        let page = backend
            .run_vectors(
                None,
                RunVectorsParams {
                    run_id: ids[0].clone(),
                    part_id: None,
                    after,
                    limit: Some(100),
                },
            )
            .await
            .assert_value();
        assert!(
            page.vectors
                .iter()
                .all(|v| v.run_id == ids[0] && v.part_id == ids[2])
        );
        actual.extend(page.vectors.into_iter().map(|v| v.id));
        after = page.next_after;
        if after.is_none() {
            break;
        }
        for id in &ids {
            poison_vector(&backend.paths(id).assert_value().ledger(), id, &source[0]);
        }
        poison_vector(
            &backend.paths(&ids[2]).assert_value().ledger(),
            &ids[2],
            &own[0],
        );
    }
    assert_eq!(actual, own);
    assert!(!actual.contains(&source[2]));
}

fn poison_vector(path: &Path, run: &RunId, id: &openengine_cluster_protocol::VectorId) {
    rusqlite::Connection::open(path).assert_value().execute(
        "UPDATE v2_run_events SET event_json = json_set(event_json, '$.vector.kind', 'unreadable_old_vector')
         WHERE run_id = ?1 AND json_extract(event_json, '$.vector.id') = ?2",
        [run.as_str(), id.as_str()],
    ).assert_value();
}

async fn append_vectors(
    ledger: &dyn RunLedger,
    run: &RunId,
    count: usize,
) -> Vec<openengine_cluster_protocol::VectorId> {
    let mut ids = Vec::new();
    for _ in 0..count {
        let event = crate::v2_run_ledger::vector_event(
            run,
            openengine_cluster_protocol::RunVectorContent::SuspendRequest {},
        )
        .assert_value();
        let crate::v2_run_ledger::RunEvent::Vector { vector } = &event else {
            unreachable!()
        };
        ids.push(vector.id.clone());
        ledger.append(run, vec![event]).await.assert_value();
    }
    ids
}
