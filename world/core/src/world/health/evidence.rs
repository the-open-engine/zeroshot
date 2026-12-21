//! Extract diagnostics from harness events, never from user prompts or tool arguments.
use serde_json::{Value, json};

fn diagnostic(text: &str) -> Option<&'static str> {
    let text = text.to_ascii_lowercase();
    if [
        "rate_limit_error",
        "rate_limit_exceeded",
        "rate_limit_event",
        "rate limit exceeded",
        "rate limit reached",
        "rate-limited",
        "too many requests",
        "http 429",
    ]
    .iter()
    .any(|s| text.contains(s))
    {
        return Some("rate-limited");
    }
    if [
        "context_length_exceeded",
        "context window full",
        "context limit",
        "context pressure",
    ]
    .iter()
    .any(|s| text.contains(s))
    {
        return Some("context-pressure");
    }
    ["retrying", "retry attempt", "retry_attempt", "reconnecting"]
        .iter()
        .any(|s| text.contains(s))
        .then_some("retry")
}

fn pressure(v: &Value) -> bool {
    let info = &v["info"];
    let used = info["last_token_usage"]["total_tokens"]
        .as_f64()
        .unwrap_or_default();
    let limit = info["model_context_window"].as_f64().unwrap_or_default();
    limit > 0.0 && used / limit >= 0.85
}

fn error_text(v: &Value) -> Option<String> {
    let error = &v["error"];
    if !error.is_null() {
        return Some(error.to_string());
    }
    if v["is_error"] == true {
        return Some(v["result"].to_string());
    }
    let kind = v["type"].as_str().unwrap_or_default();
    if matches!(
        kind,
        "error" | "retry" | "system" | "rate_limit_event" | "turn.failed" | "thread.error"
    ) {
        return Some(v.to_string());
    }
    None
}

pub fn event_action(v: &Value, at: &Value) -> Option<Value> {
    let event = v.get("payload").filter(|p| p.is_object()).unwrap_or(v);
    if event["type"] == "rate_limit_event" && event["rate_limit_info"]["status"] != "rejected" {
        return None;
    }
    let (kind, text) = if pressure(event) {
        (
            "context-pressure",
            "Context is at least 85% full".to_owned(),
        )
    } else {
        let text = error_text(event)?;
        let kind = if event["type"] == "retry" {
            "retry"
        } else {
            diagnostic(&text)?
        };
        (kind, text)
    };
    Some(
        json!({"at":at,"kind":"health","healthKind":kind,"text":text.chars().take(200).collect::<String>()}),
    )
}

pub fn log_action(text: &str, at: &Value) -> Option<Value> {
    let lower = text.trim_start().to_ascii_lowercase();
    let diagnostic_prefix = [
        "error",
        "warn",
        "api error",
        "rate",
        "retry",
        "reconnect",
        "http",
        "429",
        "too many",
        "context",
    ];
    if !diagnostic_prefix
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        return None;
    }
    Some(
        json!({"at":at,"kind":"health","healthKind":diagnostic(text)?,"text":text.chars().take(200).collect::<String>()}),
    )
}

pub fn permission_mode(v: &Value) -> Option<&'static str> {
    let p = v.get("payload").unwrap_or(v);
    let evidence = p
        .get("permissionMode")
        .or_else(|| p.get("sandbox_policy"))?;
    let mode = evidence
        .as_str()
        .or(evidence["type"].as_str())
        .unwrap_or_default();
    match mode {
        "plan" | "read-only" => Some("plan"),
        "acceptEdits" | "workspace-write" => Some("edit"),
        "bypassPermissions" | "danger-full-access" => Some("autonomous"),
        _ => Some("unknown"),
    }
}

/// Positive provider output, excluding user input, usage telemetry and error messages.
pub fn recovered(v: &Value) -> bool {
    let p = v.get("payload").filter(|p| p.is_object()).unwrap_or(v);
    if p["is_error"] == true || !p["error"].is_null() {
        return false;
    }
    match p["type"].as_str().unwrap_or_default() {
        "assistant" => has_text(&p["message"]["content"]),
        "message" if p["role"] == "assistant" => has_text(&p["content"]),
        "agent_message" => p["message"]
            .as_str()
            .or(p["text"].as_str())
            .is_some_and(|s| !s.is_empty()),
        "function_call_output" | "tool_result" => true,
        _ => false,
    }
}
fn has_text(content: &Value) -> bool {
    if content.as_str().is_some_and(|s| !s.is_empty()) {
        return true;
    }
    content.as_array().is_some_and(|blocks| {
        blocks
            .iter()
            .any(|b| b["text"].as_str().is_some_and(|s| !s.is_empty()))
    })
}
