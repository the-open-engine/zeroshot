use super::*;
use crate::native_v2_capsule::{NativeCapsuleNodeEndpoint, RemoteCapsuleNodeRunner};
use crate::native_v2_observability::NativeV2Observability;
use crate::native_v2_cli::{BuiltinGraphTemplate, TemplateDelivery};
use openengine_cluster_protocol::{RunStatus, RunStatusParams};

const QUOTA: &str = "Claude usage quota exhausted (status=rejected, type=five_hour, resetsAt=2030-01-01T00:00:00Z). Resume with `zeroshot resume RUN_ID` after provider usage becomes available.";

#[tokio::test]
async fn builtin_review_failure_preserves_quota_node_reset_and_resume_guidance_in_status() {
    for remote in [false, true] {
        let driver = FakeDriver::scripted([
            (
                "worker",
                vec![Behavior::Complete {
                    delay: Duration::ZERO,
                    outcome: WorkerOutcome::Verified {
                        output: json!({"reviewResponses":[],"reviewContext":"Focused checks passed."}),
                        artifacts: Vec::new(),
                    },
                }],
            ),
            (
                "acceptance",
                vec![Behavior::Complete {
                    delay: Duration::ZERO,
                    outcome: WorkerOutcome::Verifier {
                        output: Value::Null,
                        signals: BTreeMap::from([(
                            "verdict".parse().assert_value(),
                            "accepted".parse().assert_value(),
                        )]),
                        diagnostic: json!({"message":"accepted"}),
                        artifacts: Vec::new(),
                    },
                }],
            ),
            (
                "code",
                vec![Behavior::Fail(NodeRunnerError::QuotaExhausted(
                    QUOTA.into(),
                ))],
            ),
        ]);
        let mut harness = harness(
            BuiltinGraphTemplate::SoftwareChange
                .materialize(TemplateDelivery::None)
                .assert_value(),
            json!({"task":"test quota exhaustion"}),
            driver.clone(),
        )
        .await;
        if remote {
            let endpoint = NativeCapsuleNodeEndpoint::new(harness.supervisor.runner.clone());
            harness.supervisor.runner = Arc::new(RemoteCapsuleNodeRunner::new(Arc::new(endpoint)));
        }
        let terminal = harness.supervisor.drive().await.assert_value();
        let TerminalResult::Failed {
            reason,
            context: Some(ref context),
            ..
        } = terminal
        else {
            panic!("expected terminal failure context")
        };
        assert_eq!(reason.as_str(), "review_failed");
        assert!(context.recorded.iter().any(|failure| {
            failure
                .execution
                .as_ref()
                .is_some_and(|execution| execution.node.as_str() == "code")
                && failure.message.as_str().contains(QUOTA)
        }));
        assert_eq!(driver.starts("worker"), 1);
        assert_eq!(driver.starts("code"), 1);
        let stored = stored_run(&harness.ledger).await;
        let code = stored
            .snapshot
            .executions
            .values()
            .find(|node| node.reference.node.as_str() == "code")
            .assert_value();
        assert_eq!(
            code.outcome(),
            Some(&WorkerOutcome::declared_failure(WorkerErrorCode::Refusal))
        );
        let status = NativeV2Observability::new(harness.ledger.clone())
            .status(RunStatusParams::new(stored.snapshot.run_id.clone()))
            .await
            .assert_value();
        assert!(
            matches!(status.status, RunStatus::Finished { terminal_result, .. }
            if Some(&terminal_result) == stored.snapshot.terminal.as_ref())
        );
    }
}

#[tokio::test]
async fn authored_refusal_recovery_remains_in_control() {
    let worker = step("worker", 1_000);
    let route = json!({
        "kind":"choice", "name":"handle_refusal", "state":null_type(),
        "promotedStatePaths":[], "branches":[{
            "when":{"kind":"in","value":{"name":"worker","source":"error"},"labels":["refusal"]},
            "node":step("recovery", 1_000)
        }], "otherwise":{"kind":"fail","name":"unexpected","reason":"unexpected_failure"}
    });
    let driver = FakeDriver::scripted([(
        "worker",
        vec![Behavior::Fail(NodeRunnerError::QuotaExhausted(
            QUOTA.into(),
        ))],
    )]);
    let harness = harness(
        graph(
            sequence(vec![worker, route, succeed("done")], null_type()),
            null_type(),
        ),
        Value::Null,
        driver.clone(),
    )
    .await;
    assert!(matches!(
        harness.supervisor.drive().await.assert_value(),
        TerminalResult::Succeeded { .. }
    ));
    assert_eq!(driver.starts("worker"), 1);
    assert_eq!(driver.starts("recovery"), 1);
}

#[tokio::test]
async fn authored_loop_can_revisit_a_quota_refusal_without_a_global_cooldown() {
    let driver = FakeDriver::scripted([(
        "worker",
        vec![
            Behavior::Fail(NodeRunnerError::QuotaExhausted(QUOTA.into())),
            Behavior::Fail(NodeRunnerError::QuotaExhausted(QUOTA.into())),
        ],
    )]);
    let repeated = json!({
        "kind":"loop", "name":"authored_recovery", "state":null_type(),
        "maxIterations":2, "promotedStatePaths":[], "body":step("worker", 1_000),
        "until":{"kind":"not","guard":{"kind":"in","value":{"name":"worker","source":"error"},"labels":["refusal"]}}
    });
    let harness = harness(
        graph(
            sequence(vec![repeated, succeed("done")], null_type()),
            null_type(),
        ),
        Value::Null,
        driver.clone(),
    )
    .await;
    assert!(matches!(
        harness.supervisor.drive().await.assert_value(),
        TerminalResult::Succeeded { .. }
    ));
    assert_eq!(driver.starts("worker"), 2);
}

#[cfg(unix)]
#[tokio::test]
async fn codex_native_quota_refuses_once_despite_two_authored_attempts() {
    use crate::native_v2_codex::{NativeV2CodexAdapter, NativeV2CodexConfig};
    use crate::native_v2_candidate::test_support::TestDirectory;
    use crate::execution::process::HostedProcessPool;
    let directory = TestDirectory::new("codex-quota-supervisor");
    let executable = directory.write_executable(
        "codex",
        &openengine_cluster_testkit::fixture::python3_script(include_str!(
            "../../harnesses/adapters/core/codex/tests/app_server.py"
        )),
    );
    let mut worker = verifier("worker", 15_000);
    worker["attempts"] = json!(2);
    let mut harness = harness(
        graph(
            sequence(vec![worker, succeed("done")], null_type()),
            null_type(),
        ),
        Value::Null,
        FakeDriver::scripted([]),
    )
    .await;
    let admitted = stored_run(&harness.ledger).await.admitted;
    let runtime_home = directory.child("runtime");
    std::fs::create_dir(&runtime_home).assert_value();
    let adapter = Arc::new(NativeV2CodexAdapter::new_local(NativeV2CodexConfig {
        provider: crate::native_v2_contract::CodexProvider::OpenAi,
        executable,
        workspace: directory.path().to_owned(),
        runtime_home,
        local_user: None,
        native_environment: Default::default(),
        base_environment: BTreeMap::from([
            ("OPENAI_API_KEY".to_owned(), "credential-value".to_owned()),
            ("SCENARIO".to_owned(), "usageLimitExceeded".to_owned()),
            (
                "CAPTURE_PATH".to_owned(),
                directory.child("requests").display().to_string(),
            ),
        ]),
        search_path: std::env::var("PATH").assert_value(),
        process_pool: HostedProcessPool::new(10_002, 10_002, 20_000).assert_value(),
    }));
    harness.supervisor.runner =
        Arc::new(NativeNodeRunner::new(&admitted, adapter.clone(), adapter).assert_value());
    assert!(matches!(
        harness.supervisor.drive().await.assert_value(),
        TerminalResult::Failed { .. }
    ));
    assert_eq!(directory.read("requests").lines().count(), 1);
    let stored = stored_run(&harness.ledger).await;
    let worker = stored
        .snapshot
        .executions
        .values()
        .find(|entry| entry.reference.node.as_str() == "worker")
        .assert_value();
    assert_eq!(
        worker.outcome(),
        Some(&WorkerOutcome::declared_failure(WorkerErrorCode::Refusal))
    );
    let diagnostic = format!("{:?}", stored.snapshot.terminal);
    assert!(
        diagnostic.contains("zeroshot resume RUN_ID"),
        "{diagnostic}"
    );
    assert!(!diagnostic.contains("credential-value"));
}
