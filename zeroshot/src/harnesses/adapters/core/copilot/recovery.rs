//! Classification shared by session.error and correlated session.send RPC failures.
use serde_json::Value;
use crate::native_v2_runner::{NodeRunnerError, RetryHint};

pub(super) fn classify(data: &Value, message: &str) -> Option<NodeRunnerError> {
    let kind = data["errorType"].as_str();
    let code = data["errorCode"].as_str();
    let status = data["statusCode"]
        .as_u64()
        .and_then(|code| u16::try_from(code).ok())
        .filter(|status| (400..600).contains(status));
    if kind == Some("authentication") || status == Some(401) {
        return Some(NodeRunnerError::AuthenticationRequired(message.to_owned()));
    }
    let hint = if matches!(kind, Some("authorization" | "policy" | "context_limit"))
        || matches!(
            code,
            Some("billing_not_configured" | "insufficient_quota" | "credit_balance_exhausted")
        )
        || matches!(
            data["providerErrorType"].as_str(),
            Some("billing_error" | "insufficient_quota")
        ) {
        RetryHint::Permanent
    } else if kind == Some("quota") {
        if code == Some("quota_exceeded") {
            return Some(NodeRunnerError::QuotaExhausted(message.to_owned()));
        }
        // No authoritative mapping from a session budget to an account allowance.
        RetryHint::Permanent
    } else if matches!(status, None | Some(400))
        && message
            .to_ascii_lowercase()
            .contains("grammar compilation rate limit exceeded")
    {
        // Copilot can report this particular throttle as an otherwise non-retryable 400.
        RetryHint::Throttled
    } else if let Some(status) = status {
        RetryHint::from_http(status)
    } else if kind == Some("rate_limit") {
        RetryHint::Throttled
    } else {
        return None;
    };
    Some(NodeRunnerError::ProviderFailure(hint, message.to_owned()))
}

// The Copilot chat session can consume chat or premium interactions, never a
// completions entitlement. An unqualified account error cannot pick between two
// blocked buckets or prove a reset from a rounded percentage.
pub(super) fn reset_seconds(result: &Value) -> Option<i64> {
    let snapshots = result.get("snapshots")?.as_object()?;
    let mut blocked = ["chat", "premium_interactions"]
        .into_iter()
        .filter_map(|name| snapshots.get(name))
        .filter(|snapshot| snapshot["hasQuota"] == false);
    let snapshot = blocked.next()?;
    if blocked.next().is_some()
        || snapshot["isUnlimitedEntitlement"] != false
        || snapshot["usageAllowedWithExhaustedQuota"] != false
        || snapshot["overageAllowedWithExhaustedQuota"] != false
        || snapshot["resetDateEstimated"] != false
    {
        return None;
    }
    let millis = snapshot["resetDateEpochMs"].as_i64()?.checked_add(999)?;
    (millis > 999).then_some(millis / 1000)
}
