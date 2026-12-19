use crate::harnesses::adapters::core::stdin_messages::TurnSignal;
use crate::harnesses::adapters::core::tool_activity::{
    ToolActivity, ToolIdentity, ToolEntry, error_status,
};
use crate::native_v2_capsule::{
    provider_json_lines::{ProviderJsonLine, ProviderJsonLines, parse_provider_json},
    provider_process::{
        text::{LIVE_CHUNK_BYTES, ProviderText},
        turn::ProviderTranscript,
        ProviderProcessFailure, ProviderProcessFailureKind,
    },
};
use serde_json::Value;

use crate::native_v2_contract::TokenUsageDelta;
use crate::native_v2_runner::{
    DriverControl, LiveOutputStream, NodeRunnerError, RetryHint, bounded_log_text,
};

#[path = "transcript/diagnostic.rs"]
mod diagnostic;
#[path = "transcript/permission_denials.rs"]
mod permission_denials;
#[path = "transcript/session_id.rs"]
mod session_id;
#[path = "transcript/usage.rs"]
mod usage;

#[path = "transcript/recovery.rs"]
mod recovery;
#[path = "transcript/rejection.rs"]
mod rejection;

use diagnostic::{combine_failure_detail, error_list, record_count};
use permission_denials::PermissionDenials;
use session_id::record_session_id;
use usage::{ProvisionalUsage, ResultUsage, UsageKeys, message_identity, parse_usage_snapshot};

#[cfg(test)]
use crate::native_v2_capsule::provider_process::text::{LIVE_LINE_BYTES, utf8_chunks};

pub(super) use crate::native_v2_capsule::provider_process::{
    ProviderResult as ClaudeResult, ProviderTurnFailure as ClaudeFailure,
    ProviderAttempt as ClaudeAttempt, ProviderEmission as ClaudeEmission,
};

enum ClaudeTerminal {
    Complete(Value),
    Failed {
        diagnostic: String,
        /// A recognized native error result, rather than a malformed-result fallback.
        native_failure: bool,
    },
}

/// One `--print` process writes a result per main-loop turn: background subagent and shell
/// notifications start later turns after an earlier result. Claude Code marks no result as final,
/// so every record is read through stdout EOF and the last result written is authoritative.
pub(super) struct ClaudeTranscript {
    lines: ProviderJsonLines,
    session_id: Option<String>,
    session_failure: Option<String>,
    terminal: Option<ClaudeTerminal>,
    retryable_failure_seen: bool,
    authentication_rejected: bool,
    unavailable_model: Option<String>,
    quota_rejection: Option<(String, Option<i64>)>,
    assistant_hint: Option<RetryHint>,
    result_hint: Option<RetryHint>,
    control: Option<DriverControl>,
    subscription: bool,
    visible_text_emitted: bool,
    result_usage: ResultUsage,
    /// Streamed message usage since the last result, or since the start without one.
    provisional_usage: ProvisionalUsage,
    active_stream_message: Option<String>,
    malformed_records: usize,
    oversized_records: usize,
    permission_denials: PermissionDenials,
    pending: ProviderText,
    tools: ToolActivity,
    /// Tells the turn's stdin side what stdout shows of it; closed when stdout ends.
    input: Option<tokio::sync::mpsc::UnboundedSender<TurnSignal>>,
    memory: Option<(
        std::sync::Arc<crate::active_memory::hooks::ActiveMemoryHooks>,
        crate::native_v2_contract::ExecutionRef,
        std::path::PathBuf,
    )>,
}

impl ClaudeTranscript {
    pub(super) fn with_recovery(mut self, control: &DriverControl, subscription: bool) -> Self {
        self.control = Some(control.clone());
        self.subscription = subscription && control.subscription_wait_enabled();
        self
    }

    pub(super) fn reporting_input(
        mut self,
        input: tokio::sync::mpsc::UnboundedSender<TurnSignal>,
    ) -> Self {
        self.input = Some(input);
        self
    }

    fn signal(&self, signal: TurnSignal) {
        if let Some(input) = &self.input {
            let _ = input.send(signal);
        }
    }

    pub(super) fn new(redactions: Vec<String>) -> Self {
        Self {
            lines: ProviderJsonLines::new(),
            session_id: None,
            session_failure: None,
            terminal: None,
            retryable_failure_seen: false,
            authentication_rejected: false,
            unavailable_model: None,
            quota_rejection: None,
            assistant_hint: None,
            result_hint: None,
            control: None,
            subscription: false,
            visible_text_emitted: false,
            result_usage: ResultUsage::default(),
            provisional_usage: ProvisionalUsage::default(),
            active_stream_message: None,
            malformed_records: 0,
            oversized_records: 0,
            permission_denials: PermissionDenials::default(),
            pending: ProviderText::new(&redactions),
            tools: ToolActivity::default(),
            input: None,
            memory: None,
        }
    }

    pub(super) fn set_memory(
        &mut self,
        hooks: Option<std::sync::Arc<crate::active_memory::hooks::ActiveMemoryHooks>>,
        invocation: &crate::native_v2_runner::DriverInvocation,
        executable: Option<std::path::PathBuf>,
    ) {
        self.memory = hooks
            .filter(|_| !invocation.auxiliary)
            .zip(executable)
            .map(|(hooks, executable)| (hooks, invocation.node.reference.clone(), executable));
    }
}

impl ProviderTranscript for ClaudeTranscript {
    fn push(&mut self, chunk: &[u8]) -> Vec<ClaudeEmission> {
        let records = self.lines.push(chunk);
        self.accept_records(records)
    }

    fn finish_stream(&mut self) -> Vec<ClaudeEmission> {
        let mut emissions = self
            .lines
            .finish()
            .map_or_else(Vec::new, |record| self.accept_records([record]));
        self.pending.finish(&mut emissions);
        // Stdout has ended, so nothing more can be reported: let stdin close.
        self.input = None;
        emissions
    }

    fn token_usage(&self) -> Option<TokenUsageDelta> {
        self.result_usage.total(&self.provisional_usage)
    }

    fn is_success(&self) -> bool {
        self.session_failure.is_none() && matches!(self.terminal, Some(ClaudeTerminal::Complete(_)))
    }

    fn observe_stderr(&mut self, stderr: &[u8]) {
        self.unavailable_model = rejection::unrecognized_model(stderr);
    }

    fn failure_diagnostic(&self, process_detail: Option<&str>) -> Option<String> {
        let terminal = match &self.terminal {
            Some(ClaudeTerminal::Failed {
                diagnostic,
                native_failure,
            }) => Some(match &self.quota_rejection {
                Some((limit, _)) if *native_failure => quota_diagnostic(limit, diagnostic),
                _ => diagnostic.clone(),
            }),
            _ => None,
        };
        self.pending.failure_diagnostic(
            "Claude",
            self.session_failure
                .as_deref()
                .into_iter()
                .chain(terminal.as_deref())
                .chain(process_detail),
        )
    }

    fn finish(
        mut self,
        process_failure: Option<ProviderProcessFailure>,
    ) -> Result<ClaudeAttempt, NodeRunnerError> {
        let incomplete_input = process_failure
            .as_ref()
            .is_some_and(|failure| failure.kind == ProviderProcessFailureKind::IncompleteInput);
        let process_failure = process_failure
            .as_ref()
            .map(|failure| failure.detail.as_str())
            .filter(|detail| !detail.trim().is_empty());
        let rejected = matches!(self.terminal, Some(ClaudeTerminal::Failed { .. }));
        let missing_terminal = self.missing_terminal_detail();
        let terminal = self.terminal.take().unwrap_or(ClaudeTerminal::Failed {
            diagnostic: missing_terminal,
            native_failure: false,
        });
        match terminal {
            ClaudeTerminal::Complete(result) => self.finish_complete(result, process_failure),
            ClaudeTerminal::Failed {
                diagnostic,
                native_failure,
            } => {
                if rejected && self.session_failure.is_none() {
                    if self.authentication_rejected {
                        return Err(NodeRunnerError::AuthenticationRequired(diagnostic));
                    }
                    if let Some(model) = &self.unavailable_model {
                        return Err(NodeRunnerError::ModelUnavailable(format!(
                            "model {model}: {diagnostic}"
                        )));
                    }
                    if let Some((limit, reset)) =
                        self.quota_rejection.as_ref().filter(|_| native_failure)
                    {
                        let detail = quota_diagnostic(limit, &diagnostic);
                        if self.subscription
                            && !incomplete_input
                            && matches!(self.result_hint, None | Some(RetryHint::Throttled))
                            && let Some(reset) = *reset
                        {
                            self.result_hint = Some(RetryHint::ResetAt(reset));
                            return Ok(self.finish_failed(detail, process_failure));
                        }
                        return Err(NodeRunnerError::QuotaExhausted(detail));
                    }
                }
                if !native_failure || self.session_failure.is_some() || incomplete_input {
                    self.result_hint = None;
                }
                if self.session_failure.is_some() || incomplete_input {
                    self.retryable_failure_seen = false;
                }
                Ok(self.finish_failed(diagnostic, process_failure))
            }
        }
    }
}

impl ClaudeTranscript {
    fn finish_complete(
        self,
        result: Value,
        process_failure: Option<&str>,
    ) -> Result<ClaudeAttempt, NodeRunnerError> {
        if let Some(session_failure) = self.session_failure.as_deref() {
            return Ok(ClaudeAttempt::Failed(ClaudeFailure {
                session_id: self.session_id,
                hint: None,
                diagnostic: combine_failure_detail(session_failure, process_failure),
            }));
        }
        if let Some(process_failure) = process_failure {
            return Ok(ClaudeAttempt::Failed(ClaudeFailure {
                session_id: self.session_id,
                hint: self
                    .retryable_failure_seen
                    .then_some(RetryHint::Unclassified),
                diagnostic: process_failure.trim().to_owned(),
            }));
        }
        let message = match result {
            Value::String(message) => message,
            structured => {
                serde_json::to_string(&structured).map_err(|_| NodeRunnerError::Driver)?
            }
        };
        Ok(ClaudeAttempt::Complete(ClaudeResult {
            session_id: self.session_id,
            message,
        }))
    }

    fn finish_failed(self, diagnostic: String, process_failure: Option<&str>) -> ClaudeAttempt {
        let diagnostic = match self.session_failure {
            Some(session_failure) => combine_failure_detail(&session_failure, Some(&diagnostic)),
            None => diagnostic,
        };
        ClaudeAttempt::Failed(ClaudeFailure {
            session_id: self.session_id,
            hint: self.result_hint.or(self
                .retryable_failure_seen
                .then_some(RetryHint::Unclassified)),
            diagnostic: combine_failure_detail(&diagnostic, process_failure),
        })
    }

    fn accept_records(
        &mut self,
        records: impl IntoIterator<Item = ProviderJsonLine>,
    ) -> Vec<ClaudeEmission> {
        let mut emissions = Vec::new();
        for record in records {
            self.accept_record(record, &mut emissions);
        }
        emissions
    }

    fn accept_record(&mut self, record: ProviderJsonLine, emissions: &mut Vec<ClaudeEmission>) {
        let ProviderJsonLine::Record(line) = record else {
            self.oversized_records = self.oversized_records.saturating_add(1);
            return;
        };
        if line.iter().all(u8::is_ascii_whitespace) {
            return;
        }
        let Ok(event) = parse_provider_json(&line) else {
            self.malformed_records = self.malformed_records.saturating_add(1);
            return;
        };
        let Some(object) = event.as_object() else {
            self.malformed_records = self.malformed_records.saturating_add(1);
            return;
        };
        let Some(event_type) = object.get("type").and_then(Value::as_str) else {
            self.malformed_records = self.malformed_records.saturating_add(1);
            return;
        };
        if event_type == "user" && object.get("isReplay").and_then(Value::as_bool) == Some(true) {
            // Replay acknowledges stdin delivery; ordinary user records contain native tool results.
            if let Some(text) = object.get("message").and_then(replayed_text) {
                self.signal(TurnSignal::Replayed(text));
            }
            return;
        }
        if !matches!(
            event_type,
            "system" | "stream_event" | "assistant" | "user" | "rate_limit_event" | "result"
        ) {
            return;
        }
        if let Err(diagnostic) = record_session_id(object.get("session_id"), &mut self.session_id) {
            if self.session_failure.is_none() {
                self.session_failure = Some(diagnostic.to_owned());
            }
        }
        self.dispatch_event(event_type, object, emissions);
    }

    fn dispatch_event(
        &mut self,
        event_type: &str,
        object: &serde_json::Map<String, Value>,
        emissions: &mut Vec<ClaudeEmission>,
    ) {
        if event_type == "result" {
            self.pending.finish(emissions);
        } else if event_type != "stream_event" {
            self.pending.boundary(emissions);
        }
        match event_type {
            "system" => self.parse_system(object, emissions),
            "stream_event" => self.parse_stream_event(object, emissions),
            "assistant" => self.parse_assistant(object, emissions),
            "user" => self.parse_tool_results(object, emissions),
            "rate_limit_event" => self.parse_rate_limit_event(object, emissions),
            "result" => {
                self.parse_result(object, emissions);
                self.signal(TurnSignal::Result);
            }
            _ => {}
        }
    }

    fn parse_system(
        &mut self,
        event: &serde_json::Map<String, Value>,
        emissions: &mut Vec<ClaudeEmission>,
    ) {
        self.observe_memory_hook(event);
        if event.get("subtype").and_then(Value::as_str) != Some("api_retry") {
            return;
        }
        if event.get("error").and_then(Value::as_str) == Some("authentication_failed") {
            self.authentication_rejected = true;
        } else {
            self.retryable_failure_seen = true;
        }
        if let Some(control) = &self.control {
            control.provider_retrying();
        }
        let attempt = event.get("attempt").and_then(Value::as_u64).unwrap_or(0);
        let maximum = event
            .get("max_retries")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let error = event
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let error = match event.get("error_status") {
            Some(Value::Number(status)) => format!("{error} (HTTP {status})"),
            Some(Value::Null) if error == "unknown" => {
                "no complete response from the API".to_owned()
            }
            _ => error.to_owned(),
        };
        // This is a delay already owned by Claude, never a second wait for Zeroshot.
        let delay = event
            .get("retry_delay_ms")
            .and_then(Value::as_u64)
            .map(|ms| format!(" in {ms} ms"))
            .unwrap_or_default();
        self.pending.emit_progress(
            emissions,
            &format!("Claude API retry {attempt}/{maximum}{delay}: {error}"),
        );
    }

    fn observe_memory_hook(&self, event: &serde_json::Map<String, Value>) {
        let Some((hooks, reference, executable)) = &self.memory else {
            return;
        };
        if event.get("subtype").and_then(Value::as_str) != Some("hook_response")
            || event.get("hook_event").and_then(Value::as_str) != Some("PreToolUse")
            || event.get("outcome").and_then(Value::as_str) != Some("error")
        {
            return;
        }
        let detail = ["stderr", "output"]
            .into_iter()
            .filter_map(|key| event.get(key).and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("; ");
        // Other native hooks remain user-owned. Require evidence naming our executable/helper,
        // rather than attributing every PreToolUse failure or absent callback to Active Memory.
        let owned = detail.contains("__active-memory-hook")
            || detail.contains(executable.to_string_lossy().as_ref());
        if owned {
            hooks.carrier_failed(
                reference,
                &self.pending.redact(&format!(
                    "native hook failed (exit {}): {detail}",
                    event
                        .get("exit_code")
                        .map_or_else(|| "unknown".into(), Value::to_string)
                )),
            );
        }
    }

    fn parse_rate_limit_event(
        &mut self,
        event: &serde_json::Map<String, Value>,
        emissions: &mut Vec<ClaudeEmission>,
    ) {
        let Some(info) = event.get("rate_limit_info").and_then(Value::as_object) else {
            return;
        };
        let mut fields = Vec::new();
        if let Some(status) = info.get("status").and_then(Value::as_str) {
            if safe_rate_limit_label(status) {
                fields.push(format!("status={status}"));
            }
        }
        if let Some(utilization) = info.get("utilization").and_then(Value::as_f64) {
            if utilization.is_finite() {
                // The SDK reports this as a 0..1 fraction; keep the fallback for normalized percentages.
                let percentage = if (0.0..=1.0).contains(&utilization) {
                    utilization * 100.0
                } else {
                    utilization
                };
                fields.push(format!("utilization={}%", format_decimal(percentage)));
            }
        }
        if let Some(rate_limit_type) = info.get("rateLimitType").and_then(Value::as_str) {
            if safe_rate_limit_label(rate_limit_type) {
                fields.push(format!("type={rate_limit_type}"));
            }
        }
        if let Some(reset) = info.get("resetsAt").and_then(format_resets_at) {
            fields.push(format!("resetsAt={reset}"));
        }
        let summary = fields.join(", ");
        match info.get("status").and_then(Value::as_str) {
            Some("rejected") => {
                self.quota_rejection = Some((summary.clone(), recovery::reset_seconds(info)));
            }
            Some("allowed" | "allowed_warning") => self.quota_rejection = None,
            _ => {}
        }
        if !fields.is_empty() {
            self.pending.emit(
                emissions,
                LiveOutputStream::System,
                &format!("Claude rate limit: {summary}"),
            );
        }
    }

    fn parse_stream_event(
        &mut self,
        event: &serde_json::Map<String, Value>,
        emissions: &mut Vec<ClaudeEmission>,
    ) {
        let Some(inner) = event.get("event").and_then(Value::as_object) else {
            return;
        };
        match inner.get("type").and_then(Value::as_str) {
            Some("message_start") => {
                self.pending.boundary(emissions);
                self.parse_message_start(inner);
            }
            Some("message_delta") => self.parse_message_delta(inner),
            Some("message_stop") => {
                self.pending.boundary(emissions);
                self.active_stream_message = None;
            }
            Some("content_block_stop") => self.pending.boundary(emissions),
            Some("content_block_delta") => self.parse_content_delta(inner, emissions),
            _ => {}
        }
    }

    fn parse_content_delta(
        &mut self,
        event: &serde_json::Map<String, Value>,
        emissions: &mut Vec<ClaudeEmission>,
    ) {
        let Some(delta) = event.get("delta").and_then(Value::as_object) else {
            return;
        };
        let (field, stream) = match delta.get("type").and_then(Value::as_str) {
            Some("text_delta") => ("text", LiveOutputStream::Output),
            Some("thinking_delta") => ("thinking", LiveOutputStream::System),
            Some("input_json_delta") => {
                if let Some(control) = &self.control
                    && delta
                        .get("partial_json")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.is_empty())
                {
                    control.provider_progress();
                }
                return;
            }
            _ => return,
        };
        if let Some(text) = delta.get(field).and_then(Value::as_str) {
            if field == "text" {
                self.visible_text_emitted = true;
            }
            self.pending
                .push_delta(emissions, (stream, text), self.control.as_ref());
        }
    }

    fn parse_message_start(&mut self, event: &serde_json::Map<String, Value>) {
        self.active_stream_message = None;
        let Some(message) = event.get("message").and_then(Value::as_object) else {
            return;
        };
        let Some(message_id) = message_identity(message) else {
            if message.contains_key("usage") {
                self.provisional_usage.invalidate();
            }
            return;
        };
        self.active_stream_message = Some(message_id.to_owned());
        if message.contains_key("usage") {
            match parse_usage_snapshot(message.get("usage"), UsageKeys::CLAUDE_STREAM) {
                Some(usage) => self.provisional_usage.replace_message(message_id, usage),
                None => self.provisional_usage.invalidate(),
            }
        }
    }

    fn parse_message_delta(&mut self, event: &serde_json::Map<String, Value>) {
        if !event.contains_key("usage") {
            return;
        }
        let Some(message_id) = self.active_stream_message.as_deref() else {
            self.provisional_usage.invalidate();
            return;
        };
        match parse_usage_snapshot(event.get("usage"), UsageKeys::CLAUDE_STREAM) {
            Some(usage) => self.provisional_usage.merge_message(message_id, usage),
            None => self.provisional_usage.invalidate(),
        }
    }

    fn parse_assistant(
        &mut self,
        event: &serde_json::Map<String, Value>,
        emissions: &mut Vec<ClaudeEmission>,
    ) {
        let Some(message) = event.get("message").and_then(Value::as_object) else {
            return;
        };
        if event.get("error").and_then(Value::as_str) == Some("authentication_failed") {
            self.authentication_rejected = true;
        }
        if event.get("parent_tool_use_id").is_none_or(Value::is_null) {
            self.assistant_hint = recovery::api_hint(event);
        }
        self.record_assistant_usage(event, message);
        let visible_text_emitted = self.visible_text_emitted;
        let Some(content) = message.get("content").and_then(Value::as_array) else {
            return;
        };
        for block in content {
            let Some(block) = block.as_object() else {
                continue;
            };
            if block.get("type").and_then(Value::as_str) == Some("tool_use") {
                let identity = ToolIdentity {
                    name: block
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown")
                        .into(),
                    id: block.get("id").and_then(Value::as_str).map(str::to_owned),
                };
                if let Some(identity) = self.tools.observe(identity, false, self.control.as_ref()) {
                    self.pending.boundary(emissions);
                    ToolEntry::call(
                        "Claude",
                        identity,
                        block.get("input").cloned().unwrap_or(Value::Null),
                    )
                    .emit(&self.pending, emissions);
                }
            }
            if !visible_text_emitted && block.get("type").and_then(Value::as_str) == Some("text") {
                if let Some(text) = block.get("text").and_then(Value::as_str) {
                    self.pending.push_delta(
                        emissions,
                        (LiveOutputStream::Output, text),
                        self.control.as_ref(),
                    );
                    self.pending.boundary(emissions);
                    self.visible_text_emitted = true;
                }
            }
        }
    }

    fn parse_tool_results(
        &mut self,
        event: &serde_json::Map<String, Value>,
        emissions: &mut Vec<ClaudeEmission>,
    ) {
        let Some(content) = event
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
        else {
            return;
        };
        for block in content {
            if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                continue;
            }
            let identity = ToolIdentity {
                name: "unknown".into(),
                id: block
                    .get("tool_use_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            };
            if let Some(identity) = self.tools.observe(identity, true, self.control.as_ref()) {
                self.pending.boundary(emissions);
                ToolEntry::completed(
                    "Claude",
                    identity,
                    error_status(block.get("is_error").and_then(Value::as_bool)),
                    block.get("content").cloned().unwrap_or(Value::Null),
                )
                .emit(&self.pending, emissions);
            }
        }
    }

    fn record_assistant_usage(
        &mut self,
        event: &serde_json::Map<String, Value>,
        message: &serde_json::Map<String, Value>,
    ) {
        if !message.contains_key("usage") {
            return;
        }
        let Some(usage) = parse_usage_snapshot(message.get("usage"), UsageKeys::CLAUDE_STREAM)
        else {
            self.provisional_usage.invalidate();
            return;
        };
        let identity = message_identity(message).or_else(|| message_identity(event));
        if let Some(message_id) = identity {
            self.provisional_usage.replace_message(message_id, usage);
        } else {
            self.provisional_usage.add_anonymous(usage);
        }
    }

    /// Redacts before bounding so truncation cannot split a credential; one record per result.
    fn report_permission_denials(
        &mut self,
        event: &serde_json::Map<String, Value>,
        emissions: &mut Vec<ClaudeEmission>,
    ) {
        if let Some(summary) = self
            .permission_denials
            .summarize(event.get("permission_denials"))
        {
            let summary = bounded_log_text(self.pending.redact(&summary), LIVE_CHUNK_BYTES);
            self.pending
                .emit(emissions, LiveOutputStream::Error, &summary);
        }
    }

    fn parse_result(
        &mut self,
        event: &serde_json::Map<String, Value>,
        emissions: &mut Vec<ClaudeEmission>,
    ) {
        self.report_permission_denials(event, emissions);
        self.result_usage
            .record(event.get("model_usage_since_last_result"));
        self.provisional_usage = ProvisionalUsage::default();
        let unsuccessful = event.get("subtype").and_then(Value::as_str) != Some("success")
            || event.get("is_error").and_then(Value::as_bool) == Some(true);
        let assistant = self.assistant_hint.take();
        self.result_hint = None;
        if unsuccessful {
            self.result_hint = recovery::result_hint(event, assistant);
            self.authentication_rejected |=
                event.get("api_error_status").and_then(Value::as_u64) == Some(401);
            let diagnostic = event
                .get("result")
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
                .map(str::to_owned)
                .or_else(|| error_list(event.get("errors")))
                .unwrap_or_else(|| {
                    format!(
                        "Claude result {}",
                        event
                            .get("subtype")
                            .and_then(Value::as_str)
                            .unwrap_or("failed")
                    )
                });
            self.terminal = Some(ClaudeTerminal::Failed {
                diagnostic,
                native_failure: match event.get("subtype").and_then(Value::as_str) {
                    Some("success") => event.get("is_error").and_then(Value::as_bool) == Some(true),
                    Some(
                        "error_during_execution"
                        | "error_max_turns"
                        | "error_max_budget_usd"
                        | "error_max_structured_output_retries",
                    ) => true,
                    _ => false,
                },
            });
            return;
        }
        self.authentication_rejected = false;
        self.quota_rejection = None;
        // `subagent_stats` holds this process's running totals. `killed.system` counts subagents
        // Claude Code stopped itself, as at its background wait ceiling; their work is missing.
        if let Some(stopped) = event
            .get("subagent_stats")
            .and_then(|stats| stats.pointer("/killed/system"))
            .and_then(Value::as_u64)
            .filter(|stopped| *stopped > 0)
        {
            self.terminal = Some(ClaudeTerminal::Failed {
                diagnostic: format!(
                    "Claude Code stopped unfinished subagents itself (subagent_stats.killed.system = {stopped}); the final result does not include their work"
                ),
                native_failure: false,
            });
            return;
        }
        self.terminal = Some(ClaudeTerminal::Complete(
            event
                .get("structured_output")
                .filter(|value| !value.is_null())
                .or_else(|| event.get("result"))
                .cloned()
                .unwrap_or(Value::Null),
        ));
    }

    fn missing_terminal_detail(&self) -> String {
        let mut diagnostic = if self.retryable_failure_seen {
            "Claude execution ended after a retryable API error without a terminal result"
                .to_owned()
        } else {
            "Claude output ended without a terminal result".to_owned()
        };
        let mut discarded = Vec::new();
        if self.malformed_records > 0 {
            discarded.push(record_count(self.malformed_records, "malformed"));
        }
        if self.oversized_records > 0 {
            discarded.push(record_count(self.oversized_records, "oversized"));
        }
        if !discarded.is_empty() {
            diagnostic.push_str("; discarded ");
            diagnostic.push_str(&discarded.join(" and "));
        }
        diagnostic
    }
}

fn safe_rate_limit_label(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.')
        })
}

fn format_decimal(value: f64) -> String {
    let mut formatted = format!("{value:.2}");
    while formatted.ends_with('0') {
        formatted.pop();
    }
    if formatted.ends_with('.') {
        formatted.pop();
    }
    formatted
}

fn quota_diagnostic(limit: &str, native_result: &str) -> String {
    format!(
        "Claude usage quota exhausted. Resume with `zeroshot resume RUN_ID` after provider usage becomes available. Limit: {limit}. Native result: {native_result}"
    )
}

fn format_resets_at(value: &Value) -> Option<String> {
    // Text can be a local clock hint. Preserve it without inferring a date or timezone.
    if let Some(text) = value.as_str() {
        return (!text.trim().is_empty()).then(|| text.to_owned());
    }
    let Some(number) = value.as_i64().filter(|number| *number >= 0) else {
        // Unrepresentable or fractional numbers remain native hints, without a guessed instant.
        return value.as_number().map(ToString::to_string);
    };
    // The SDK currently reports Unix seconds, but accept milliseconds as its account shape evolves.
    let seconds = if number >= 1_000_000_000_000 {
        // Retain subsecond values as supplied rather than rounding to a different instant.
        if number % 1000 != 0 {
            return Some(value.to_string());
        }
        number / 1000
    } else {
        number
    };
    Some(
        time::OffsetDateTime::from_unix_timestamp(seconds)
            .map(|timestamp| {
                format!(
                    "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
                    timestamp.year(),
                    u8::from(timestamp.month()),
                    timestamp.day(),
                    timestamp.hour(),
                    timestamp.minute(),
                    timestamp.second()
                )
            })
            .unwrap_or_else(|_| value.to_string()),
    )
}

/// The text of a user message as it was written to stdin.
fn replayed_text(message: &Value) -> Option<String> {
    match message.get("content")? {
        Value::String(text) => Some(text.clone()),
        Value::Array(blocks) => Some(
            blocks
                .iter()
                .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect(),
        ),
        _ => None,
    }
}

#[cfg(test)]
#[path = "transcript/tests.rs"]
mod tests;
