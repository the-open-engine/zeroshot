use super::*;

const RETAINED_THREAD_SCRIPT: &str = r#"#!/bin/sh
set -eu
cat > /dev/null
{
  for argument in "$@"; do printf 'arg=%s\n' "$argument"; done
  printf '%s\n' '---'
} >> "$CAPTURE_PATH"
if [ ! -e "$STATE_PATH" ]; then
  : > "$STATE_PATH"
  printf '%s\n' '{"type":"thread.started","thread_id":"retained-thread"}'
  printf '%s%s\n' \
    '{"type":"item.completed","item":{"type":"agent_message",' \
    '"text":"{\"response\":{\"answer\":42}}"}}'
else
  printf '%s%s\n' \
    '{"type":"item.completed","item":{"type":"agent_message",' \
    '"text":"{\"response\":{\"answer\":43}}"}}'
fi
printf '%s\n' '{"type":"turn.completed"}'
"#;

async fn assert_two_turn_outputs(
    runtime: &NativeNodeRunner,
    admitted: &AdmittedRun,
    values: &[(&str, String)],
) {
    for (execution, expected) in [(1, 42), (2, 43)] {
        let mut handle = start(runtime, admitted, execution, values).await;
        assert!(matches!(
            handle.completion().await.assert_value().outcome,
            WorkerOutcome::Verified { output, .. } if output == json!({"answer":expected})
        ));
    }
}

#[tokio::test]
async fn long_provider_thread_id_survives_and_resumes_exactly() {
    let directory = TestDirectory::new("codex-long-thread-id");
    let capture = directory.child("capture");
    let thread_id = format!("thread-{}", "x".repeat(1024));
    let (admitted, runtime) = openai_runtime(
        &directory,
        SessionScope::NodeInstance,
        &["CAPTURE_PATH", "OPENAI_API_KEY", "THREAD_ID"],
    )
    .await;
    let values = [
        ("CAPTURE_PATH", capture.display().to_string()),
        ("OPENAI_API_KEY", "fake-openai-key".to_owned()),
        ("THREAD_ID", thread_id.clone()),
    ];

    assert_two_turn_outputs(&runtime, &admitted, &values).await;

    let capture = fs::read_to_string(capture).assert_value();
    assert_eq!(capture.matches("rpc=thread/resume").count(), 1);
    assert_eq!(capture.matches(&format!("thread={thread_id}\n")).count(), 1);
}

#[tokio::test]
async fn retained_resume_allows_a_turn_without_an_observed_thread_id() {
    let directory = TestDirectory::new("codex-retained-thread");
    let capture = directory.child("capture");
    let state = directory.child("state");
    let (admitted, runtime) = openai_scripted_runtime(
        &directory,
        OpenAiScript {
            scope: SessionScope::NodeInstance,
            environment: &["CAPTURE_PATH", "OPENAI_API_KEY", "STATE_PATH"],
            name: "retained-thread",
            body: RETAINED_THREAD_SCRIPT,
        },
    )
    .await;
    let values = [
        ("CAPTURE_PATH", capture.display().to_string()),
        ("OPENAI_API_KEY", "fake-openai-key".to_owned()),
        ("STATE_PATH", state.display().to_string()),
    ];
    assert_two_turn_outputs(&runtime, &admitted, &values).await;

    let capture = fs::read_to_string(capture).assert_value();
    assert_eq!(capture.matches("rpc=thread/resume\n").count(), 1);
    assert_eq!(capture.matches("thread=retained-thread\n").count(), 1);
}

#[tokio::test]
async fn node_instance_session_resumes_after_late_exit_or_forced_release() {
    for teardown in ["exit 1", "sleep 30"] {
        let directory = TestDirectory::new("codex-resume-after-release");
        let capture = directory.child("capture");
        let state = directory.child("state");
        let script = format!("{RETAINED_THREAD_SCRIPT}\n{teardown}\n");
        let (admitted, runtime) = openai_scripted_runtime(
            &directory,
            OpenAiScript {
                scope: SessionScope::NodeInstance,
                environment: &["CAPTURE_PATH", "OPENAI_API_KEY", "STATE_PATH"],
                name: "resume-after-release",
                body: &script,
            },
        )
        .await;
        let values = [
            ("CAPTURE_PATH", capture.display().to_string()),
            ("OPENAI_API_KEY", "fake-openai-key".to_owned()),
            ("STATE_PATH", state.display().to_string()),
        ];
        tokio::time::timeout(
            std::time::Duration::from_secs(15),
            assert_two_turn_outputs(&runtime, &admitted, &values),
        )
        .await
        .assert_value_with("both turns must settle after bounded release");
        let capture = fs::read_to_string(capture).assert_value();
        assert_eq!(capture.matches("rpc=thread/resume\n").count(), 1);
        assert_eq!(capture.matches("thread=retained-thread\n").count(), 1);
    }
}
