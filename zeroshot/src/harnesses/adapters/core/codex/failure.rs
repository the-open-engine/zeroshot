//! Codex 0.178 app-server terminal errors and account limits. No diagnostic text is parsed.
use serde_json::Value;
use crate::native_v2_runner::{NodeRunnerError, RetryHint};

pub(super) enum Failure {
    Auth,
    Model,
    Quota,
    Provider(RetryHint),
}

impl Failure {
    pub(super) fn parse(info: &Value) -> Option<Self> {
        let hint = match info.as_str() {
            Some("usageLimitExceeded") => return Some(Self::Quota),
            Some("unauthorized") => return Some(Self::Auth),
            Some("modelNotFound") => return Some(Self::Model),
            Some("rateLimitExceeded") => RetryHint::Throttled,
            Some(
                "serverOverloaded"
                | "internalServerError"
                | "flexUnavailable"
                | "policyCapacityUnavailable",
            ) => RetryHint::Transient,
            Some(
                "apiKeySpendLimitExceeded"
                | "projectSpendLimitExceeded"
                | "organizationSpendLimitExceeded"
                | "gatewaySpendLimitExceeded"
                | "sessionBudgetExceeded"
                | "contextWindowExceeded"
                | "badRequest"
                | "cyberPolicy"
                | "bioPolicy"
                | "misalignmentPolicyViolation"
                | "tooManyDenials"
                | "inferenceHookDenied"
                | "sandboxError"
                | "threadRollbackFailed",
            ) => RetryHint::Permanent,
            Some(_) => return None,
            None => return Self::connection(info),
        };
        Some(Self::Provider(hint))
    }

    fn connection(info: &Value) -> Option<Self> {
        let object = info.as_object().filter(|object| object.len() == 1)?;
        let (kind, fields) = object.iter().next()?;
        if kind == "activeTurnNotSteerable" {
            return Some(Self::Provider(RetryHint::Permanent));
        }
        if !matches!(
            kind.as_str(),
            "httpConnectionFailed"
                | "responseStreamConnectionFailed"
                | "responseStreamDisconnected"
                | "responseTooManyFailedAttempts"
        ) {
            return None;
        }
        let status = fields.as_object()?.get("httpStatusCode");
        let status = match status {
            None | Some(Value::Null) => return Some(Self::Provider(RetryHint::Transient)),
            Some(code) => u16::try_from(code.as_u64()?).ok()?,
        };
        Some(match status {
            401 | 403 => Self::Auth,
            // A stream can disconnect after the HTTP handshake succeeded.
            200..=299 if kind == "responseStreamDisconnected" => {
                Self::Provider(RetryHint::Transient)
            }
            _ => Self::Provider(RetryHint::from_http(status)),
        })
    }

    pub(super) fn rejection(&self, detail: String) -> NodeRunnerError {
        match self {
            Self::Auth => NodeRunnerError::AuthenticationRequired(detail),
            Self::Model => NodeRunnerError::ModelUnavailable(detail),
            Self::Quota => NodeRunnerError::QuotaExhausted(format!(
                "Codex usage quota exhausted. Resume with `zeroshot resume RUN_ID` after provider usage becomes available. Native result: {detail}"
            )),
            Self::Provider(hint) => NodeRunnerError::ProviderFailure(*hint, detail),
        }
    }
}

/// Identifies the account only inside this invocation. Never included in a diagnostic or checkpoint.
pub(super) struct Reset {
    pub(super) account: String,
    pub(super) at: i64,
}

impl Reset {
    pub(super) fn blocked(result: &Value) -> Option<Self> {
        // This flag is validated against the active account by the app-server. Percentages
        // alone cannot establish either exhaustion or subsequent permission to use the account.
        if result["ordinaryUsageAllowed"] != false {
            return None;
        }
        let account = result["accountId"].as_str().filter(|s| !s.is_empty())?;
        let bucket = match &result["rateLimitsByLimitId"] {
            Value::Null => &result["rateLimits"],
            map => &map["codex"],
        };
        if bucket["limitId"] != "codex"
            || bucket["spendControlReached"] == true
            || (!bucket["rateLimitReachedType"].is_null()
                && bucket["rateLimitReachedType"] != "rate_limit_reached")
        {
            return None;
        }
        let mut at = None;
        for window in [&bucket["primary"], &bucket["secondary"]] {
            if window.is_null() {
                continue;
            }
            match window["usedPercent"].as_u64()? {
                0..=99 => continue,
                100 => {
                    let reset = window["resetsAt"].as_i64()?;
                    at = Some(reset.max(at.unwrap_or(reset)));
                }
                _ => return None,
            }
        }
        Some(Self {
            account: account.to_owned(),
            at: at?,
        })
    }
}
