use super::*;
use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::json;

fn decoder() -> CodexOutputDecoder {
    let mut decoder = CodexOutputDecoder::new();
    decoder.set_thread("thread").assert_value();
    decoder.set_turn("turn").assert_value();
    decoder
}
fn event(method: &str, extra: Value) -> Value {
    let mut params = json!({"threadId":"thread","turnId":"turn"});
    params
        .as_object_mut()
        .assert_value()
        .extend(extra.as_object().assert_value().clone());
    json!({"method":method,"params":params})
}

#[test]
fn only_failed_terminal_native_kinds_confirm_rejections() {
    for (kind, expected) in [
        ("usageLimitExceeded", "quota"),
        ("unauthorized", "auth"),
        ("modelNotFound", "model"),
        ("rateLimitExceeded", "throttle"),
        ("other", "unknown"),
    ] {
        for retry in [true, false] {
            let mut decoder = decoder();
            decoder.accept(&event("error", json!({"willRetry":retry,"error":{"message":"quota exhausted", "codexErrorInfo":kind}}))).assert_value();
            assert!(decoder.finish().rejection().is_none());
        }
        let mut decoder = decoder();
        decoder.accept(&event("turn/completed", json!({"turn":{"id":"turn","status":"failed","error":{"message":"native failure", "codexErrorInfo":kind}}}))).assert_value();
        let actual = match decoder.finish().rejection() {
            Some(NodeRunnerError::QuotaExhausted(_)) => "quota",
            Some(NodeRunnerError::AuthenticationRequired(_)) => "auth",
            Some(NodeRunnerError::ModelUnavailable(_)) => "model",
            Some(NodeRunnerError::ProviderFailure(
                crate::native_v2_runner::RetryHint::Throttled,
                _,
            )) => "throttle",
            None => "unknown",
            result => panic!("unexpected rejection {result:?}"),
        };
        assert_eq!(actual, expected);
    }
}

#[test]
fn message_and_tool_content_never_classify_failures() {
    let mut decoder = decoder();
    decoder
        .accept(&event(
            "item/completed",
            json!({"item":{"type":"agentMessage", "text":"usageLimitExceeded quota exhausted"}}),
        ))
        .assert_value();
    decoder.accept(&event("turn/completed", json!({"turn":{"id":"turn","status":"failed","error":{"message":"usageLimitExceeded quota exhausted"}}}))).assert_value();
    assert!(decoder.finish().rejection().is_none());
}

#[test]
fn notifications_require_the_owned_thread_and_turn() {
    for (thread, turn) in [("foreign", "turn"), ("thread", "foreign")] {
        let mut decoder = decoder();
        assert!(decoder.accept(&json!({"method":"thread/tokenUsage/updated","params":{"threadId":thread,"turnId":turn,"tokenUsage":{"total":{"inputTokens":999,"outputTokens":999}}}})).assert_value().is_empty());
        assert!(decoder.token_usage().is_none());
        decoder.accept(&json!({"method":"turn/completed","params":{"threadId":thread,"turn":{"id":turn,"status":"failed","error":{"codexErrorInfo":"usageLimitExceeded","message":"foreign"}}}})).assert_value();
        assert!(!decoder.is_settled());
    }
    assert!(decoder().set_thread("").is_err());
    assert!(decoder().set_turn("bad\0id").is_err());
}

#[test]
fn native_total_usage_replaces_updates_and_retains_a_postterminal_report() {
    let mut decoder = decoder();
    for (input, output) in [(120, 12), (100, 10), (100, 10)] {
        decoder.accept(&event("thread/tokenUsage/updated", json!({"tokenUsage":{"total":{"inputTokens":input,"outputTokens":output,"cachedInputTokens":20,"cacheWriteInputTokens":10},"last":{"inputTokens":99999}}}))).assert_value();
        assert_eq!(
            decoder.token_usage().assert_value().input_tokens.get(),
            input
        );
    }
    decoder
        .accept(&event(
            "item/completed",
            json!({"item":{"type":"agentMessage", "text":"done"}}),
        ))
        .assert_value();
    decoder
        .accept(&event(
            "turn/completed",
            json!({"turn":{"id":"turn","status":"completed"}}),
        ))
        .assert_value();
    decoder
        .accept(&event(
            "thread/tokenUsage/updated",
            json!({"tokenUsage":{"total":{"inputTokens":130,"outputTokens":13}}}),
        ))
        .assert_value();
    let output = decoder.finish();
    assert_eq!(output.token_usage().assert_value().input_tokens.get(), 130);
    assert_eq!(output.final_message().assert_value(), "done");
}

#[test]
fn tools_preserve_native_actions_and_deduplicate_snapshots() {
    for item in [
        json!({"id":"tool","type":"collabAgentToolCall","tool":"spawnAgent", "senderThreadId":"sender","receiverThreadIds":["receiver"], "prompt":"task", "agentsStates":{"receiver":{"status":"completed"}}}),
        json!({"id":"tool","type":"webSearch","action":{"type":"search","queries":["first","second"]}}),
        json!({"id":"tool","type":"webSearch","action":{"type":"openPage","url":"https://example.invalid"}}),
        json!({"id":"tool","type":"webSearch","action":{"type":"findInPage","pattern":"needle"}}),
        json!({"id":"tool","type":"mcpToolCall","server":"server","tool":"lookup","arguments":{"query":"test"},"result":"result"}),
        json!({"id":"tool","type":"commandExecution","command":"scan","aggregatedOutput":"output", "exitCode":0}),
    ] {
        let mut decoder = decoder();
        let mut emissions = Vec::new();
        for method in [
            "item/started",
            "item/started",
            "item/completed",
            "item/completed",
        ] {
            emissions.extend(
                decoder
                    .accept(&event(method, json!({"item":item})))
                    .assert_value(),
            );
        }
        assert_eq!(emissions.len(), 2);
        let mut rendered = Vec::new();
        for emission in emissions {
            emission.emit(&ProviderText::new(&[]), &mut rendered);
        }
        assert!(!rendered.is_empty());
    }
}

// Settlement unit tests retain a small semantic transcript builder, outside the product decoder.
pub(super) fn parse_transcript(bytes: &[u8]) -> CodexOutput {
    let mut decoder = decoder();
    for line in bytes.split(|byte| *byte == b'\n') {
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let method = value["type"].as_str().unwrap_or_default();
        let extra = match method {
            "item.completed" => {
                let mut item = value["item"].clone();
                item["type"] = json!("agentMessage");
                json!({"item":item})
            }
            "turn.completed" | "turn.failed" => {
                json!({"turn":{"id":"turn","status":if method == "turn.completed" {"completed"} else {"failed"},"error":value["error"]}})
            }
            _ => continue,
        };
        if let Some(usage) = value.get("usage") {
            decoder.accept(&event("thread/tokenUsage/updated", json!({"tokenUsage":{"total":{"inputTokens":usage["input_tokens"],"outputTokens":usage["output_tokens"],"cachedInputTokens":usage["cached_input_tokens"],"cacheWriteInputTokens":usage["cache_write_input_tokens"]}}}))).assert_value();
        }
        decoder
            .accept(&event(&method.replace('.', "/"), extra))
            .assert_value();
    }
    decoder.finish()
}

#[test]
fn terminal_http_variants_use_typed_status_only() {
    use crate::native_v2_runner::RetryHint;
    for (kind, hint) in [
        (
            json!({"responseTooManyFailedAttempts":{"httpStatusCode":429}}),
            RetryHint::Throttled,
        ),
        (
            json!({"responseStreamDisconnected":{"httpStatusCode":null}}),
            RetryHint::Transient,
        ),
        (
            json!({"responseStreamDisconnected":{"httpStatusCode":200}}),
            RetryHint::Transient,
        ),
        (
            json!({"activeTurnNotSteerable":{"turnKind":"review"}}),
            RetryHint::Permanent,
        ),
        (
            json!({"httpConnectionFailed":{"httpStatusCode":503}}),
            RetryHint::Transient,
        ),
        (
            json!({"responseStreamConnectionFailed":{"httpStatusCode":400}}),
            RetryHint::Permanent,
        ),
        (
            json!("organizationSpendLimitExceeded"),
            RetryHint::Permanent,
        ),
        (json!("serverOverloaded"), RetryHint::Transient),
        (json!("contextWindowExceeded"), RetryHint::Permanent),
    ] {
        let mut d = decoder();
        d.accept(&event("turn/completed", json!({"turn":{"id":"turn","status":"failed","error":{"message":"fixture","codexErrorInfo":kind}}}))).assert_value();
        assert_eq!(
            d.finish().rejection(),
            Some(NodeRunnerError::ProviderFailure(hint, "fixture".into()))
        );
    }
    for invalid in [
        json!({"other":{"httpStatusCode":429}}),
        json!({"httpConnectionFailed":{"httpStatusCode":"429"}}),
        json!({"responseTooManyFailedAttempts":{"httpStatusCode":429},"unknown":{}}),
    ] {
        assert!(Failure::parse(&invalid).is_none());
    }
    let mut d = decoder();
    d.reject_request(&json!({"code":-1,"message":"auth","data":{"codexErrorInfo":{"httpConnectionFailed":{"httpStatusCode":401}}}}), true).assert_value();
    assert!(matches!(
        d.finish().rejection(),
        Some(NodeRunnerError::AuthenticationRequired(_))
    ));
}

#[test]
fn only_nonempty_deltas_for_the_active_turn_mark_progress() {
    let mut decoder = decoder();
    for method in [
        "item/reasoning/textDelta",
        "item/reasoning/summaryTextDelta",
        "item/agentMessage/delta",
        "item/plan/delta",
    ] {
        let accepted = decoder
            .accept(&event(method, json!({"delta":"private"})))
            .assert_value();
        assert!(matches!(accepted.as_slice(), [CodexEmission::ModelDelta]));
        for other in [
            json!({"delta":""}),
            json!({"turnId":"foreign","delta":"ignored"}),
        ] {
            assert!(
                decoder
                    .accept(&event(method, other))
                    .assert_value()
                    .is_empty()
            );
        }
    }
}
