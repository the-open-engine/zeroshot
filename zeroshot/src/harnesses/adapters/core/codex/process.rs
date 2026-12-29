use std::sync::Arc;
use std::time::Duration;
use std::ops::{Deref, DerefMut};
use serde_json::{Value, json};
use tokio::time::Instant;
use tokio::sync::mpsc;
use crate::execution::process::{
    ProcessRunnerError, ProcessSessionCommand, ProcessSessionOutput, ProcessStdout, ProcessFrame,
    MAX_PROCESS_MESSAGE_BYTES,
};
use crate::native_v2_capsule::provider_process::{
    ProviderExecutionFiles, ProviderProcess, open_provider_process_with_cancellation,
    process_failure_evidence, provider_failure_diagnostic, report_cleanup_failure,
    require_process_cleanup, text::ProviderText,
};
use crate::native_v2_capsule::provider_json_lines::{
    ProviderJsonLine, ProviderJsonLines, parse_provider_json, MAX_PROVIDER_JSONL_RECORD_BYTES,
};
use crate::native_v2_contract::TokenUsageDelta;
use crate::native_v2_runner::{
    DriverControl, DriverInvocation, LiveOutput, LiveOutputStream, NodeRunnerError,
    ProviderSchemaDialect,
};
use super::output::{CodexEmission, CodexOutput, CodexOutputDecoder};
use super::session::CodexSession;
use super::protocol::{CodexProtocol, Limits};

const COMPLETED_TURN_GRACE: Duration = Duration::from_millis(250);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const INTERRUPT_GRACE: Duration = Duration::from_secs(1);

pub(super) struct CodexProcess {
    process: ProviderProcess,
    api_key: Option<String>,
    pub(super) limits: Limits,
    pub(super) login: Option<super::chatgpt::WorkerLogin>,
    cancellation: tokio::task::JoinHandle<()>,
}
impl Deref for CodexProcess {
    type Target = ProviderProcess;
    fn deref(&self) -> &ProviderProcess {
        &self.process
    }
}
impl DerefMut for CodexProcess {
    fn deref_mut(&mut self) -> &mut ProviderProcess {
        &mut self.process
    }
}
impl Drop for CodexProcess {
    fn drop(&mut self) {
        self.cancellation.abort();
    }
}

pub(super) struct ProcessTurnContext<'a> {
    pub(super) control: &'a DriverControl,
    pub(super) session: &'a CodexSession,
    pub(super) resumed: bool,
    pub(super) resume: Option<&'a str>,
    pub(super) invocation: &'a DriverInvocation,
}
struct CollectedOutput {
    output: CodexOutput,
    delivery_error: Option<NodeRunnerError>,
    usage: Option<TokenUsageDelta>,
}

pub(super) async fn open_process(
    files: Arc<ProviderExecutionFiles>,
    mut command: ProcessSessionCommand,
    control: &DriverControl,
) -> Result<CodexProcess, NodeRunnerError> {
    // Unlike exec, app-server deliberately does not read CODEX_API_KEY. Supply it on the
    // private initialized channel with native in-memory storage, preserving the user's login.
    let api_key = command
        .environment
        .get("CODEX_API_KEY")
        .filter(|key| !key.is_empty())
        .cloned();
    if api_key.is_some() {
        command.argv.extend([
            "--config".to_owned(),
            "cli_auth_credentials_store=\"ephemeral\"".to_owned(),
        ]);
    }
    let (kill, cancellation) = tokio::sync::watch::channel(false);
    let process = open_provider_process_with_cancellation(
        files,
        command,
        control,
        crate::execution::driver::DriverCancellation::new(cancellation),
    )
    .await?
    .map_err(|error| {
        NodeRunnerError::provider_stopped(format!("provider process could not start: {error}"))
    })?;
    // The host's cancellation still forces cleanup if the protocol stalls or the writer blocks.
    let mut cancellation = control.cancellation();
    let cancellation = tokio::spawn(async move {
        cancellation.cancelled().await;
        tokio::time::sleep(INTERRUPT_GRACE).await;
        kill.send_replace(true);
    });
    Ok(CodexProcess {
        process,
        api_key,
        limits: Limits::Disabled,
        login: None,
        cancellation,
    })
}

async fn write_protocol(
    process: &ProviderProcess,
    mut messages: mpsc::Receiver<Value>,
) -> Result<(), ProcessRunnerError> {
    while let Some(message) = messages.recv().await {
        let mut bytes = serde_json::to_vec(&message)
            .map_err(|error| ProcessRunnerError::Io(error.to_string()))?;
        if bytes.len() > MAX_PROVIDER_JSONL_RECORD_BYTES {
            return Err(ProcessRunnerError::Io(
                "Codex app-server request exceeds the protocol limit".to_owned(),
            ));
        }
        bytes.push(b'\n');
        for chunk in bytes.chunks(MAX_PROCESS_MESSAGE_BYTES) {
            process.send(ProcessFrame::new(chunk.to_vec())?).await?;
        }
    }
    Ok(())
}

struct ProtocolReader<'a> {
    protocol: CodexProtocol,
    stdout: ProcessStdout,
    sender: mpsc::Sender<Value>,
    context: &'a ProcessTurnContext<'a>,
    redactions: &'a mut Vec<String>,
    login: Option<super::chatgpt::WorkerLogin>,
    input: tokio::sync::oneshot::Receiver<Option<String>>,
    delivery_error: Option<NodeRunnerError>,
}
impl ProtocolReader<'_> {
    async fn collect(mut self) -> CollectedOutput {
        let mut lines = ProviderJsonLines::new();
        let mut deadline = Instant::now() + REQUEST_TIMEOUT;
        let mut cancellation = self.context.control.cancellation();
        let mut interrupted = false;
        let mut terminal = false;
        let mut error = None;
        let mut input_failed = false;
        'read: loop {
            let bounded = self.protocol.waiting() || terminal || interrupted;
            let chunk = tokio::select! {
                biased;
                result = &mut self.input, if !input_failed => {
                    let detail = result.ok().flatten().map_or_else(|| "Codex protocol writer stopped".to_owned(), |error| format!("provider process input failed: {error}"));
                    error = Some(detail);
                    input_failed = true;
                    terminal = true;
                    deadline = Instant::now() + COMPLETED_TURN_GRACE;
                    continue;
                }
                () = cancellation.cancelled(), if !interrupted => {
                    interrupted = true;
                    deadline = Instant::now() + INTERRUPT_GRACE;
                    if let Some(message) = self.protocol.interrupt() { let _ = self.sender.try_send(message); }
                    continue;
                }
                _ = tokio::time::sleep_until(deadline), if bounded => {
                    if !terminal && !interrupted { error = Some("Codex app-server request timed out".to_owned()); }
                    break;
                }
                chunk = self.stdout.recv() => chunk,
            };
            let records = match &chunk {
                Some(chunk) => lines.push(chunk.as_slice()),
                None => lines.finish().into_iter().collect(),
            };
            for record in records {
                let result = match record {
                    ProviderJsonLine::Oversized => {
                        Err("Codex app-server record exceeds the protocol limit".to_owned())
                    }
                    ProviderJsonLine::Record(bytes)
                        if bytes.iter().all(u8::is_ascii_whitespace) =>
                    {
                        Ok(false)
                    }
                    ProviderJsonLine::Record(bytes) => match parse_provider_json(&bytes) {
                        Ok(message) => self.receive(message).await,
                        Err(_) if self.protocol.decoder.is_settled() => Ok(false),
                        Err(_) => Err("Codex app-server emitted malformed JSON".to_owned()),
                    },
                };
                match result {
                    Ok(true) if !terminal && !interrupted => {
                        deadline = Instant::now() + REQUEST_TIMEOUT;
                    }
                    Ok(_) => {}
                    Err(detail) => {
                        error = Some(detail);
                        break 'read;
                    }
                }
                if !terminal
                    && self.protocol.decoder.is_settled()
                    && !self.protocol.awaiting_limits()
                {
                    terminal = true;
                    deadline = Instant::now() + COMPLETED_TURN_GRACE;
                }
            }
            if chunk.is_none() {
                break;
            }
        }
        if error.is_none() && self.protocol.waiting() && !interrupted {
            error = Some("Codex app-server ended before acknowledging its request".to_owned());
        }
        if let Some(detail) = error {
            self.protocol.decoder.protocol_failure(detail);
        }
        finish_collection(self.protocol.decoder, self.delivery_error)
    }

    async fn receive(&mut self, message: Value) -> Result<bool, String> {
        if message["method"] == "account/chatgptAuthTokens/refresh"
            && self.protocol.can_refresh()
            && let Some(login) = &mut self.login
        {
            let reply = match login.refresh(&message, self.context.control).await {
                Ok(reply) => reply,
                Err(detail) => {
                    self.protocol.decoder.authentication_failed();
                    return Err(detail);
                }
            };
            self.redactions.push(login.token().to_owned());
            self.sender
                .try_send(reply)
                .map_err(|_| "Codex refresh response queue is full or closed".to_owned())?;
            return Ok(false);
        }
        let mut requests = self.protocol.accept(&message)?;
        let emissions = self.protocol.decoder.accept(&message)?;
        if let Some(read) = self.protocol.inspect_quota() {
            requests.push(read);
        }
        // Notifications and replies to server requests do not renew a pending request's budget.
        let sent_request = requests
            .iter()
            .any(|request| request.get("method").is_some() && request.get("id").is_some());
        for request in requests {
            self.sender
                .try_send(request)
                .map_err(|_| "Codex protocol writer queue is full or closed".to_owned())?;
        }
        for emission in emissions {
            match &emission {
                CodexEmission::ModelDelta => {
                    self.context.control.provider_progress();
                    continue;
                }
                CodexEmission::StreamError(_) if message["params"]["willRetry"] == true => {
                    self.context.control.provider_retrying()
                }
                CodexEmission::Tool(entry) => {
                    self.context.control.provider_tool(entry.is_completed())
                }
                _ => {}
            }
            if self.delivery_error.is_none() {
                self.delivery_error = emit_text(self.context.control, &emission, self.redactions)
                    .await
                    .err();
            }
        }
        // Provisional cumulative observations replace one another. Only the reconciled final
        // delta enters durable totals; shared live-total policy belongs to #1404.
        let usage = self
            .context
            .session
            .usage_delta(self.protocol.decoder.token_usage(), self.context.resumed)
            .await;
        self.context.control.observe_token_usage(usage);
        Ok(sent_request)
    }
}

pub(super) async fn exchange_turn(
    process: &mut CodexProcess,
    prompt: &str,
    context: &ProcessTurnContext<'_>,
    redactions: &mut Vec<String>,
) -> Result<CodexOutput, NodeRunnerError> {
    let (model, effort) = super::command::agent_selection(&context.invocation.node.binding)?;
    let mut thread = json!({"model":model.as_str()});
    let mut turn = json!({
        "input":[{"type":"text","text":prompt,"text_elements":[]}],
        "effort":effort.map(|effort| crate::native_v2_capsule::provider_process::effort_token(*effort)),
        "outputSchema":context.invocation.response.provider_schema(ProviderSchemaDialect::OpenAiStrict)
    });
    super::command::rpc_options(&context.invocation.node.binding, &mut thread, &mut turn)?;
    let mut protocol = CodexProtocol::new(context.resume, thread, turn, process.api_key.as_deref());
    protocol.limits = std::mem::take(&mut process.limits);
    let login = process.login.take();
    if let Some(login) = &login {
        protocol.use_chatgpt(login.credentials());
    }
    let stdout = process.detach_stdout();
    let (sender, messages) = mpsc::channel(8);
    sender
        .try_send(CodexProtocol::initialize())
        .map_err(|_| NodeRunnerError::Driver)?;
    let (input_done, input) = tokio::sync::oneshot::channel();
    let reader = ProtocolReader {
        protocol,
        login,
        stdout,
        sender,
        context,
        redactions,
        input,
        delivery_error: None,
    };
    let (collected, input_error) = {
        let writer = async {
            let result = write_protocol(process, messages).await;
            let _ = input_done.send(result.as_ref().err().map(ToString::to_string));
            result
        };
        tokio::pin!(writer);
        let reader = reader.collect();
        tokio::pin!(reader);
        let (collected, input_error) = tokio::select! {
            biased;
            collected = &mut reader => {
                let error = match tokio::time::timeout(COMPLETED_TURN_GRACE, &mut writer).await {
                    Ok(result) => result.err(),
                    Err(_) => Some(ProcessRunnerError::Io("provider process input did not finish after the completed turn".to_owned())),
                };
                (collected, error)
            },
            result = &mut writer => (reader.await, result.err()),
        };
        (collected, input_error)
    };
    let _ = tokio::time::timeout(COMPLETED_TURN_GRACE, process.close_stdin()).await;
    let completion = match tokio::time::timeout(COMPLETED_TURN_GRACE, process.wait()).await {
        Ok(result) => result,
        Err(_) => process.release().await,
    };
    let usage = collected.usage;
    let output = retain_delivery_evidence(collected.output, collected.delivery_error);
    if expected_forced_release(
        &output,
        &completion,
        input_error.as_ref(),
        process.forced_on_release(),
    ) {
        let detail = completion_detail(&completion, false).unwrap_or_default();
        // Escalation and the observed exit can coincide with an external kill. Record facts,
        // without attributing the signal to the supervisor or classifying it as a failure.
        let text = crate::native_v2_runner::bounded_log_text(
            ProviderText::new(redactions).redact(&format!(
                "Codex process settlement after completed turn (release wait expired; tree empty): {detail}"
            )),
            8 * 1024,
        );
        let publication = tokio::time::timeout(Duration::from_millis(100), async {
            context
                .control
                .emit(LiveOutput::new(LiveOutputStream::System, text)?)
                .await
        })
        .await;
        if !matches!(publication, Ok(Ok(()))) {
            context.control.mark_diagnostics_incomplete();
        }
    } else if let Some(detail) =
        cleanup_failure_diagnostic(&output, &completion, input_error.as_ref(), redactions)
    {
        report_cleanup_failure(context.control, detail).await;
    }
    let mut resolved = match input_error {
        Some(error) => {
            resolve_input_failure(output, error, completion, context.control.is_cancelled())
        }
        None => resolve_process_completion(output, completion, context.control.is_cancelled()),
    };
    // Completion can append stderr to the protocol error, including credentials rotated mid-turn.
    if let Ok(output) = &mut resolved {
        output.redact_failure(redactions);
    }
    let normalized = context.session.usage_delta(usage, context.resumed).await;
    let recorded = context.control.record_token_usage(normalized).await;
    if matches!(
        &resolved,
        Err(NodeRunnerError::Cancelled | NodeRunnerError::CleanupUnconfirmed)
    ) {
        return resolved;
    }
    recorded?;
    context.session.commit_usage(usage, context.resumed).await;
    resolved
}

fn cleanup_failure_diagnostic(
    output: &Result<CodexOutput, NodeRunnerError>,
    completion: &Result<ProcessSessionOutput, ProcessRunnerError>,
    input_error: Option<&ProcessRunnerError>,
    redactions: &[String],
) -> Option<String> {
    if require_process_cleanup(completion).is_ok() {
        if input_error.is_none()
            && output.as_ref().is_ok_and(CodexOutput::is_completed)
            && !completion.as_ref().is_ok_and(|process| process.cancelled)
        {
            let detail = completion_detail(completion, false)?;
            return Some(provider_failure_diagnostic(
                "Codex",
                Some(&format!(
                    "process teardown failed after the completed turn: {detail}"
                )),
                None,
                redactions,
            ));
        }
        return None;
    }
    let mut details = match output {
        Ok(output) => output.failure_message().map(str::to_owned),
        Err(NodeRunnerError::DriverDetail(detail)) => Some(detail.clone()),
        _ => None,
    }
    .into_iter()
    .collect::<Vec<_>>();
    if let Some(error) = input_error {
        details.push(format!("provider process input failed: {error}"));
    }
    let process = completion_detail(completion, !details.is_empty());
    details.extend(process);
    (!details.is_empty())
        .then(|| provider_failure_diagnostic("Codex", Some(&details.join("; ")), None, redactions))
}

fn expected_forced_release(
    output: &Result<CodexOutput, NodeRunnerError>,
    completion: &Result<ProcessSessionOutput, ProcessRunnerError>,
    input_error: Option<&ProcessRunnerError>,
    forced_on_release: bool,
) -> bool {
    forced_on_release
        && input_error.is_none()
        && output.as_ref().is_ok_and(CodexOutput::is_completed)
        && completion.as_ref().is_ok_and(|process| {
            process.cleanup.proves_tree_empty()
                && !process.cancelled
                && !process.timed_out
                && !process.core_dumped
                && process.post_launch_error.is_none()
                && matches_forced_termination(process)
        })
}

fn matches_forced_termination(process: &ProcessSessionOutput) -> bool {
    #[cfg(unix)]
    {
        process.exit_code.is_none() && process.termination_signal == Some(libc::SIGKILL)
    }
    #[cfg(windows)]
    {
        process.exit_code == Some(1) && process.termination_signal.is_none()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = process;
        false
    }
}

fn finish_collection(
    decoder: CodexOutputDecoder,
    error: Option<NodeRunnerError>,
) -> CollectedOutput {
    let output = decoder.finish();
    let usage = output.token_usage();
    CollectedOutput {
        output,
        delivery_error: error,
        usage,
    }
}

fn retain_delivery_evidence(
    mut output: CodexOutput,
    error: Option<NodeRunnerError>,
) -> Result<CodexOutput, NodeRunnerError> {
    match error {
        Some(NodeRunnerError::Cancelled) => Err(NodeRunnerError::Cancelled),
        Some(error) => {
            output.merge_failure_detail(format!("provider output delivery failed: {error}"));
            Ok(output)
        }
        None => Ok(output),
    }
}

pub(super) fn resolve_process_completion(
    output: Result<CodexOutput, NodeRunnerError>,
    completion: Result<ProcessSessionOutput, ProcessRunnerError>,
    cancelled: bool,
) -> Result<CodexOutput, NodeRunnerError> {
    check_process_completion(&output, &completion, cancelled)?;
    if output.as_ref().is_ok_and(CodexOutput::is_completed) {
        return output;
    }
    let provider_output_failed = output
        .as_ref()
        .map_or(true, |output| output.failure_message().is_some());
    let process_detail = completion_detail(&completion, provider_output_failed);
    merge_completion_detail(output, process_detail)
}

pub(super) fn resolve_input_failure(
    output: Result<CodexOutput, NodeRunnerError>,
    input_error: ProcessRunnerError,
    completion: Result<ProcessSessionOutput, ProcessRunnerError>,
    cancelled: bool,
) -> Result<CodexOutput, NodeRunnerError> {
    check_process_completion(&output, &completion, cancelled)?;
    let mut output = output.unwrap_or_else(|error| {
        CodexOutput::provider_failure(format!("provider output collection failed: {error}"))
    });
    output.merge_failure_detail(format!("provider process input failed: {input_error}"));
    if let Some(detail) = completion_detail(&completion, true) {
        output.merge_failure_detail(detail);
    }
    Ok(output)
}

fn check_process_completion(
    output: &Result<CodexOutput, NodeRunnerError>,
    completion: &Result<ProcessSessionOutput, ProcessRunnerError>,
    externally_cancelled: bool,
) -> Result<(), NodeRunnerError> {
    require_process_cleanup(completion)?;
    if externally_cancelled || matches!(output, Err(NodeRunnerError::Cancelled)) {
        Err(NodeRunnerError::Cancelled)
    } else {
        Ok(())
    }
}

fn completion_detail(
    completion: &Result<ProcessSessionOutput, ProcessRunnerError>,
    provider_output_failed: bool,
) -> Option<String> {
    match completion {
        Err(error) => Some(format!("provider process completion failed: {error}")),
        Ok(completion) => process_failure_evidence(completion, provider_output_failed)
            .map(|failure| failure.detail),
    }
}

fn merge_completion_detail(
    output: Result<CodexOutput, NodeRunnerError>,
    process_detail: Option<String>,
) -> Result<CodexOutput, NodeRunnerError> {
    match (output, process_detail) {
        (Ok(mut output), Some(detail)) => {
            output.merge_failure_detail(detail);
            Ok(output)
        }
        (Ok(output), None) => Ok(output),
        (Err(error), Some(detail)) => {
            let mut output = CodexOutput::provider_failure(format!(
                "provider output collection failed: {error}"
            ));
            output.merge_failure_detail(detail);
            Ok(output)
        }
        (Err(error), None) => Err(error),
    }
}

async fn emit_text(
    control: &DriverControl,
    emission: &CodexEmission,
    redactions: &[String],
) -> Result<(), NodeRunnerError> {
    let mut emissions = Vec::new();
    emission.emit(&ProviderText::new(redactions), &mut emissions);
    for output in emissions {
        if control.is_cancelled() {
            control.emit_final(output).await?;
        } else {
            control.emit(output).await?;
        }
    }
    if matches!(emission, CodexEmission::AgentMessage(text) if text.is_empty()) {
        control
            .emit(LiveOutput::new(LiveOutputStream::Output, "")?)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "process/tests.rs"]
mod tests;
