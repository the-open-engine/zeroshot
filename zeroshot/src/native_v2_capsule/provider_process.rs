//! Shared contained-process mechanics for native-v2 agent harnesses.

use std::path::{Path, PathBuf};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tokio::sync::Mutex;
use openengine_cluster_protocol::{FailureDiagnosticKind, WorkerOutcome};

use crate::execution::{SessionScope, WorkspaceAccessMode};
use crate::execution::process::{
    HostedProcessPool, HostedProcessScope, LocalProcessRunner, ProcessFrame, ProcessLaunchEvidence,
    ProcessRunnerError, ProcessSession, ProcessSessionCommand, ProcessSessionOutput,
    MAX_PROCESS_MESSAGE_BYTES,
};
use crate::native_v2_contract::{NodeInstanceId, NodeRuntimeBinding};
use crate::native_v2_runner::{
    DriverControl, DriverInvocation, LiveOutput, LiveOutputStream, NodeRole, NodeRunnerError,
    RetryHint,
};
use crate::worker_catalog::ReasoningEffort;

mod context;
pub(crate) use context::{apply_execution_environment, is_execution_environment_name};

mod environment;
pub(crate) use environment::{
    LocalHarnessEnvironment, current_process_environment, extend_declared_environment,
    merge_local_environment, private_shell_values, provider_redactions,
};
pub(crate) mod text;
pub(crate) mod turn;
pub(crate) use crate::native_v2_runner::LiveOutput as ProviderEmission;

pub(crate) struct ProviderResult {
    pub(crate) session_id: Option<String>,
    pub(crate) message: String,
}

pub(crate) struct ProviderTurnFailure {
    pub(crate) hint: Option<RetryHint>,
    pub(crate) session_id: Option<String>,
    pub(crate) diagnostic: String,
}

pub(crate) enum ProviderAttempt {
    Complete(ProviderResult),
    Failed(ProviderTurnFailure),
}

impl ProviderAttempt {
    pub(crate) fn process_failure(diagnostic: impl Into<String>) -> Self {
        Self::Failed(ProviderTurnFailure {
            hint: None,
            session_id: None,
            diagnostic: diagnostic.into(),
        })
    }
}

mod configuration;
pub(crate) use configuration::{
    ConfigurationRequest, PermissionPolicy, inspect_configuration, report_unavailable_inspection,
};
mod contained;
mod filesystem;
mod provider_file;
#[cfg(feature = "contributed-harnesses")]
pub(crate) use provider_file::ProviderFile;
pub(crate) use provider_file::{write_provider_file, write_provider_file_below};

pub(crate) use contained::ProviderProcess;
pub(crate) use filesystem::{
    ProviderExecution, ProviderExecutionFiles, ProviderFilesystemConfig, copy_workspace_entry,
    copy_workspace_entry_until_stopped, copy_workspace_entry_with_options, WorkspaceCopyOptions,
};

pub(crate) const CONTINUE_PROMPT: &str = "Continue";

/// Agent roles share execution permissions; verifier edit restrictions live in the prompt.
pub(crate) fn agent_workspace_access(
    role: NodeRole,
) -> Result<WorkspaceAccessMode, NodeRunnerError> {
    match role {
        NodeRole::Worker | NodeRole::Verifier => Ok(WorkspaceAccessMode::ReadWrite),
        NodeRole::GitDelivery | NodeRole::CommentDelivery => Err(NodeRunnerError::Driver),
    }
}

#[path = "provider_process/diagnostic.rs"]
mod diagnostic;
pub(crate) use diagnostic::{
    provider_failure_diagnostic, redact_provider_error, redact_stderr_boundary, safe_provider_text,
};
#[cfg(test)]
use diagnostic::MAX_PROVIDER_DIAGNOSTIC_BYTES;

#[derive(Clone, Copy)]
pub(crate) enum ProviderProcessRunners {
    Hosted(HostedProcessPool),
    Local,
}

impl ProviderProcessRunners {
    pub(crate) const fn hosted(pool: HostedProcessPool) -> Self {
        Self::Hosted(pool)
    }

    pub(crate) const fn local() -> Self {
        Self::Local
    }

    pub(crate) const fn is_hosted(self) -> bool {
        matches!(self, Self::Hosted(_))
    }

    pub(crate) fn turn_process(
        self,
        root: &Path,
        scopes: (HostedProcessScope, HostedProcessScope),
    ) -> Result<(LocalProcessRunner, PathBuf), ProcessRunnerError> {
        match self {
            Self::Hosted(pool) => {
                let identity = pool.identity(scopes.0)?;
                let home = identity.prepare_private_home_for(root, scopes.1)?;
                Ok((identity.runner(), home))
            }
            Self::Local => {
                let home = crate::execution::process::prepare_local_private_home(root, scopes.1)?;
                Ok((LocalProcessRunner::new(), home))
            }
        }
    }
}

pub(crate) async fn send_process_input(
    process: &mut ProcessSession,
    bytes: &[u8],
) -> Result<(), ProcessRunnerError> {
    write_process_input(process, bytes).await?;
    process.close_stdin().await
}

async fn write_process_input(
    process: &ProcessSession,
    bytes: &[u8],
) -> Result<(), ProcessRunnerError> {
    for chunk in bytes.chunks(MAX_PROCESS_MESSAGE_BYTES) {
        process.send(ProcessFrame::new(chunk.to_vec())?).await?;
    }
    Ok(())
}

/// Messages a harness reads on stdin after its prompt, while the turn runs. Stdin stays open
/// until the stream ends.
pub(crate) type LiveInput<'a> = futures_util::stream::BoxStream<'a, Vec<u8>>;

async fn send_live_process_input(
    process: &mut ProcessSession,
    bytes: &[u8],
    mut live: LiveInput<'_>,
) -> Result<(), ProcessRunnerError> {
    write_process_input(process, bytes).await?;
    while let Some(message) = futures_util::StreamExt::next(&mut live).await {
        // A message that can no longer be written was not handed over; the turn itself is
        // judged by its output and exit, not by this.
        if write_process_input(process, &message).await.is_err() {
            break;
        }
    }
    // The stream ends once the turn's output has been read. A harness that has exited by then
    // has closed its stdin already, which is no input failure.
    let _ = process.close_stdin().await;
    Ok(())
}

pub(crate) enum ProcessExchange<T> {
    Complete(T),
    InputFailure(ProcessInputFailure<T>),
}

pub(crate) struct ProcessInputFailure<T> {
    pub(crate) output: T,
    pub(crate) input_error: ProcessRunnerError,
    pub(crate) completion: Result<ProcessSessionOutput, ProcessRunnerError>,
}

/// Streams stdin while the provider-owned parser drains the existing bounded stdout queue.
/// Cleanup and output draining remain concurrent after an input failure so parsed metadata is
/// retained without introducing another output buffer.
pub(crate) async fn exchange_process_io<T>(
    process: &mut ProviderProcess,
    bytes: &[u8],
    live: Option<LiveInput<'_>>,
    output: impl Future<Output = T>,
) -> ProcessExchange<T> {
    enum First<T> {
        Input(Result<(), ProcessRunnerError>),
        Output(T),
    }

    let mut input: std::pin::Pin<Box<dyn Future<Output = _> + Send + '_>> = match live {
        Some(live) => Box::pin(send_live_process_input(process, bytes, live)),
        None => Box::pin(send_process_input(process, bytes)),
    };
    let mut output = Box::pin(output);
    let first = tokio::select! {
        result = &mut input => First::Input(result),
        result = &mut output => First::Output(result),
    };

    match first {
        First::Input(Ok(())) => ProcessExchange::Complete(output.await),
        First::Input(Err(input_error)) => {
            drop(input);
            let (completion, output) = tokio::join!(process.release(), output);
            ProcessExchange::InputFailure(ProcessInputFailure {
                output,
                input_error,
                completion,
            })
        }
        First::Output(output_result) => {
            drop(output);
            match input.await {
                Ok(()) => ProcessExchange::Complete(output_result),
                Err(input_error) => ProcessExchange::InputFailure(ProcessInputFailure {
                    output: output_result,
                    input_error,
                    completion: process.release().await,
                }),
            }
        }
    }
}

pub(crate) async fn open_provider_process(
    files: Arc<ProviderExecutionFiles>,
    command: ProcessSessionCommand,
    control: &DriverControl,
) -> Result<Result<ProviderProcess, ProcessRunnerError>, NodeRunnerError> {
    open_provider_process_with_cancellation(files, command, control, control.cancellation()).await
}

/// Adapters with native detached jobs first request and confirm native cleanup, then trip their
/// bounded kill signal. Other adapters retain the ordinary immediate cancellation behavior.
pub(crate) async fn open_provider_process_with_cancellation(
    files: Arc<ProviderExecutionFiles>,
    command: ProcessSessionCommand,
    control: &DriverControl,
    cancellation: crate::execution::driver::DriverCancellation,
) -> Result<Result<ProviderProcess, ProcessRunnerError>, NodeRunnerError> {
    files.begin_process();
    match files.runner.open(command, cancellation).await {
        Ok(process) => Ok(Ok(ProviderProcess::new(process, files))),
        Err(error) => {
            if error.launch_evidence() == ProcessLaunchEvidence::MayHaveStarted {
                let _ = control.record_token_usage(None).await;
                return Err(NodeRunnerError::CleanupUnconfirmed);
            } else {
                files.process_reaped();
            }
            if control.is_cancelled() {
                return Err(NodeRunnerError::Cancelled);
            }
            Ok(Err(error))
        }
    }
}

pub(crate) struct ProviderSessionCore {
    live: AtomicBool,
    pub(crate) turn: Mutex<()>,
    home: Mutex<Option<Arc<filesystem::PrivateDirectory>>>,
    conversation: Arc<Mutex<ProviderConversationState>>,
    conversation_io: crate::native_v2_runner::conversations::ConversationIo,
}

#[derive(Default)]
struct ProviderConversationState {
    owner: Option<crate::native_v2_runner::conversations::ConversationOwner>,
    layout: Option<crate::native_v2_runner::conversations::ConversationLayout>,
    metadata: Option<crate::native_v2_runner::conversations::ConversationMetadata>,
    pending: Option<crate::native_v2_runner::conversations::ConversationSource>,
}

macro_rules! impl_provider_node_session {
    ($session:ty) => {
        #[async_trait::async_trait]
        impl crate::native_v2_runner::NodeSession for $session {
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }

            async fn is_live(&self) -> bool {
                self.core.is_live()
            }

            async fn close(&self) {
                self.core.close().await;
            }

            async fn conversation(
                &self,
            ) -> Result<crate::native_v2_runner::conversations::ConversationSource, &'static str>
            {
                self.core.capture_conversation().await
            }

            async fn restore_conversation(
                &self,
                source: crate::native_v2_runner::conversations::ConversationSource,
            ) -> bool {
                self.core.queue_conversation(source).await;
                true
            }
        }
    };
}

pub(crate) use impl_provider_node_session;

/// Agent sessions share role admission while each adapter constructs its native session state.
macro_rules! impl_provider_session_factory {
    ($adapter:ty, $session:expr, $format:expr) => {
        #[async_trait::async_trait]
        impl crate::native_v2_runner::SessionFactory for $adapter {
            fn validate_conversation(
                &self,
                _binding: &crate::native_v2_contract::NodeRuntimeBinding,
                source: &crate::native_v2_runner::conversations::ConversationSource,
            ) -> Result<(), &'static str> {
                $format.validate(source)
            }

            async fn open(
                &self,
                invocation: &crate::native_v2_contract::NodeInvocation,
                _environment: &crate::native_v2_runner::ResolvedEnvironment,
            ) -> Result<
                std::sync::Arc<dyn crate::native_v2_runner::NodeSession>,
                crate::native_v2_runner::NodeRunnerError,
            > {
                if !matches!(
                    invocation.binding,
                    crate::native_v2_contract::NodeRuntimeBinding::Agent { .. }
                ) {
                    return Err(crate::native_v2_runner::NodeRunnerError::SessionOpen);
                }
                Ok(std::sync::Arc::new($session))
            }
        }
    };
}

pub(crate) use impl_provider_session_factory;

/// A node instance keeps its provider session across revisits; an execution starts fresh.
pub(crate) fn reuses_session(binding: &NodeRuntimeBinding) -> bool {
    matches!(
        binding,
        NodeRuntimeBinding::Agent {
            session_scope: SessionScope::NodeInstance,
            ..
        }
    )
}

/// Drivers resolve only the session type owned by their admitted lane's factory.
pub(crate) fn invocation_session<T: crate::native_v2_runner::NodeSession>(
    invocation: &DriverInvocation,
) -> Result<&T, NodeRunnerError> {
    invocation
        .session
        .as_any()
        .downcast_ref::<T>()
        .ok_or(NodeRunnerError::Driver)
}

#[derive(Clone, Copy)]
pub(crate) enum ClosedSessionFailure {
    Driver,
    SessionLost,
}

impl ClosedSessionFailure {
    const fn runner_error(self) -> NodeRunnerError {
        match self {
            Self::Driver => NodeRunnerError::Driver,
            Self::SessionLost => NodeRunnerError::SessionLost,
        }
    }
}

type StagedConversation =
    Result<Option<crate::native_v2_runner::conversations::ConversationMetadata>, NodeRunnerError>;

impl ProviderSessionCore {
    pub(super) async fn conversation_owner(
        &self,
        owner: Option<crate::native_v2_runner::conversations::ConversationOwner>,
    ) {
        self.conversation.lock().await.owner = owner;
    }

    pub(crate) async fn queue_conversation(
        &self,
        source: crate::native_v2_runner::conversations::ConversationSource,
    ) {
        self.conversation.lock().await.pending = Some(source);
    }

    pub(crate) async fn prepare_conversation(
        &self,
        layout: Option<crate::native_v2_runner::conversations::ConversationLayout>,
        invocation: &DriverInvocation,
        control: &DriverControl,
    ) -> StagedConversation {
        let restored = self.stage_conversation(layout, invocation, control).await?;
        if restored.is_some() {
            control.mark_conversation_restored();
        }
        Ok(restored)
    }

    /// Stage the portable files. An adapter that still has to import them confirms native
    /// restoration only after the provider acknowledges the imported session identity.
    pub(crate) async fn stage_conversation(
        &self,
        layout: Option<crate::native_v2_runner::conversations::ConversationLayout>,
        invocation: &DriverInvocation,
        control: &DriverControl,
    ) -> StagedConversation {
        let mut state = self.conversation.clone().lock_owned().await;
        state.layout = layout.clone();
        let Some(source) = state.pending.take() else {
            return Ok(None);
        };
        let operation = self.conversation_io.with_request(control.cancellation());
        let guard = operation.cancel_on_drop();
        let copying = operation.clone();
        let home = self.home.lock().await.clone();
        let restored = tokio::task::spawn_blocking(move || {
            // The worker keeps both the state lock and home until staging/install/rollback ends.
            // close() cancels before waiting for that lock; dropping this await cancels as well.
            let _home = home;
            let layout = layout.ok_or("provider conversation layout cannot be restored")?;
            layout.restore_until_stopped(&source, state.owner.as_ref(), &copying)?;
            state.metadata = Some(source.metadata.clone());
            Ok(source.metadata)
        })
        .await
        .unwrap_or(Err("conversation restoration task failed"));
        guard.disarm();
        if control.is_cancelled() || !self.is_live() {
            return Err(NodeRunnerError::Cancelled);
        }
        match restored {
            Ok(metadata) => Ok(Some(metadata)),
            Err(reason) => {
                control
                    .emit(LiveOutput::new(
                        LiveOutputStream::System,
                        format!(
                            "node {} starts a new conversation: {reason}",
                            invocation.node.reference.node.as_str()
                        ),
                    )?)
                    .await?;
                Ok(None)
            }
        }
    }

    pub(crate) async fn record_conversation(
        &self,
        id: Option<String>,
        usage: Option<crate::native_v2_contract::TokenUsageDelta>,
    ) {
        let mut state = self.conversation.lock().await;
        state.metadata = id.and_then(|id| {
            state.layout.as_ref().map(|layout| {
                crate::native_v2_runner::conversations::ConversationMetadata {
                    harness: layout.format.harness.to_owned(),
                    id,
                    usage,
                }
            })
        });
    }

    pub(crate) async fn capture_conversation(
        &self,
    ) -> Result<crate::native_v2_runner::conversations::ConversationSource, &'static str> {
        let state = self.conversation.lock().await;
        let layout = state
            .layout
            .clone()
            .ok_or("provider conversation layout cannot be captured")?;
        let metadata = state
            .metadata
            .clone()
            .ok_or("provider did not retain a conversation identifier")?;
        let private_home = state.owner.as_ref().map(|owner| owner.home.clone());
        drop(state);
        tokio::task::spawn_blocking(move || layout.capture_in_home(metadata, private_home))
            .await
            .unwrap_or(Err("conversation capture task failed"))
    }

    pub(crate) fn new() -> Self {
        Self {
            live: AtomicBool::new(true),
            turn: Mutex::new(()),
            home: Mutex::new(None),
            conversation: Arc::default(),
            conversation_io: Default::default(),
        }
    }

    pub(crate) fn is_live(&self) -> bool {
        self.live.load(Ordering::Acquire)
    }

    pub(crate) async fn close(&self) {
        self.live.store(false, Ordering::Release);
        self.conversation_io.cancel();
        self.conversation.lock().await.pending.take();
        self.home.lock().await.take();
    }

    async fn retain_home(
        &self,
        path: PathBuf,
    ) -> Result<Arc<filesystem::PrivateDirectory>, ProcessRunnerError> {
        let mut home = self.home.lock().await;
        if !self.is_live() {
            return Err(ProcessRunnerError::InvalidCommand(
                "provider session is closed".to_owned(),
            ));
        }
        if let Some(home) = home.as_ref() {
            if home.path() != path {
                return Err(ProcessRunnerError::InvalidCommand(
                    "provider session home changed".to_owned(),
                ));
            }
            return Ok(home.clone());
        }
        let directory = Arc::new(filesystem::PrivateDirectory::retained(path));
        *home = Some(directory.clone());
        Ok(directory)
    }

    pub(crate) fn ensure_live(
        &self,
        closed_session: ClosedSessionFailure,
    ) -> Result<(), NodeRunnerError> {
        self.is_live()
            .then_some(())
            .ok_or(closed_session.runner_error())
    }
}

pub(crate) fn process_scope(
    invocation: &DriverInvocation,
) -> Result<HostedProcessScope, NodeRunnerError> {
    provider_scope(invocation, invocation.provider_session_slot)
}

pub(crate) fn home_scope(
    invocation: &DriverInvocation,
) -> Result<HostedProcessScope, NodeRunnerError> {
    provider_scope(invocation, invocation.provider_home_slot)
}

fn provider_scope(
    invocation: &DriverInvocation,
    identity: NodeInstanceId,
) -> Result<HostedProcessScope, NodeRunnerError> {
    let scope = match &invocation.node.binding {
        NodeRuntimeBinding::Agent { session_scope, .. } => *session_scope,
        NodeRuntimeBinding::Script { .. } => SessionScope::Execution,
        _ => return Err(NodeRunnerError::Driver),
    };
    let node_instance = identity.get();
    let execution = node_instance;
    match (invocation.role, scope) {
        (NodeRole::Worker, SessionScope::NodeInstance) => {
            Ok(HostedProcessScope::WriterNodeInstance(node_instance))
        }
        (NodeRole::Worker, SessionScope::Execution) => {
            Ok(HostedProcessScope::WriterExecution(execution))
        }
        (NodeRole::Verifier, SessionScope::NodeInstance) => {
            Ok(HostedProcessScope::VerifierNodeInstance(node_instance))
        }
        (NodeRole::Verifier, SessionScope::Execution) => {
            Ok(HostedProcessScope::VerifierExecution(execution))
        }
        (NodeRole::GitDelivery | NodeRole::CommentDelivery, _) => Err(NodeRunnerError::Driver),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProviderProcessFailureKind {
    IncompleteInput,
    Completion,
    Stderr,
}

pub(crate) struct ProviderProcessFailure {
    pub(crate) kind: ProviderProcessFailureKind,
    pub(crate) detail: String,
}

/// Returns fatal process facts and, once either the process or provider output failed, stderr.
pub(crate) fn process_failure_detail(
    output: &ProcessSessionOutput,
    externally_cancelled: bool,
    provider_output_failed: bool,
) -> Result<Option<String>, NodeRunnerError> {
    process_failure_context(output, externally_cancelled, provider_output_failed)
        .map(|failure| failure.map(|failure| failure.detail))
}

/// Native transcripts distinguish failed execution from stderr accompanying a provider failure.
pub(crate) fn process_failure_context(
    output: &ProcessSessionOutput,
    externally_cancelled: bool,
    provider_output_failed: bool,
) -> Result<Option<ProviderProcessFailure>, NodeRunnerError> {
    if output.cancelled || externally_cancelled {
        return Err(NodeRunnerError::Cancelled);
    }
    Ok(process_failure_evidence(output, provider_output_failed))
}

/// Captured process facts remain useful when cleanup fails, even after cancellation.
/// This only formats evidence; callers still own cancellation and cleanup classification.
pub(crate) fn process_failure_evidence(
    output: &ProcessSessionOutput,
    provider_output_failed: bool,
) -> Option<ProviderProcessFailure> {
    let mut failures = process_failure_reasons(output);
    if failures.is_empty() && !provider_output_failed {
        return None;
    }
    let kind = if failures.is_empty() {
        ProviderProcessFailureKind::Stderr
    } else {
        ProviderProcessFailureKind::Completion
    };
    append_process_stderr(
        &mut failures,
        &output.stderr_tail,
        output.stderr_tail_truncated,
    );
    (!failures.is_empty()).then(|| ProviderProcessFailure {
        kind,
        detail: failures.join("; "),
    })
}

fn process_failure_reasons(output: &ProcessSessionOutput) -> Vec<String> {
    let mut failures = Vec::new();
    if output.timed_out {
        failures.push("provider process timed out".to_owned());
    }
    if !output.cleanup.proves_tree_empty() {
        failures.push("process cleanup did not prove the process tree empty".to_owned());
    }
    if let Some(error) = output
        .post_launch_error
        .as_deref()
        .filter(|error| !error.trim().is_empty())
    {
        failures.push(error.to_owned());
    }
    if !output.timed_out {
        if let Some(signal) = output.termination_signal {
            let core_dump = if output.core_dumped {
                " (core dumped)"
            } else {
                ""
            };
            failures.push(format!(
                "provider process terminated by signal {signal}{core_dump}"
            ));
        } else if output.exit_code != Some(0) {
            failures.push(match output.exit_code {
                Some(code) => format!("provider process exited with status {code}"),
                None => "provider process exited without a status".to_owned(),
            });
        }
    }
    failures
}

fn append_process_stderr(failures: &mut Vec<String>, stderr: &[u8], truncated: bool) {
    if stderr.is_empty() {
        return;
    }
    let stderr = String::from_utf8_lossy(stderr);
    if !stderr.trim().is_empty() {
        let prefix = if truncated {
            "stderr (truncated tail): "
        } else {
            "stderr: "
        };
        failures.push(format!("{prefix}{}", stderr.trim()));
    }
}

/// Adds provider-safe context at a seam whose legacy error carried only `Driver`.
///
/// More specific failures retain their classification. Callers supply static context or values
/// that are safe to publish; terminal reporting applies credential redaction before emission.
pub(crate) fn with_driver_detail(
    error: NodeRunnerError,
    detail: impl Into<String>,
) -> NodeRunnerError {
    match error {
        NodeRunnerError::Driver => NodeRunnerError::DriverDetail(detail.into()),
        error => error,
    }
}

pub(crate) struct ProviderFailureRetry {
    provider: &'static str,
    initial_prompt: String,
    redactions: Vec<String>,
}

impl ProviderFailureRetry {
    pub(crate) fn new(
        provider: &'static str,
        initial_prompt: String,
        redactions: Vec<String>,
    ) -> Self {
        Self {
            provider,
            initial_prompt,
            redactions,
        }
    }

    /// Include all credentials seen by earlier attempts in this session's live output filter.
    pub(crate) fn redactions(&self) -> &[String] {
        &self.redactions
    }

    pub(crate) fn extend_redactions(&mut self, values: &[String]) {
        self.redactions.extend(values.iter().cloned());
        normalize_redactions(&mut self.redactions);
    }

    pub(crate) async fn after_turn_failure(
        &self,
        control: &DriverControl,
        failure: ProviderTurnFailure,
    ) -> Result<String, NodeRunnerError> {
        let diagnostic = provider_failure_diagnostic(
            self.provider,
            Some(&failure.diagnostic),
            None,
            &self.redactions,
        );
        let Some(hint) = failure.hint else {
            return Err(NodeRunnerError::DriverDetail(diagnostic));
        };
        // A failed checkpoint restore can use the graph's fresh-session attempt.
        // Keep known provider failures and any tool activity out of that fallback.
        if hint == RetryHint::Unclassified
            && control.is_restored_conversation()
            && !control.provider_tool_seen()
        {
            return Err(NodeRunnerError::DriverDetail(diagnostic));
        }
        if hint == RetryHint::Permanent
            || (failure.session_id.is_none() && control.provider_tool_seen())
        {
            return Err(NodeRunnerError::provider_stopped(diagnostic));
        }
        control
            .emit(LiveOutput::new(LiveOutputStream::Error, &diagnostic)?)
            .await?;
        control
            .retry_provider(self.provider, hint)
            .await
            .map_err(|mut error| {
                if let NodeRunnerError::ProviderFailure(_, reason)
                | NodeRunnerError::QuotaExhausted(reason) = &mut error
                {
                    *reason = format!("{diagnostic}. {reason}");
                }
                error
            })?;
        Ok(if failure.session_id.is_some() {
            CONTINUE_PROMPT.to_owned()
        } else {
            self.initial_prompt.clone()
        })
    }

    pub(crate) async fn report_response(
        &self,
        control: &DriverControl,
        response: &crate::native_v2_runner::AgentResponse,
    ) -> Result<(), NodeRunnerError> {
        if let crate::native_v2_runner::AgentResponse::Complete(outcome) = response {
            report_verifier_result(outcome, &self.redactions, control).await?;
        }
        // The response remains unchanged for graph reduction.
        Ok(())
    }

    pub(crate) fn redact_error(&self, error: NodeRunnerError) -> NodeRunnerError {
        redact_provider_error(error, &self.redactions)
    }

    pub(crate) async fn report_correction(
        &self,
        control: &DriverControl,
        response: &crate::native_v2_runner::AgentResponse,
        terminal: bool,
    ) -> Result<(), NodeRunnerError> {
        if let Some(error) = response.correction_error()
            && let Some(mut output) =
                provider_error_output(self.provider, &error, &self.redactions)?
        {
            output.diagnostic = terminal.then_some(FailureDiagnosticKind::Failure);
            control.emit(output).await?;
        }
        Ok(())
    }
}

/// Publish only verifier channels, with the complete adapter-owned credential set.
pub(crate) async fn report_verifier_result(
    outcome: &WorkerOutcome,
    redactions: &[String],
    control: &DriverControl,
) -> Result<(), NodeRunnerError> {
    if let WorkerOutcome::Verifier {
        signals,
        diagnostic,
        ..
    } = outcome
    {
        let text = serde_json::to_string(
            &serde_json::json!({"signals": signals, "diagnostic": diagnostic}),
        )
        .map_err(|_| NodeRunnerError::Driver)?;
        let mut public_redactions = redactions.to_vec();
        for secret in redactions {
            if let Ok(encoded) = serde_json::to_string(secret) {
                public_redactions.push(encoded[1..encoded.len() - 1].to_owned());
            }
        }
        let text = crate::native_v2_runner::bounded_log_text(
            safe_provider_text(&text, &public_redactions),
            openengine_cluster_protocol::MAX_LOG_MESSAGE_BYTES,
        );
        let mut output = LiveOutput::new(LiveOutputStream::System, text)?;
        output.diagnostic = Some(FailureDiagnosticKind::Verifier);
        control.emit(output).await?;
    }
    Ok(())
}

/// Publish useful provider-owned detail after redacting credentials known at this boundary.
pub(crate) async fn report_provider_error(
    provider: &str,
    error: &NodeRunnerError,
    redactions: &[String],
    control: &DriverControl,
) -> Result<(), NodeRunnerError> {
    if let Some(output) = provider_error_output(provider, error, redactions)? {
        control.emit(output).await?;
    }
    Ok(())
}

/// Cleanup failure must settle even if its durable consumer has stopped reading.
pub(crate) async fn report_cleanup_failure(control: &DriverControl, diagnostic: String) {
    let publication = tokio::time::timeout(
        std::time::Duration::from_millis(100),
        control.emit(LiveOutput::diagnostic(
            FailureDiagnosticKind::Failure,
            diagnostic,
        )),
    )
    .await;
    if !matches!(publication, Ok(Ok(()))) {
        control.mark_diagnostics_incomplete();
    }
}

pub(crate) fn provider_error_output(
    provider: &str,
    error: &NodeRunnerError,
    redactions: &[String],
) -> Result<Option<LiveOutput>, NodeRunnerError> {
    let detail = match error {
        NodeRunnerError::Driver => None,
        NodeRunnerError::DriverDetail(detail)
        | NodeRunnerError::AuthenticationRequired(detail)
        | NodeRunnerError::ModelUnavailable(detail)
        | NodeRunnerError::ProviderFailure(_, detail)
        | NodeRunnerError::QuotaExhausted(detail) => Some(detail.as_str()),
        _ => return Ok(None),
    };
    let diagnostic = provider_failure_diagnostic(provider, detail, None, redactions);
    LiveOutput::new(LiveOutputStream::Error, diagnostic).map(Some)
}

pub(crate) fn redaction_values<'a>(values: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut values = values
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    normalize_redactions(&mut values);
    values
}

fn normalize_redactions(values: &mut Vec<String>) {
    values.retain(|value| !value.is_empty());
    values.sort_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
    values.dedup();
}

pub(crate) const fn effort_token(effort: ReasoningEffort) -> &'static str {
    match effort {
        ReasoningEffort::Low => "low",
        ReasoningEffort::Medium => "medium",
        ReasoningEffort::High => "high",
        ReasoningEffort::Xhigh => "xhigh",
        ReasoningEffort::Max => "max",
    }
}

#[cfg(test)]
#[path = "provider_process/tests.rs"]
mod tests;

// An opened provider without confirmed cleanup may still mutate the candidate. This failure must
// never become a retryable provider error or be hidden by cancellation.
pub(crate) fn require_process_cleanup(
    completion: &Result<ProcessSessionOutput, ProcessRunnerError>,
) -> Result<&ProcessSessionOutput, NodeRunnerError> {
    completion
        .as_ref()
        .ok()
        .filter(|output| output.cleanup.proves_tree_empty())
        .ok_or(NodeRunnerError::CleanupUnconfirmed)
}
