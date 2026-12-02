//! Antigravity: the adapter holds what its tool calls selected until the hook before the next
//! model call of the same conversation takes it.

use super::*;

fn before_model_call(conversation: &str) -> Value {
    json!({"hookEventName":"PreInvocation","conversationId":conversation})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_next_model_call_of_the_conversation_takes_what_its_tool_calls_selected() {
    let (hooks, ledger, run, invocation) = steered_conversation(&["Direction"]).await;
    let directory = tempfile::tempdir().assert_value();
    let waiting = Arc::new(NextCall::default());
    let installation = HookInstallation {
        invocation: &invocation,
        home: directory.path(),
        steers: SteerRoute::NextCall(waiting.clone()),
    };
    let cap = installed_capability(&hooks, installation, |_, _| Ok(()));
    let input = json!({"tool_name":"Read","session_id":"c-1"});
    let call = ToolCall {
        invocation: &invocation,
        input: &input,
        workspace: Path::new("/workspace"),
        steers: SteerCarrier::ShownMessage,
        context_kept: true,
    };
    let (query, delivery) = hooks.tool_delivery(call).await;
    waiting.hold(&query, delivery);
    let reply = tokio::task::spawn_blocking(move || {
        // A native subagent's model call takes nothing.
        assert_eq!(callback(&cap, &cap.token, before_model_call("c-2")), "");
        // A hand-over the hook never acknowledged leaves everything for the next call.
        let (offered, unacknowledged) =
            callback_response(&cap, &cap.token, before_model_call("c-1"));
        drop(unacknowledged);
        let taken = callback(&cap, &cap.token, before_model_call("c-1"));
        assert_eq!(taken, offered);
        assert_eq!(callback(&cap, &cap.token, before_model_call("c-1")), "");
        taken
    })
    .await
    .assert_value();
    let reply: Value = serde_json::from_str(&reply).assert_value();
    assert_eq!(reply["context"], MEMORY);
    let [steer] = reply["steers"].as_array().assert_value().as_slice() else {
        panic!("one steer message: {reply}");
    };
    assert!(steer.as_str().assert_value().contains("Direction"));
    // Taking the message showed it: the steer has its receipt and nothing is left for stdin.
    assert_eq!(received(ledger.as_ref(), &run).await, [1]);
    let left = waiting.take(None);
    assert!(left.steers.is_empty() && left.context.is_empty());
}

#[test]
fn the_helper_answers_antigravity_with_steps_whatever_the_size_of_its_prompt() {
    let fixture = BrokerFixture::new();
    let waiting = Arc::new(NextCall::default());
    fixture
        ._hooks
        .broker
        .route(&invocation(), SteerRoute::NextCall(waiting.clone()));
    let query = |conversation: &str| HookQuery {
        native_session_id: Some(conversation.to_owned()),
        ..broker::HookScope::new(&invocation(), Path::new("/workspace")).query(&json!({}))
    };
    let delivery = |context: &str, steer: &str| HookDelivery {
        context: context.to_owned(),
        steer: steer.to_owned(),
        ..HookDelivery::default()
    };
    waiting.hold(&query("c-1"), delivery(MEMORY, "<steer>First</steer>"));
    waiting.hold(&query("c-1"), delivery("", "<steer>Second</steer>"));
    let directory = tempfile::tempdir().assert_value();
    let path = capability_file(&fixture, directory.path());
    let event = json!({"hookEventName":"PreInvocation","conversationId":"c-1",
        "lastUserInput":"x".repeat(400 * 1024)});
    let mut output = Vec::new();
    broker::run_helper_io(&path, event.to_string().as_bytes(), &mut output).assert_value();
    let output: Value = serde_json::from_slice(&output).assert_value();
    assert_eq!(
        output,
        json!({"injectSteps":[
            {"systemMessage":{"systemMessage":MEMORY}},
            {"userMessage":"<steer>First</steer>"},
            {"userMessage":"<steer>Second</steer>"},
        ]})
    );
    // Nothing waits any more, so the next model call is told nothing.
    let mut output = Vec::new();
    broker::run_helper_io(&path, event.to_string().as_bytes(), &mut output).assert_value();
    assert_eq!(output, b"{}");
}
