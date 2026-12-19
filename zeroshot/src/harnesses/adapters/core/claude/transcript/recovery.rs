//! Native error fields are only authoritative alongside a failed terminal result.
use serde_json::{Map, Value};
use crate::native_v2_runner::RetryHint;

pub(super) fn api_hint(event: &Map<String, Value>) -> Option<RetryHint> {
    let error = event.get("error").and_then(Value::as_str);
    if matches!(
        event.get("api_error_code").and_then(Value::as_str),
        Some(
            "enforced_spend_limit_reached"
                | "insufficient_quota"
                | "credits_required"
                | "billing_error"
        )
    ) || matches!(
        error,
        Some(
            "billing_error"
                | "account_on_hold"
                | "verification_required"
                | "oauth_org_not_allowed"
                | "cloud_credential_error"
                | "invalid_request"
                | "max_output_tokens"
                | "model_not_found"
        )
    ) {
        return Some(RetryHint::Permanent);
    }
    if let Some(status) = event
        .get("api_error_status")
        .and_then(Value::as_u64)
        .and_then(|value| u16::try_from(value).ok())
        .filter(|value| (400..600).contains(value))
    {
        return Some(match status {
            529 => RetryHint::Transient, // Anthropic overload
            _ => RetryHint::from_http(status),
        });
    }
    match error {
        Some("rate_limit") => Some(RetryHint::Throttled),
        Some("overloaded" | "server_error") => Some(RetryHint::Transient),
        _ => None,
    }
}

pub(super) fn result_hint(
    event: &Map<String, Value>,
    assistant: Option<RetryHint>,
) -> Option<RetryHint> {
    if assistant == Some(RetryHint::Permanent)
        || matches!(
            event.get("subtype").and_then(Value::as_str),
            Some(
                "error_max_turns" | "error_max_structured_output_retries" | "error_max_budget_usd"
            )
        )
    {
        return Some(RetryHint::Permanent);
    }
    api_hint(event).or(assistant)
}

pub(super) fn reset_seconds(info: &Map<String, Value>) -> Option<i64> {
    if !matches!(
        info.get("rateLimitType").and_then(Value::as_str),
        Some("five_hour" | "seven_day" | "seven_day_sonnet" | "seven_day_opus")
    ) || ["errorCode", "limitScope"]
        .iter()
        .any(|key| info.get(*key).is_some_and(|value| !value.is_null()))
        || ["isUsingOverage", "overageInUse"]
            .iter()
            .any(|key| info.get(*key).is_some_and(|value| value != false))
    {
        return None;
    }
    let value = info.get("resetsAt")?.as_i64()?;
    // Claude reports epoch seconds. Preserve other shapes as diagnostics only.
    (1..1_000_000_000_000).contains(&value).then_some(value)
}
