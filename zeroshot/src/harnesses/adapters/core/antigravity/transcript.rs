//! Antigravity's stream-json event stream.
//!
//! One JSON line per event: `init`, a `step_update` for every step of the conversation, and a
//! `result` when a turn ends. A message queued on stdin starts a further turn in the same
//! process with a result of its own, so the last result is the node's answer.

use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;

use openengine_cluster_protocol::TokenCount;

use crate::harnesses::adapters::core::stdin_messages::TurnSignal;
use crate::harnesses::adapters::core::tool_activity::{
    ToolActivity, ToolEntry, ToolIdentity, error_status,
};
use crate::native_v2_capsule::provider_json_lines::{
    ProviderJsonLine, ProviderJsonLines, parse_provider_json,
};
use crate::native_v2_capsule::provider_process::{
    ProviderAttempt, ProviderEmission, ProviderProcessFailure, ProviderProcessFailureKind,
    ProviderResult, ProviderTurnFailure, text::ProviderText, turn::ProviderTranscript,
};
use crate::native_v2_contract::TokenUsageDelta;
use crate::native_v2_runner::{DriverControl, LiveOutputStream, NodeRunnerError, RetryHint};

/// Antigravity's stderr record of the provider error that ended a turn.
const NATIVE_ERROR: &str = "AGY_ERROR: ";

enum Terminal {
    Complete(String),
    Failed(String),
    /// The turn ended at a tool call its permission settings do not allow. Another turn under
    /// the same settings would end there again.
    Denied(String),
}

/// What the stdin side of a turn learns from stdout, in the order stdout reported it.
#[derive(Debug, PartialEq)]
pub(super) enum TurnEvent {
    /// A tool call, as the hook event shared memory matches on.
    ToolCall(Value),
    Signal(TurnSignal),
}

pub(super) struct AntigravityTranscript {
    lines: ProviderJsonLines,
    conversation: Option<String>,
    conflicting_identity: bool,
    /// The result of the turn that has ended. A queued message starts a further turn, which
    /// alone answers from then on.
    terminal: Option<Terminal>,
    /// Sum over the model requests that have ended in this process.
    usage: Option<TokenUsageDelta>,
    /// A malformed count or an overflow makes the total permanently incomplete.
    usage_invalid: bool,
    output: ProviderText,
    tools: ToolActivity,
    control: Option<DriverControl>,
    /// The turn in progress has answered through the `finish` tool.
    finished: bool,
    native_error: Option<Value>,
    events: Option<UnboundedSender<TurnEvent>>,
}

impl AntigravityTranscript {
    pub(super) fn new(redactions: Vec<String>) -> Self {
        Self {
            lines: ProviderJsonLines::new(),
            conversation: None,
            conflicting_identity: false,
            terminal: None,
            usage: None,
            usage_invalid: false,
            output: ProviderText::new(&redactions),
            tools: ToolActivity::default(),
            control: None,
            finished: false,
            native_error: None,
            events: None,
        }
    }

    pub(super) fn with_control(mut self, control: &DriverControl) -> Self {
        self.control = Some(control.clone());
        self
    }

    pub(super) fn reporting(mut self, events: UnboundedSender<TurnEvent>) -> Self {
        self.events = Some(events);
        self
    }

    fn accept(
        &mut self,
        records: impl IntoIterator<Item = ProviderJsonLine>,
    ) -> Vec<ProviderEmission> {
        let mut emissions = Vec::new();
        for record in records {
            // An oversized or malformed record never fails the turn on its own: a turn without
            // a result still settles as a failure.
            let ProviderJsonLine::Record(bytes) = record else {
                continue;
            };
            let Ok(value) = parse_provider_json(&bytes) else {
                continue;
            };
            match value.get("event").and_then(Value::as_str) {
                Some("init") => self.observe_conversation(&value),
                Some("step_update") => self.accept_step(&value["step_update"], &mut emissions),
                Some("result") => self.accept_result(&value["result"], &mut emissions),
                _ => {}
            }
        }
        emissions
    }

    fn observe_conversation(&mut self, record: &Value) {
        let Some(id) = record["conversation_id"]
            .as_str()
            .filter(|id| !id.is_empty())
        else {
            return;
        };
        if let Some(known) = &self.conversation {
            self.conflicting_identity |= known != id;
        } else {
            self.conversation = Some(id.to_owned());
        }
    }

    fn accept_step(&mut self, step: &Value, emissions: &mut Vec<ProviderEmission>) {
        let settled = settled(step);
        match step["step_type"].as_str() {
            Some("agent_response") => {
                if let Some(text) = step["text_delta"].as_str() {
                    self.output.push_delta(
                        emissions,
                        (LiveOutputStream::Output, text),
                        self.control.as_ref(),
                    );
                }
                if settled {
                    self.output.boundary(emissions);
                    self.record_usage(step.get("usage"));
                }
            }
            Some("tool") => self.accept_tool(step, &step["tool_info"], emissions),
            Some("subagent") => {
                // A native subagent's own model requests and tool calls are not reported.
                self.usage_invalid = true;
                let info = json!({"parameters": step["subagent_info"]});
                self.accept_tool(step, &info, emissions);
            }
            Some("finish") if step["state"] == "DONE" => self.finished = true,
            // A further turn opens after a result: the ended turn's answer no longer counts.
            Some("user_input") if settled && self.terminal.is_some() => {
                self.terminal = None;
                self.report(TurnEvent::Signal(TurnSignal::Taken));
            }
            // Antigravity retries a failed model request itself and names the cause only in the
            // error that ends the turn.
            Some("error_message") if settled => {
                if let Some(control) = &self.control {
                    control.provider_retrying();
                }
                self.output
                    .emit_progress(emissions, "Antigravity reported a failed model request");
            }
            _ => {}
        }
    }

    fn accept_tool(&mut self, step: &Value, info: &Value, emissions: &mut Vec<ProviderEmission>) {
        self.output.boundary(emissions);
        let identity = ToolIdentity {
            name: step["tool_name"].as_str().unwrap_or("unknown").to_owned(),
            id: step.get("step_index").map(Value::to_string),
        };
        // A step that settles at once may be reported only settled.
        if let Some(identity) = self
            .tools
            .observe(identity.clone(), false, self.control.as_ref())
        {
            self.report(TurnEvent::ToolCall(json!({
                "tool_name": identity.name,
                "tool_input": info["parameters"],
                "session_id": self.conversation,
            })));
            ToolEntry::call("Antigravity", identity, info["parameters"].clone())
                .emit(&self.output, emissions);
        }
        if settled(step)
            && let Some(identity) = self.tools.observe(identity, true, self.control.as_ref())
        {
            let (error, output) = (&info["error"], &info["output"]);
            // A denied call and a subagent settle with neither an output nor an error.
            let failed = match (error, output) {
                (Value::Null, Value::Null) => (step["state"] == "ERROR").then_some(true),
                _ => Some(!error.is_null()),
            };
            let result = if error.is_null() { output } else { error };
            ToolEntry::completed(
                "Antigravity",
                identity,
                error_status(failed),
                result.clone(),
            )
            .emit(&self.output, emissions);
        }
    }

    fn accept_result(&mut self, result: &Value, emissions: &mut Vec<ProviderEmission>) {
        self.output.boundary(emissions);
        self.observe_conversation(result);
        let text = |name: &str| result[name].as_str().unwrap_or_default();
        // Antigravity repeats a conversation's last structured output in every later result,
        // so only a turn that called the `finish` tool has one of its own.
        let finished = std::mem::take(&mut self.finished);
        self.terminal = Some(if text("status") != "SUCCESS" {
            // `response` may still hold an earlier turn's text here.
            let error = text("error");
            let detail = if error.is_empty() {
                text("status")
            } else {
                error
            };
            Terminal::Failed(detail.to_owned())
        } else {
            let answer = match &result["structured_output"] {
                structured if finished && !structured.is_null() => structured.to_string(),
                _ => text("response").to_owned(),
            };
            match denied_actions(result) {
                // Without a terminal to ask in, Antigravity denies the call and ends the turn.
                Some(denied) if answer.is_empty() => Terminal::Denied(format!(
                    "Antigravity denied {denied} and ended the turn: a run has nobody to \
                     approve a tool call. Allow it in Antigravity's permission settings, or add \
                     `--dangerously-skip-permissions` to the node's harnessConfig.args"
                )),
                _ => Terminal::Complete(answer),
            }
        });
        self.report(TurnEvent::Signal(TurnSignal::Result));
    }

    fn record_usage(&mut self, usage: Option<&Value>) {
        let Some(usage) = usage else {
            return;
        };
        let total = parse_usage(usage).and_then(|request| match self.usage {
            Some(total) => TokenUsageDelta::checked_add(total, request),
            None => Some(request),
        });
        self.usage_invalid |= total.is_none();
        self.usage = total.or(self.usage);
    }

    fn report(&self, event: TurnEvent) {
        if let Some(events) = &self.events {
            let _ = events.send(event);
        }
    }

    /// The provider's own verdict on a failed turn, where Antigravity states one.
    fn retry_hint(&self, detail: &str) -> Result<Option<RetryHint>, NodeRunnerError> {
        let detail = self.output.redact(detail);
        // Antigravity's own startup diagnostics, before any conversation exists.
        if self.conversation.is_none() {
            if detail.starts_with("authentication failed") {
                return Err(NodeRunnerError::AuthenticationRequired(format!(
                    "{detail}: sign in by running `agy`, or declare a `google` connection"
                )));
            }
            if detail.starts_with("invalid model selection") {
                return Err(NodeRunnerError::ModelUnavailable(detail));
            }
        }
        // A conversation Antigravity was asked to continue and no longer has. A reused session
        // is never replaced silently.
        let lost = |id: &str| detail == format!("conversation \"{id}\" not found");
        if self.conversation.as_deref().is_some_and(lost) {
            return Err(NodeRunnerError::SessionLost);
        }
        let Some(error) = &self.native_error else {
            return Ok(None);
        };
        match error["status"].as_str() {
            Some("UNAUTHENTICATED" | "PERMISSION_DENIED") => {
                Err(NodeRunnerError::AuthenticationRequired(detail))
            }
            // The Gemini API's reason code for a key it does not know.
            Some("INVALID_ARGUMENT") if detail.contains("API_KEY_INVALID") => {
                Err(NodeRunnerError::AuthenticationRequired(detail))
            }
            Some("NOT_FOUND") => Err(NodeRunnerError::ModelUnavailable(detail)),
            // A throttle is distinct from a hard quota only with explicit native advice.
            Some("RESOURCE_EXHAUSTED") if error["retryable"] == true => {
                Ok(Some(RetryHint::Throttled))
            }
            Some("RESOURCE_EXHAUSTED") => Err(NodeRunnerError::QuotaExhausted(detail)),
            Some("CANCELLED" | "INVALID_ARGUMENT" | "FAILED_PRECONDITION" | "OUT_OF_RANGE") => {
                Err(NodeRunnerError::provider_stopped(detail))
            }
            _ if error["retryable"] == false => Err(NodeRunnerError::provider_stopped(detail)),
            Some("UNAVAILABLE" | "INTERNAL" | "DEADLINE_EXCEEDED") => {
                Ok(Some(RetryHint::Transient))
            }
            _ if error["retryable"] == true => Ok(Some(RetryHint::Unclassified)),
            _ => Ok(None),
        }
    }
}

impl ProviderTranscript for AntigravityTranscript {
    fn push(&mut self, chunk: &[u8]) -> Vec<ProviderEmission> {
        let records = self.lines.push(chunk);
        self.accept(records)
    }

    fn finish_stream(&mut self) -> Vec<ProviderEmission> {
        let mut emissions = self
            .lines
            .finish()
            .map_or_else(Vec::new, |record| self.accept([record]));
        self.output.finish(&mut emissions);
        // Stdout has ended, so nothing more can be reported: let stdin close.
        self.events = None;
        emissions
    }

    fn token_usage(&self) -> Option<TokenUsageDelta> {
        self.usage.filter(|_| !self.usage_invalid)
    }

    /// Antigravity exits zero after a turn that failed, so only a successful result counts.
    fn is_success(&self) -> bool {
        !self.conflicting_identity && matches!(self.terminal, Some(Terminal::Complete(_)))
    }

    fn observe_stderr(&mut self, stderr: &[u8]) {
        self.native_error = String::from_utf8_lossy(stderr)
            .lines()
            .rev()
            .find_map(|line| serde_json::from_str(line.strip_prefix(NATIVE_ERROR)?).ok());
    }

    fn failure_diagnostic(&self, process_detail: Option<&str>) -> Option<String> {
        let detail = match &self.terminal {
            Some(Terminal::Failed(detail) | Terminal::Denied(detail)) => Some(detail.as_str()),
            _ => None,
        };
        self.output
            .failure_diagnostic("Antigravity", detail.into_iter().chain(process_detail))
    }

    fn finish(
        mut self,
        process_failure: Option<ProviderProcessFailure>,
    ) -> Result<ProviderAttempt, NodeRunnerError> {
        // A final record may arrive without its newline when the process exits.
        let _ = self.finish_stream();
        if self.conflicting_identity {
            return Err(NodeRunnerError::provider_stopped(
                "Antigravity changed its conversation identity during a turn",
            ));
        }
        let process_failure = process_failure.filter(|failure| !failure.detail.trim().is_empty());
        let session_id = self.conversation.clone();
        let failed = |hint, diagnostic: &str| {
            Ok(ProviderAttempt::Failed(ProviderTurnFailure {
                session_id: session_id.clone(),
                hint,
                diagnostic: self.output.redact(diagnostic),
            }))
        };
        match (self.terminal.take(), process_failure) {
            (Some(Terminal::Complete(message)), None) => {
                Ok(ProviderAttempt::Complete(ProviderResult {
                    session_id,
                    message,
                }))
            }
            // A process that failed after producing an answer must not be treated as usable.
            (Some(Terminal::Complete(_)), Some(failure)) => failed(None, &failure.detail),
            (Some(Terminal::Denied(detail)), _) => failed(None, &detail),
            (Some(Terminal::Failed(detail)), failure) => {
                let hint = self.retry_hint(&detail)?;
                let incomplete = failure.is_some_and(|failure| {
                    failure.kind == ProviderProcessFailureKind::IncompleteInput
                });
                failed(hint.filter(|_| !incomplete), &detail)
            }
            (None, failure) => failed(
                None,
                failure
                    .as_ref()
                    .map_or("Antigravity ended without a result", |failure| {
                        failure.detail.as_str()
                    }),
            ),
        }
    }
}

/// A step that is no longer in progress.
fn settled(step: &Value) -> bool {
    step["state"] != "ACTIVE"
}

/// The actions a turn was denied, by Antigravity's own names for them.
fn denied_actions(result: &Value) -> Option<String> {
    let denied: Vec<_> = result["denied_actions"]
        .as_array()?
        .iter()
        .filter_map(|denied| {
            denied["display_name"]
                .as_str()
                .or(denied["action"].as_str())
        })
        .collect();
    (!denied.is_empty()).then(|| denied.join(", "))
}

/// Antigravity reports uncached input and cache reads apart; thinking is part of the output.
fn parse_usage(usage: &Value) -> Option<TokenUsageDelta> {
    let count = |name: &str| {
        usage[name]
            .as_u64()
            .and_then(|value| TokenCount::new(value).ok())
    };
    Some(TokenUsageDelta {
        input_tokens: count("input_tokens")?,
        output_tokens: count("output_tokens")?,
        cache_read_input_tokens: match usage.get("cache_read_tokens") {
            Some(_) => Some(count("cache_read_tokens")?),
            None => None,
        },
        cache_creation_input_tokens: None,
    })
}

#[cfg(test)]
#[path = "tests/transcript.rs"]
mod tests;
