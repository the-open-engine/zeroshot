use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::{Value, json};

use super::*;
use crate::native_v2_capsule::provider_process::ProviderProcessFailureKind;

#[path = "tests/input.rs"]
mod input_tests;
#[path = "tests/limits.rs"]
mod limit_tests;
#[path = "tests/quota.rs"]
mod quota_tests;
#[path = "tests/redaction.rs"]
mod redaction_tests;
#[path = "tests/unicode.rs"]
mod unicode_tests;
#[path = "tests/usage.rs"]
mod usage_tests;

struct Decoded {
    attempt: ClaudeAttempt,
    emissions: Vec<ClaudeEmission>,
    usage: Option<TokenUsageDelta>,
}

fn append_event(bytes: &mut Vec<u8>, event: Value) {
    bytes.extend(serde_json::to_vec(&event).assert_value());
    bytes.push(b'\n');
}

#[tokio::test]
async fn owned_native_hook_failure_is_redacted_bounded_and_deduplicated() {
    for helper_named in [false, true] {
        use std::sync::Arc;
        use crate::active_memory::hooks::ActiveMemoryHooks;
        use crate::v2_run_ledger::{RunLedger, RunEvent, SafeLogStream};
        let admitted = crate::native_v2_runner::test_support::admitted();
        let run = openengine_cluster_protocol::RunId::new("hook-failure");
        let ledger = Arc::new(crate::v2_run_ledger::fake::FakeRunLedger::new());
        ledger
            .create_or_get(crate::v2_run_ledger::CreateRun {
                run_id: run.clone(),
                submission_key: openengine_cluster_protocol::IdempotencyKey::new("hook-failure")
                    .assert_value(),
                submission_digest: openengine_cluster_protocol::Sha256Digest::new("a".repeat(64))
                    .assert_value(),
                admitted,
            })
            .await
            .assert_value();
        struct Memory;
        impl crate::active_memory::hooks::ActiveMemorySource for Memory {
            fn tool_context(&self, _: &crate::active_memory::hooks::HookQuery) -> String {
                String::new()
            }
            fn graph_context(&self, _: &str, _: &str) -> String {
                String::new()
            }
        }
        let hooks = Arc::new(ActiveMemoryHooks::new(Arc::new(Memory)).assert_value());
        hooks.bind_ledger(run, ledger.clone());
        let reference =
            crate::native_v2_runner::test_support::request("hook-failure", "worker", (1, 2))
                .invocation
                .reference;
        let mut transcript = ClaudeTranscript::new(vec!["private-hook-token".into()]);
        let directory = tempfile::tempdir().assert_value();
        let installed = directory.path().join("zeroshot-original");
        std::fs::write(&installed, b"installed executable").assert_value();
        transcript.memory = Some((hooks.clone(), reference.clone(), installed.clone()));
        std::fs::rename(&installed, directory.path().join("zeroshot-moved")).assert_value();
        // A failed user-owned hook cannot establish an Active Memory failure.
        let mut event = json!({"type":"system","subtype":"hook_response","hook_event":"PreToolUse",
        "outcome":"error","exit_code":127,"stderr":"some user hook failed"});
        let mut bytes = Vec::new();
        append_event(&mut bytes, event.clone());
        transcript.push(&bytes);
        hooks.finish_steers(reference.execution.get(), true).await;
        assert!(
            ledger
                .snapshot_and_tail(&reference.run_id, None)
                .await
                .assert_value()
                .events
                .is_empty()
        );
        event["stderr"] = if helper_named {
            json!(format!(
                "__active-memory-hook failed private-hook-token {}",
                "界".repeat(8000)
            ))
        } else {
            // Shell startup failures name only the installed path, which no longer exists.
            json!(format!("sh: 1: {}: not found", installed.display()))
        };
        for _ in 0..2 {
            let mut bytes = Vec::new();
            append_event(&mut bytes, event.clone());
            transcript.push(&bytes);
        }
        hooks.finish_steers(reference.execution.get(), true).await;
        let tail = ledger
            .snapshot_and_tail(&reference.run_id, None)
            .await
            .assert_value();
        let errors: Vec<_> = tail
            .events
            .iter()
            .filter_map(|event| match &event.event {
                RunEvent::SafeLog {
                    stream: SafeLogStream::Error,
                    line,
                    diagnostic,
                    ..
                } => {
                    assert!(diagnostic.is_none());
                    Some(line.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("exit 127"));
        if helper_named {
            assert!(errors[0].contains("[REDACTED]"));
        } else {
            assert!(errors[0].contains(installed.to_string_lossy().as_ref()));
            assert!(!errors[0].contains("__active-memory-hook"));
        }
        assert!(!errors[0].contains("private-hook-token"));
        assert!(errors[0].len() <= crate::v2_run_ledger::MAX_SAFE_LOG_BYTES);
        assert!(tail.snapshot.failure_context.is_none());
    }
}

#[test]
fn retry_progress_names_http_and_incomplete_response_causes() {
    for (error, status, expected) in [
        ("overloaded", Some(json!(529)), "overloaded (HTTP 529)"),
        ("server_error", Some(json!(500)), "server_error (HTTP 500)"),
        (
            "unknown",
            Some(Value::Null),
            "no complete response from the API",
        ),
        ("overloaded", Some(Value::Null), "overloaded"),
        ("unknown", None, "unknown"),
        ("unknown", Some(json!("529")), "unknown"),
    ] {
        let mut event = json!({
            "type":"system", "subtype":"api_retry", "attempt":3,
            "max_retries":10, "error":error
        });
        if let Some(status) = status {
            event["error_status"] = status;
        }
        let mut bytes = Vec::new();
        append_event(&mut bytes, event);
        let mut transcript = ClaudeTranscript::new(Vec::new());
        let emissions = transcript.push(&bytes);
        assert_eq!(
            emitted(&emissions),
            [(
                LiveOutputStream::System,
                format!("Claude API retry 3/10: {expected}").as_str()
            )]
        );
        assert_eq!(
            failed_attempt(transcript.finish(None).assert_value()).hint,
            Some(RetryHint::Unclassified)
        );
    }
}

#[test]
fn retry_progress_redacts_before_bounding_without_shortening_final_failure() {
    let secret = "private-provider-token";
    for message in [
        format!("overloaded {secret}"),
        format!("{} {secret} {} {secret}", "é".repeat(232), "界".repeat(600)),
    ] {
        let mut transcript = ClaudeTranscript::new(vec![secret.to_owned()]);
        let mut bytes = Vec::new();
        append_event(
            &mut bytes,
            json!({"type":"system", "subtype":"api_retry",
            "attempt":3, "max_retries":10, "error":message, "error_status":529}),
        );
        append_event(&mut bytes, failure(&message, "session-1"));
        let emissions = transcript.push(&bytes);
        assert_eq!(emissions.len(), 1);
        assert_eq!(emissions[0].stream, LiveOutputStream::System);
        let line = &emissions[0].text;
        assert!(line.len() <= LIVE_LINE_BYTES, "{} bytes", line.len());
        assert!(line.contains("[REDACTED]"));
        assert!(!line.contains("private"));
        assert!(line.ends_with("(HTTP 529)"));
        let failure = failed_attempt(transcript.finish(None).assert_value());
        assert_eq!(failure.hint, Some(RetryHint::Unclassified));
        assert_eq!(failure.diagnostic, message);
    }
}

/// Usage that one result states for the calls since the previous result.
fn since_last_result(input: u64, output: u64) -> Value {
    json!({"model":{
        "inputTokens":input,
        "outputTokens":output,
        "cacheReadInputTokens":6,
        "cacheCreationInputTokens":2
    }})
}

fn success(response: Value, session: &str) -> Value {
    json!({
        "type":"result",
        "subtype":"success",
        "is_error":false,
        "session_id":session,
        "structured_output":{"response":response},
        "usage":{
            "input_tokens":11,
            "output_tokens":4,
            "cache_read_input_tokens":6,
            "cache_creation_input_tokens":2
        },
        "model_usage_since_last_result":since_last_result(11, 4)
    })
}

fn failure(diagnostic: &str, session: &str) -> Value {
    json!({
        "type":"result",
        "subtype":"error_during_execution",
        "is_error":true,
        "session_id":session,
        "result":diagnostic
    })
}

fn decode(bytes: &[u8], chunk_bytes: usize, process_failure: Option<&str>) -> Decoded {
    let mut transcript = ClaudeTranscript::new(Vec::new());
    let mut emissions = Vec::new();
    for chunk in bytes.chunks(chunk_bytes.max(1)) {
        emissions.extend(transcript.push(chunk));
    }
    emissions.extend(transcript.finish_stream());
    let usage = transcript.token_usage();
    let attempt = transcript
        .finish(process_failure.map(|detail| ProviderProcessFailure {
            kind: ProviderProcessFailureKind::Completion,
            detail: detail.to_owned(),
        }))
        .assert_value();
    Decoded {
        attempt,
        emissions,
        usage,
    }
}

fn completed_response(attempt: ClaudeAttempt) -> Value {
    let result = match attempt {
        ClaudeAttempt::Complete(result) => Some(result),
        ClaudeAttempt::Failed(_) => None,
    };
    let result = result.assert_value();
    serde_json::from_str::<Value>(&result.message)
        .assert_value()
        .get("response")
        .cloned()
        .assert_value()
}

fn failed_attempt(attempt: ClaudeAttempt) -> ClaudeFailure {
    match attempt {
        ClaudeAttempt::Complete(_) => None,
        ClaudeAttempt::Failed(failure) => Some(failure),
    }
    .assert_value()
}

fn session_change_prefix() -> Vec<u8> {
    let mut bytes = Vec::new();
    append_event(
        &mut bytes,
        json!({"type":"system","subtype":"init","session_id":"session-1"}),
    );
    append_event(
        &mut bytes,
        json!({"type":"system","subtype":"init","session_id":"session-2"}),
    );
    bytes
}

#[test]
fn structured_error_lists_keep_only_nonempty_string_diagnostics_in_order() {
    for (value, expected) in [
        (None, None),
        (Some(json!(null)), None),
        (Some(json!({"message":"not an array"})), None),
        (Some(json!([])), None),
        (Some(json!(["", "  ", null, 7])), None),
        (
            Some(json!(["first failure", null, " second failure ", 7])),
            Some("first failure;  second failure ".to_owned()),
        ),
    ] {
        assert_eq!(error_list(value.as_ref()), expected);
    }
}

fn assert_failed_with_usage(
    decoded: Decoded,
    expected_diagnostic: &str,
    expected_usage: [u64; 2],
) -> ClaudeFailure {
    let failure = failed_attempt(decoded.attempt);
    assert_eq!(failure.diagnostic, expected_diagnostic);
    let usage = decoded.usage.assert_value();
    assert_eq!(
        [usage.input_tokens.get(), usage.output_tokens.get()],
        expected_usage
    );
    failure
}

#[test]
fn redactions_are_deduplicated_and_longest_first() {
    let mut transcript = ClaudeTranscript::new(vec![
        "secret".to_owned(),
        "secret-tail".to_owned(),
        "secret".to_owned(),
        String::new(),
    ]);
    let mut bytes = Vec::new();
    append_event(
        &mut bytes,
        json!({
            "type":"stream_event",
            "event":{
                "type":"content_block_delta",
                "delta":{"type":"text_delta","text":"value=secret-tail\u{0}"}
            }
        }),
    );
    append_event(&mut bytes, success(json!("done"), "session-1"));

    let emissions = transcript.push(&bytes);
    assert_eq!(emissions.len(), 1);
    let emission = emissions.first().assert_value();
    assert_eq!(emission.text, "value=[REDACTED]\u{fffd}");
    assert!(!emission.text.contains('\0'));
}

fn delta(delta_type: &str, field: &str, text: &str) -> Value {
    json!({
        "type":"stream_event",
        "event":{"type":"content_block_delta","delta":{"type":delta_type, field:text}}
    })
}

fn block_stop() -> Value {
    json!({"type":"stream_event","event":{"type":"content_block_stop","index":0}})
}

fn emitted(emissions: &[ClaudeEmission]) -> Vec<(LiveOutputStream, &str)> {
    emissions
        .iter()
        .map(|emission| (emission.stream, emission.text.as_str()))
        .collect()
}

#[test]
fn streamed_text_deltas_are_published_as_whole_lines() {
    let mut transcript = ClaudeTranscript::new(Vec::new());
    let mut bytes = Vec::new();
    for text in [
        "Now let's rewrite `",
        "runtime-controls.test",
        ".ts`:\nNext",
        " line",
    ] {
        append_event(&mut bytes, delta("text_delta", "text", text));
    }
    let emissions = transcript.push(&bytes);
    assert_eq!(
        emitted(&emissions),
        [(
            LiveOutputStream::Output,
            "Now let's rewrite `runtime-controls.test.ts`:\n"
        )]
    );

    let mut bytes = Vec::new();
    append_event(&mut bytes, block_stop());
    let emissions = transcript.push(&bytes);
    assert_eq!(
        emitted(&emissions),
        [(LiveOutputStream::Output, "Next line")]
    );
}

#[test]
fn long_streamed_text_without_a_line_break_is_published_at_a_word_break() {
    let mut transcript = ClaudeTranscript::new(Vec::new());
    let word = "wordé ";
    let text = word.repeat(LIVE_LINE_BYTES / word.len() + 1);
    let mut bytes = Vec::new();
    append_event(&mut bytes, delta("text_delta", "text", &text));
    append_event(&mut bytes, delta("text_delta", "text", "tail"));

    let emissions = transcript.push(&bytes);
    assert_eq!(emissions.len(), 1);
    assert_eq!(emissions[0].text, text);
    let emissions = transcript.finish_stream();
    assert_eq!(emitted(&emissions), [(LiveOutputStream::Output, "tail")]);
}

#[test]
fn pending_text_keeps_stream_order_and_is_published_before_terminal_events() {
    let mut transcript = ClaudeTranscript::new(Vec::new());
    let mut bytes = Vec::new();
    for event in [
        delta("thinking_delta", "thinking", "consider"),
        delta("thinking_delta", "thinking", "ing"),
        delta("text_delta", "text", "answer"),
        json!({"type":"system","subtype":"api_retry","attempt":1,"max_retries":3}),
        delta("text_delta", "text", "after retry"),
        success(json!("done"), "session-1"),
    ] {
        append_event(&mut bytes, event);
    }

    let emissions = transcript.push(&bytes);
    assert_eq!(
        emitted(&emissions),
        [
            (LiveOutputStream::System, "considering"),
            (LiveOutputStream::Output, "answer"),
            (LiveOutputStream::System, "Claude API retry 1/3: unknown"),
            (LiveOutputStream::Output, "after retry"),
        ]
    );
    assert!(transcript.finish_stream().is_empty());
}

#[test]
fn pending_text_is_published_when_output_ends_without_a_result() {
    let mut transcript = ClaudeTranscript::new(Vec::new());
    let mut bytes = Vec::new();
    append_event(&mut bytes, delta("text_delta", "text", "partial"));
    bytes.extend_from_slice(br#"{"type":"stream_event","event":{"type":"content_block_delta","#);

    assert!(transcript.push(&bytes).is_empty());
    let emissions = transcript.finish_stream();
    assert_eq!(emitted(&emissions), [(LiveOutputStream::Output, "partial")]);
}

#[test]
fn streaming_events_are_semantic_bounded_and_do_not_duplicate_assistant_text() {
    let mut transcript = ClaudeTranscript::new(Vec::new());
    let mut bytes = Vec::new();
    append_event(&mut bytes, json!({"type":"system","subtype":"api_retry"}));
    append_event(&mut bytes, json!({"type":"stream_event"}));
    append_event(
        &mut bytes,
        json!({"type":"stream_event","event":{"type":"future_event"}}),
    );
    append_event(
        &mut bytes,
        json!({"type":"stream_event","event":{"type":"content_block_delta"}}),
    );
    append_event(
        &mut bytes,
        json!({
            "type":"stream_event",
            "event":{"type":"content_block_delta","delta":{"type":"future_delta"}}
        }),
    );
    let thinking = format!("{}é", "x".repeat(LIVE_CHUNK_BYTES - 1));
    append_event(
        &mut bytes,
        json!({
            "type":"stream_event",
            "event":{"type":"content_block_delta","delta":{
                "type":"thinking_delta","thinking":thinking
            }}
        }),
    );
    append_event(
        &mut bytes,
        json!({
            "type":"stream_event",
            "event":{"type":"content_block_delta","delta":{
                "type":"text_delta","text":"visible"
            }}
        }),
    );
    append_event(
        &mut bytes,
        json!({
            "type":"assistant",
            "message":{"content":[{"type":"text","text":"duplicate"}]}
        }),
    );
    append_event(&mut bytes, json!({"type":"result","is_error":true}));

    let emissions = transcript.push(&bytes);
    assert_eq!(
        emissions
            .iter()
            .map(|emission| emission.stream)
            .collect::<Vec<_>>(),
        [
            LiveOutputStream::System,
            LiveOutputStream::System,
            LiveOutputStream::System,
            LiveOutputStream::Output,
        ]
    );
    assert_eq!(
        emissions.first().assert_value().text,
        "Claude API retry 0/0: unknown"
    );
    assert_eq!(emissions[1].text.len(), LIVE_CHUNK_BYTES - 1);
    assert_eq!(emissions[2].text, "é");
    assert_eq!(emissions[3].text, "visible");
    assert!(
        emissions
            .iter()
            .all(|emission| emission.text != "duplicate")
    );
    assert!(!transcript.is_success());
    assert!(transcript.push(b"ignored after terminal").is_empty());
    let failure = failed_attempt(transcript.finish(None).assert_value());
    assert_eq!(failure.hint, Some(RetryHint::Unclassified));
    assert_eq!(failure.diagnostic, "Claude result failed");
}

#[test]
fn assistant_fallback_ignores_incomplete_blocks_before_emitting_visible_text_once() {
    assert!(utf8_chunks("", LIVE_CHUNK_BYTES).is_empty());
    let mut bytes = Vec::new();
    for event in [
        json!({"type":"assistant"}),
        json!({"type":"assistant","message":{}}),
        json!({
            "type":"assistant",
            "message":{"content":[7,{"type":"text"},{"type":"tool"}]}
        }),
        json!({
            "type":"assistant",
            "message":{"content":[{"type":"text","text":"fallback"}]}
        }),
        json!({
            "type":"assistant",
            "message":{"content":[{"type":"text","text":"duplicate"}]}
        }),
        success(json!("done"), "session-1"),
    ] {
        append_event(&mut bytes, event);
    }

    let decoded = decode(&bytes, 37, None);
    assert_eq!(completed_response(decoded.attempt), json!("done"));
    assert_eq!(
        decoded
            .emissions
            .iter()
            .map(|emission| emission.text.as_str())
            .collect::<Vec<_>>(),
        ["fallback"]
    );
}

#[test]
fn malformed_ancillary_records_do_not_hide_a_valid_result() {
    let mut bytes = b"not-json\n[]\n{}\n{\"type\":1}\n".to_vec();
    append_event(&mut bytes, success(json!("done"), "session-1"));

    let decoded = decode(&bytes, 13, None);
    assert_eq!(completed_response(decoded.attempt), json!("done"));
}

#[test]
fn unknown_event_types_are_ignored_before_session_validation() {
    let mut bytes = Vec::new();
    append_event(
        &mut bytes,
        json!({"type":"future_progress","session_id":{"future":"shape"}}),
    );
    append_event(
        &mut bytes,
        json!({"type":"system","subtype":"init","session_id":"session-1"}),
    );
    append_event(
        &mut bytes,
        json!({"type":"future_progress","session_id":"conflicting-session"}),
    );
    append_event(&mut bytes, success(json!("done"), "session-1"));

    assert_eq!(
        completed_response(decode(&bytes, 11, None).attempt),
        json!("done")
    );
}

#[test]
fn oversized_ancillary_record_does_not_hide_a_valid_result() {
    let mut transcript = ClaudeTranscript::new(Vec::new());
    let result = serde_json::to_vec(&success(json!("done"), "session-1")).assert_value();
    let emissions = transcript.accept_records([
        ProviderJsonLine::Oversized,
        ProviderJsonLine::Record(result),
    ]);
    assert!(emissions.is_empty());

    assert_eq!(
        completed_response(transcript.finish(None).assert_value()),
        json!("done")
    );
}

#[test]
fn missing_terminal_result_reports_discarded_record_counts() {
    let mut transcript = ClaudeTranscript::new(Vec::new());
    let emissions = transcript.accept_records([
        ProviderJsonLine::Record(b"not-json".to_vec()),
        ProviderJsonLine::Record(b"[]".to_vec()),
        ProviderJsonLine::Oversized,
    ]);
    assert!(emissions.is_empty());

    let failure = failed_attempt(transcript.finish(None).assert_value());
    assert_eq!(failure.hint, None);
    assert_eq!(
        failure.diagnostic,
        concat!(
            "Claude output ended without a terminal result; discarded ",
            "2 malformed JSONL records and 1 oversized JSONL record"
        )
    );
}

#[test]
fn truncated_preterminal_record_has_an_actionable_failure() {
    let mut bytes = Vec::new();
    append_event(
        &mut bytes,
        json!({"type":"system","subtype":"init","session_id":"session-1"}),
    );
    bytes.extend_from_slice(br#"{"type":"result","subtype":"success"#);

    let failure = failed_attempt(decode(&bytes, 17, None).attempt);
    assert_eq!(
        failure.diagnostic,
        concat!(
            "Claude output ended without a terminal result; discarded ",
            "1 malformed JSONL record"
        )
    );
}

#[test]
fn every_record_is_read_and_the_last_result_is_authoritative() {
    let mut bytes = Vec::new();
    append_event(&mut bytes, success(json!("first"), "session-1"));
    append_event(
        &mut bytes,
        json!({
            "type":"system",
            "subtype":"api_retry",
            "attempt":1,
            "max_retries":3,
            "error":"late"
        }),
    );
    let mut late = success(json!("last"), "session-1");
    late["model_usage_since_last_result"] = since_last_result(7, 3);
    append_event(&mut bytes, late);
    bytes.extend_from_slice(b"not-json\nunterminated");

    let decoded = decode(&bytes, 7, None);
    assert_eq!(completed_response(decoded.attempt), json!("last"));
    assert_eq!(
        emitted(&decoded.emissions),
        [(LiveOutputStream::System, "Claude API retry 1/3: late")]
    );
    let usage = decoded.usage.assert_value();
    assert_eq!(
        [usage.input_tokens.get(), usage.output_tokens.get()],
        [18, 7]
    );

    let mut later_failure = Vec::new();
    append_event(&mut later_failure, success(json!("early"), "session-1"));
    append_event(
        &mut later_failure,
        failure("authoritative failure", "session-1"),
    );
    let decoded = decode(&later_failure, later_failure.len(), None);
    assert_eq!(
        failed_attempt(decoded.attempt).diagnostic,
        "authoritative failure"
    );
    // An error result without per-result usage leaves the invocation's usage unknown.
    assert!(decoded.usage.is_none());

    let mut later_success = Vec::new();
    append_event(&mut later_success, failure("early failure", "session-1"));
    append_event(&mut later_success, success(json!("final"), "session-1"));
    let decoded = decode(&later_success, later_success.len(), None);
    assert_eq!(completed_response(decoded.attempt), json!("final"));
}

fn denied(mut result: Value, calls: &[(&str, &str)]) -> Value {
    result["permission_denials"] = calls
        .iter()
        .map(|(id, tool)| json!({"tool_name":tool,"tool_use_id":id,"tool_input":{"secret":id}}))
        .collect();
    result
}

#[test]
fn denied_calls_are_reported_once_per_process_and_never_decide_the_attempt() {
    let mut bytes = Vec::new();
    let first = success(json!("first"), "session-1");
    append_event(
        &mut bytes,
        denied(first, &[("t1", "Write"), ("t2", "Bash"), ("t3", "Write")]),
    );
    // Claude Code lists each turn's own denials; a repeated call is still reported only once.
    let last = success(json!("last"), "session-1");
    append_event(&mut bytes, denied(last, &[("t1", "Write"), ("t4", "Edit")]));
    append_event(
        &mut bytes,
        denied(success(json!("final"), "session-1"), &[]),
    );

    let decoded = decode(&bytes, 11, None);
    assert_eq!(completed_response(decoded.attempt), json!("final"));
    assert_eq!(
        emitted(&decoded.emissions),
        [
            (
                LiveOutputStream::Error,
                "Claude Code denied permission for 3 tool calls: Write (2), Bash (1). Denied calls do not change the node's outcome."
            ),
            (
                LiveOutputStream::Error,
                "Claude Code denied permission for 1 tool call: Edit (1). Denied calls do not change the node's outcome."
            ),
        ]
    );

    let mut failed = Vec::new();
    append_event(
        &mut failed,
        denied(
            failure("authoritative failure", "session-1"),
            &[("t1", "Bash")],
        ),
    );
    let decoded = decode(&failed, failed.len(), None);
    assert_eq!(decoded.emissions.len(), 1);
    assert_eq!(
        failed_attempt(decoded.attempt).diagnostic,
        "authoritative failure"
    );
}

#[test]
fn subagents_claude_code_stopped_fail_the_result_they_were_missing_from() {
    let mut bytes = Vec::new();
    let mut held = success(json!("early"), "session-1");
    held["subagent_stats"] =
        json!({"spawned":2,"completed":1,"killed":{"parent":0,"user":0,"system":1}});
    append_event(&mut bytes, held);

    let failure = failed_attempt(decode(&bytes, 13, None).attempt);
    assert_eq!(failure.hint, None);
    assert_eq!(
        failure.diagnostic,
        concat!(
            "Claude Code stopped unfinished subagents itself (subagent_stats.killed.system = 1); ",
            "the final result does not include their work"
        )
    );

    let mut finished = Vec::new();
    let mut stopped_by_agent = success(json!("done"), "session-1");
    stopped_by_agent["subagent_stats"] =
        json!({"spawned":2,"completed":1,"killed":{"parent":1,"user":0,"system":0}});
    append_event(&mut finished, stopped_by_agent);
    assert_eq!(
        completed_response(decode(&finished, 13, None).attempt),
        json!("done")
    );
}

#[test]
fn preterminal_session_change_waits_for_result_and_preserves_terminal_usage() {
    let mut bytes = session_change_prefix();
    append_event(&mut bytes, success(json!("ignored"), "session-1"));
    append_event(
        &mut bytes,
        json!({
            "type":"result",
            "subtype":"success",
            "is_error":false,
            "session_id":"session-1",
            "result":"trailing",
            "usage":{"input_tokens":999,"output_tokens":999},
            "model_usage_since_last_result":since_last_result(7, 3)
        }),
    );

    let decoded = decode(&bytes, 64 * 1024, None);
    let failure = assert_failed_with_usage(
        decoded,
        "Claude output changed session identifier during one turn",
        [18, 7],
    );
    assert_eq!(failure.hint, None);
    assert_eq!(failure.session_id.as_deref(), Some("session-1"));
}

#[test]
fn session_change_on_the_result_still_records_its_usage() {
    let mut bytes = Vec::new();
    append_event(
        &mut bytes,
        json!({
            "session_id":"session-1", "type":"system", "subtype":"api_retry", "error":"rate_limit"
        }),
    );
    append_event(&mut bytes, success(json!("ignored"), "session-2"));

    let decoded = decode(&bytes, 7, None);
    let failure = assert_failed_with_usage(
        decoded,
        "Claude output changed session identifier during one turn",
        [11, 4],
    );
    assert_eq!(failure.session_id.as_deref(), Some("session-1"));
    assert_eq!(failure.hint, None);
}

#[test]
fn session_change_preserves_later_terminal_failure_detail_and_usage() {
    let mut bytes = session_change_prefix();
    let mut terminal = failure("provider terminal detail", "session-1");
    terminal["model_usage_since_last_result"] = since_last_result(29, 13);
    append_event(&mut bytes, terminal);

    let decoded = decode(&bytes, 9, None);
    assert_failed_with_usage(
        decoded,
        concat!(
            "Claude output changed session identifier during one turn; ",
            "provider terminal detail"
        ),
        [29, 13],
    );
}

#[test]
fn session_identifiers_preserve_opaque_whitespace_and_reject_nul() {
    let session = "  opaque session\nwith tab\t ";
    let mut bytes = Vec::new();
    append_event(&mut bytes, success(json!("done"), session));
    let attempt = decode(&bytes, 23, None).attempt;
    let result = match attempt {
        ClaudeAttempt::Complete(result) => Some(result),
        ClaudeAttempt::Failed(_) => None,
    }
    .assert_value();
    assert_eq!(result.session_id.as_deref(), Some(session));

    let mut invalid = Vec::new();
    append_event(&mut invalid, success(json!("ignored"), "nul\0session"));
    let decoded = decode(&invalid, 23, None);
    assert_failed_with_usage(
        decoded,
        "Claude output contained an invalid session identifier",
        [11, 4],
    );
}

#[test]
fn only_an_api_retry_signal_makes_a_missing_result_retryable() {
    let ordinary = failed_attempt(decode(b"not-json\n", 64, None).attempt);
    assert_eq!(ordinary.hint, None);

    let mut retry = Vec::new();
    append_event(
        &mut retry,
        json!({
            "type":"system",
            "subtype":"api_retry",
            "attempt":1,
            "max_retries":3,
            "error":"overloaded"
        }),
    );
    let retry = failed_attempt(decode(&retry, 64, None).attempt);
    assert_eq!(retry.hint, Some(RetryHint::Unclassified));
    assert!(retry.diagnostic.contains("retryable API error"));
}

#[test]
fn process_failures_are_merged_into_terminal_attempts() {
    let process = "provider process exited with status 17; stderr: useful detail";
    let mut complete = Vec::new();
    append_event(&mut complete, success(json!("ignored"), "session-1"));
    let complete = failed_attempt(decode(&complete, 64 * 1024, Some(process)).attempt);
    assert_eq!(complete.diagnostic, process);
    assert_eq!(complete.hint, None);

    let mut failed = Vec::new();
    append_event(
        &mut failed,
        failure("provider rejected request", "session-1"),
    );
    let failed = failed_attempt(decode(&failed, 64 * 1024, Some(process)).attempt);
    assert_eq!(
        failed.diagnostic,
        "provider rejected request; provider process exited with status 17; stderr: useful detail"
    );
}

#[test]
fn native_api_retry_metadata_cannot_authorize_retry_after_incomplete_input() {
    for (kind, detail) in [
        (
            ProviderProcessFailureKind::Completion,
            "provider process exited with status 1",
        ),
        (
            ProviderProcessFailureKind::IncompleteInput,
            "provider process input failed: broken pipe",
        ),
    ] {
        for retryable in [false, true] {
            let mut bytes = Vec::new();
            if retryable {
                append_event(&mut bytes, json!({"type":"system", "subtype":"api_retry"}));
            }
            append_event(&mut bytes, failure("native API failure", "session-1"));
            let mut transcript = ClaudeTranscript::new(Vec::new());
            transcript.push(&bytes);
            transcript.finish_stream();
            let failure = failed_attempt(
                transcript
                    .finish(Some(ProviderProcessFailure {
                        kind,
                        detail: detail.to_owned(),
                    }))
                    .assert_value(),
            );
            assert_eq!(
                failure.hint,
                (retryable && kind != ProviderProcessFailureKind::IncompleteInput)
                    .then_some(RetryHint::Unclassified)
            );
            assert_eq!(failure.session_id.as_deref(), Some("session-1"));
            assert!(failure.diagnostic.contains("native API failure"));
            assert!(failure.diagnostic.contains(detail));
        }
    }
}

#[test]
fn redacted_values_are_never_split_between_published_parts() {
    let value = "first-line\nsecond-line";
    let mut transcript = ClaudeTranscript::new(vec![value.to_owned()]);
    let mut bytes = Vec::new();
    for text in ["before\nvalue first-", "line\nsecond-", "line after\n"] {
        append_event(&mut bytes, delta("text_delta", "text", text));
    }
    append_event(&mut bytes, block_stop());

    let emissions = transcript.push(&bytes);
    let joined = emissions
        .iter()
        .map(|emission| emission.text.as_str())
        .collect::<String>();
    assert_eq!(joined, "before\nvalue [REDACTED] after\n");
    assert!(emissions.iter().all(|emission| {
        !emission.text.contains("first-line") && !emission.text.contains("second-line")
    }));

    let mut transcript = ClaudeTranscript::new(vec![value.to_owned()]);
    let mut bytes = Vec::new();
    append_event(
        &mut bytes,
        delta(
            "text_delta",
            "text",
            &format!("x {value} {}", "y".repeat(24)),
        ),
    );
    let emissions = transcript.push(&bytes);
    assert_eq!(emitted(&emissions), [(LiveOutputStream::Output, "x ")]);
    let emissions = transcript.finish_stream();
    assert_eq!(
        emitted(&emissions),
        [(
            LiveOutputStream::Output,
            "[REDACTED] yyyyyyyyyyyyyyyyyyyyyyyy"
        )]
    );
}

fn split_value_emissions(delta_type: &str, field: &str) -> String {
    let mut transcript = ClaudeTranscript::new(vec!["sk-test-0123456789abcdef".to_owned()]);
    let mut bytes = Vec::new();
    for part in ["token is sk-test-01234", "56789abcdef ok"] {
        append_event(&mut bytes, delta(delta_type, field, part));
    }
    append_event(&mut bytes, success(json!("done"), "session-1"));
    transcript
        .push(&bytes)
        .into_iter()
        .map(|emission| emission.text)
        .collect()
}

#[test]
fn a_redacted_value_split_across_text_deltas_is_redacted() {
    assert_eq!(
        split_value_emissions("text_delta", "text"),
        "token is [REDACTED] ok"
    );
}

#[test]
fn a_redacted_value_split_across_thinking_deltas_is_redacted() {
    assert_eq!(
        split_value_emissions("thinking_delta", "thinking"),
        "token is [REDACTED] ok"
    );
}

#[test]
fn held_back_text_is_cut_on_character_boundaries() {
    let mut transcript = ClaudeTranscript::new(vec!["0123456789".to_owned()]);
    let mut bytes = Vec::new();
    for text in ["line\nééééé", "\n"] {
        append_event(&mut bytes, delta("text_delta", "text", text));
    }
    append_event(&mut bytes, block_stop());

    let emissions = transcript.push(&bytes);
    assert_eq!(
        emitted(&emissions),
        [
            (LiveOutputStream::Output, "line\n"),
            (LiveOutputStream::Output, "ééééé\n"),
        ]
    );
}

#[test]
fn rate_limit_events_are_normalized_for_display() {
    let mut bytes = Vec::new();
    append_event(
        &mut bytes,
        json!({
            "type":"rate_limit_event",
            "session_id":"session-1",
            "rate_limit_info":{
                "status":"allowed_warning",
                "resetsAt":1780000000,
                "rateLimitType":"five_hour",
                "utilization":0.825
            }
        }),
    );
    append_event(&mut bytes, success(json!("done"), "session-1"));

    let decoded = decode(&bytes, 11, None);
    assert_eq!(decoded.emissions.len(), 1);
    let emission = decoded.emissions.first().assert_value();
    assert_eq!(emission.stream, LiveOutputStream::System);
    assert_eq!(
        emission.text,
        "Claude rate limit: status=allowed_warning, utilization=82.5%, type=five_hour, resetsAt=2026-05-28T20:26:40Z"
    );
    assert_eq!(
        decoded.usage.map(|usage| usage.input_tokens.get()),
        Some(11)
    );
}

#[test]
fn rate_limit_reset_milliseconds_are_normalized_for_display() {
    let mut bytes = Vec::new();
    append_event(
        &mut bytes,
        json!({
            "type":"rate_limit_event",
            "session_id":"session-2",
            "rate_limit_info":{
                "resetsAt":1780000000000_i64
            }
        }),
    );
    append_event(&mut bytes, success(json!("done"), "session-2"));

    let decoded = decode(&bytes, 7, None);
    assert_eq!(decoded.emissions.len(), 1);
    let emission = decoded.emissions.first().assert_value();
    assert_eq!(emission.stream, LiveOutputStream::System);
    assert_eq!(
        emission.text,
        "Claude rate limit: resetsAt=2026-05-28T20:26:40Z"
    );
}

#[test]
fn transcripts_without_rate_limit_events_keep_their_existing_output_behavior() {
    let mut bytes = Vec::new();
    append_event(&mut bytes, success(json!("done"), "session-1"));

    let decoded = decode(&bytes, 17, None);
    assert!(decoded.emissions.is_empty());
    assert_eq!(completed_response(decoded.attempt), json!("done"));
}

#[test]
fn tool_activity_survives_streamed_commentary() {
    let mut transcript = ClaudeTranscript::new(Vec::new());
    let stream = concat!(
        r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"before"}}}"#,
        "\n",
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"before"},{"type":"tool_use","id":"tool-1","name":"Bash","input":{"command":"check-tool"}}]}}"#,
        "\n",
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tool-1","content":"tool-result","is_error":false}]}}"#,
        "\n"
    );
    let mut logs = transcript.push(stream.as_bytes());
    logs.extend(transcript.finish_stream());
    assert_eq!(logs[0].text, "before");
    let text = logs
        .iter()
        .map(|log| log.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    for expected in ["before", "Bash", "tool-1", "check-tool", "tool-result"] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }
}

#[test]
fn tool_activity_success_failure_unknown_and_repeated_events() {
    for is_error in [Some(false), Some(true), None] {
        let mut transcript = ClaudeTranscript::new(vec!["secret-key".into()]);
        let call = json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read","id":"call-2","input":{"file_path":"source.rs","credential":"secret-key"}}]}});
        let mut result = json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"call-2","content":[{"type":"text","text":"HEAD secret-key".to_owned() + &"界".repeat(9000) + " secret-key TAIL"}]}]}});
        if let Some(error) = is_error {
            result["message"]["content"][0]["is_error"] = json!(error);
        }
        let mut logs = Vec::new();
        for event in [&call, &call, &result, &result] {
            let wire = format!("{event}\n").replace("secret-key", r"\u0073ecret-key");
            for chunk in wire.as_bytes().chunks(97) {
                logs.extend(transcript.push(chunk));
            }
        }
        logs.extend(transcript.finish_stream());
        assert_eq!(logs.len(), 2);
        for log in &logs {
            assert!(log.text.len() <= 8192);
            assert!(log.text.contains("call-2"));
            assert!(!log.text.contains("secret-key"));
        }
        assert!(logs[0].text.contains("source.rs"));
        assert!(logs[1].text.contains("HEAD"));
        assert!(logs[1].text.contains("TAIL"));
        assert!(logs[1].text.contains("[truncated]"));
        let status = match is_error {
            Some(true) => "error",
            Some(false) => "success",
            None => "unknown",
        };
        assert!(logs[1].text.contains(&format!("status={status}")));
    }
}
