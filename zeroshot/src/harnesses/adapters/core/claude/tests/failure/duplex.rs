use super::*;

const LARGE_INPUT_BYTES: usize = 9 * 1024 * 1024;

const INPUT_FAILURE_FIRST: &str = r#"
set -eu
printf '%s\n' '{"type":"system","subtype":"init","session_id":"duplex-session"}'
printf '%s%s%s%s%s\n' \
  '{"type":"result","subtype":"success","is_error":false,' \
  '"session_id":"duplex-session","structured_output":{"response":"ignored"},' \
  '"usage":{"input_tokens":23,"output_tokens":9,' \
  '"cache_read_input_tokens":17,"cache_creation_input_tokens":5},' \
  '"model_usage_since_last_result":{"model":{"inputTokens":23,"outputTokens":9,"cacheReadInputTokens":17,"cacheCreationInputTokens":5}}}'
exec 0<&-
sleep 30
"#;

const OUTPUT_FAILURE_FIRST: &str = r#"
set -eu
if [ ! -e duplex.state ]; then
  : > duplex.state
  printf '%s\n' '{"type":"system","subtype":"init","session_id":"duplex-session"}'
  printf '%s\n' '{"type":"system","subtype":"api_retry","attempt":1,"max_retries":3,"error":"overloaded"}'
  printf '%s%s%s%s%s\n' \
    '{"type":"result","subtype":"success","is_error":false,' \
    '"session_id":"duplex-session","structured_output":{"response":"ignored"},' \
    '"usage":{"input_tokens":23,"output_tokens":9,' \
    '"cache_read_input_tokens":17,"cache_creation_input_tokens":5},' \
    '"model_usage_since_last_result":{"model":{"inputTokens":23,"outputTokens":9,"cacheReadInputTokens":17,"cacheCreationInputTokens":5}}}'
  exec 1>&-
  sleep 1
  exec 0<&-
  sleep 30
fi
head -n 1 > retry.prompt
for argument in "$@"; do printf '%s\n' "$argument" >> retry.args; done
printf '%s\n' '{"type":"system","subtype":"init","session_id":"duplex-session"}'
printf '%s%s\n' \
  '{"type":"result","subtype":"success","is_error":false,"session_id":"duplex-session",' \
  '"structured_output":{"response":"done"},"usage":{},"modelUsage":null}'
"#;

#[test]
fn duplex_fixtures_resolve_sleep_from_path() {
    for (script, arguments) in [
        (INPUT_FAILURE_FIRST, "30\n"),
        (OUTPUT_FAILURE_FIRST, "1\n30\n"),
    ] {
        let workspace = TestDirectory::new("claude-duplex-utility-path");
        workspace.write_executable(
            "sleep",
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >> sleep.args\nif [ \"$1\" = 30 ]; then exit 19; fi\nexit 0\n",
        );
        let output = std::process::Command::new("/bin/sh")
            .args(["-c", script])
            .env_clear()
            .env("PATH", workspace.path())
            .current_dir(workspace.path())
            .output()
            .assert_value();
        assert_eq!(output.status.code(), Some(19));
        assert_eq!(workspace.read("sleep.args"), arguments);
        assert!(String::from_utf8_lossy(&output.stdout).contains("\"type\":\"result\""));
    }
}

#[tokio::test]
async fn input_failure_wins_while_the_unfinished_transcript_is_drained() {
    let workspace = TestDirectory::new("claude-duplex-input-first");
    write_claude_script(&workspace, INPUT_FAILURE_FIRST);
    let (logs, usages) = anthropic_failure_capture(
        &workspace,
        SessionScope::Execution,
        Some(json!("x".repeat(LARGE_INPUT_BYTES))),
    )
    .await;

    assert!(logs.contains("provider process input failed"));
    assert_eq!(usages.len(), 1);
    assert_token_usage(usages.first().copied().flatten(), [23, 9, 17, 5]);
}

#[tokio::test]
async fn completed_output_cannot_mask_input_failure_and_retry_metadata() {
    let workspace = TestDirectory::new("claude-duplex-output-first");
    write_claude_script(&workspace, OUTPUT_FAILURE_FIRST);
    let handle = start_anthropic_input(&workspace, json!("x".repeat(LARGE_INPUT_BYTES))).await;
    let (captured, completion) = complete_with_durable(handle).await;

    assert_verified_completion(completion, json!("done"));
    assert!(
        captured
            .logs
            .join("\n")
            .contains("provider process input failed")
    );
    assert_eq!(captured.usages.len(), 2);
    assert_token_usage(captured.usages.first().copied().flatten(), [23, 9, 17, 5]);
    assert_eq!(captured.usages.get(1).copied().flatten(), None);
    assert_eq!(prompt_text(&workspace.read("retry.prompt")), "Continue");
    let arguments = workspace.read("retry.args");
    assert!(arguments.lines().any(|argument| argument == "--resume"));
    assert!(
        arguments
            .lines()
            .any(|argument| argument == "duplex-session")
    );
}
