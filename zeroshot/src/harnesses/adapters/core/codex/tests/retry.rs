use super::*;

const RETRY_SCRIPT_PREFIX: &str = r#"#!/bin/sh
set -eu
prompt=$(cat)
printf '%s\n' "$HOME" "$TMPDIR" "$PWD" >> "$STATE_PATH.files"
if [ -e "$STATE_PATH" ]; then attempt=2; else attempt=1; : > "$STATE_PATH"; fi
printf '%s' "$prompt" > "$STATE_PATH.prompt.$attempt"
{
  printf 'rpc=%s\nthread=%s\n' "$CODEX_FIXTURE_REQUEST" "$CODEX_FIXTURE_THREAD"
  for argument in "$@"; do printf 'arg=%s\n' "$argument"; done
} > "$STATE_PATH.args.$attempt"
if [ "$attempt" = 1 ]; then
  if [ "$NO_FIRST_SESSION" != true ]; then
    printf '%s\n' '{"type":"thread.started","thread_id":"retry-thread"}'
  fi
  printf '%s\n' '{"type":"turn.started"}'
  printf '%s%s%s\n' \
    '{"type":"item.completed","item":{"type":"command_execution",' \
    '"command":"cargo test","aggregated_output":"hidden sentinel-secret",' \
    '"exit_code":1,"status":"failed"}}'
  printf '%s%s\n' \
    '{"type":"turn.failed","usage":{"input_tokens":13,"output_tokens":5},' \
    '"error":{"message":"provider lost sentinel-secret"}}'
  exit 1
fi
printf '%s\n' '{"type":"thread.started","thread_id":"retry-thread"}'
printf '%s\n' '{"type":"turn.started"}'
if [ "$FAIL_TWICE" = true ]; then
  printf '%s\n' '{"type":"turn.failed","error":{"message":"provider still unavailable"}}'
  exit 1
fi
printf '%s%s\n' \
  '{"type":"item.completed","item":{"type":"file_change",' \
  '"changes":[{"path":"src/lib.rs","kind":"update"}],"status":"completed"}}'
"#;

const PROCESS_FAILURE_SCRIPT_PREFIX: &str = r#"#!/bin/sh
set -eu
cat > /dev/null
if [ ! -e "$STATE_PATH" ]; then
  : > "$STATE_PATH"
  printf '%s\n' '{"type":"thread.started","thread_id":"process-retry-thread"}'
  printf '%s\n' 'provider stderr contains sentinel-secret' >&2
  exit 17
fi
printf '%s\n' '{"type":"thread.started","thread_id":"process-retry-thread"}'
"#;

const CLEAN_EXIT_INCOMPLETE_SCRIPT_PREFIX: &str = r#"#!/bin/sh
set -eu
prompt=$(cat)
if [ ! -e "$STATE_PATH" ]; then
  : > "$STATE_PATH"
  printf '%s\n' '{"type":"thread.started","thread_id":"clean-exit-retry-thread"}'
  printf '%s\n' 'clean-exit stderr contains sentinel-secret' >&2
  exit 0
fi
printf '%s' "$prompt" > "$STATE_PATH.prompt.2"
printf '%s\n' '{"type":"thread.started","thread_id":"clean-exit-retry-thread"}'
"#;

#[test]
fn retry_fixture_resolves_utilities_from_path() {
    let directory = TestDirectory::new("codex-fixture-utility-path");
    directory.write_executable("cat", "#!/bin/sh\nprintf 'prompt from PATH utility'\n");
    let state = directory.child("state");
    let output = std::process::Command::new("/bin/sh")
        .args(["-c", RETRY_SCRIPT_PREFIX])
        .env_clear()
        .env("PATH", directory.path())
        .env("HOME", directory.path())
        .env("TMPDIR", directory.path())
        .env("STATE_PATH", &state)
        .env("NO_FIRST_SESSION", "false")
        .env("FAIL_TWICE", "false")
        .env("CODEX_FIXTURE_REQUEST", "thread/start")
        .env("CODEX_FIXTURE_THREAD", "")
        .current_dir(directory.path())
        .output()
        .assert_value();
    // The first authored turn fails after reading its prompt, independently of utility layout.
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stdout).contains("\"type\":\"turn.failed\""));
    assert_eq!(directory.read("state.prompt.1"), "prompt from PATH utility");
}

async fn codex_retry_runtime(
    directory: &TestDirectory,
    scope: SessionScope,
) -> (AdmittedRun, NativeNodeRunner, PathBuf) {
    let state = directory.child("retry-state");
    let script = script_with_success(RETRY_SCRIPT_PREFIX);
    let adapter = scripted_adapter_with(
        directory,
        CodexProvider::OpenAi,
        "codex-retry-script",
        &script,
    );
    let admitted = admitted(
        binding(
            scope,
            &[
                "FAIL_TWICE",
                "NO_FIRST_SESSION",
                "OPENAI_API_KEY",
                "STATE_PATH",
                "TEST_SECRET",
            ],
        ),
        CodexProvider::OpenAi,
    )
    .await;
    let runtime = runner(&admitted, adapter);
    (admitted, runtime, state)
}

fn retry_values(state: &Path, fail_twice: bool, no_first_session: bool) -> Vec<(&str, String)> {
    vec![
        ("FAIL_TWICE", fail_twice.to_string()),
        ("NO_FIRST_SESSION", no_first_session.to_string()),
        ("OPENAI_API_KEY", "fake-openai-key".to_owned()),
        ("STATE_PATH", state.display().to_string()),
        ("TEST_SECRET", "sentinel-secret".to_owned()),
    ]
}

async fn process_retry_logs(label: &str, script_prefix: &str) -> String {
    let directory = TestDirectory::new(label);
    let state = directory.child("retry-state");
    let script = script_with_success(script_prefix);
    let adapter = scripted_adapter_with(&directory, CodexProvider::OpenAi, label, &script);
    let admitted = admitted(
        binding(
            SessionScope::Execution,
            &["OPENAI_API_KEY", "STATE_PATH", "TEST_SECRET"],
        ),
        CodexProvider::OpenAi,
    )
    .await;
    let runtime = runner(&admitted, adapter);
    let handle = start(
        &runtime,
        &admitted,
        1,
        &[
            ("OPENAI_API_KEY", "fake-openai-key".to_owned()),
            ("STATE_PATH", state.display().to_string()),
            ("TEST_SECRET", "sentinel-secret".to_owned()),
        ],
    )
    .await;
    complete_verified_with_logs(handle).await
}

#[tokio::test]
async fn terminal_error_continues_once_in_the_same_session() {
    let directory = TestDirectory::new("codex-provider-retry");
    let (admitted, runtime, state) = codex_retry_runtime(&directory, SessionScope::Execution).await;
    let handle = start(&runtime, &admitted, 1, &retry_values(&state, false, false)).await;
    let rendered = complete_verified_with_logs(handle).await;
    assert_eq!(
        fs::read_to_string(state.with_extension("prompt.2")).assert_value(),
        "Continue"
    );
    assert!(
        rendered
            .contains("Codex tool call: command_execution id=unknown status=unknown\ncargo test")
    );
    assert!(rendered.contains("status=failed exit=1"));
    assert!(rendered.contains("hidden [REDACTED]"));
    assert!(rendered.contains("Codex provider failure: provider lost [REDACTED]"));
    assert!(rendered.contains("Codex provider failed; continuing once"));
    assert!(rendered.contains("Codex tool completed: file_change"));
    assert!(rendered.contains(r#""kind":"update","path":"src/lib.rs""#));
    assert!(!rendered.contains("sentinel-secret"));
    let paths = fs::read_to_string(state.with_extension("files")).assert_value();
    let paths = paths.lines().collect::<Vec<_>>();
    assert_eq!(&paths[..3], &paths[3..]);
    assert!(!Path::new(paths[0]).exists());
    assert!(!Path::new(paths[1]).exists());
    assert!(Path::new(paths[2]).exists());
}

#[tokio::test]
async fn terminal_failure_usage_is_recorded_before_the_retry() {
    let directory = TestDirectory::new("codex-provider-retry-usage");
    let (admitted, runtime, state) = codex_retry_runtime(&directory, SessionScope::Execution).await;
    let mut handle = start(&runtime, &admitted, 1, &retry_values(&state, false, false)).await;
    let mut output = handle.take_initial_output().assert_value();

    let failed_usage = output.recv_usage().await.assert_value().assert_value();
    assert_eq!(failed_usage.input_tokens.get(), 13);
    assert_eq!(failed_usage.output_tokens.get(), 5);
    assert_eq!(output.recv_usage().await.assert_value(), None);
    assert!(matches!(
        handle.completion().await.assert_value().outcome,
        WorkerOutcome::Verified { .. }
    ));
}

#[tokio::test]
async fn unmetered_retry_preserves_the_native_threads_usage_baseline() {
    const SCRIPT: &str = r#"#!/bin/sh
set -eu
cat >/dev/null
resumed=false
for argument in "$@"; do
  if [ "$argument" = resume ]; then resumed=true; fi
done
if [ ! -e "$STATE_PATH" ]; then
  : > "$STATE_PATH"
  printf '%s%s\n' \
    '{"type":"turn.failed","usage":{"input_tokens":13,"output_tokens":5},' \
    '"error":{"message":"failed without a resumable thread ID"}}'
  exit 1
fi
printf '%s\n' '{"type":"thread.started","thread_id":"new-thread"}'
printf '%s%s\n' \
  '{"type":"item.completed","item":{"type":"agent_message",' \
  '"text":"{\"response\":{\"answer\":42}}"}}'
if [ -e "$STATE_PATH.recovered" ]; then
  printf '%s\n' '{"type":"turn.completed","usage":{"input_tokens":20,"output_tokens":8}}'
else
  : > "$STATE_PATH.recovered"
  printf '%s\n' '{"type":"turn.completed"}'
fi
"#;
    let directory = TestDirectory::new("codex-new-thread-usage");
    let state = directory.child("state");
    let (admitted, runtime) = openai_scripted_runtime(
        &directory,
        OpenAiScript {
            scope: SessionScope::NodeInstance,
            environment: &["OPENAI_API_KEY", "STATE_PATH"],
            name: "new-thread-usage",
            body: SCRIPT,
        },
    )
    .await;
    let values = [
        ("OPENAI_API_KEY", "fake-openai-key".to_owned()),
        ("STATE_PATH", state.display().to_string()),
    ];
    let mut first = start(&runtime, &admitted, 1, &values).await;
    let mut first_output = first.take_initial_output().assert_value();
    assert!(matches!(
        first.completion().await.assert_value().outcome,
        WorkerOutcome::Verified { .. }
    ));
    assert_eq!(
        first_output.recv_usage().await.assert_value(),
        Some(token_usage(13, 5, None, None))
    );
    assert_eq!(first_output.recv_usage().await.assert_value(), None);

    let mut second = start(&runtime, &admitted, 2, &values).await;
    let mut second_output = second.take_initial_output().assert_value();
    assert!(matches!(
        second.completion().await.assert_value().outcome,
        WorkerOutcome::Verified { .. }
    ));
    assert_eq!(
        second_output.recv_usage().await.assert_value(),
        Some(token_usage(7, 3, None, None)),
        "the resumed thread retains its latest measured baseline across an unmetered retry"
    );
}

#[tokio::test]
async fn thread_response_retains_identity_without_a_redundant_started_notification() {
    let directory = TestDirectory::new("codex-provider-retry-no-session");
    let (admitted, runtime, state) =
        codex_retry_runtime(&directory, SessionScope::NodeInstance).await;
    let mut handle = start(&runtime, &admitted, 1, &retry_values(&state, false, true)).await;

    assert!(matches!(
        handle.completion().await.assert_value().outcome,
        WorkerOutcome::Verified { .. }
    ));
    assert_eq!(
        fs::read_to_string(state.with_extension("prompt.2")).assert_value(),
        "Continue"
    );
    assert!(
        fs::read_to_string(state.with_extension("args.2"))
            .assert_value()
            .contains("rpc=thread/resume")
    );
}

#[tokio::test]
async fn terminal_error_is_retried_only_once() {
    let directory = TestDirectory::new("codex-provider-retry-limit");
    let (admitted, runtime, state) = codex_retry_runtime(&directory, SessionScope::Execution).await;
    let mut handle = start(&runtime, &admitted, 1, &retry_values(&state, true, false)).await;

    assert!(
        matches!(handle.completion().await, Err(NodeRunnerError::ProviderFailure(RetryHint::Permanent, ref detail))
        if detail.contains("provider still unavailable"))
    );
    assert!(state.with_extension("prompt.2").exists());
    assert!(!state.with_extension("prompt.3").exists());
}

#[tokio::test]
async fn message_only_usage_limit_is_limited_to_one_unclassified_continuation() {
    // Native errors without a stable kind remain unclassified.
    // A usage-looking message cannot authorize machine-readable classification.
    let directory = TestDirectory::new("codex-message-only-quota");
    let state = directory.child("retry-state");
    let script = script_with_success(
        &RETRY_SCRIPT_PREFIX
            .replace(
                "provider lost sentinel-secret",
                "You’ve hit your usage limit; try again at 5:08 PM sentinel-secret",
            )
            .replace(
                "provider still unavailable",
                "You’ve hit your usage limit; try again at 5:08 PM",
            ),
    );
    let adapter = scripted_adapter_with(&directory, CodexProvider::OpenAi, "codex-quota", &script);
    let admitted = admitted(
        binding(
            SessionScope::Execution,
            &[
                "FAIL_TWICE",
                "NO_FIRST_SESSION",
                "OPENAI_API_KEY",
                "STATE_PATH",
                "TEST_SECRET",
            ],
        ),
        CodexProvider::OpenAi,
    )
    .await;
    let runtime = runner(&admitted, adapter);
    let mut handle = start(&runtime, &admitted, 1, &retry_values(&state, true, false)).await;
    let mut output = handle.take_initial_output().assert_value();
    let collect = async {
        let mut logs = String::new();
        while let Ok(event) = output.recv().await {
            if let crate::native_v2_runner::DurableNodeEvent::Output { output, .. } = event {
                logs.push_str(&output.text);
            }
        }
        logs
    };
    let (logs, result) = tokio::join!(collect, handle.completion());
    assert!(
        matches!(result, Err(NodeRunnerError::ProviderFailure(RetryHint::Permanent, detail)) if detail.contains("5:08 PM"))
    );
    assert!(logs.contains("continuing once"));
    assert_eq!(
        fs::read_to_string(state.with_extension("prompt.2")).assert_value(),
        "Continue"
    );
}

#[tokio::test]
async fn process_failure_detail_and_stderr_are_preserved_before_retry() {
    let rendered = process_retry_logs(
        "codex-process-failure-script",
        PROCESS_FAILURE_SCRIPT_PREFIX,
    )
    .await;
    assert!(rendered.contains("provider process exited with status 17"));
    assert!(rendered.contains("stderr: provider stderr contains [REDACTED]"));
    assert!(!rendered.contains("execution failed without provider detail"));
    assert!(!rendered.contains("sentinel-secret"));
}

#[tokio::test]
async fn clean_exit_incomplete_stream_preserves_stderr_and_retries() {
    let rendered = process_retry_logs(
        "codex-clean-exit-incomplete-script",
        CLEAN_EXIT_INCOMPLETE_SCRIPT_PREFIX,
    )
    .await;
    assert!(rendered.contains("Codex output ended without a terminal turn event"));
    assert!(rendered.contains("stderr: clean-exit stderr contains [REDACTED]"));
    assert!(rendered.contains("Codex provider failed; continuing once"));
    assert!(!rendered.contains("execution failed without provider detail"));
    assert!(!rendered.contains("sentinel-secret"));
}

#[tokio::test]
async fn exhausted_provider_failure_reopens_a_node_instance_session_for_retry() {
    let directory = TestDirectory::new("codex-verifier-session-replacement");
    let (admitted, runtime, state) =
        codex_retry_runtime(&directory, SessionScope::NodeInstance).await;
    let mut failed = start(&runtime, &admitted, 1, &retry_values(&state, true, false)).await;
    assert!(
        matches!(failed.completion().await, Err(NodeRunnerError::ProviderFailure(RetryHint::Permanent, ref detail))
        if detail.contains("provider still unavailable"))
    );
    assert!(
        fs::read_to_string(state.with_extension("args.2"))
            .assert_value()
            .contains("rpc=thread/resume")
    );

    let retry = start(&runtime, &admitted, 2, &retry_values(&state, false, false)).await;
    complete_verified_with_logs(retry).await;
    assert!(
        !fs::read_to_string(state.with_extension("args.2"))
            .assert_value()
            .contains("rpc=thread/resume")
    );
}
