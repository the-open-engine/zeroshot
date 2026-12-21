use super::*;
use crate::native_v2_contract::TokenUsageDelta;
use crate::native_v2_runner::DurableNodeEvent;

const EARLY_EXIT_SCRIPT: &str = r#"#!/bin/sh
set -eu
# A native server receives initialize before any turn input. Exit before acknowledging it.
IFS= read -r initialize
exec 0<&-
printf '%s\n' 'early provider exit contains sentinel-secret' >&2
exit 23
"#;

type CompletionResult = Result<crate::native_v2_contract::NodeCompletion, NodeRunnerError>;

fn adapter_with_paths(
    directory: &TestDirectory,
    executable: PathBuf,
    runtime_home: PathBuf,
) -> Arc<NativeV2CodexAdapter> {
    adapter_with_configuration(directory, CodexProvider::OpenAi, executable, runtime_home)
}

async fn failed_with_logs(
    adapter: Arc<NativeV2CodexAdapter>,
    environment: &[&str],
    values: &[(&str, String)],
) -> (NodeRunnerError, String) {
    let (error, logs, _) = failed_with_events(adapter, environment, values).await;
    (error, logs)
}

async fn failed_with_events(
    adapter: Arc<NativeV2CodexAdapter>,
    environment: &[&str],
    values: &[(&str, String)],
) -> (NodeRunnerError, String, Vec<Option<TokenUsageDelta>>) {
    let (admitted, runtime) = failure_runtime(adapter, environment).await;
    let handle = start(&runtime, &admitted, 1, values).await;
    let (completion, logs, usages) = complete_with_events(handle).await;
    (completion.err().assert_value(), logs, usages)
}

async fn complete_with_events(
    mut handle: NodeHandle,
) -> (CompletionResult, String, Vec<Option<TokenUsageDelta>>) {
    let mut durable = handle.take_initial_output().assert_value();
    let collect = async {
        let (mut logs, mut usages) = (Vec::new(), Vec::new());
        while let Ok(event) = durable.recv().await {
            match event {
                DurableNodeEvent::TokenUsage(usage) => usages.push(usage),
                DurableNodeEvent::Output { output, .. } => logs.push(output.text),
                DurableNodeEvent::DeliveryState(_) | DurableNodeEvent::DeliveryProgress(_) => {
                    panic!("unexpected delivery facts in Codex output")
                }
            }
        }
        (logs, usages)
    };
    let ((logs, usages), completion) = tokio::join!(collect, handle.completion());
    (completion, logs.join("\n"), usages)
}

async fn failure_runtime(
    adapter: Arc<NativeV2CodexAdapter>,
    environment: &[&str],
) -> (AdmittedRun, NativeNodeRunner) {
    let admitted = admitted(
        binding(SessionScope::Execution, environment),
        CodexProvider::OpenAi,
    )
    .await;
    let runtime = runner(&admitted, adapter);
    (admitted, runtime)
}

async fn failed_with_openai_key(adapter: Arc<NativeV2CodexAdapter>) -> (NodeRunnerError, String) {
    failed_with_logs(
        adapter,
        &["OPENAI_API_KEY"],
        &[("OPENAI_API_KEY", "fake-openai-key".to_owned())],
    )
    .await
}

fn assert_actionable_retry(error: &NodeRunnerError, logs: &str) {
    assert!(
        matches!(error, NodeRunnerError::ProviderFailure(RetryHint::Permanent, detail) if detail.contains("Codex provider failure:"))
    );
    assert_eq!(
        logs.matches("Codex provider failed; continuing once")
            .count(),
        1
    );
    assert!(!logs.contains("execution failed without provider detail"));
}

#[tokio::test]
async fn nonexistent_executable_reports_launch_detail_without_retry() {
    let directory = TestDirectory::new("codex-missing-executable");
    let runtime_home = directory.child("runtime-home");
    fs::create_dir_all(&runtime_home).assert_value();
    let adapter = adapter_with_paths(&directory, directory.child("missing-codex"), runtime_home);
    let (error, logs) = failed_with_openai_key(adapter).await;

    assert!(
        matches!(error, NodeRunnerError::ProviderFailure(RetryHint::Permanent, detail)
        if detail.contains("provider process could not start: process launch failed before start"))
    );
    assert!(!logs.contains("continuing once"));
}

#[tokio::test]
async fn early_exit_preserves_stdin_or_exit_detail_and_redacted_stderr() {
    let directory = TestDirectory::new("codex-early-exit");
    let executable = directory.write_executable("early-exit", EARLY_EXIT_SCRIPT);
    let runtime_home = directory.child("runtime-home");
    fs::create_dir_all(&runtime_home).assert_value();
    let adapter = adapter_with_paths(&directory, executable, runtime_home);
    let (error, logs, usages) = failed_with_events(
        adapter,
        &["OPENAI_API_KEY", "TEST_SECRET"],
        &[
            ("OPENAI_API_KEY", "fake-openai-key".to_owned()),
            ("TEST_SECRET", "sentinel-secret".to_owned()),
        ],
    )
    .await;

    assert_actionable_retry(&error, &logs);
    assert!(
        logs.contains("provider process exited with status 23"),
        "{logs}"
    );
    assert!(logs.contains("stderr: early provider exit contains [REDACTED]"));
    assert!(!logs.contains("sentinel-secret"));
    assert_eq!(usages, [None, None]);
}

#[tokio::test]
async fn delegated_thread_notifications_preserve_owned_turn_usage() {
    let directory = TestDirectory::new("codex-preterminal-thread-conflict-usage");
    let adapter = scripted_adapter_with(
        &directory,
        CodexProvider::OpenAi,
        "thread-conflict",
        r#"#!/bin/sh
set -eu
cat >/dev/null
printf '%s\n' '{"type":"thread.started","thread_id":"thread-one"}'
printf '%s\n' '{"type":"thread.started","thread_id":"thread-two"}'
printf '%s%s\n' \
  '{"type":"item.completed","item":{"type":"agent_message",' \
  '"text":"{\"response\":{\"answer\":42}}"}}'
printf '%s%s\n' \
  '{"type":"turn.completed","usage":{"input_tokens":43,"output_tokens":19,' \
  '"cached_input_tokens":13,"cache_write_input_tokens":5}}'
"#,
    );
    let (admitted, runtime) = failure_runtime(adapter, &["OPENAI_API_KEY"]).await;
    let handle = start(
        &runtime,
        &admitted,
        1,
        &[("OPENAI_API_KEY", "fake-openai-key".to_owned())],
    )
    .await;
    let (completion, logs, usages) = complete_with_events(handle).await;
    assert!(matches!(
        completion.assert_value().outcome,
        WorkerOutcome::Verified { .. }
    ));
    assert!(!logs.contains("continuing once"));
    assert_eq!(usages.len(), 1);
    let usage = usages[0].assert_value();
    assert_eq!(usage, token_usage(25, 19, Some(13), Some(5)));
}

#[tokio::test]
async fn private_home_setup_failure_is_actionable_without_retry() {
    let directory = TestDirectory::new("codex-private-home-failure");
    let runtime_home = directory.write("runtime-home", "not a directory");
    let executable = directory.write_executable("unused-codex", "#!/bin/sh\nexit 0\n");
    let adapter = adapter_with_paths(&directory, executable, runtime_home);
    let (error, logs) = failed_with_openai_key(adapter).await;

    assert!(
        matches!(error, NodeRunnerError::ProviderFailure(RetryHint::Permanent, detail)
        if detail.contains("provider process setup failed: process launch failed before start")
        && detail.contains("provider private home create failed"))
    );
    assert!(!logs.contains("continuing once"));
}
