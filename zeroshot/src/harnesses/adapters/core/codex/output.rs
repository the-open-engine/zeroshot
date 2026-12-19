use serde_json::Value;
use super::failure::{Failure, Reset};
use crate::harnesses::adapters::core::tool_activity::{ToolActivity, ToolIdentity, ToolEntry};
use crate::native_v2_capsule::provider_process::{ProviderEmission, text::ProviderText};
use crate::native_v2_contract::{TokenUsageDelta, parse_token_usage_delta};
use crate::native_v2_runner::{LiveOutputStream, NodeRunnerError, RetryHint};

pub(super) enum CodexEmission {
    /// The model is producing content. Never forward raw reasoning or repeat the final answer.
    ModelDelta,
    AgentMessage(String),
    Progress(String),
    StreamError(String),
    Tool(ToolEntry),
}
impl CodexEmission {
    pub(super) fn emit(&self, publisher: &ProviderText, emissions: &mut Vec<ProviderEmission>) {
        match self {
            Self::ModelDelta => {}
            Self::AgentMessage(text) => publisher.emit(emissions, LiveOutputStream::Output, text),
            Self::Progress(text) => publisher.emit(emissions, LiveOutputStream::System, text),
            Self::StreamError(text) => publisher.emit_progress(emissions, text),
            Self::Tool(entry) => entry.emit(publisher, emissions),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Terminal {
    Completed,
    Failed,
    Disconnected,
}

pub(super) struct CodexOutput {
    pub(super) thread_id: Option<String>,
    pub(super) task_started: bool,
    turn_id: Option<String>,
    final_message: Option<String>,
    terminal: Option<Terminal>,
    failure: Option<String>,
    failure_kind: Option<Failure>,
    pub(super) reset: Option<Reset>,
    token_usage: Option<TokenUsageDelta>,
    tools: ToolActivity,
}

pub(super) struct CodexOutputDecoder {
    output: CodexOutput,
}
impl CodexOutputDecoder {
    pub(super) fn new() -> Self {
        Self {
            output: CodexOutput::empty(),
        }
    }
    pub(super) fn is_settled(&self) -> bool {
        self.output.is_settled()
    }
    pub(super) fn thread_id(&self) -> Option<&str> {
        self.output.thread_id.as_deref()
    }
    pub(super) fn turn_id(&self) -> Option<&str> {
        self.output.turn_id.as_deref()
    }
    pub(super) fn token_usage(&self) -> Option<TokenUsageDelta> {
        self.output.token_usage()
    }
    pub(super) fn set_thread(&mut self, id: &str) -> Result<(), String> {
        valid_id(id)?;
        if self.thread_id().is_some_and(|current| current != id) {
            return Err("Codex output contained conflicting thread IDs".to_owned());
        }
        self.output.thread_id = Some(id.to_owned());
        Ok(())
    }
    pub(super) fn set_turn(&mut self, id: &str) -> Result<(), String> {
        valid_id(id)?;
        if self.turn_id().is_some_and(|current| current != id) {
            return Err("Codex output contained conflicting turn IDs".to_owned());
        }
        self.output.turn_id = Some(id.to_owned());
        Ok(())
    }
    pub(super) fn reject_request(&mut self, error: &Value, turn_start: bool) -> Result<(), String> {
        let message = error["message"]
            .as_str()
            .ok_or("Codex returned an invalid RPC error")?;
        if error["code"].as_i64().is_none() {
            return Err("Codex returned an invalid RPC error".to_owned());
        }
        self.output.merge_failure_detail(message.to_owned());
        // A correlated turn/start rejection establishes that the prompt was not accepted.
        self.output.failure_kind = Failure::parse(&error["data"]["codexErrorInfo"])
            .or_else(|| turn_start.then_some(Failure::Provider(RetryHint::Unclassified)));
        Ok(())
    }
    pub(super) fn quota_exhausted(&self) -> bool {
        matches!(self.output.failure_kind, Some(Failure::Quota))
    }
    pub(super) fn record_limits(&mut self, result: &Value) {
        self.output.reset = Reset::blocked(result);
    }
    pub(super) fn deny_recovery(&mut self) {
        self.output.failure_kind = Some(Failure::Quota);
        self.output.merge_failure_detail(
            "Codex could not confirm restored included usage on the original account".to_owned(),
        );
    }
    pub(super) fn authentication_failed(&mut self) {
        self.output.failure_kind = Some(Failure::Auth);
    }
    pub(super) fn protocol_failure(&mut self, detail: String) {
        self.output.merge_failure_detail(detail);
    }
    pub(super) fn finish(mut self) -> CodexOutput {
        if self.output.terminal.is_none() {
            self.output.terminal = Some(Terminal::Disconnected);
            self.output.merge_failure_detail(
                "Codex output ended without a terminal turn event".to_owned(),
            );
        } else if self.output.is_completed() && self.output.final_message.is_none() {
            self.output.merge_failure_detail(
                "Codex turn completed without a final agent message".to_owned(),
            );
        } else if self.output.terminal == Some(Terminal::Failed) && self.output.failure.is_none() {
            self.output
                .merge_failure_detail("Codex turn failed without provider detail".to_owned());
        }
        self.output
    }
    pub(super) fn accept(&mut self, event: &Value) -> Result<Vec<CodexEmission>, String> {
        let Some(method) = event["method"].as_str() else {
            return Ok(Vec::new());
        };
        let params = &event["params"];
        if method == "thread/started" {
            let thread = params["thread"]["id"]
                .as_str()
                .ok_or("Codex thread notification has no ID")?;
            if self.thread_id().is_none() {
                self.set_thread(thread)?;
            }
            // Native delegated threads can notify on the same private server. Their events
            // must never settle the owning turn or contribute another thread's usage.
            return Ok(Vec::new());
        }
        let delta = matches!(
            method,
            "item/agentMessage/delta"
                | "item/plan/delta"
                | "item/reasoning/textDelta"
                | "item/reasoning/summaryTextDelta"
        );
        if !delta
            && !matches!(
                method,
                "turn/started"
                    | "turn/completed"
                    | "item/started"
                    | "item/completed"
                    | "error"
                    | "thread/tokenUsage/updated"
                    | "turn/plan/updated"
            )
        {
            return Ok(Vec::new());
        }
        let thread = params["threadId"]
            .as_str()
            .ok_or("Codex notification has no thread ID")?;
        if self.thread_id() != Some(thread) {
            return Ok(Vec::new());
        }
        let turn = if matches!(method, "turn/started" | "turn/completed") {
            params["turn"]["id"].as_str()
        } else {
            params["turnId"].as_str()
        }
        .ok_or("Codex notification has no turn ID")?;
        if self.turn_id().is_none() && method == "turn/started" {
            self.set_turn(turn)?;
        }
        if self.turn_id() != Some(turn) {
            return Ok(Vec::new());
        }
        // Final usage can follow completion while the private stream drains.
        if method == "thread/tokenUsage/updated" {
            self.output.token_usage = native_usage(&params["tokenUsage"]["total"]);
            return Ok(Vec::new());
        }
        if self.is_settled() {
            return Ok(Vec::new());
        }
        let emission = match method {
            _ if delta
                && params["delta"]
                    .as_str()
                    .is_some_and(|text| !text.is_empty()) =>
            {
                CodexEmission::ModelDelta
            }
            "turn/started" => {
                self.output.task_started = true;
                CodexEmission::Progress("Codex turn started".to_owned())
            }
            "turn/completed" => self.finish_turn(&params["turn"])?,
            "error" => {
                // Retry notices, including willRetry=false, are not terminal evidence. Only the
                // failed turn or a rejected RPC request supplies a native failure classification.
                let detail =
                    error_detail(&params["error"]).unwrap_or_else(|| "unknown error".to_owned());
                CodexEmission::StreamError(format!("Codex stream error: {detail}"))
            }
            "item/started" | "item/completed" => {
                return self
                    .output
                    .accept_item(&params["item"], method == "item/completed");
            }
            "turn/plan/updated" => {
                CodexEmission::Progress(format!("Codex plan: {}", params["plan"]))
            }
            _ => return Ok(Vec::new()),
        };
        Ok(vec![emission])
    }

    fn finish_turn(&mut self, turn: &Value) -> Result<CodexEmission, String> {
        match turn["status"].as_str() {
            Some("completed") => self.output.terminal = Some(Terminal::Completed),
            Some("failed") => {
                self.output.terminal = Some(Terminal::Failed);
                let error = &turn["error"];
                self.output.failure = error_detail(error);
                self.output.failure_kind = Failure::parse(&error["codexErrorInfo"]);
            }
            Some("interrupted") => self
                .output
                .merge_failure_detail("Codex turn interrupted".to_owned()),
            _ => return Err("Codex terminal turn has an invalid status".to_owned()),
        }
        Ok(CodexEmission::Progress(
            if self.output.is_completed() {
                "Codex turn completed"
            } else {
                "Codex turn failed"
            }
            .to_owned(),
        ))
    }
}

impl CodexOutput {
    #[cfg(test)]
    pub(super) fn parse(bytes: &[u8]) -> Self {
        tests::parse_transcript(bytes)
    }
    fn empty() -> Self {
        Self {
            thread_id: None,
            task_started: false,
            turn_id: None,
            final_message: None,
            terminal: None,
            failure: None,
            failure_kind: None,
            reset: None,
            token_usage: None,
            tools: ToolActivity::default(),
        }
    }
    pub(super) fn provider_failure(detail: String) -> Self {
        let mut output = Self::empty();
        output.merge_failure_detail(detail);
        output
    }
    pub(super) fn is_settled(&self) -> bool {
        self.terminal.is_some()
    }
    pub(super) fn is_completed(&self) -> bool {
        self.terminal == Some(Terminal::Completed) && self.failure.is_none()
    }
    pub(super) fn merge_failure_detail(&mut self, detail: String) {
        let detail = detail.trim();
        if detail.is_empty() {
            return;
        }
        self.failure = Some(match self.failure.take() {
            Some(existing) if existing == detail => existing,
            Some(existing) => format!("{existing}; {detail}"),
            None => detail.to_owned(),
        });
        self.terminal.get_or_insert(Terminal::Failed);
    }
    pub(super) fn disconnected(&self) -> bool {
        self.terminal == Some(Terminal::Disconnected)
    }
    pub(super) fn failure_message(&self) -> Option<&str> {
        self.failure.as_deref()
    }
    pub(super) fn token_usage(&self) -> Option<TokenUsageDelta> {
        self.token_usage
    }
    pub(super) fn final_message(&self) -> Result<&str, NodeRunnerError> {
        self.final_message.as_deref().ok_or(NodeRunnerError::Driver)
    }
    pub(super) fn redact_failure(&mut self, redactions: &[String]) {
        if let Some(detail) = &mut self.failure {
            *detail =
                crate::native_v2_capsule::provider_process::safe_provider_text(detail, redactions);
        }
    }
    pub(super) fn rejection(&self) -> Option<NodeRunnerError> {
        let detail = self
            .failure
            .clone()
            .unwrap_or_else(|| "Codex rejected the turn".to_owned());
        Some(self.failure_kind.as_ref()?.rejection(detail))
    }
    pub(super) fn accepted(&self) -> bool {
        self.turn_id.is_some()
    }
    fn accept_item(&mut self, item: &Value, completed: bool) -> Result<Vec<CodexEmission>, String> {
        let kind = item["type"].as_str().ok_or("Codex item has no type")?;
        if kind == "agentMessage" {
            if !completed {
                return Ok(Vec::new());
            }
            let text = item["text"]
                .as_str()
                .ok_or("Codex agent message has no text")?;
            self.final_message = Some(text.to_owned());
            return Ok(vec![CodexEmission::AgentMessage(text.to_owned())]);
        }
        if matches!(
            kind,
            "commandExecution" | "fileChange" | "mcpToolCall" | "collabAgentToolCall" | "webSearch"
        ) {
            return Ok(self.accept_tool(item, kind, completed));
        }
        let phase = if completed { "completed" } else { "started" };
        let text = match kind {
            "reasoning" => format!(
                "Codex reasoning {phase}: {}",
                item["summary"]
                    .as_array()
                    .map(|parts| parts
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("\n"))
                    .unwrap_or_default()
            ),
            "plan" => format!(
                "Codex plan {phase}: {}",
                item["text"].as_str().unwrap_or_default()
            ),
            _ => format!("Codex activity {phase}: {kind}"),
        };
        Ok(vec![CodexEmission::Progress(text)])
    }
    fn accept_tool(&mut self, item: &Value, kind: &str, completed: bool) -> Vec<CodexEmission> {
        let name = match kind {
            "mcpToolCall" => format!(
                "{}.{}",
                item["server"].as_str().unwrap_or("unknown"),
                item["tool"].as_str().unwrap_or("unknown")
            ),
            "collabAgentToolCall" => item["tool"].as_str().unwrap_or("unknown").to_owned(),
            "commandExecution" => "command_execution".to_owned(),
            "fileChange" => "file_change".to_owned(),
            _ => "web_search".to_owned(),
        };
        let identity = ToolIdentity {
            name,
            id: item["id"].as_str().map(str::to_owned),
        };
        let mut emissions = Vec::new();
        if let Some(identity) = self.tools.record(identity.clone(), false) {
            let input = match kind {
                "commandExecution" => item["command"].clone(),
                "fileChange" => item["changes"].clone(),
                "mcpToolCall" => item["arguments"].clone(),
                "collabAgentToolCall" => {
                    serde_json::json!({"sender_thread_id":item["senderThreadId"], "receiver_thread_ids":item["receiverThreadIds"], "prompt":item["prompt"]})
                }
                _ => serde_json::json!({"action":item["action"], "query":item["query"]}),
            };
            emissions.push(CodexEmission::Tool(ToolEntry::call(
                "Codex", identity, input,
            )));
        }
        if completed && let Some(identity) = self.tools.record(identity, true) {
            let mut status = item["status"].as_str().unwrap_or("unknown").to_owned();
            if let Some(exit) = item["exitCode"].as_i64() {
                status.push_str(&format!(" exit={exit}"));
            }
            let result = match kind {
                "commandExecution" => item["aggregatedOutput"].clone(),
                "fileChange" => item["changes"].clone(),
                "mcpToolCall" => {
                    serde_json::json!({"result":item["result"], "error":item["error"]})
                }
                "collabAgentToolCall" => {
                    serde_json::json!({"sender_thread_id":item["senderThreadId"], "receiver_thread_ids":item["receiverThreadIds"], "agents_states":item["agentsStates"]})
                }
                _ => serde_json::json!({"action":item["action"], "query":item["query"]}),
            };
            emissions.push(CodexEmission::Tool(ToolEntry::completed(
                "Codex", identity, status, result,
            )));
        }
        emissions
    }
}
fn valid_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.contains('\0') {
        Err("Codex supplied an invalid native ID".to_owned())
    } else {
        Ok(())
    }
}
fn native_usage(value: &Value) -> Option<TokenUsageDelta> {
    let mut counters = serde_json::Map::new();
    for (native, internal) in [
        ("inputTokens", "input_tokens"),
        ("outputTokens", "output_tokens"),
        ("cachedInputTokens", "cached_input_tokens"),
        ("cacheWriteInputTokens", "cache_write_input_tokens"),
    ] {
        if let Some(value) = value.get(native).filter(|value| !value.is_null()) {
            counters.insert(internal.to_owned(), value.clone());
        }
    }
    parse_token_usage_delta(
        Some(&Value::Object(counters)),
        Some("cached_input_tokens"),
        Some("cache_write_input_tokens"),
    )
}
fn error_detail(error: &Value) -> Option<String> {
    let message = error["message"].as_str()?;
    Some(
        match error["additionalDetails"]
            .as_str()
            .filter(|detail| !detail.is_empty())
        {
            Some(detail) => format!("{message}; {detail}"),
            None => message.to_owned(),
        },
    )
}

#[cfg(test)]
#[path = "output/tests.rs"]
mod tests;
