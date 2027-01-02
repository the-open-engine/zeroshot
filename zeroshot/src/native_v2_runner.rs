//! Native-v2 node execution boundary.
//!
//! The runner owns session lifetimes, live output, and durable handoff while
//! provider processes remain behind [`NodeDriver`].

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use openengine_cluster_protocol::{
    FailureDiagnosticKind, GraphNode, NodeInstructions, NodeName, RunId, UnixTimestampMillis,
    WorkerOutcome, WorkerRef,
};
use tokio::sync::{broadcast, oneshot, watch, Mutex};

use crate::execution::driver::DriverCancellation;
use crate::execution::SessionScope;
use crate::full_v1_reducer::{ExecutionId, NodeInstanceId};
use crate::native_v2_contract::{
    AdmittedRun, EnvironmentVariableName, ExecutionRef, NodeCompletion, NodeInvocation,
    NodeRuntimeBinding, TokenUsageDelta,
};

const LIVE_OUTPUT_CAPACITY: usize = 256;
pub(crate) const MAX_LIVE_OUTPUT_BYTES: usize = 16 * 1024;
pub(crate) const DURABLE_OUTPUT_CAPACITY: usize = 1024;

pub mod conversations;
mod global;
pub(crate) use global::record_global_output;
mod handle;
mod output;
mod remote;
mod response;
mod retry;
pub use retry::RetryHint;
pub(crate) use retry::RetrySettings;

pub use handle::NodeHandle;
pub use output::{AttachReceiveError, DurableOutput, LiveOutputSource, ReadOnlyAttach};
pub(crate) use output::{bounded_log_text, DeliveryStateAcknowledgement};
use output::{DurableEventSender, durable_event_channel, durable_output_event};
pub use response::{render_agent_prompt, NodeResponseContract};
pub(crate) use response::ProviderSchemaDialect;
pub(crate) use response::{
    AgentResponse, AgentResponseState, ResponseDelivery, render_agent_prompt_with_schema,
    resolve_agent_response_with_delivery, resolve_agent_response_with_dialect,
    resolve_agent_response_with_schema,
};
pub(crate) use remote::{RemoteNodeHandleBridge, remote_node_handle};

mod plan;
pub use plan::NodeRole;
use plan::NodeRolePlan;
mod environment;
pub use environment::{EnvironmentResolutionError, ResolvedEnvironment};
pub(crate) use environment::{EnvironmentRefreshError, RuntimeEnvironmentRefresh};

pub(crate) fn with_environment_refresh(
    environment: ResolvedEnvironment,
    refresh: Arc<dyn RuntimeEnvironmentRefresh>,
) -> ResolvedEnvironment {
    environment::with_refresh(environment, refresh)
}

pub(crate) async fn refresh_environment(
    environment: &ResolvedEnvironment,
) -> Result<ResolvedEnvironment, EnvironmentRefreshError> {
    environment::refreshed(environment).await
}

/// Transient reducer dispatch facts, separate from durable invocations and provider sessions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NodeDispatchMetadata {
    /// One-based reducer attempt within the current node visit.
    pub attempt: u64,
    /// Innermost authored loop iteration, or zero outside authored loops.
    pub iteration: u64,
}

impl Default for NodeDispatchMetadata {
    fn default() -> Self {
        Self {
            attempt: 1,
            iteration: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct NodeRunRequest {
    /// Trusted provider state restored from the run's bound delivery authority.
    pub delivery_state: Option<crate::native_v2_contract::DeliveryCheckpoint>,
    pub dispatch: NodeDispatchMetadata,
    pub invocation: NodeInvocation,
    pub environment: ResolvedEnvironment,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LiveOutputStream {
    /// Trusted recovery state. None clears the wait for this execution.
    ProviderRetry(Option<openengine_cluster_protocol::UnixTimestampMillis>),
    Output,
    Error,
    System,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LiveOutput {
    pub stream: LiveOutputStream,
    pub text: String,
    pub diagnostic: Option<FailureDiagnosticKind>,
}

impl LiveOutput {
    pub fn new(stream: LiveOutputStream, text: impl Into<String>) -> Result<Self, NodeRunnerError> {
        let text = text.into();
        if text.len() > MAX_LIVE_OUTPUT_BYTES || text.contains('\0') {
            return Err(NodeRunnerError::UnsafeOutput);
        }
        Ok(Self {
            stream,
            text,
            diagnostic: None,
        })
    }

    /// The producer must redact owned credentials before constructing a public diagnostic.
    pub(crate) fn diagnostic(kind: FailureDiagnosticKind, message: impl Into<String>) -> Self {
        Self {
            stream: LiveOutputStream::Error,
            text: bounded_log_text(message.into(), MAX_LIVE_OUTPUT_BYTES / 2),
            diagnostic: Some(kind),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DurableNodeEvent {
    Output {
        output: LiveOutput,
        timestamp: UnixTimestampMillis,
    },
    TokenUsage(Option<TokenUsageDelta>),
    DeliveryState(crate::native_v2_contract::DeliveryCheckpoint),
    DeliveryProgress(Box<openengine_cluster_protocol::DeliveryStatus>),
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum NodeRunnerError {
    #[error("node role does not match its admitted runtime binding")]
    InvalidRole,
    #[error("node session could not be opened")]
    SessionOpen,
    #[error("a reusable node session was lost and cannot be replaced")]
    SessionLost,
    #[error("node execution failed")]
    Driver,
    /// User-visible error context. Producers must redact credentials before returning it.
    #[error("node execution failed: {0}")]
    DriverDetail(String),
    /// Machine-readable provider rejection. Producers redact credentials before returning it.
    #[error("provider rejected authentication: {0}")]
    AuthenticationRequired(String),
    /// The provider, rather than a runtime model catalog, rejected the requested model.
    #[error("provider rejected model: {0}")]
    ModelUnavailable(String),
    /// Confirmed native usage exhaustion, without a new public outcome code or reason.
    #[error("provider quota exhausted: {0}")]
    QuotaExhausted(String),
    /// A classified provider failure leaving the adapter is terminal for this visit.
    #[error("provider request failed: {1}")]
    ProviderFailure(RetryHint, String),
    #[error("the remote node runtime connection was lost")]
    ConnectionLost,
    #[error("provider process cleanup could not be confirmed")]
    CleanupUnconfirmed,
    #[error("node execution was cancelled")]
    Cancelled,
    #[error("live output was not safe to publish")]
    UnsafeOutput,
    #[error("durable output bridge closed before node completion")]
    DurableOutputClosed,
    #[error("node completion channel closed")]
    CompletionClosed,
    #[error("run is already closed")]
    RunClosed,
    #[error("node execution is already active")]
    ExecutionActive,
}

#[async_trait]
pub trait NodeSession: Any + Send + Sync {
    fn as_any(&self) -> &dyn Any;
    async fn is_live(&self) -> bool;
    async fn close(&self);

    /// Called only at a quiescent checkpoint. Unsupported or missing files never fail a run.
    async fn conversation(&self) -> Result<conversations::ConversationSource, &'static str> {
        Err("provider conversation layout cannot be captured")
    }

    /// Install private checkpoint material before this session's first turn.
    async fn restore_conversation(&self, _source: conversations::ConversationSource) -> bool {
        false
    }
}

/// Optional run-global work is a runner lifecycle contract, independent of graph execution.
pub use crate::active_memory::postmortem::{
    PostmortemError, PostmortemReport, PostmortemRequest, RunPostmortem,
};

/// Returned error details enter user logs; implementations must redact owned credentials.
#[async_trait]
pub trait SessionFactory: Send + Sync {
    /// Validate saved material before it can be carried into another checkpoint, even when the
    /// node is never visited. Custom factories keep ownership of their existing opaque formats.
    fn validate_conversation(
        &self,
        _binding: &NodeRuntimeBinding,
        _source: &conversations::ConversationSource,
    ) -> Result<(), &'static str> {
        Ok(())
    }

    async fn open(
        &self,
        invocation: &NodeInvocation,
        environment: &ResolvedEnvironment,
    ) -> Result<Arc<dyn NodeSession>, NodeRunnerError>;
}

/// Supplies bounded, nonsecret host facts and guidance for the current agent turn.
/// Implementations must return promptly and must not execute workspace-controlled programs.
pub trait AgentContextProvider: Send + Sync {
    fn context(&self) -> String;
}

#[derive(Clone)]
pub struct DriverInvocation {
    /// Host-owned run input roots, independent of workspace and authored values.
    pub file_roots: Vec<std::path::PathBuf>,
    pub dispatch: NodeDispatchMetadata,
    /// Transient host context; never part of the authored graph or durable invocation.
    pub host_context: Option<String>,
    pub node: NodeInvocation,
    pub role: NodeRole,
    pub response: NodeResponseContract,
    pub environment: ResolvedEnvironment,
    pub session: Arc<dyn NodeSession>,
    /// Compact cleanup slot held until this provider session is confirmed closed.
    pub provider_session_slot: NodeInstanceId,
    /// Fresh private-home identity; cleanup slot reuse never reuses a native session directory.
    pub provider_home_slot: NodeInstanceId,
    /// Runtime-owned auxiliary work; numeric IDs and authored node names never establish ownership.
    pub auxiliary: bool,
}

impl DriverInvocation {
    pub(crate) fn response_context<'a>(
        &'a self,
        workspace: &'a std::path::Path,
        control: &DriverControl,
    ) -> response::AgentResponseContext<'a> {
        response::AgentResponseContext {
            software_worker: control.software_worker
                || self.node.worker.as_str() == response::SOFTWARE_WORKER_REF,
            filepaths: self.filepaths(workspace),
        }
    }

    pub(crate) fn filepaths<'a>(
        &'a self,
        workspace: &'a std::path::Path,
    ) -> response::FilepathContext<'a> {
        response::FilepathContext {
            workspace,
            inputs: &self.file_roots,
        }
    }

    pub(crate) fn agent_prompt(&self) -> Result<String, NodeRunnerError> {
        self.agent_prompt_with_delivery(ResponseDelivery::Message)
    }

    pub(crate) fn agent_prompt_with_delivery(
        &self,
        delivery: ResponseDelivery,
    ) -> Result<String, NodeRunnerError> {
        let prompt = response::render_agent_prompt_with_delivery(
            self.agent_instructions()?,
            &self.node.input,
            &self.response,
            delivery,
        )?;
        Ok(self.with_host_context(prompt))
    }

    pub(crate) fn agent_prompt_with_schema(
        &self,
        dialect: ProviderSchemaDialect,
    ) -> Result<String, NodeRunnerError> {
        let prompt = render_agent_prompt_with_schema(
            self.agent_instructions()?,
            &self.node.input,
            &self.response,
            dialect,
        )?;
        Ok(self.with_host_context(prompt))
    }

    pub(crate) fn prepend_host_context(prompt: String, context: &str) -> String {
        let prefix = "Runtime-owned execution context:\n";
        let body = prompt.strip_prefix(prefix).unwrap_or(&prompt);
        format!("{prefix}{context}\n\n{body}")
    }

    fn with_host_context(&self, prompt: String) -> String {
        match self.host_context.as_deref().filter(|text| !text.is_empty()) {
            Some(context) => format!("Runtime-owned execution context:\n{context}\n\n{prompt}"),
            None => prompt,
        }
    }

    pub(crate) fn agent_instructions(&self) -> Result<&NodeInstructions, NodeRunnerError> {
        if !matches!(&self.node.binding, NodeRuntimeBinding::Agent { .. }) {
            return Err(NodeRunnerError::InvalidRole);
        }
        self.node
            .instructions
            .as_ref()
            .ok_or(NodeRunnerError::InvalidRole)
    }
}

#[derive(Default)]
struct DeliveryPublication {
    generation: u64,
    acknowledged: Option<serde_json::Value>,
}

#[derive(Clone)]
pub struct DriverControl {
    /// Derived from the frozen graph, including saved-profile worker qualification.
    software_worker: bool,
    recovery: retry::Recovery,
    /// Explicitly admitted forge for a review node, including third-party registry bindings.
    pub(crate) delivery_forge: Option<Arc<openengine_cluster_protocol::SourceForgeIdentity>>,
    token_usage_observation: Arc<std::sync::Mutex<Option<TokenUsageDelta>>>,
    conversation_checkpoints: bool,
    restored_conversation: Arc<AtomicBool>,
    delivery_publication: Arc<Mutex<DeliveryPublication>>,
    delivery_state: Option<crate::native_v2_contract::DeliveryCheckpoint>,
    cancellation: watch::Receiver<bool>,
    live_output: broadcast::Sender<LiveOutput>,
    durable_output: DurableEventSender,
}

impl DriverControl {
    /// Replaces the current provisional observation. It may be corrected by the provider;
    /// durable accounting still receives only reconciled deltas through record_token_usage.
    pub(crate) fn observe_token_usage(&self, usage: Option<TokenUsageDelta>) {
        *self
            .token_usage_observation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = usage;
    }

    #[cfg(test)]
    pub(crate) fn observed_token_usage(&self) -> Option<TokenUsageDelta> {
        *self
            .token_usage_observation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether the host requested conversation checkpoints for this run-scoped session.
    #[must_use]
    pub fn prepares_conversation_checkpoints(&self) -> bool {
        self.conversation_checkpoints
    }

    pub(crate) fn mark_conversation_restored(&self) {
        self.restored_conversation.store(true, Ordering::Release);
    }

    pub(crate) fn is_restored_conversation(&self) -> bool {
        self.restored_conversation.load(Ordering::Acquire)
    }

    pub(crate) fn delivery_state(&self) -> Option<&serde_json::Value> {
        self.delivery_state
            .as_ref()
            .map(|checkpoint| &checkpoint.state)
    }

    /// Publish an observation without granting the authority of a delivery checkpoint.
    pub(crate) async fn record_delivery_progress(
        &self,
        status: openengine_cluster_protocol::DeliveryStatus,
    ) -> Result<(), NodeRunnerError> {
        self.durable_output
            .send_terminal(
                DurableNodeEvent::DeliveryProgress(Box::new(status)),
                self.cancellation.clone(),
            )
            .await
    }

    /// Enqueue final metadata while cancellation cleanup continues draining output.
    pub(crate) async fn record_delivery_state(
        &self,
        state: serde_json::Value,
    ) -> Result<(), NodeRunnerError> {
        self.publish_delivery_state(state, false).await
    }

    /// A forge effect may proceed only after the trusted ledger writer acknowledges this state.
    pub(crate) async fn checkpoint_delivery_state(
        &self,
        state: serde_json::Value,
    ) -> Result<(), NodeRunnerError> {
        self.publish_delivery_state(state, true).await
    }

    async fn publish_delivery_state(
        &self,
        state: serde_json::Value,
        wait: bool,
    ) -> Result<(), NodeRunnerError> {
        let mut publication = self.delivery_publication.lock().await;
        if wait && self.is_cancelled() {
            return Err(NodeRunnerError::Cancelled);
        }
        if wait && publication.acknowledged.as_ref() == Some(&state) {
            return Ok(());
        }
        publication.generation = publication
            .generation
            .checked_add(1)
            .ok_or(NodeRunnerError::Driver)?;
        publication.acknowledged = None;
        let acknowledged = wait.then(|| state.clone());
        let checkpoint = crate::native_v2_contract::DeliveryCheckpoint {
            generation: openengine_cluster_protocol::PositiveInteger::new(publication.generation)
                .map_err(|_| NodeRunnerError::Driver)?,
            state,
        };
        self.durable_output
            .send_terminal(
                DurableNodeEvent::DeliveryState(checkpoint),
                self.cancellation.clone(),
            )
            .await?;
        if wait {
            let mut cancellation = self.cancellation.clone();
            tokio::select! {
                biased;
                _ = wait_for_cancellation(&mut cancellation) => return Err(NodeRunnerError::Cancelled),
                result = self.durable_output.wait_delivery_ack(publication.generation) => result?,
            }
            publication.acknowledged = acknowledged;
        }
        Ok(())
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        *self.cancellation.borrow()
    }

    pub async fn cancelled(&mut self) {
        while !*self.cancellation.borrow_and_update() {
            if self.cancellation.changed().await.is_err() {
                return;
            }
        }
    }

    #[must_use]
    pub fn cancellation(&self) -> DriverCancellation {
        DriverCancellation::new(self.cancellation.clone())
    }

    pub async fn emit(&self, output: LiveOutput) -> Result<(), NodeRunnerError> {
        if output.stream == LiveOutputStream::Output && !output.text.is_empty() {
            self.provider_progress();
        }
        self.send_durable(durable_output_event(output.clone()))
            .await?;
        let _ = self.live_output.send(output);
        Ok(())
    }

    /// Publishes output a driver held back until its provider stream ended. Unlike `emit`, this
    /// still records after cancellation, through the bounded terminal lane.
    pub async fn emit_final(&self, output: LiveOutput) -> Result<(), NodeRunnerError> {
        self.durable_output
            .send_terminal(
                durable_output_event(output.clone()),
                self.cancellation.clone(),
            )
            .await?;
        let _ = self.live_output.send(output);
        Ok(())
    }

    pub(crate) fn mark_diagnostics_incomplete(&self) {
        self.durable_output.mark_diagnostics_incomplete();
    }

    pub async fn record_token_usage(
        &self,
        usage: Option<TokenUsageDelta>,
    ) -> Result<(), NodeRunnerError> {
        self.durable_output
            .send_terminal(
                DurableNodeEvent::TokenUsage(usage),
                self.cancellation.clone(),
            )
            .await
    }

    async fn send_durable(&self, event: DurableNodeEvent) -> Result<(), NodeRunnerError> {
        self.durable_output
            .send(event, self.cancellation.clone())
            .await
    }
}

/// Returned error details enter user logs; implementations must redact owned credentials.
#[async_trait]
pub trait NodeDriver: Send + Sync {
    fn delivery_hooks(&self) -> Option<Arc<crate::active_memory::hooks::ActiveMemoryHooks>> {
        None
    }

    /// Runs until the provider has completed or consumed cancellation and finished process cleanup.
    async fn run(
        &self,
        invocation: DriverInvocation,
        control: DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError>;

    /// Releases run-owned bookkeeping after this runner's invocations have drained.
    /// Repeated calls must be harmless and leave owner-scoped sessions available.
    async fn close_run(&self, _run_id: &RunId) {}
}

#[async_trait]
pub trait NodeRunner: Send + Sync {
    /// Publish host-validated input roots for dispatches after a live file answer commits.
    fn replace_file_inputs(&self, _roots: Vec<std::path::PathBuf>) {}

    /// The input roots filepath values are currently validated under, for artifact publication.
    fn file_inputs(&self) -> Vec<std::path::PathBuf> {
        Vec::new()
    }

    fn delivery_hooks(&self) -> Option<Arc<crate::active_memory::hooks::ActiveMemoryHooks>> {
        None
    }

    async fn capture_conversations(&self, _run_id: &RunId) -> conversations::ConversationCapture {
        conversations::ConversationCapture::default()
    }

    /// Capture observes a controller stop and drains blocking copies before releasing sessions.
    /// Existing embedders retain their previous optional capture implementation.
    async fn capture_conversations_until_stopped(
        &self,
        run_id: &RunId,
        _cancellation: crate::execution::driver::DriverCancellation,
    ) -> conversations::ConversationCapture {
        self.capture_conversations(run_id).await
    }

    /// Initialize the attached conversation store before dispatch, including for a fresh run.
    /// Restored history identifies eligible node instances; a restart at the graph root supplies none.
    async fn restore_conversations(
        &self,
        _history: &[crate::full_v1_reducer::DurableExecution],
        _files: Option<conversations::ConversationFiles>,
    ) {
    }

    /// Optional host-owned global work, separate from reducer executions and checkpoints.
    fn postmortem(&self) -> Option<Arc<dyn RunPostmortem>> {
        None
    }

    /// Reserves execution and returns ownership before asynchronous provider startup.
    /// This future must be cancellation-safe: dropping it before a handle is returned
    /// leaves no running work behind. Once returned, cancel and drain the handle to
    /// retain cleanup and durable metadata, including failures during startup.
    async fn start(&self, request: NodeRunRequest) -> Result<NodeHandle, NodeRunnerError>;
    async fn close_run(&self, run_id: &RunId);
}

/// Run-owned capability to create isolated built-in global-agent sessions on the same adapters.
#[async_trait]
pub trait AuxiliaryRunnerFactory: Send + Sync {
    fn fork(&self, admitted: &AdmittedRun) -> Result<Arc<dyn NodeRunner>, NodeRunnerError>;
    async fn close_run(&self, _run_id: &RunId) {}
}

struct NativeAuxiliaryRunnerFactory {
    file_roots: watch::Sender<Vec<std::path::PathBuf>>,
    agent_context: Option<Arc<dyn AgentContextProvider>>,
    driver: Arc<dyn NodeDriver>,
    sessions: SessionPool,
    capacity: Arc<tokio::sync::Semaphore>,
    state: std::sync::Mutex<AuxiliaryRunners>,
}

#[derive(Default)]
struct AuxiliaryRunners {
    closed: bool,
    runners: Vec<Arc<dyn NodeRunner>>,
}

// Primary execution numbers are minted only on admission, with at most this many attempts.
// This metadata namespace is independent of the compact contained-process cleanup reservation.
pub(crate) const AUXILIARY_EXECUTION_OFFSET: u64 =
    openengine_cluster_server::graph_verifier::FULL_V1_MAX_NODE_EXECUTIONS
        * openengine_cluster_server::graph_verifier::FULL_V1_MAX_ATTEMPTS_PER_NODE;

#[async_trait]
impl AuxiliaryRunnerFactory for NativeAuxiliaryRunnerFactory {
    fn fork(&self, admitted: &AdmittedRun) -> Result<Arc<dyn NodeRunner>, NodeRunnerError> {
        let runner: Arc<dyn NodeRunner> = Arc::new(NativeNodeRunner {
            mcp: None,
            file_roots: self.file_roots.clone(),
            agent_context: self.agent_context.clone(),
            driver: self.driver.clone(),
            sessions: self.sessions.isolated(),
            capacity: self.capacity.clone(),
            auxiliary: true,
            subscription_wait: false,
            auxiliary_stop: watch::channel(false).0,
            roles: NodeRolePlan::from_admitted(admitted)?,
            activity: ActivityRegistry::default(),
        });
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.closed {
            return Err(NodeRunnerError::RunClosed);
        }
        state.runners.push(runner.clone());
        Ok(runner)
    }

    async fn close_run(&self, run_id: &RunId) {
        let runners = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.closed = true;
            state.runners.clone()
        };
        for runner in runners {
            runner.close_run(run_id).await;
        }
    }
}

#[derive(Clone)]
pub struct NativeNodeRunner {
    mcp: Option<Arc<crate::harnesses::mcp::Inventory>>,
    file_roots: watch::Sender<Vec<std::path::PathBuf>>,
    agent_context: Option<Arc<dyn AgentContextProvider>>,
    driver: Arc<dyn NodeDriver>,
    sessions: SessionPool,
    roles: NodeRolePlan,
    capacity: Arc<tokio::sync::Semaphore>,
    auxiliary: bool,
    subscription_wait: bool,
    auxiliary_stop: watch::Sender<bool>,
    activity: ActivityRegistry,
}

impl NativeNodeRunner {
    pub(crate) fn with_mcp(mut self, inventory: crate::harnesses::mcp::Inventory) -> Self {
        self.mcp = Some(Arc::new(inventory));
        self
    }

    pub(crate) fn with_subscription_wait(mut self, enabled: bool) -> Self {
        self.subscription_wait = enabled;
        self
    }

    #[must_use]
    pub fn with_file_inputs(mut self, roots: Vec<std::path::PathBuf>) -> Self {
        self.file_roots = watch::Sender::new(roots);
        self
    }

    #[must_use]
    pub fn with_agent_context(mut self, context: Option<Arc<dyn AgentContextProvider>>) -> Self {
        self.agent_context = context;
        self
    }

    #[must_use]
    pub fn auxiliary_factory(&self) -> Arc<dyn AuxiliaryRunnerFactory> {
        Arc::new(NativeAuxiliaryRunnerFactory {
            file_roots: self.file_roots.clone(),
            agent_context: self.agent_context.clone(),
            driver: self.driver.clone(),
            sessions: self.sessions.clone(),
            capacity: self.capacity.clone(),
            state: std::sync::Mutex::default(),
        })
    }
    pub fn new(
        admitted: &AdmittedRun,
        driver: Arc<dyn NodeDriver>,
        sessions: Arc<dyn SessionFactory>,
    ) -> Result<Self, NodeRunnerError> {
        Self::from_sessions(
            admitted,
            driver,
            SessionPool::new(sessions, admitted.runtime.workspace_checkpoints),
        )
    }

    /// Builds an owner-scoped runner whose sessions survive serialized runs.
    pub(crate) fn new_owner_scoped(
        admitted: &AdmittedRun,
        driver: Arc<dyn NodeDriver>,
        sessions: Arc<dyn SessionFactory>,
    ) -> Result<Self, NodeRunnerError> {
        Self::from_sessions(admitted, driver, SessionPool::new_owner_scoped(sessions))
    }

    fn from_sessions(
        admitted: &AdmittedRun,
        driver: Arc<dyn NodeDriver>,
        sessions: SessionPool,
    ) -> Result<Self, NodeRunnerError> {
        Ok(Self {
            file_roots: watch::Sender::new(Vec::new()),
            agent_context: None,
            mcp: None,
            driver,
            sessions,
            roles: NodeRolePlan::from_admitted(admitted)?,
            capacity: Arc::new(tokio::sync::Semaphore::new(
                admitted.runtime.effective_max_concurrency() as usize,
            )),
            auxiliary: false,
            subscription_wait: true,
            auxiliary_stop: watch::channel(false).0,
            activity: ActivityRegistry::default(),
        })
    }

    /// Permanently closes this runner and every provider session owned by it.
    pub(crate) async fn close_session(&self) {
        let targets = self.activity.begin_close_all().await;
        for target in &targets {
            if let Some(binding) = &target.binding {
                self.sessions.close_bound(binding.clone(), true).await;
            }
        }
        self.sessions.close_all().await;
        wait_for_activity(targets).await;
    }
}

#[async_trait]
impl NodeRunner for NativeNodeRunner {
    fn replace_file_inputs(&self, roots: Vec<std::path::PathBuf>) {
        self.file_roots.send_replace(roots);
    }

    fn file_inputs(&self) -> Vec<std::path::PathBuf> {
        self.file_roots.borrow().clone()
    }

    fn delivery_hooks(&self) -> Option<Arc<crate::active_memory::hooks::ActiveMemoryHooks>> {
        self.driver.delivery_hooks()
    }

    async fn capture_conversations(&self, run_id: &RunId) -> conversations::ConversationCapture {
        self.capture_conversations_until_stopped(
            run_id,
            DriverCancellation::new(watch::channel(false).1),
        )
        .await
    }

    async fn capture_conversations_until_stopped(
        &self,
        run_id: &RunId,
        cancellation: DriverCancellation,
    ) -> conversations::ConversationCapture {
        let operation = conversations::ConversationIo::default().with_request(cancellation);
        if !self.activity.capture(run_id, &operation).await {
            return conversations::ConversationCapture::default();
        }
        let receipts = self
            .driver
            .delivery_hooks()
            .map(|hooks| hooks.capture_steers())
            .unwrap_or_default();
        self.sessions
            .capture_conversations(run_id, operation, receipts)
            .await
    }

    async fn restore_conversations(
        &self,
        history: &[crate::full_v1_reducer::DurableExecution],
        files: Option<conversations::ConversationFiles>,
    ) {
        let receipts = self
            .sessions
            .restore_conversations(&self.roles, history, files)
            .await;
        if let Some(hooks) = self.driver.delivery_hooks() {
            for (instance, receipts) in receipts {
                hooks.restore_steers(instance.get(), receipts);
            }
        }
    }

    async fn start(&self, request: NodeRunRequest) -> Result<NodeHandle, NodeRunnerError> {
        let plan = self.roles.resolve(&request.invocation)?;
        let mut request = request;
        if let Some(inventory) = &self.mcp {
            request.environment.mcp = inventory.select(
                &request.invocation.reference.node,
                request.invocation.binding.mcp(),
            )?;
        } else if self.auxiliary && !request.invocation.binding.mcp().is_empty() {
            return Err(NodeRunnerError::InvalidRole);
        }
        let permit = if self.auxiliary {
            let mut stop = self.auxiliary_stop.subscribe();
            tokio::select! {
                biased;
                _ = wait_for_cancellation(&mut stop) => return Err(NodeRunnerError::RunClosed),
                permit = self.capacity.clone().acquire_owned() => permit.map_err(|_| NodeRunnerError::CleanupUnconfirmed)?,
            }
        } else {
            self.capacity
                .clone()
                .try_acquire_owned()
                .map_err(|error| match error {
                    tokio::sync::TryAcquireError::Closed => NodeRunnerError::CleanupUnconfirmed,
                    tokio::sync::TryAcquireError::NoPermits => NodeRunnerError::ExecutionActive,
                })?
        };
        let reference = request.invocation.reference.clone();
        let (cancel_sender, cancel_receiver) = watch::channel(false);
        let (output_sender, _) = broadcast::channel(LIVE_OUTPUT_CAPACITY);
        let (durable_output_sender, durable_output) = durable_event_channel();
        let (completion_sender, completion_receiver) = oneshot::channel();
        let activity = self
            .activity
            .register(&reference, cancel_sender.clone())
            .await?;
        let runtime = RunnerTaskRuntime {
            delivery_forge: if plan.role == NodeRole::GitDelivery
                && request.invocation.worker.as_str()
                    != crate::native_v2_contract::GIT_DELIVERY_PUSH_WORKER_REF
            {
                self.roles.delivery_forge.clone()
            } else {
                None
            },
            file_roots: self.file_roots.borrow().clone(),
            agent_context: self.agent_context.clone(),
            driver: self.driver.clone(),
            sessions: self.sessions.clone(),
        };
        let task_output = output_sender.clone();
        let auxiliary = self.auxiliary;
        let subscription_wait = self.subscription_wait;

        let capacity = self.capacity.clone();
        tokio::spawn(async move {
            let task = RunnerTask {
                software_worker: plan.software_worker,
                request,
                role: plan.role,
                response: plan.response,
                owner_slot: plan.provider_session_slot,
                auxiliary,
                subscription_wait,
                cancellation: cancel_receiver,
                output: task_output,
                durable_output: durable_output_sender,
                activity: &activity,
            };
            let result = execute(runtime, task).await;
            if matches!(result, Err(NodeRunnerError::CleanupUnconfirmed)) {
                capacity.close();
                permit.forget();
            } else {
                drop(permit);
            }
            activity.finish().await;
            let _ = completion_sender.send(result);
        });

        Ok(NodeHandle {
            reference,
            cancel: cancel_sender,
            output: Some(output_sender),
            initial_output: Some(durable_output),
            completion: Some(completion_receiver),
            cancel_on_drop: true,
        })
    }

    async fn close_run(&self, run_id: &RunId) {
        if self.auxiliary {
            self.auxiliary_stop.send_replace(true);
        }
        let targets = self.activity.begin_close(run_id).await;
        for target in &targets {
            if let Some(binding) = &target.binding {
                self.sessions.close_bound(binding.clone(), false).await;
            }
        }
        self.sessions.close_run(run_id).await;
        wait_for_activity(targets).await;
        self.driver.close_run(run_id).await;
    }
}

struct RunnerTaskRuntime {
    delivery_forge: Option<Arc<openengine_cluster_protocol::SourceForgeIdentity>>,
    file_roots: Vec<std::path::PathBuf>,
    agent_context: Option<Arc<dyn AgentContextProvider>>,
    driver: Arc<dyn NodeDriver>,
    sessions: SessionPool,
}

struct RunnerTask<'a> {
    software_worker: bool,
    request: NodeRunRequest,
    role: NodeRole,
    response: NodeResponseContract,
    owner_slot: u64,
    auxiliary: bool,
    subscription_wait: bool,
    cancellation: watch::Receiver<bool>,
    output: broadcast::Sender<LiveOutput>,
    durable_output: DurableEventSender,
    activity: &'a ActivityToken,
}

async fn execute(
    runtime: RunnerTaskRuntime,
    mut task: RunnerTask<'_>,
) -> Result<NodeCompletion, NodeRunnerError> {
    let lease = match runtime
        .sessions
        .checkout(
            SessionCheckout {
                invocation: &task.request.invocation,
                environment: &task.request.environment,
                owner_slot: task.owner_slot,
            },
            &mut task.cancellation,
        )
        .await
    {
        Ok(lease) => lease,
        Err(error) => return Err(error),
    };
    if task.activity.bind_session(lease.binding()).await.is_err() {
        lease.finish(false).await;
        return Err(NodeRunnerError::Cancelled);
    }
    let response = task.response;
    let host_context = if matches!(
        &task.request.invocation.binding,
        NodeRuntimeBinding::Agent { .. }
    ) {
        runtime
            .agent_context
            .as_ref()
            .map(|provider| provider.context())
    } else {
        None
    };
    let driver_invocation = DriverInvocation {
        dispatch: task.request.dispatch,
        host_context,
        file_roots: runtime.file_roots,
        node: task.request.invocation.clone(),
        role: task.role,
        response: response.clone(),
        environment: task.request.environment,
        session: lease.session.inner(),
        provider_session_slot: lease.session.process_slot.slot,
        provider_home_slot: lease.session.process_slot.home,
        auxiliary: task.auxiliary,
    };
    let control = DriverControl {
        software_worker: task.software_worker,
        recovery: retry::Recovery::new(RetrySettings::from_env(task.subscription_wait)),
        delivery_forge: runtime.delivery_forge,
        token_usage_observation: Default::default(),
        conversation_checkpoints: runtime.sessions.prepares_conversations(),
        restored_conversation: Arc::default(),
        delivery_publication: Arc::new(Mutex::new(DeliveryPublication {
            generation: task
                .request
                .delivery_state
                .as_ref()
                .map_or(0, |state| state.generation.get()),
            acknowledged: task
                .request
                .delivery_state
                .as_ref()
                .map(|state| state.state.clone()),
        })),
        delivery_state: task.request.delivery_state,
        cancellation: task.cancellation.clone(),
        live_output: task.output,
        durable_output: task.durable_output,
    };
    if let Some(reason) = runtime
        .sessions
        .restore_session(&driver_invocation.node, &lease.session)
        .await
    {
        if let Err(error) = control
            .emit(LiveOutput::new(
                LiveOutputStream::System,
                format!(
                    "node {} starts a new conversation: {reason}",
                    driver_invocation.node.reference.node.as_str()
                ),
            )?)
            .await
        {
            lease.finish(false).await;
            return Err(error);
        }
    }
    let driver_result = if matches!(
        driver_invocation.node.binding,
        NodeRuntimeBinding::Agent { .. }
    ) {
        retry::run_agent(runtime.driver.as_ref(), driver_invocation, control).await
    } else {
        runtime.driver.run(driver_invocation, control).await
    };
    match driver_result {
        Ok(outcome) => {
            if response.validate_outcome(&outcome).is_err() {
                lease.finish(false).await;
                return Err(NodeRunnerError::Driver);
            }
            lease.finish(true).await;
            Ok(NodeCompletion {
                reference: task.request.invocation.reference,
                outcome,
            })
        }
        Err(error) => {
            if error == NodeRunnerError::CleanupUnconfirmed {
                lease.session.process_slot.quarantine();
            }
            lease.finish(false).await;
            Err(error)
        }
    }
}

async fn wait_for_activity(targets: Vec<ActivityCloseTarget>) {
    for target in targets {
        let mut completion = target.done;
        while !*completion.borrow_and_update() {
            if completion.changed().await.is_err() {
                break;
            }
        }
    }
}

async fn wait_for_cancellation(receiver: &mut watch::Receiver<bool>) {
    while !*receiver.borrow_and_update() {
        if receiver.changed().await.is_err() {
            return;
        }
    }
}

fn session_scope(binding: &NodeRuntimeBinding) -> Result<SessionScope, NodeRunnerError> {
    match binding {
        NodeRuntimeBinding::Agent { session_scope, .. } => Ok(*session_scope),
        NodeRuntimeBinding::Request {}
        | NodeRuntimeBinding::Script { .. }
        | NodeRuntimeBinding::Decision { .. }
        | NodeRuntimeBinding::GitDelivery { .. }
        | NodeRuntimeBinding::IssueDelivery { .. }
        | NodeRuntimeBinding::CommentDelivery { .. } => Ok(SessionScope::Execution),
    }
}

mod process_slots;
use process_slots::{ProcessSlot, ProcessSlots};
pub(crate) use process_slots::MAX_PROCESS_SLOTS;
mod state;
use state::*;
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
#[path = "native_v2_runner/tests.rs"]
mod tests;

pub(crate) use output::current_timestamp;
