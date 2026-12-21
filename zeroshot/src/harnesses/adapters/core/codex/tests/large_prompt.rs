use super::*;

#[tokio::test]
async fn stdout_is_drained_while_a_multiframe_prompt_is_delivered_in_full() {
    let directory = TestDirectory::new("codex-large-prompt");
    let capture = directory.child("prompt-size");
    let adapter = app_server::native_adapter(&directory);
    let admitted = admitted(
        binding(
            SessionScope::Execution,
            &["CAPTURE_PATH", "OPENAI_API_KEY", "SCENARIO"],
        ),
        CodexProvider::OpenAi,
    )
    .await;
    let runtime = runner(&admitted, adapter);
    let values = [
        ("CAPTURE_PATH", capture.display().to_string()),
        ("OPENAI_API_KEY", "fake-openai-key".to_owned()),
        ("SCENARIO", "large-prompt".to_owned()),
    ];
    let mut large_request = request(&admitted, 1, &values);
    large_request.invocation.input = json!({"task": "x".repeat(8 * 1024 * 1024)});
    let handle = runtime.start(large_request).await.assert_value();

    complete_verified_with_logs(handle).await;
    let delivered = fs::read_to_string(capture)
        .assert_value()
        .trim()
        .parse::<usize>()
        .assert_value();
    assert!(delivered > 8 * 1024 * 1024);
}
