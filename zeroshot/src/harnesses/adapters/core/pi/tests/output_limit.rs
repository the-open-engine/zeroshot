use super::*;
use crate::native_v2_runner::test_support::control;
use crate::native_v2_runner::{
    DriverControl, DurableNodeEvent, LiveOutputStream, NodeDriver, NodeRunnerError, RetryHint,
};
use openengine_cluster_protocol::WorkerOutcome;
use openengine_cluster_testkit::fixture::python3_script;
use serde_json::json;

fn message(stop: &str, text: Option<&str>) -> Value {
    let mut event = json!({"type":"message_end","message":{
        "role":"assistant","stopReason":stop,"usage":{"input":3,"output":5}}});
    if let Some(text) = text {
        event["message"]["content"] = json!([{"type":"text","text":text}]);
    }
    event
}

fn scripted_turns(directory: &TestDirectory, turns: Vec<Vec<Value>>) -> PiAdapter {
    let wire = serde_json::to_string(&json!(turns).to_string()).assert_value();
    process::scripted_adapter(
        directory,
        &python3_script(&format!(
            r#"#!/usr/bin/env python3
import json, pathlib, sys
attempt = 1
while pathlib.Path(f'prompt-{{attempt}}').exists():
    attempt += 1
pathlib.Path(f'prompt-{{attempt}}').write_text(sys.stdin.read())
pathlib.Path(f'args-{{attempt}}').write_text(json.dumps(sys.argv[1:]))
turns = json.loads({wire})
for event in turns[attempt - 1]:
    print(json.dumps(event))
"#
        )),
    )
}

fn invocation() -> DriverInvocation {
    super::invocation(
        agent_binding("claude-sonnet-4-5", None, SessionScope::NodeInstance, &[]),
        NodeRole::Worker,
        resolved(&[], &[]),
    )
}

async fn run(
    adapter: &PiAdapter,
    turn: DriverInvocation,
    control: DriverControl,
    mut durable: crate::native_v2_runner::DurableOutput,
) -> (
    Result<WorkerOutcome, NodeRunnerError>,
    Vec<DurableNodeEvent>,
) {
    let drain = tokio::spawn(async move {
        let mut events = Vec::new();
        while let Ok(event) = durable.recv().await {
            events.push(event);
        }
        events
    });
    let outcome = adapter.run(turn, control).await;
    (outcome, drain.await.assert_value())
}

fn logs(events: &[DurableNodeEvent]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            DurableNodeEvent::Output { output, .. } => Some(output.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn assert_attempts(directory: &TestDirectory, count: usize) {
    let first = directory.read("workspace/args-1");
    for attempt in 2..=count {
        assert_eq!(directory.read(&format!("workspace/args-{attempt}")), first);
        assert_eq!(
            directory.read(&format!("workspace/prompt-{attempt}")),
            "Continue"
        );
    }
    assert!(
        !directory
            .child(&format!("workspace/prompt-{}", count + 1))
            .exists()
    );
}

#[tokio::test]
async fn length_stops_continue_with_a_new_answer_without_requesting_json_correction() {
    for text in [
        None,
        Some(""),
        Some("{\"response\":"),
        Some("still working"),
        Some("{\"response\":null}"),
        Some("{\"response\":\"truncated\"}"),
    ] {
        let directory = TestDirectory::new("pi-output-limit-recovery");
        let adapter = scripted_turns(
            &directory,
            vec![
                vec![
                    message("stop", Some("{\"response\":null}")),
                    message("length", text),
                ],
                vec![message(
                    "stop",
                    Some("{\"response\":\"finished the work\"}"),
                )],
            ],
        );
        let mut turn = invocation();
        turn.response = NodeResponseContract::Worker {
            output: PayloadType::String,
        };
        let (_cancel, control, durable) = control();
        let (outcome, events) = run(&adapter, turn, control, durable).await;
        assert!(
            matches!(outcome, Ok(WorkerOutcome::Verified { output, .. }) if output == "finished the work")
        );
        assert_attempts(&directory, 2);
        let text = logs(&events);
        assert!(text.contains("output token limit"), "{text}");
        assert!(text.contains("continuing once"), "{text}");
        assert!(!text.contains("requesting correction"), "{text}");
        let usage = events
            .iter()
            .filter_map(|event| match event {
                DurableNodeEvent::TokenUsage(usage) => Some(usage.assert_value()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(usage.len(), 2);
        assert_eq!(
            (usage[0].input_tokens.get(), usage[0].output_tokens.get()),
            (6, 10)
        );
        assert_eq!(
            (usage[1].input_tokens.get(), usage[1].output_tokens.get()),
            (3, 5)
        );
    }
}

#[tokio::test]
async fn repeated_length_or_a_spent_budget_fails_with_the_output_limit_cause() {
    for prior_failure in [false, true] {
        let directory = TestDirectory::new("pi-output-limit-exhausted");
        let first = if prior_failure {
            vec![
                json!({"type":"auto_retry_start","attempt":1}),
                json!({"type":"message_end","message":{
                    "role":"assistant","stopReason":"error","errorMessage":"transient"}}),
            ]
        } else {
            vec![message("length", Some("{\"response\":null}"))]
        };
        let adapter = scripted_turns(&directory, vec![first, vec![message("length", None)]]);
        let (_cancel, control, durable) = control();
        let (outcome, events) = run(&adapter, invocation(), control, durable).await;
        let Err(NodeRunnerError::ProviderFailure(RetryHint::Permanent, detail)) = outcome else {
            panic!("expected terminal exhaustion, got {outcome:?}");
        };
        assert!(detail.contains("output token limit"), "{detail}");
        assert!(detail.contains("retry attempts exhausted"), "{detail}");
        assert_attempts(&directory, 2);
        assert!(!logs(&events).contains("requesting correction"));
    }
}

#[tokio::test]
async fn unsafe_replay_does_not_continue_a_length_stop() {
    for unsafe_state in ["restored", "active_tool"] {
        let directory = TestDirectory::new("pi-output-limit-unsafe");
        let adapter = scripted_turns(&directory, vec![vec![message("length", None)]]);
        let (_cancel, control, durable) = control();
        match unsafe_state {
            "restored" => control.mark_conversation_restored(),
            "active_tool" => control.provider_tool(false),
            _ => unreachable!(),
        }
        let (outcome, events) = run(&adapter, invocation(), control, durable).await;
        let detail = outcome.unwrap_err().to_string();
        assert!(detail.contains("output token limit"), "{detail}");
        assert_attempts(&directory, 1);
        assert!(!logs(&events).contains("requesting correction"));
        assert!(!events.iter().any(|event| matches!(event,
            DurableNodeEvent::Output { output, .. } if matches!(output.stream, LiveOutputStream::ProviderRetry(_)))));
    }
}

#[tokio::test]
async fn cancellation_during_output_limit_recovery_never_starts_a_second_turn() {
    let directory = TestDirectory::new("pi-output-limit-cancelled");
    let adapter = scripted_turns(&directory, vec![vec![message("length", None)]]);
    let (cancel, control, mut durable) = control();
    let drain = tokio::spawn(async move {
        let mut events = Vec::new();
        while let Ok(event) = durable.recv().await {
            if matches!(&event, DurableNodeEvent::Output { output, .. }
                if matches!(output.stream, LiveOutputStream::ProviderRetry(Some(_))))
            {
                cancel.send(true).assert_value();
            }
            events.push(event);
        }
        events
    });
    let outcome = adapter.run(invocation(), control).await;
    let events = drain.await.assert_value();
    assert!(
        matches!(outcome, Err(NodeRunnerError::Cancelled)),
        "{outcome:?}"
    );
    assert_attempts(&directory, 1);
    assert!(logs(&events).contains("output token limit"));
    assert!(!logs(&events).contains("requesting correction"));
}

#[tokio::test]
async fn runner_preserves_usage_and_node_instance_sessions_without_a_correction_exchange() {
    use crate::native_v2_contract::{RuntimeLane, RuntimePlan};
    use crate::native_v2_runner::{NativeNodeRunner, NodeRunner};
    use openengine_cluster_testkit::fixture::run_size;

    for repeated_length in [false, true] {
        let directory = TestDirectory::new("pi-output-limit-runner");
        let complete = message("stop", Some("{\"response\":null}"));
        let adapter = Arc::new(scripted_turns(
            &directory,
            vec![
                vec![message("length", Some("{\"response\":null}"))],
                vec![if repeated_length {
                    message("length", None)
                } else {
                    complete.clone()
                }],
                vec![complete],
            ],
        ));
        let mut admitted = crate::native_v2_runner::test_support::admitted();
        admitted.runtime = RuntimePlan::new(
            RuntimeLane::new("pi", "anthropic").assert_value(),
            run_size("medium"),
            admitted.runtime.nodes().clone(),
        );
        let runner = NativeNodeRunner::new(&admitted, adapter.clone(), adapter).assert_value();
        let mut handle = runner
            .start(crate::native_v2_runner::test_support::request(
                "pi-output-limit",
                "looped",
                (1, 1),
            ))
            .await
            .assert_value();
        let mut output = handle.take_initial_output().assert_value();
        let (events, outcome) = tokio::join!(
            async {
                let mut events = Vec::new();
                while let Ok(event) = output.recv().await {
                    events.push(event);
                }
                events
            },
            handle.completion()
        );
        let text = logs(&events);
        assert!(text.contains("output token limit"), "{text}");
        assert!(!text.contains("requesting correction"), "{text}");
        let usage = events
            .iter()
            .filter_map(|event| match event {
                DurableNodeEvent::TokenUsage(Some(usage)) => Some(usage),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(usage.len(), 2);
        assert_eq!(
            usage
                .iter()
                .map(|usage| usage.input_tokens.get())
                .sum::<u64>(),
            6
        );
        assert_eq!(
            usage
                .iter()
                .map(|usage| usage.output_tokens.get())
                .sum::<u64>(),
            10
        );
        assert_attempts(&directory, 2);
        if repeated_length {
            assert!(
                outcome
                    .unwrap_err()
                    .to_string()
                    .contains("output token limit")
            );
        } else {
            assert!(
                matches!(outcome.assert_value().outcome, WorkerOutcome::Verified { output, .. } if output.is_null())
            );
            // The loop revisits its session with the ordinary node prompt, without a prior
            // mechanical correction telling the model to close unfinished work.
            let mut next = runner
                .start(crate::native_v2_runner::test_support::request(
                    "pi-output-limit",
                    "looped",
                    (1, 2),
                ))
                .await
                .assert_value();
            let mut output = next.take_initial_output().assert_value();
            let (_, outcome) = tokio::join!(
                async { while output.recv().await.is_ok() {} },
                next.completion()
            );
            outcome.assert_value();
            assert_eq!(
                directory.read("workspace/args-3"),
                directory.read("workspace/args-1")
            );
            assert_eq!(
                directory.read("workspace/prompt-3"),
                directory.read("workspace/prompt-1")
            );
            assert!(!directory.child("workspace/prompt-4").exists());
        }
        runner.close_run(&RunId::new("pi-output-limit")).await;
    }
}
