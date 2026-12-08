//! Antigravity: the adapter holds what its tool calls selected until the hook before the next
//! model call of the same conversation takes it.

use super::*;

fn before_model_call(conversation: &str) -> Value {
    json!({"hookEventName":"PreInvocation","conversationId":conversation})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_next_model_call_of_the_conversation_takes_its_memory_and_the_steers_due() {
    let (hooks, ledger, run, invocation) = steered_conversation(&[]).await;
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
    let (_, delivery) = hooks.tool_delivery(call).await;
    waiting.open("c-1");
    waiting.hold(delivery);
    // Recorded after the last tool call: the next model call picks it up itself.
    record_steer(ledger.as_ref(), &run, "Direction").await;
    await_steer(&hooks, &invocation, "Direction").await;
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
    let [memory, steer] = reply["injectSteps"].as_array().assert_value().as_slice() else {
        panic!("memory, then one steer message: {reply}");
    };
    assert_eq!(memory["systemMessage"]["systemMessage"], MEMORY);
    assert!(
        steer["userMessage"]
            .as_str()
            .assert_value()
            .contains("Direction")
    );
    // Taking the message showed it: the steer has its receipt and nothing is left for stdin.
    assert_eq!(received(ledger.as_ref(), &run).await, [1]);
    let left = waiting.take();
    assert!(left.steers.is_empty() && left.context.is_empty());
}

#[test]
fn the_helper_hands_antigravity_whole_texts_that_fit_one_answer_whatever_its_prompt() {
    let fixture = BrokerFixture::new();
    let waiting = Arc::new(NextCall::default());
    fixture
        ._hooks
        .broker
        .route(&invocation(), SteerRoute::NextCall(waiting.clone()));
    let delivery = |context: &str, steer: &str| HookDelivery {
        context: context.to_owned(),
        steer: steer.to_owned(),
        ..HookDelivery::default()
    };
    // Antigravity cuts a long injected message, so a long text arrives in several.
    let euros = format!("<steer>{}</steer>", "€".repeat(60_000));
    let large = format!("<steer>{}</steer>", "b".repeat(900 * 1024));
    waiting.open("c-1");
    waiting.hold(delivery(MEMORY, "<steer>First</steer>"));
    waiting.hold(delivery("", &euros));
    waiting.hold(delivery("", &large));
    let directory = tempfile::tempdir().assert_value();
    let path = capability_file(&fixture, directory.path());
    let event = json!({"hookEventName":"PreInvocation","conversationId":"c-1",
        "lastUserInput":"x".repeat(4 * 1024 * 1024)})
    .to_string();
    let answer = || {
        let mut output = Vec::new();
        broker::run_helper_io(&path, event.as_bytes(), &mut output).assert_value();
        serde_json::from_slice::<Value>(&output).assert_value()
    };
    let users = |steps: &Value| -> Vec<String> {
        let steps = steps["injectSteps"].as_array().assert_value();
        steps
            .iter()
            .filter_map(|step| step["userMessage"].as_str().map(str::to_owned))
            .collect()
    };
    // A timed-out callback returns an empty response and leaves its delivery pending.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let first = loop {
        let reply = answer();
        if reply != json!({}) {
            break reply;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "pending delivery never arrived"
        );
        std::thread::sleep(std::time::Duration::from_millis(25));
    };
    assert_eq!(
        first["injectSteps"][0],
        json!({"systemMessage":{"systemMessage":MEMORY}})
    );
    let messages = users(&first);
    assert_eq!(messages[0], "<steer>First</steer>");
    assert!(messages[1..].iter().all(|piece| piece.len() <= 160 * 1024));
    assert_eq!(messages[1..].concat(), format!("{euros}{large}"));
    assert_eq!(answer(), json!({}));
}

#[test]
fn an_answer_is_bounded_and_what_does_not_fit_waits_whole() {
    let huge = |mark: char| format!("<steer>{}</steer>", mark.to_string().repeat(9 << 20));
    let taken = Waiting {
        steers: vec![huge('c'), huge('d')],
        context: vec![MEMORY.to_owned()],
        ..Waiting::default()
    };
    let (handed, rest) = broker::fitting(taken);
    assert_eq!(handed.steers, [huge('c')]);
    assert_eq!(handed.context, [MEMORY]);
    assert_eq!(rest.steers, [huge('d')]);
    assert!(rest.context.is_empty());
}
