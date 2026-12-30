//! One private app-server conversation. Request IDs and native thread/turn IDs never cross owners.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::output::CodexOutputDecoder;
use crate::native_v2_runner::DriverInvocation;

const NAME_REQUEST_ID: u64 = 6;

fn thread_name(invocation: &DriverInvocation, redactions: &[String]) -> String {
    let reference = &invocation.node.reference;
    let run = reference
        .public_run_id
        .as_ref()
        .unwrap_or(&reference.run_id)
        .as_str();
    // UUIDv7 prefixes are timestamps shared by concurrent runs. Never echo arbitrary run IDs.
    let tag = match uuid::Uuid::try_parse(run) {
        Ok(id) => format!("{:08x}", id.as_u128() as u32),
        Err(_) => format!("{:x}", Sha256::digest(run.as_bytes()))[..8].to_owned(),
    };
    // Only the runtime can identify an auxiliary invocation. An authored node can
    // have the same name and still needs its instance and execution numbers.
    let node = reference.node.as_str();
    let (label, suffix) = match (invocation.auxiliary, node) {
        (true, "active_memory_graph") => ("Graph memory".to_owned(), String::new()),
        (true, "active_memory_graph_maintenance") => {
            ("Graph memory maintenance".to_owned(), String::new())
        }
        (true, "active_memory_repository") => ("Repository memory".to_owned(), String::new()),
        // Repository maintenance maps batches concurrently. Keep one distinguishing ID.
        (true, "active_memory_repository_maintenance") => (
            "Repository memory maintenance".to_owned(),
            format!(" · {}", reference.execution),
        ),
        _ => (
            node_label(node),
            format!(" · {}.{}", reference.node_instance, reference.execution),
        ),
    };
    // The display spelling can match a private value even if the identifier did not.
    let private = redactions
        .iter()
        .any(|secret| node.contains(secret) || label.contains(secret));
    let label = if private { "Node" } else { &label };
    format!("Zeroshot · {tag} · {label}{suffix}")
}

fn node_label(node: &str) -> String {
    if node.len() > 32 {
        return "Node".to_owned();
    }
    let mut label = node
        .split(['_', '-'])
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    // NodeName contains only ASCII. A separators-only name has no displayable words.
    let Some(first) = label.get_mut(..1) else {
        return "Node".to_owned();
    };
    first.make_ascii_uppercase();
    label
}

#[derive(Default)]
pub(super) enum Limits {
    #[default]
    Disabled,
    Inspect,
    Verify(String),
}

pub(super) struct CodexProtocol {
    pub(super) limits: Limits,
    pub(super) decoder: CodexOutputDecoder,
    pending: Option<u8>,
    name_pending: bool,
    interrupt_pending: bool,
    resume: Option<String>,
    login: Option<Value>,
    chatgpt: bool,
    thread: Value,
    turn: Value,
}

impl CodexProtocol {
    pub(super) fn new(
        resume: Option<&str>,
        thread: Value,
        turn: Value,
        api_key: Option<&str>,
    ) -> Self {
        Self {
            limits: Limits::Disabled,
            decoder: CodexOutputDecoder::new(),
            pending: Some(0),
            name_pending: false,
            interrupt_pending: false,
            resume: resume.map(str::to_owned),
            login: api_key.map(|key| json!({"type":"apiKey","apiKey":key})),
            chatgpt: false,
            thread,
            turn,
        }
    }

    pub(super) fn use_chatgpt(&mut self, mut params: Value) {
        params["type"] = json!("chatgptAuthTokens");
        self.login = Some(params);
        self.chatgpt = true;
    }

    pub(super) fn can_refresh(&self) -> bool {
        self.chatgpt
            && !matches!(self.pending, Some(0 | 4))
            && !self.interrupt_pending
            && (!self.decoder.is_settled() || self.awaiting_limits())
    }

    pub(super) fn initialize() -> Value {
        json!({"id":0,"method":"initialize","params":{
            "clientInfo":{"name":"zeroshot","version":env!("CARGO_PKG_VERSION")},
            "capabilities":{"experimentalApi":true}
        }})
    }

    pub(super) fn waiting(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn name_new_thread(
        &mut self,
        request: &Value,
        invocation: &DriverInvocation,
        redactions: &[String],
    ) -> Option<Value> {
        if self.resume.is_some() || request["method"] != "turn/start" {
            return None;
        }
        let thread = self.decoder.thread_id()?;
        self.name_pending = true;
        Some(
            json!({"id":NAME_REQUEST_ID,"method":"thread/name/set","params":{
                "threadId":thread,"name":thread_name(invocation, redactions)
            }}),
        )
    }

    pub(super) fn accept(&mut self, message: &Value) -> Result<Vec<Value>, String> {
        if message.get("method").is_some() {
            if let Some(id) = message.get("id") {
                // Graph agents are noninteractive. Never authorize a server-requested action.
                return Ok(vec![json!({"id":id,"error":{"code":-32601,
                    "message":"Zeroshot runs non-interactively"}})]);
            }
            return Ok(Vec::new());
        }
        let id = message["id"]
            .as_u64()
            .ok_or("Codex response has no request ID")?;
        if id == NAME_REQUEST_ID && self.name_pending {
            // Naming is optional. Its reply cannot settle, reject or extend the turn.
            self.name_pending = false;
            return Ok(Vec::new());
        }
        if id == 3 && self.interrupt_pending {
            self.interrupt_pending = false;
            if message.get("error").is_some() || !message["result"].is_object() {
                return Err("Codex interruption was not acknowledged".to_owned());
            }
            return Ok(Vec::new()); // terminal turn still required
        }
        self.accept_pending_response(id, message)
    }

    fn accept_pending_response(&mut self, id: u64, message: &Value) -> Result<Vec<Value>, String> {
        if self.pending.map(u64::from) != Some(id) {
            return Err("Codex response has an unexpected request ID".to_owned());
        }
        if message.get("error").is_some() && message.get("result").is_some() {
            return Err("Codex response contains both result and error".to_owned());
        }
        if id == 5 {
            if message["error"]["data"]["codexErrorInfo"] == "unauthorized" {
                self.pending = None;
                self.decoder.authentication_failed();
                self.decoder
                    .protocol_failure("Codex rejected the account limits lookup".into());
                return Ok(Vec::new());
            }
            return Ok(self.accept_limits(&message["result"]));
        }
        if let Some(error) = message.get("error") {
            self.pending = None;
            self.decoder.reject_request(error, id == 2)?;
            return Ok(Vec::new());
        }
        let result = message
            .get("result")
            .filter(|value| value.is_object())
            .ok_or("Codex response has no result")?;
        match id {
            0 => {
                let next = if let Some(params) = self.login.take() {
                    if !self.chatgpt {
                        if matches!(self.limits, Limits::Verify(_)) {
                            self.pending = None;
                            self.decoder.deny_recovery();
                            return Ok(Vec::new());
                        }
                        self.limits = Limits::Disabled;
                    }
                    self.pending = Some(4);
                    json!({"id":4,"method":"account/login/start","params":params})
                } else {
                    self.start_thread()
                };
                Ok(vec![json!({"method":"initialized","params":{}}), next])
            }
            4 if self.chatgpt && result["type"] != "chatgptAuthTokens" => {
                Err("Codex did not acknowledge ChatGPT authentication".into())
            }
            4 => Ok(vec![self.start_thread()]),
            1 => self.accept_thread(result),
            2 => {
                self.decoder.set_turn(
                    result["turn"]["id"]
                        .as_str()
                        .ok_or("Codex turn response has no ID")?,
                )?;
                self.pending = None;
                Ok(Vec::new())
            }
            _ => Err("Codex response has an unexpected request ID".to_owned()),
        }
    }

    fn accept_thread(&mut self, result: &Value) -> Result<Vec<Value>, String> {
        let thread = result["thread"]["id"]
            .as_str()
            .ok_or("Codex thread response has no ID")?;
        if self
            .resume
            .as_deref()
            .is_some_and(|expected| expected != thread)
        {
            return Err("Codex output thread ID did not match the resumed session".to_owned());
        }
        self.decoder.set_thread(thread)?;
        self.turn["threadId"] = json!(thread);
        self.append_workspace_roots(result)?;
        if result["modelProvider"] != "openai" {
            if matches!(self.limits, Limits::Verify(_)) {
                self.decoder.deny_recovery();
                self.pending = None;
                return Ok(Vec::new());
            }
            self.limits = Limits::Disabled;
        }
        if matches!(self.limits, Limits::Verify(_)) {
            return Ok(vec![self.read_limits()]);
        }
        Ok(vec![self.start_turn()])
    }

    fn start_turn(&mut self) -> Value {
        self.pending = Some(2);
        json!({"id":2,"method":"turn/start","params":self.turn.take()})
    }

    pub(super) fn awaiting_limits(&self) -> bool {
        self.pending == Some(5)
    }

    pub(super) fn inspect_quota(&mut self) -> Option<Value> {
        (matches!(self.limits, Limits::Inspect)
            && self.pending.is_none()
            && self.decoder.quota_exhausted()
            // turn/start consumes the payload even if rejected before assigning a turn ID.
            && self.turn.is_null()
            && self.decoder.thread_id().is_some())
        .then(|| self.read_limits())
    }

    fn read_limits(&mut self) -> Value {
        self.pending = Some(5);
        json!({"id":5,"method":"account/rateLimits/read","params":{
            "threadId":self.decoder.thread_id(),"excludeResetCreditDetails":true
        }})
    }

    fn accept_limits(&mut self, result: &Value) -> Vec<Value> {
        self.pending = None;
        match std::mem::take(&mut self.limits) {
            Limits::Inspect => self.decoder.record_limits(result),
            Limits::Verify(account) => {
                if result["accountId"] == account && result["ordinaryUsageAllowed"] == true {
                    return vec![self.start_turn()];
                }
                self.decoder.deny_recovery();
            }
            Limits::Disabled => {}
        }
        Vec::new()
    }

    fn append_workspace_roots(&mut self, result: &Value) -> Result<(), String> {
        let Some(directories) = self.turn.get("runtimeWorkspaceRoots") else {
            return Ok(());
        };
        let cwd = result["cwd"]
            .as_str()
            .map(std::path::Path::new)
            .filter(|path| path.is_absolute())
            .ok_or("Codex thread response has no absolute working directory")?;
        let mut roots = result["runtimeWorkspaceRoots"]
            .as_array()
            .cloned()
            .ok_or("Codex thread response has no workspace roots")?;
        for directory in directories
            .as_array()
            .ok_or("Codex additional workspace roots are not an array")?
        {
            let path = cwd.join(
                directory
                    .as_str()
                    .ok_or("Codex additional workspace root is not a path")?,
            );
            let path = json!(path);
            if !roots.contains(&path) {
                roots.push(path);
            }
        }
        // Preserve native legacy/profile roots and let Codex apply the selected permission policy.
        self.turn["runtimeWorkspaceRoots"] = json!(roots);
        Ok(())
    }

    fn start_thread(&mut self) -> Value {
        self.pending = Some(1);
        let method = if let Some(resume) = &self.resume {
            self.thread["threadId"] = json!(resume);
            self.thread["excludeTurns"] = json!(true);
            "thread/resume"
        } else {
            "thread/start"
        };
        json!({"id":1,"method":method,"params":self.thread.take()})
    }

    pub(super) fn interrupt(&mut self) -> Option<Value> {
        let thread = self.decoder.thread_id()?;
        let turn = self.decoder.turn_id()?;
        self.interrupt_pending = true;
        Some(json!({"id":3,"method":"turn/interrupt","params":{
            "threadId":thread,"turnId":turn
        }}))
    }
}

#[cfg(test)]
#[path = "protocol/tests.rs"]
mod tests;
