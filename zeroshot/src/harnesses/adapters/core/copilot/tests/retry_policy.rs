use super::*;

#[tokio::test]
async fn retry_preserves_the_session_and_continues_only_an_accepted_prompt() {
    for (mode, accepted) in [("quota_once", true), ("throttle_rpc", false)] {
        let fixture = Fixture::new(mode).await;
        let events = verified_events(&fixture).await;
        let capture = fixture.capture();
        assert_eq!(
            method_count(&capture, "session.quota.get"),
            usize::from(accepted)
        );
        assert_eq!(method_count(&capture, "session.resume"), 1);
        let sends = capture
            .iter()
            .filter(|message| message["method"] == "session.send")
            .collect::<Vec<_>>();
        assert_eq!(sends.len(), 2);
        let expected = if accepted {
            crate::native_v2_capsule::provider_process::CONTINUE_PROMPT
        } else {
            sends[0]["params"]["prompt"].as_str().assert_value()
        };
        assert_eq!(sends[1]["params"]["prompt"], expected);
        assert!(!format!("{events:?}").contains("gho_fake-secret"));
    }
}

#[tokio::test]
async fn terminal_and_uncorrelated_failures_never_replay_the_turn() {
    for mode in [
        "billing_rpc",
        "active_tool_rpc",
        "quota_estimated",
        "unrelated_quota",
    ] {
        let fixture = Fixture::new(mode).await;
        let (_, outcome) = complete(fixture.start(1).await).await;
        assert!(!format!("{outcome:?}").contains("gho_fake-secret"));
        match mode {
            "unrelated_quota" => verified(outcome),
            "quota_estimated" => {
                assert!(matches!(outcome, Err(NodeRunnerError::QuotaExhausted(_))))
            }
            _ => assert!(matches!(
                outcome,
                Err(NodeRunnerError::ProviderFailure(RetryHint::Permanent, _))
            )),
        }
        let capture = fixture.capture();
        assert_eq!(method_count(&capture, "session.send"), 1);
        assert_eq!(
            method_count(&capture, "session.quota.get"),
            usize::from(mode == "quota_estimated")
        );
    }
}

#[test]
fn only_a_single_confirmed_blocking_chat_entitlement_has_a_trusted_reset() {
    let bucket = json!({"hasQuota":false,"isUnlimitedEntitlement":false,
        "usageAllowedWithExhaustedQuota":false,"overageAllowedWithExhaustedQuota":false,
        "resetDateEstimated":false,"resetDateEpochMs":1893456000001_i64});
    let mut data = json!({"snapshots":{"premium_interactions":bucket}});
    assert_eq!(recovery::reset_seconds(&data), Some(1893456001));
    for field in [
        "hasQuota",
        "isUnlimitedEntitlement",
        "usageAllowedWithExhaustedQuota",
        "overageAllowedWithExhaustedQuota",
        "resetDateEstimated",
    ] {
        for value in [Value::Null, Value::Bool(true)] {
            let mut invalid = data.clone();
            invalid["snapshots"]["premium_interactions"][field] = value;
            assert_eq!(recovery::reset_seconds(&invalid), None);
        }
    }
    data["snapshots"]["chat"] = bucket.clone();
    assert_eq!(recovery::reset_seconds(&data), None);
    assert_eq!(
        recovery::reset_seconds(&json!({"snapshots":{"completions":bucket}})),
        None
    );
}

#[test]
fn grammar_throttles_require_the_specific_message_and_cannot_override_billing() {
    for message in [
        "400 Grammar compilation rate limit exceeded. You can try again later.",
        "GRAMMAR COMPILATION RATE LIMIT EXCEEDED",
    ] {
        for data in [Value::Null, json!({"statusCode":400})] {
            assert!(matches!(
                recovery::classify(&data, message),
                Some(NodeRunnerError::ProviderFailure(RetryHint::Throttled, _))
            ));
        }
        let billing = json!({"errorType":"quota", "errorCode":"billing_not_configured"});
        assert!(matches!(
            recovery::classify(&billing, message),
            Some(NodeRunnerError::ProviderFailure(RetryHint::Permanent, _))
        ));
    }
    for message in [
        "HTTP 400: Invalid JSON schema",
        "generic rate limit exceeded",
    ] {
        assert!(recovery::classify(&Value::Null, message).is_none());
    }
}
