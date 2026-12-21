use futures_util::FutureExt;
use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::json;
use tokio::sync::mpsc::unbounded_channel;

use super::*;

fn event(name: &str, payload: Value) -> Vec<u8> {
    let mut line = json!({"event": name, name: payload})
        .to_string()
        .into_bytes();
    line.push(b'\n');
    line
}

fn init() -> Vec<u8> {
    b"{\"event\":\"init\",\"conversation_id\":\"c-1\",\"init\":{}}\n".to_vec()
}

fn step(payload: Value) -> Vec<u8> {
    event("step_update", payload)
}

fn result(payload: Value) -> Vec<u8> {
    event("result", payload)
}

fn transcript() -> AntigravityTranscript {
    AntigravityTranscript::new(vec!["secret-value".to_owned()])
}

fn usage(input: u64, output: u64) -> Value {
    json!({"input_tokens": input, "output_tokens": output, "cache_read_tokens": 7})
}

fn failed(transcript: AntigravityTranscript) -> ProviderTurnFailure {
    match transcript.finish(None).assert_value() {
        ProviderAttempt::Failed(failure) => failure,
        ProviderAttempt::Complete(result) => panic!("unexpected answer {}", result.message),
    }
}

#[test]
fn a_turn_settles_from_its_result_with_usage_summed_over_model_requests() {
    let mut transcript = transcript();
    let mut text = Vec::new();
    for chunk in [
        init(),
        step(json!({"step_type":"agent_response","state":"DONE","usage":usage(100, 10)})),
        step(json!({"step_type":"agent_response","state":"ACTIVE","text_delta":"the secret-"})),
        step(
            json!({"step_type":"agent_response","state":"DONE","text_delta":"value is out",
                    "usage":usage(20, 5)}),
        ),
        step(json!({"step_type":"finish","state":"DONE"})),
        result(
            json!({"conversation_id":"c-1","status":"SUCCESS","response":"ignored",
                      "structured_output":{"response":null},"usage":usage(1, 1)}),
        ),
    ] {
        text.extend(transcript.push(&chunk));
    }
    assert!(transcript.is_success());
    let total = transcript.token_usage().assert_value();
    assert_eq!(
        (total.input_tokens.get(), total.output_tokens.get()),
        (120, 15)
    );
    assert_eq!(total.cache_read_input_tokens.assert_value().get(), 14);
    let text = text
        .iter()
        .map(|emission| emission.text.as_str())
        .collect::<String>();
    assert!(
        text.contains("is out") && !text.contains("secret-value"),
        "{text}"
    );
    let ProviderAttempt::Complete(answer) = transcript.finish(None).assert_value() else {
        panic!("a successful result is the answer");
    };
    assert_eq!(answer.session_id.as_deref(), Some("c-1"));
    assert_eq!(answer.message, r#"{"response":null}"#);
}

#[test]
fn the_last_result_is_the_answer_and_each_later_turn_reports_its_queued_message() {
    let (events, mut seen) = unbounded_channel();
    let mut transcript = transcript().reporting(events);
    for chunk in [
        init(),
        // The prompt's own step opens no later turn.
        step(json!({"step_type":"user_input","state":"DONE"})),
        result(json!({"status":"SUCCESS","response":"first"})),
        step(json!({"step_type":"user_input","state":"DONE"})),
        // A user message a hook injects inside a turn is no queued message either.
        step(json!({"step_type":"user_input","state":"DONE"})),
        result(json!({"status":"SUCCESS","response":"second"})),
    ] {
        transcript.push(&chunk);
    }
    let mut signalled = Vec::new();
    while let Ok(event) = seen.try_recv() {
        signalled.push(event);
    }
    assert_eq!(
        signalled,
        [TurnSignal::Result, TurnSignal::Taken, TurnSignal::Result].map(TurnEvent::Signal)
    );
    let ProviderAttempt::Complete(answer) = transcript.finish(None).assert_value() else {
        panic!("the later turn succeeded");
    };
    assert_eq!(answer.message, "second");
}

#[test]
fn the_end_of_stdout_releases_the_stdin_side_of_a_turn_without_a_result() {
    let (events, mut reported) = unbounded_channel();
    let mut transcript = transcript().reporting(events);
    transcript.push(&init());
    assert!(reported.try_recv().is_err() && !reported.is_closed());
    transcript.finish_stream();
    assert_eq!(reported.recv().now_or_never(), Some(None));
}

#[test]
fn a_further_turn_without_a_result_never_answers_with_the_earlier_turns() {
    let mut transcript = transcript();
    transcript.push(&init());
    transcript.push(&result(json!({"status":"SUCCESS","response":"first"})));
    transcript.push(&step(json!({"step_type":"user_input","state":"DONE"})));
    assert!(!transcript.is_success());
    let failure = failed(transcript);
    assert_eq!(failure.diagnostic, "Antigravity ended without a result");
    assert!(failure.hint.is_none());
}

#[test]
fn a_failed_model_request_is_logged_while_antigravity_retries_it() {
    let mut transcript = transcript();
    transcript.push(&init());
    let logged = transcript
        .push(&step(json!({"step_type":"error_message","state":"DONE"})))
        .iter()
        .map(|emission| emission.text.as_str())
        .collect::<String>();
    assert!(
        logged.contains("Antigravity reported a failed model request"),
        "{logged}"
    );
}

#[test]
fn a_failed_turn_without_an_error_text_is_described_by_its_status() {
    let mut transcript = transcript();
    transcript.push(&init());
    transcript.push(&result(json!({"status":"ERROR"})));
    // What the turn reported and what the process reported are joined for a cleanup failure.
    let cleanup = transcript
        .failure_diagnostic(Some("exited with status 1"))
        .assert_value();
    assert!(
        cleanup.contains("ERROR") && cleanup.contains("exited with status 1"),
        "{cleanup}"
    );
    assert_eq!(failed(transcript).diagnostic, "ERROR");
}

#[test]
fn a_turn_whose_input_was_not_fully_written_is_not_retried() {
    let mut transcript = transcript();
    transcript.push(&init());
    transcript.push(&result(
        json!({"status":"ERROR","error":"agent executor error"}),
    ));
    transcript.observe_stderr(b"AGY_ERROR: {\"status\":\"UNAVAILABLE\",\"retryable\":true}\n");
    let attempt = transcript
        .finish(Some(ProviderProcessFailure {
            kind: ProviderProcessFailureKind::IncompleteInput,
            detail: "provider input was not fully written".to_owned(),
        }))
        .assert_value();
    let ProviderAttempt::Failed(failure) = attempt else {
        panic!("a failed result is no answer");
    };
    assert!(failure.hint.is_none());
}

#[test]
fn a_failed_result_never_returns_an_earlier_turns_text() {
    let mut transcript = transcript();
    transcript.push(&init());
    transcript.push(&result(json!({"status":"SUCCESS","response":"first"})));
    transcript.push(&result(json!({"status":"ERROR","response":"first",
                                   "error":"agent executor error near secret-value"})));
    assert!(!transcript.is_success());
    let failure = failed(transcript);
    assert_eq!(failure.diagnostic, "agent executor error near [REDACTED]");
    assert!(failure.hint.is_none(), "no structured retry advice");
    assert_eq!(failure.session_id.as_deref(), Some("c-1"));
}

#[test]
fn a_turn_without_a_result_or_with_a_failed_process_is_no_answer() {
    let mut silent = transcript();
    silent.push(b"not json\n{\"event\":\"later-version-event\"}\n");
    assert_eq!(
        failed(silent).diagnostic,
        "Antigravity ended without a result"
    );

    let mut answered = transcript();
    answered.push(&result(json!({"status":"SUCCESS","response":"answer"})));
    let attempt = answered
        .finish(Some(ProviderProcessFailure {
            kind: ProviderProcessFailureKind::Stderr,
            detail: "provider process exited with status 2".to_owned(),
        }))
        .assert_value();
    let ProviderAttempt::Failed(failure) = attempt else {
        panic!("a process that failed after its answer has no usable answer");
    };
    assert!(failure.hint.is_none());
}

#[test]
fn provider_rejections_are_classified_from_antigravitys_own_markers() {
    let rejected = |started: bool, error: &str, native: Option<Value>| {
        let mut transcript = transcript();
        if started {
            transcript.push(&init());
        }
        transcript.push(&result(
            json!({"conversation_id":"","status":"ERROR","error":error}),
        ));
        if let Some(native) = native {
            transcript.observe_stderr(format!("error: {error}\nAGY_ERROR: {native}\n").as_bytes());
        }
        transcript.finish(None)
    };
    // Nobody is signed in and no key is declared: the failure names both remedies.
    assert!(matches!(
        rejected(false, "authentication failed or timed out", None),
        Err(NodeRunnerError::AuthenticationRequired(detail)) if detail.contains("running `agy`")
    ));
    assert!(matches!(
        rejected(
            false,
            "invalid model selection (--model \"m\" --effort \"\")",
            None
        ),
        Err(NodeRunnerError::ModelUnavailable(_))
    ));
    for (status, error, expected) in [
        ("UNAUTHENTICATED", "Error 401", "authentication"),
        ("PERMISSION_DENIED", "Error 403", "authentication"),
        (
            "INVALID_ARGUMENT",
            "Error 400, reason:API_KEY_INVALID",
            "authentication",
        ),
        ("NOT_FOUND", "Error 404", "model"),
    ] {
        let outcome = rejected(true, error, Some(json!({"status":status,"retryable":true})));
        let kind = match outcome {
            Err(NodeRunnerError::AuthenticationRequired(_)) => "authentication",
            Err(NodeRunnerError::ModelUnavailable(_)) => "model",
            other => panic!("{status} was not classified: {:?}", other.map(|_| ())),
        };
        assert_eq!(kind, expected, "{status}");
    }
    use crate::native_v2_runner::RetryHint;
    for status in ["UNAVAILABLE", "RESOURCE_EXHAUSTED"] {
        let native = json!({"status":status,"retryable":true});
        let Ok(ProviderAttempt::Failed(failure)) = rejected(true, "Error", Some(native)) else {
            panic!("expected a retryable {status} failure");
        };
        assert_eq!(failure.session_id.as_deref(), Some("c-1"));
        assert_eq!(
            failure.hint,
            Some(if status == "UNAVAILABLE" {
                RetryHint::Transient
            } else {
                RetryHint::Throttled
            })
        );
    }
    for status in ["INVALID_ARGUMENT", "UNAVAILABLE"] {
        let native = json!({"status":status,"retryable":false});
        assert!(matches!(
            rejected(true, "Error", Some(native)),
            Err(NodeRunnerError::ProviderFailure(RetryHint::Permanent, _))
        ));
    }
    let native = json!({"status":"RESOURCE_EXHAUSTED"});
    assert!(matches!(
        rejected(true, "Error", Some(native)),
        Err(NodeRunnerError::QuotaExhausted(_))
    ));
    // A conversation Antigravity was asked to continue and no longer has.
    let mut lost = transcript();
    lost.push(&result(json!({"conversation_id":"c-9","status":"ERROR",
                             "error":"conversation \"c-9\" not found"})));
    assert!(matches!(
        lost.finish(None),
        Err(NodeRunnerError::SessionLost)
    ));
    // The startup diagnostics name no conversation; the same words later are provider text.
    assert!(matches!(
        rejected(true, "authentication failed or timed out", None),
        Ok(ProviderAttempt::Failed(_))
    ));
}

#[test]
fn tool_steps_are_logged_once_and_reported_as_hook_events() {
    let (events, mut reported) = unbounded_channel();
    let mut transcript = transcript().reporting(events);
    let tool = |index: u64, state: &str, info: Value| {
        step(json!({"step_index":index,"step_type":"tool","state":state,
                    "tool_name":"run_command","tool_info":info}))
    };
    let mut log = Vec::new();
    for chunk in [
        init(),
        tool(2, "ACTIVE", json!({"parameters":{"CommandLine":"make"}})),
        tool(2, "ACTIVE", json!({"parameters":{"CommandLine":"make"}})),
        tool(
            2,
            "DONE",
            json!({"parameters":{"CommandLine":"make"},"output":"built"}),
        ),
        // A step that fails, reported only once it has settled.
        tool(
            4,
            "ERROR",
            json!({"parameters":{"CommandLine":"x"},
                                "error":{"type":"TOOL_ERROR","message":"refused"}}),
        ),
    ] {
        log.extend(transcript.push(&chunk));
    }
    let log: Vec<_> = log.iter().map(|emission| emission.text.as_str()).collect();
    assert_eq!(log.len(), 4, "{log:?}");
    assert!(log[0].starts_with("Antigravity tool call: run_command id=2 status=unknown"));
    assert!(log[1].starts_with("Antigravity tool completed: run_command id=2 status=success"));
    assert!(log[1].ends_with("built"));
    assert!(log[2].starts_with("Antigravity tool call: run_command id=4"));
    assert!(log[3].starts_with("Antigravity tool completed: run_command id=4 status=error"));
    assert!(log[3].contains("refused"));
    assert_eq!(
        reported.try_recv().assert_value(),
        TurnEvent::ToolCall(json!({
            "tool_name":"run_command", "tool_input":{"CommandLine":"make"}, "session_id":"c-1",
        }))
    );
    let TurnEvent::ToolCall(failed) = reported.try_recv().assert_value() else {
        panic!("the failed step is a tool call too");
    };
    assert_eq!(failed["tool_input"]["CommandLine"], "x");
    assert!(reported.try_recv().is_err());
}

#[test]
fn a_denied_call_is_no_success_and_the_turn_it_ends_is_no_answer() {
    let mut transcript = transcript();
    let mut log = Vec::new();
    for chunk in [
        init(),
        // Antigravity settles a call it denied with neither an output nor an error.
        step(
            json!({"step_index":2,"step_type":"tool","state":"DONE","tool_name":"run_command",
                    "tool_info":{"name":"run_command","parameters":{"CommandLine":"make"}}}),
        ),
        // The structured output is an earlier turn's: this one never finished.
        result(
            json!({"conversation_id":"c-1","status":"SUCCESS","response":"",
                      "structured_output":{"response":null},
                      "denied_actions":[{"action":"command","display_name":"Bash"}]}),
        ),
    ] {
        log.extend(transcript.push(&chunk));
    }
    assert!(
        log[1]
            .text
            .starts_with("Antigravity tool completed: run_command id=2 status=unknown")
    );
    assert!(!transcript.is_success());
    let failure = failed(transcript);
    assert!(
        failure
            .diagnostic
            .starts_with("Antigravity denied Bash and ended the turn"),
        "{}",
        failure.diagnostic
    );
    // The same settings would deny the same call again.
    assert!(failure.hint.is_none());

    // A turn that went on to answer after a denied call has its answer.
    let mut answered = self::transcript();
    answered.push(&result(json!({"status":"SUCCESS","response":"answer",
                                 "denied_actions":[{"action":"command"}]})));
    assert!(answered.is_success());
}

#[test]
fn a_structured_answer_counts_only_for_the_turn_that_finished_with_it() {
    let structured = json!({"response": null});
    let mut transcript = transcript();
    for chunk in [
        init(),
        step(json!({"step_type":"finish","state":"DONE"})),
        result(json!({"status":"SUCCESS","response":"first","structured_output":structured})),
        // Antigravity repeats the conversation's last structured output in later results.
        result(json!({"status":"SUCCESS","response":"plain","structured_output":structured})),
    ] {
        transcript.push(&chunk);
    }
    let ProviderAttempt::Complete(answer) = transcript.finish(None).assert_value() else {
        panic!("the later turn succeeded");
    };
    assert_eq!(answer.message, "plain");
}

#[test]
fn a_native_subagent_is_a_tool_call_whose_own_usage_is_not_reported() {
    let (events, mut reported) = unbounded_channel();
    let mut transcript = transcript().reporting(events);
    let subagents = json!({"subagents":[{"type_name":"helper","role":"worker"}]});
    let subagent = |state: &str| {
        step(json!({"step_index":3,"step_type":"subagent","state":state,
                    "tool_name":"invoke_subagent","subagent_info":subagents}))
    };
    let mut log = Vec::new();
    for chunk in [
        init(),
        step(json!({"step_type":"agent_response","state":"DONE","usage":usage(1, 1)})),
        subagent("ACTIVE"),
        subagent("ERROR"),
    ] {
        log.extend(transcript.push(&chunk));
    }
    let log: Vec<_> = log.iter().map(|emission| emission.text.as_str()).collect();
    assert!(
        log[0].starts_with("Antigravity tool call: invoke_subagent id=3"),
        "{log:?}"
    );
    assert!(log[0].contains("helper"));
    assert!(log[1].starts_with("Antigravity tool completed: invoke_subagent id=3 status=error"));
    assert_eq!(
        reported.try_recv().assert_value(),
        TurnEvent::ToolCall(json!({
            "tool_name":"invoke_subagent", "tool_input":subagents, "session_id":"c-1",
        }))
    );
    // The subagent's own model requests appear nowhere in the stream.
    assert!(transcript.token_usage().is_none());
}

#[test]
fn malformed_usage_makes_the_total_unknown() {
    let mut transcript = transcript();
    transcript.push(&step(
        json!({"step_type":"agent_response","state":"DONE","usage":usage(1, 1)}),
    ));
    assert!(transcript.token_usage().is_some());
    transcript.push(&step(json!({"step_type":"agent_response","state":"DONE",
                                 "usage":{"input_tokens":"many"}})));
    assert!(transcript.token_usage().is_none());
}

#[test]
fn conflicting_native_conversation_ids_block_recovery() {
    let mut transcript = transcript();
    transcript.push(&init());
    transcript.push(&result(
        json!({"status":"ERROR","conversation_id":"another"}),
    ));
    transcript
        .observe_stderr(b"AGY_ERROR: {\"status\":\"RESOURCE_EXHAUSTED\",\"retryable\":true}\n");
    assert!(matches!(
        transcript.finish(None),
        Err(NodeRunnerError::ProviderFailure(
            crate::native_v2_runner::RetryHint::Permanent,
            _
        ))
    ));
}
