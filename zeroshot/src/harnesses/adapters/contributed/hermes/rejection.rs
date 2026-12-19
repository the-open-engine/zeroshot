//! Preserve native result classifications; legacy message-only failures remain crashes.
use serde_json::Value;
use crate::native_v2_runner::{NodeRunnerError, RetryHint};

pub(super) fn classify(event: &Value, model: &str, detail: String) -> NodeRunnerError {
    match event.get("failure_reason").and_then(Value::as_str) {
        Some("auth" | "auth_permanent") => NodeRunnerError::AuthenticationRequired(detail),
        Some("model_not_found" | "model_entitlement") => {
            NodeRunnerError::ModelUnavailable(format!("model {model}: {detail}"))
        }
        Some("billing") => NodeRunnerError::QuotaExhausted(detail),
        Some(
            "ssl_cert_verification"
            | "context_overflow"
            | "payload_too_large"
            | "provider_policy_blocked"
            | "content_policy_blocked"
            | "data_policy_denied"
            | "format_error",
        ) => NodeRunnerError::ProviderFailure(RetryHint::Permanent, detail),
        Some("rate_limit" | "upstream_rate_limit") if can_continue(event) => {
            NodeRunnerError::ProviderFailure(RetryHint::Throttled, detail)
        }
        Some("overloaded" | "server_error" | "timeout") if can_continue(event) => {
            NodeRunnerError::ProviderFailure(RetryHint::Transient, detail)
        }
        _ => NodeRunnerError::DriverDetail(detail),
    }
}

fn can_continue(event: &Value) -> bool {
    event["failed"] == true && event["interrupted"] == false && event["completed"] == false
}

#[cfg(test)]
mod tests;
