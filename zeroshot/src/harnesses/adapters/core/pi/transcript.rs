//! Pi JSONL event stream reader.
//!
//! Pi's `message_update` records are delta-only, so live output accumulates deltas while the
//! response value itself is taken from the authoritative final assistant message. Only the last
//! assistant message is the node's response: Pi can emit several per run.

use crate::harnesses::adapters::core::tool_activity::{
    ToolActivity, ToolIdentity, ToolEntry, error_status,
};
use crate::native_v2_capsule::{
    provider_json_lines::{ProviderJsonLine, ProviderJsonLines, parse_provider_json},
    provider_process::{
        text::ProviderText, turn::ProviderTranscript, ProviderProcessFailure,
        ProviderProcessFailureKind,
    },
};
use serde_json::Value;

use openengine_cluster_protocol::TokenCount;

use crate::native_v2_contract::TokenUsageDelta;
use crate::native_v2_runner::{LiveOutputStream, NodeRunnerError, TurnEvidence, TurnOutcome};

pub(super) use crate::native_v2_capsule::provider_process::{
    ProviderResult as PiResult, ProviderTurnFailure as PiFailure, ProviderAttempt as PiAttempt,
    ProviderEmission as PiEmission,
};

enum Terminal {
    /// The final assistant message settled with text the contract may judge.
    Complete(String),
    /// The final assistant message carried no text at all, so there is nothing to judge.
    Empty,
    /// The provider cut the reply at its declared output limit before the verdict ended.
    Length(String),
    Failed(String),
}

pub(crate) struct PiTranscript {
    lines: ProviderJsonLines,
    session_id: Option<String>,
    terminal: Option<Terminal>,
    /// Usage already committed from assistant messages that have ended this turn. Pi resets usage
    /// for each assistant message, and one turn runs one model request per tool step, so the turn
    /// total is the sum across messages.
    usage: Option<TokenUsageDelta>,
    /// Latest cumulative usage for the assistant message currently streaming. Pi reports usage as
    /// the running total of its message, so each update replaces this rather than adding to it.
    current_usage: Option<TokenUsageDelta>,
    /// Malformed counts or overflow make the turn total permanently incomplete.
    usage_invalid: bool,
    /// Pi's own stop reason for the last assistant message, kept even when the turn settles as a
    /// failure. A `length` stop means the provider cut the reply at its declared output limit.
    last_stop_reason: Option<String>,
    /// Bytes of the final assistant message Pi actually delivered, before any parsing.
    final_message_bytes: usize,
    /// Pi's reasoning share of the last message's output, when it reported one.
    reasoning_tokens: Option<openengine_cluster_protocol::TokenCount>,
    output: ProviderText,
    tools: ToolActivity,
    /// Receives the text of each user message Pi puts into the conversation: the prompt, and
    /// any message an extension sent while the turn ran.
    user_messages: Option<tokio::sync::mpsc::UnboundedSender<String>>,
}

impl PiTranscript {
    pub(super) fn new(redactions: Vec<String>) -> Self {
        Self {
            lines: ProviderJsonLines::new(),
            session_id: None,
            terminal: None,
            usage: None,
            current_usage: None,
            usage_invalid: false,
            last_stop_reason: None,
            final_message_bytes: 0,
            reasoning_tokens: None,
            output: ProviderText::new(&redactions),
            tools: ToolActivity::default(),
            user_messages: None,
        }
    }

    pub(super) fn reporting_user_messages(
        mut self,
        user_messages: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> Self {
        self.user_messages = Some(user_messages);
        self
    }
}

impl ProviderTranscript for PiTranscript {
    fn push(&mut self, chunk: &[u8]) -> Vec<PiEmission> {
        let records = self.lines.push(chunk);
        self.accept(records)
    }

    fn finish_stream(&mut self) -> Vec<PiEmission> {
        let mut emissions = self
            .lines
            .finish()
            .map_or_else(Vec::new, |record| self.accept([record]));
        self.output.finish(&mut emissions);
        emissions
    }

    fn token_usage(&self) -> Option<TokenUsageDelta> {
        if self.usage_invalid {
            return None;
        }
        match (self.usage, self.current_usage) {
            (Some(total), Some(current)) => TokenUsageDelta::checked_add(total, current),
            (Some(total), None) => Some(total),
            (None, current) => current,
        }
    }

    /// True when the provider delivered a final assistant message, even an empty or length-cut one.
    /// A failed or aborted model response is reported in the event stream while Pi still exits zero,
    /// so exit status alone is insufficient; an empty or cut reply is a delivered answer whose
    /// severity the response contract decides, never a missing answer whose stderr becomes fatal.
    fn is_success(&self) -> bool {
        matches!(
            self.terminal,
            Some(Terminal::Complete(_) | Terminal::Empty | Terminal::Length(_))
        )
    }

    fn failure_diagnostic(&self, process_detail: Option<&str>) -> Option<String> {
        let detail = match &self.terminal {
            Some(Terminal::Failed(detail)) => Some(detail.as_str()),
            _ => None,
        };
        self.output
            .failure_diagnostic("Pi", detail.into_iter().chain(process_detail))
    }

    /// Settles the attempt from the last assistant message. A recovered retry is a success, and a
    /// failure reported after the final answer is a failure, because the last message is
    /// authoritative.
    fn finish(
        mut self,
        process_failure: Option<ProviderProcessFailure>,
    ) -> Result<PiAttempt, NodeRunnerError> {
        let process_failure = process_failure
            .as_ref()
            .filter(|failure| !failure.detail.trim().is_empty());
        // A final record may arrive without its newline when the process exits, so drain the
        // pending record before settling.
        let _ = self.finish_stream();
        let terminal = self.terminal.take();
        let session_id = self.session_id.clone();
        let evidence = |outcome: TurnOutcome| TurnEvidence {
            outcome,
            stop_reason: self.last_stop_reason.clone(),
            output_tokens: self
                .token_usage()
                .map(|usage: TokenUsageDelta| usage.output_tokens),
            reasoning_tokens: self.reasoning_tokens,
            final_message_bytes: self.final_message_bytes,
            ..TurnEvidence::default()
        };
        match terminal {
            // Stderr alone may be startup noise, but failed input or completion must remain visible
            // alongside the native error. Incomplete input cannot be continued in the session.
            Some(Terminal::Failed(mut detail)) => {
                if let Some(failure) = process_failure
                    .filter(|failure| failure.kind != ProviderProcessFailureKind::Stderr)
                {
                    if !detail.trim().is_empty() {
                        detail.push_str("; ");
                    }
                    detail.push_str(failure.detail.trim());
                }
                Ok(PiAttempt::Failed(PiFailure {
                    session_id,
                    retryable: !process_failure.is_some_and(|failure| {
                        failure.kind == ProviderProcessFailureKind::IncompleteInput
                    }),
                    diagnostic: self.safe(&detail),
                }))
            }
            Some(Terminal::Complete(message)) => {
                // A process that failed after producing an answer must not be treated as usable.
                if let Some(detail) = process_failure {
                    return Ok(PiAttempt::Failed(PiFailure {
                        session_id,
                        retryable: false,
                        diagnostic: self.safe(&detail.detail),
                    }));
                }
                Ok(PiAttempt::Complete(PiResult {
                    session_id,
                    message,
                    evidence: evidence(TurnOutcome::Complete),
                }))
            }
            // An empty or length-stopped turn still delivers its final message, even an empty one:
            // the contract decides the named outcome, and the reply's own bytes stay available for
            // the bounded correction. Only a native failure is a provider failure.
            Some(terminal @ (Terminal::Empty | Terminal::Length(_))) => {
                // Stderr alone is startup noise beside a delivered message; only a failed process is
                // fatal here, because the contract decides what an unreadable reply means.
                if let Some(detail) = process_failure
                    .filter(|failure| failure.kind != ProviderProcessFailureKind::Stderr)
                {
                    return Ok(PiAttempt::Failed(PiFailure {
                        session_id,
                        retryable: false,
                        diagnostic: self.safe(&detail.detail),
                    }));
                }
                let (outcome, message) = match terminal {
                    Terminal::Length(message) => (TurnOutcome::Length, message),
                    _ => (TurnOutcome::Empty, String::new()),
                };
                Ok(PiAttempt::Complete(PiResult {
                    session_id,
                    message,
                    evidence: evidence(outcome),
                }))
            }
            None => Ok(PiAttempt::Failed(PiFailure {
                session_id,
                retryable: false,
                diagnostic: self.safe(
                    process_failure.map_or("Pi ended without a settled answer", |failure| {
                        failure.detail.as_str()
                    }),
                ),
            })),
        }
    }
}

impl PiTranscript {
    fn accept(&mut self, records: impl IntoIterator<Item = ProviderJsonLine>) -> Vec<PiEmission> {
        let mut emissions = Vec::new();
        for record in records {
            let ProviderJsonLine::Record(bytes) = record else {
                // Drop the oversized record; a later valid terminal message can still settle the turn.
                continue;
            };
            if bytes.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            let Ok(value) = parse_provider_json(&bytes) else {
                // A malformed record never fails the turn on its own: Pi may interleave records a
                // future version adds. A turn with no terminal event still settles as a failure.
                continue;
            };
            self.accept_record(&value, &mut emissions);
        }
        emissions
    }

    fn accept_record(&mut self, value: &Value, emissions: &mut Vec<PiEmission>) {
        let Some(kind) = value.get("type").and_then(Value::as_str) else {
            return;
        };
        match kind {
            "session" => {
                if let Some(id) = value.get("id").and_then(Value::as_str) {
                    self.session_id = Some(id.to_owned());
                }
            }
            "message_start" => {
                let role = value
                    .get("message")
                    .and_then(|message| message.get("role"))
                    .and_then(Value::as_str);
                // A new assistant message is a new model request whose usage starts over, so the
                // previous message's latest usage becomes part of the turn total. A `message_end`
                // normally commits it already; this also covers a stream that omitted one.
                if role == Some("assistant") {
                    self.commit_usage();
                    // Pi may reuse native tool IDs in a later model step.
                    self.tools = ToolActivity::default();
                    // The last assistant message is the node's answer, so a message that starts
                    // after one already settled must not leave that earlier text in place.
                    self.terminal = None;
                    self.last_stop_reason = None;
                    self.final_message_bytes = 0;
                }
                if role == Some("user")
                    && let Some(user_messages) = &self.user_messages
                    && let Some(text) = value.get("message").and_then(message_text)
                {
                    let _ = user_messages.send(text);
                }
            }
            "message_update" => {
                self.record_usage(value.get("usage"));
                if let Some(text) = self.record_delta(value) {
                    self.output.push(emissions, LiveOutputStream::Output, &text);
                }
            }
            "message_end" => {
                self.output.boundary(emissions);
                self.record_message_end(value);
            }
            "tool_execution_start" | "tool_execution_end" => {
                self.output.boundary(emissions);
                let completed = kind == "tool_execution_end";
                let identity = ToolIdentity {
                    name: value
                        .get("toolName")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown")
                        .into(),
                    id: value
                        .get("toolCallId")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                };
                if let Some(identity) = self.tools.record(identity, completed) {
                    let entry = if completed {
                        ToolEntry::completed(
                            "Pi",
                            identity,
                            error_status(value.get("isError").and_then(Value::as_bool)),
                            value.get("result").cloned().unwrap_or(Value::Null),
                        )
                    } else {
                        ToolEntry::call(
                            "Pi",
                            identity,
                            value.get("args").cloned().unwrap_or(Value::Null),
                        )
                    };
                    entry.emit(&self.output, emissions);
                }
            }
            "compaction_start" => {
                self.output.emit(
                    emissions,
                    LiveOutputStream::System,
                    "Pi compacted the session context",
                );
            }
            "auto_retry_start" => {
                let attempt = value.get("attempt").and_then(Value::as_i64).unwrap_or(0);
                let mut message = format!("Pi is retrying the model turn (attempt {attempt})");
                if let Some(error) = value.get("errorMessage").and_then(Value::as_str) {
                    message.push_str(": ");
                    message.push_str(error);
                }
                self.output.emit_progress(emissions, &message);
            }
            // Unknown future event types are ignored before any provider-owned field is validated.
            _ => {}
        }
    }

    fn record_message_end(&mut self, value: &Value) {
        let Some(message) = value.get("message") else {
            return;
        };
        if message.get("role").and_then(Value::as_str) != Some("assistant") {
            return;
        }
        let text = assistant_text(message);
        // The settled message carries the authoritative usage for this model request, so replace
        // any streaming value with it before committing the message to the turn total.
        self.record_usage(message.get("usage"));
        self.commit_usage();
        self.last_stop_reason = message
            .get("stopReason")
            .and_then(Value::as_str)
            .map(str::to_owned);
        self.final_message_bytes = text.as_deref().map_or(0, str::len);
        self.reasoning_tokens = message.get("usage").and_then(parse_reasoning_usage);
        match message.get("stopReason").and_then(Value::as_str) {
            // An error or aborted stop reason means the turn produced no usable answer, even
            // though Pi exits successfully and reports it only in the event stream.
            Some("error") | Some("aborted") => {
                let detail = message
                    .get("errorMessage")
                    .and_then(Value::as_str)
                    .unwrap_or("Pi reported a failed model response");
                self.terminal = Some(Terminal::Failed(detail.to_owned()));
            }
            // A tool-use step is narration, never the node's answer: Pi emits one assistant
            // message per tool call, so the answer is whatever follows the last tool result.
            Some("toolUse") => {}
            // The provider cut the reply at its declared output limit. Keep the bytes it did
            // deliver so the contract reports the length outcome instead of a shape fault.
            Some("length") => {
                self.terminal = Some(Terminal::Length(text.unwrap_or_default()));
            }
            // The last assistant message is authoritative, including when it carries no text. An
            // empty answer is its own named outcome, never replaced by an earlier message's text.
            _ => match text {
                Some(text) if !text.is_empty() => {
                    self.terminal = Some(Terminal::Complete(text));
                }
                _ => self.terminal = Some(Terminal::Empty),
            },
        }
    }

    fn record_delta(&self, value: &Value) -> Option<String> {
        let event = value.get("assistantMessageEvent")?;
        match event.get("type").and_then(Value::as_str)? {
            // Pi streams a model response as many small `text_delta` events. The final assistant
            // message, not these deltas, is the node's response, so only live output is kept here.
            "text_delta" => event
                .get("delta")
                .and_then(Value::as_str)
                .map(str::to_owned),
            _ => None,
        }
    }

    fn record_usage(&mut self, usage: Option<&Value>) {
        let Some(usage) = usage else {
            return;
        };
        let Some(current) = parse_usage(usage) else {
            self.usage_invalid = true;
            return;
        };
        self.current_usage = Some(current);
        if let Some(total) = self.usage {
            self.usage_invalid |= TokenUsageDelta::checked_add(total, current).is_none();
        }
    }

    /// Folds the in-flight assistant message's usage into the turn total.
    fn commit_usage(&mut self) {
        if let Some(current) = self.current_usage.take() {
            self.usage = match self.usage {
                Some(total) => TokenUsageDelta::checked_add(total, current),
                None => Some(current),
            };
            self.usage_invalid |= self.usage.is_none();
        }
    }

    fn safe(&self, text: &str) -> String {
        self.output.redact(text)
    }
}

/// Pi already separates uncached input, cache reads and cache writes. See badlogic/pi-mono at
/// 749d88d70047ef9053b0ab35efb192bca7d5a301, packages/ai/src/api/:
/// openai-responses-shared.ts (processResponsesStream), openai-completions.ts (parseChunkUsage),
/// and anthropic-messages.ts (message_start/message_delta usage).
fn parse_usage(value: &Value) -> Option<TokenUsageDelta> {
    let usage = value.as_object()?;
    let count = |name: &str| {
        usage
            .get(name)
            .and_then(Value::as_u64)
            .and_then(|value| TokenCount::new(value).ok())
    };
    let optional = |name: &str| {
        usage
            .get(name)
            .map_or(Some(None), |_| count(name).map(Some))
    };
    Some(TokenUsageDelta {
        input_tokens: count("input")?,
        output_tokens: count("output")?,
        cache_read_input_tokens: optional("cacheRead")?,
        cache_creation_input_tokens: optional("cacheWrite")?,
    })
}

/// Pi reports reasoning as its own usage bucket beside output. It stays out of the neutral output
/// counter, and a malformed value leaves the receipt's reasoning count unknown.
fn parse_reasoning_usage(value: &Value) -> Option<TokenCount> {
    value
        .as_object()?
        .get("reasoning")
        .and_then(Value::as_u64)
        .and_then(|value| TokenCount::new(value).ok())
}

/// Live assistant text of one message, concatenated in content order.
fn assistant_text(message: &Value) -> Option<String> {
    message_text(message)
}

/// The text of one message, concatenated in content order.
fn message_text(message: &Value) -> Option<String> {
    let content = message.get("content")?;
    let blocks = match content {
        Value::Array(blocks) => blocks,
        Value::String(text) => return Some(text.clone()),
        _ => return None,
    };
    let mut text = String::new();
    for block in blocks {
        if block.get("type").and_then(Value::as_str) != Some("text") {
            continue;
        }
        if let Some(part) = block.get("text").and_then(Value::as_str) {
            text.push_str(part);
        }
    }
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
#[path = "transcript/tests.rs"]
mod tests;
