//! OpenCode maps provider responses to Session.StructuredError before emitting JSONL.
//! See packages/core/src/session/to-session-error.ts at 101776024cc69bafb3f9dc90027ab4d1eab40a2a.
use serde_json::Value;
use std::time::Duration;
use crate::native_v2_runner::{NodeRunnerError, RetryHint};

pub(super) fn classify(error: &Value) -> Option<NodeRunnerError> {
    let kind = error["type"].as_str()?.strip_prefix("provider.")?;
    let detail = error["message"].as_str().unwrap_or(kind).to_owned();
    let status = error["status"]
        .as_u64()
        .and_then(|n| u16::try_from(n).ok())
        .filter(|n| (400..600).contains(n));
    let body = error
        .pointer("/response/body")
        .and_then(Value::as_str)
        .and_then(|text| serde_json::from_str::<Value>(text).ok());
    let upstream = body
        .as_ref()
        .and_then(|body| body.get("error"))
        .unwrap_or(&Value::Null);
    if kind == "auth" || status == Some(401) {
        return Some(NodeRunnerError::AuthenticationRequired(detail));
    }
    if (kind == "invalid-request" && status == Some(404) && upstream["code"] == "model_not_found")
        || (kind == "no-route" && detail.starts_with("Model unavailable:"))
    {
        return Some(NodeRunnerError::ModelUnavailable(detail));
    }
    let hint = match kind {
        "chatgpt-limit"
        | "free-limit"
        | "go-limit"
        | "budget-limit"
        | "model-budget-limit"
        | "content-filter"
        | "invalid-request"
        | "unsupported-operation"
        | "no-route" => RetryHint::Permanent,
        // OpenRouter also returns 402 while earlier requests are still settling.
        _ if status == Some(402)
            && upstream["metadata"]["limit_source"] == "openrouter_in_flight_budget"
            && upstream["metadata"]["reason"] == "in_flight_budget_exhausted" =>
        {
            RetryHint::Throttled
        }
        "quota" => RetryHint::Permanent,
        _ if upstream["code"] == "insufficient_quota" || upstream["type"] == "billing_error" => {
            RetryHint::Permanent
        }
        "rate-limit" if status.is_none() => RetryHint::Throttled,
        "transport" | "timeout" | "internal" if status.is_none() => RetryHint::Transient,
        _ => RetryHint::from_http(status?),
    };
    // The CLI normalizes provider retry headers to one millisecond delay.
    let hint = match error["retryAfterMs"].as_u64() {
        Some(ms) if hint != RetryHint::Permanent => RetryHint::After(Duration::from_millis(ms)),
        _ => hint,
    };
    Some(NodeRunnerError::ProviderFailure(hint, detail))
}
