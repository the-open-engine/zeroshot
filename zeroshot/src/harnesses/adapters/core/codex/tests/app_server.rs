use super::*;
use std::time::Duration;
use crate::native_v2_runner::{DurableNodeEvent, NodeDriver, test_support};

pub(super) fn native_adapter(directory: &TestDirectory) -> Arc<NativeV2CodexAdapter> {
    let executable = directory.write_executable(
        "native-app-server",
        &openengine_cluster_testkit::fixture::python3_script(include_str!("app_server.py")),
    );
    let home = directory.child("runtime-home");
    fs::create_dir(&home).assert_value();
    adapter_with_configuration(directory, CodexProvider::OpenAi, executable, home)
}

async fn run_scenario(
    scenario: &str,
) -> (
    TestDirectory,
    String,
    Result<WorkerOutcome, NodeRunnerError>,
) {
    let directory = TestDirectory::new("native-codex-app-server");
    let adapter = native_adapter(&directory);
    let admitted = admitted(
        binding(
            SessionScope::Execution,
            &["CAPTURE_PATH", "SCENARIO", "OPENAI_API_KEY"],
        ),
        CodexProvider::OpenAi,
    )
    .await;
    let runtime = runner(&admitted, adapter);
    let values = [
        (
            "CAPTURE_PATH",
            directory.child("requests").display().to_string(),
        ),
        ("SCENARIO", scenario.to_owned()),
        ("OPENAI_API_KEY", "credential-value".to_owned()),
    ];
    let (logs, result) = tokio::time::timeout(
        Duration::from_secs(15),
        complete_with_logs(start(&runtime, &admitted, 1, &values).await),
    )
    .await
    .assert_value();
    (directory, logs, result)
}

#[tokio::test]
async fn native_terminal_rejections_skip_continuation_and_keep_redacted_reset_hints() {
    for scenario in ["usageLimitExceeded", "unauthorized", "modelNotFound"] {
        let (directory, logs, result) = run_scenario(scenario).await;
        match (scenario, result) {
            ("usageLimitExceeded", Err(NodeRunnerError::QuotaExhausted(detail))) => {
                assert!(detail.contains("zeroshot resume RUN_ID"));
                assert!(detail.contains("3pm [REDACTED]; No date or timezone"));
            }
            ("unauthorized", Err(NodeRunnerError::AuthenticationRequired(_)))
            | ("modelNotFound", Err(NodeRunnerError::ModelUnavailable(_))) => {}
            (_, result) => panic!("unexpected native result: {result:?}"),
        }
        assert_eq!(directory.read("requests").lines().count(), 1);
        assert!(!logs.contains("continuing once"));
        assert!(!logs.contains("credential-value"));
    }
}

#[tokio::test]
async fn retrying_and_unknown_errors_keep_existing_recovery_semantics() {
    for scenario in ["retry", "unknown-recovery", "other"] {
        let (directory, logs, result) = run_scenario(scenario).await;
        if matches!(scenario, "retry" | "unknown-recovery") {
            assert!(matches!(
                result.assert_value(),
                WorkerOutcome::Verified { .. }
            ));
            assert_eq!(directory.read("requests").lines().count(), 1);
            assert!(!logs.contains("usage quota exhausted"));
        } else {
            assert!(matches!(
                result,
                Err(NodeRunnerError::ProviderFailure(RetryHint::Permanent, _))
            ));
            assert_eq!(directory.read("requests").lines().count(), 2);
            assert!(logs.contains("continuing once"));
        }
    }
}

async fn subscription_attempt(scenario: &str) -> (usize, Result<WorkerOutcome, NodeRunnerError>) {
    let directory = TestDirectory::new("codex-native-subscription-retry");
    let mut config = native_adapter(&directory).config.clone();
    let codex_home = directory.child("codex-home");
    fs::create_dir(&codex_home).assert_value();
    config.local_user = Some(NativeV2CodexUser {
        home: directory.path().to_owned(),
        codex_home,
    });
    let adapter = Arc::new(NativeV2CodexAdapter::new_for_test(config));
    let capture_path = directory.child("requests").display().to_string();
    let values = [
        ("SCENARIO", scenario.to_owned()),
        ("CAPTURE_PATH", capture_path),
    ];
    let mut worker = binding(SessionScope::Execution, &["CAPTURE_PATH", "SCENARIO"]);
    if scenario == "lost-verification" {
        crate::harnesses::native_config::tests::set(
            &mut worker,
            json!({"args":["--color","never"]}),
        );
    }
    let admitted = admitted(worker, CodexProvider::OpenAi).await;
    let runtime = runner(&admitted, adapter);
    let (logs, result) = tokio::time::timeout(
        Duration::from_secs(20),
        complete_with_logs(start(&runtime, &admitted, 1, &values).await),
    )
    .await
    .assert_value();
    assert!(logs.contains("subscription exhausted"), "{logs}");
    assert!(!logs.contains("private-account"));
    (directory.read("requests").lines().count(), result)
}

#[tokio::test]
async fn native_subscription_wait_rechecks_usage_before_resuming_the_failed_turn() {
    let (attempts, result) = subscription_attempt("subscription").await;
    assert!(matches!(
        result.assert_value(),
        WorkerOutcome::Verified { .. }
    ));
    assert_eq!(attempts, 2);
}

#[tokio::test]
async fn interrupted_account_check_cannot_restart_a_configured_agent() {
    let (attempts, result) = subscription_attempt("lost-verification").await;
    assert!(
        matches!(
            result,
            Err(NodeRunnerError::ProviderFailure(RetryHint::Permanent, _))
        ),
        "{result:?}"
    );
    assert_eq!(attempts, 1);
}

#[tokio::test]
async fn rejected_start_retries_the_unaccepted_prompt_instead_of_sending_continue() {
    let (directory, logs, result) = run_scenario("reject-start").await;
    result.assert_value_with(&logs);
    let requests = directory.read("requests");
    let inputs: Vec<_> = requests
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).assert_value()["params"]["input"].clone())
        .collect();
    assert_eq!(inputs.len(), 2);
    assert!(inputs[0][0]["text"].is_string());
    assert_eq!(inputs[0], inputs[1]);
}

#[tokio::test]
async fn typed_throttle_continues_the_failed_turn_in_the_original_thread() {
    let (directory, logs, result) = run_scenario("rateLimitExceeded").await;
    assert!(matches!(
        result.assert_value_with(&logs),
        WorkerOutcome::Verified { .. }
    ));
    let requests = directory.read("requests");
    assert_eq!(requests.lines().count(), 2);
    assert!(requests.lines().last().assert_value().contains("Continue"));
    assert!(logs.contains("Retrying in"), "{logs}");
    assert!(!logs.contains("credential-value"));
}

#[tokio::test]
async fn malformed_foreign_and_exited_servers_settle_without_hanging() {
    for scenario in ["malformed", "foreign", "exit", "missing-thread"] {
        let (_, _, result) = run_scenario(scenario).await;
        // A foreign completion leaves the owning turn without a terminal response.
        if matches!(scenario, "foreign" | "exit") {
            assert!(
                matches!(
                    result,
                    Err(NodeRunnerError::DriverDetail(ref detail))
                        if detail.contains("ended without a terminal turn event")
                ),
                "{scenario}: {result:?}"
            );
        } else {
            assert!(matches!(
                result,
                Err(NodeRunnerError::ProviderFailure(RetryHint::Permanent, _))
            ));
        }
    }
}

async fn wait_for_file(path: &Path) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !path.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .assert_value();
}

#[tokio::test]
async fn live_usage_replaces_corrections_and_reconciles_after_completion_or_native_interrupt() {
    for scenario in ["usage", "interrupt"] {
        let directory = TestDirectory::new("native-codex-live-usage");
        let adapter = native_adapter(&directory);
        let mut invocation = test_support::null_worker_invocation(
            test_support::request("usage", "worker", (1, 1)),
            Arc::new(CodexSession::new()),
        );
        invocation.response = crate::native_v2_runner::NodeResponseContract::Worker { output: serde_json::from_value(json!({"kind":"record","fields":{"answer":{"type":{"kind":"integer"},"required":true}}})).assert_value() };
        invocation.environment = invocation
            .environment
            .clone()
            .with_variables(&BTreeMap::from([
                (
                    environment_name("OPENAI_API_KEY"),
                    "credential-value".to_owned(),
                ),
                (environment_name("SCENARIO"), scenario.to_owned()),
                (
                    environment_name("CAPTURE_PATH"),
                    directory.child("requests").display().to_string(),
                ),
            ]));
        let session = Arc::new(CodexSession::new());
        invocation.session = session;
        let (cancel, control, mut durable) = test_support::control_with_capacity(32);
        let observer = control.clone();
        let task = tokio::spawn(async move { adapter.run(invocation, control).await });
        wait_for_file(&directory.child("requests.ready")).await;
        tokio::time::timeout(Duration::from_secs(5), async {
            while observer
                .observed_token_usage()
                .is_none_or(|usage| usage.output_tokens.get() != 10)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .assert_value();
        assert!(!task.is_finished());
        assert_eq!(
            observer.observed_token_usage().assert_value(),
            token_usage(70, 10, Some(20), Some(10))
        );
        if scenario == "interrupt" {
            cancel.send_replace(true);
        } else {
            directory.write("requests.release", "go");
        }
        let result = tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .assert_value()
            .assert_value();
        if scenario == "interrupt" {
            assert_eq!(result, Err(NodeRunnerError::Cancelled));
            let interruption =
                fs::read_to_string(directory.child("requests.interrupted")).assert_value();
            assert!(interruption.contains("native-turn"));
        } else {
            assert!(matches!(
                result.assert_value(),
                WorkerOutcome::Verified { .. }
            ));
        }
        drop(observer);
        let mut usage = Vec::new();
        while let Ok(event) = durable.recv().await {
            if let DurableNodeEvent::TokenUsage(value) = event {
                usage.push(value);
            }
        }
        assert_eq!(
            usage,
            vec![Some(if scenario == "interrupt" {
                token_usage(80, 11, Some(20), Some(10))
            } else {
                token_usage(100, 13, Some(20), Some(10))
            })]
        );
    }
}

#[tokio::test]
#[ignore = "requires a configured Codex 0.178.0 account and an isolated matrix fixture copy"]
async fn native_app_server_smoke() {
    let directory = TestDirectory::new("codex-native-smoke");
    let executable = std::env::var_os("ZEROSHOT_TEST_CODEX_EXECUTABLE").assert_value();
    let workspace = std::env::var_os("ZEROSHOT_TEST_CODEX_WORKSPACE").assert_value();
    let user_home = PathBuf::from(std::env::var_os("HOME").assert_value());
    let codex_home =
        std::env::var_os("CODEX_HOME").map_or_else(|| user_home.join(".codex"), PathBuf::from);
    assert!(
        codex_home.is_dir(),
        "prepared native CODEX_HOME is required"
    );
    let previous_auth = fs::read(codex_home.join("auth.json")).ok();
    let previous_config = fs::read(codex_home.join("config.toml")).ok();
    let environment = crate::native_v2_capsule::provider_process::LocalHarnessEnvironment::new(
        std::env::vars().collect(),
    );
    let base_environment = std::env::vars()
        .filter(|(name, _)| {
            matches!(
                name.as_str(),
                "HTTP_PROXY"
                    | "HTTPS_PROXY"
                    | "ALL_PROXY"
                    | "NO_PROXY"
                    | "http_proxy"
                    | "https_proxy"
                    | "all_proxy"
                    | "no_proxy"
                    | "SSL_CERT_FILE"
                    | "SSL_CERT_DIR"
                    | "REQUESTS_CA_BUNDLE"
                    | "NODE_EXTRA_CA_CERTS"
            )
        })
        .collect();
    let runtime_home = directory.child("runtime");
    fs::create_dir(&runtime_home).assert_value();
    let adapter = Arc::new(NativeV2CodexAdapter::new_local(NativeV2CodexConfig {
        provider: CodexProvider::OpenAi,
        executable: executable.into(),
        workspace: workspace.into(),
        runtime_home,
        local_user: Some(NativeV2CodexUser {
            home: user_home,
            codex_home: codex_home.clone(),
        }),
        native_environment: environment,
        base_environment,
        search_path: std::env::var("PATH").assert_value(),
        process_pool: HostedProcessPool::new(10_002, 10_002, 20_000).assert_value(),
    }));
    let model =
        std::env::var("ZEROSHOT_TEST_CODEX_MODEL").unwrap_or_else(|_| "gpt-5.6-sol".to_owned());
    let extra = directory.child("additional-root");
    fs::create_dir(&extra).assert_value();
    let mut binding = binding_with_model(&model, SessionScope::NodeInstance, &[]);
    crate::harnesses::native_config::tests::set(
        &mut binding,
        json!({"args":["--approve-for-me","--add-dir",extra,"--add-dir=."]}),
    );
    let admitted = admitted(binding, CodexProvider::OpenAi).await;
    let runtime = runner(&admitted, adapter);
    for execution in [1, 2] {
        let mut request = request(&admitted, execution, &[]);
        request.invocation.input = json!({"task":"Run npm test in the current workspace. Do not change files. Return answer 42 in the required JSON response."});
        let (logs, completion) = tokio::time::timeout(
            Duration::from_secs(180),
            complete_with_logs(runtime.start(request).await.assert_value()),
        )
        .await
        .assert_value();
        assert!(
            matches!(completion.assert_value_with(&logs), WorkerOutcome::Verified { output, .. } if output == json!({"answer":42}))
        );
    }
    assert!(
        fs::read(codex_home.join("auth.json")).ok() == previous_auth,
        "native login changed the user's saved credentials"
    );
    assert!(
        fs::read(codex_home.join("config.toml")).ok() == previous_config,
        "native turn changed the user's configuration"
    );
}

#[tokio::test]
async fn resumed_thread_response_cannot_switch_native_identity() {
    let (directory, _, result) = run_scenario("changed-thread").await;
    assert!(
        matches!(result, Err(NodeRunnerError::ProviderFailure(RetryHint::Permanent, ref detail)) if detail.contains("did not match the resumed session")),
        "{result:?}"
    );
    assert_eq!(directory.read("requests").lines().count(), 1);
}
