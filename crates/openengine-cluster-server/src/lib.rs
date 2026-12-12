//! Backend-neutral Cluster Protocol dispatcher and transport-neutral connection core.

pub mod admission;
pub mod agent_attach;
pub mod graph_verifier;
pub mod identity;
pub mod lifecycle;
pub mod logs;
pub mod method_registry;
pub mod native_v2;
pub mod stdio;
pub mod watch;
pub mod websocket;
pub mod worker_registry;

mod connection;
mod dispatch;
mod subscription_stream;
mod wire;
#[cfg(test)]
mod test_support {
    pub async fn initialize<B: super::ClusterBackend>(dispatcher: &super::Dispatcher<B>) {
        let response = dispatcher.dispatch_decoded(
            openengine_cluster_protocol::RequestId::Integer(-1), "initialize",
            serde_json::json!({"protocolVersion":openengine_cluster_protocol::PROTOCOL_VERSION}),
        ).await;
        let value: serde_json::Value = serde_json::from_str(&response).unwrap();
        assert!(value.get("error").is_none(), "{response}");
    }
}
pub(crate) use wire::{serialize_backend_error, serialize_error, serialize_success};

// A node-sized answer plus the existing request budget for fresh credentials and JSON-RPC framing.
const MAX_INCOMING_FRAME_BYTES: usize = 2 * 1024 * 1024;

use std::sync::Arc;

use async_trait::async_trait;
use openengine_cluster_protocol::{
    AgentAttachParams, AgentAttachResult, ApplyParams, ApplyResult, DeleteParams, DeleteResult,
    GetParams, GetResult, InitializeParams, InitializeResult, LogsParams, LogsResult, PlanParams,
    PlanResult, INVALID_PHASE, ResubmitParams, ResubmitResult, RetryParams, RetryResult,
    RunAttachParams, RunAttachResult, RunForceParams, RunForceResult, RunListParams, RunListResult,
    RunLogsParams, RunLogsResult, RunStatusParams, RunStatusResult, RunSubmitParams,
    RunSubmitResult, RunWatchParams, RunWatchResult, StopParams, StopResult, UpdateParams,
    UpdateResult, WatchParams, WatchResult,
};
use serde_json::Value;
use thiserror::Error;

use crate::agent_attach::{AgentAttachEventStream, AgentAttachHandle};
use crate::logs::{LogEventStream, LogsHandle};
use crate::native_v2::{RunAttachEventStream, RunLogEventStream, RunWatchEventStream};
use crate::watch::{WatchEventStream, WatchHandle};
use crate::identity::ConnectionIdentity;

/// Stable domain code emitted when bounded connection admission has no task slot available.
pub const SERVER_BUSY: &str = "SERVER_BUSY";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConnectionContext {
    identity: ConnectionIdentity,
    pub cancellation: admission::CancellationSignal,
}

impl ConnectionContext {
    #[must_use]
    pub fn new(identity: ConnectionIdentity, cancellation: admission::CancellationSignal) -> Self {
        Self {
            identity,
            cancellation,
        }
    }

    #[must_use]
    pub fn identity(&self) -> &ConnectionIdentity {
        &self.identity
    }
}

impl Default for ConnectionContext {
    fn default() -> Self {
        Self::new(
            ConnectionIdentity::local_default(),
            admission::CancellationSignal::default(),
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BackendErrorKind {
    Internal,
    InvalidParams,
    Application,
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
#[error("{message}")]
pub struct BackendError {
    pub kind: BackendErrorKind,
    pub code: String,
    pub message: String,
    pub details: Option<Value>,
}

impl BackendError {
    #[must_use]
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            kind: BackendErrorKind::Internal,
            code: code.into(),
            message: message.into(),
            details: None,
        }
    }

    #[must_use]
    pub fn invalid_params(
        code: impl Into<String>,
        message: impl Into<String>,
        details: Option<Value>,
    ) -> Self {
        Self {
            kind: BackendErrorKind::InvalidParams,
            code: code.into(),
            message: message.into(),
            details,
        }
    }

    #[must_use]
    pub fn application(
        code: impl Into<String>,
        message: impl Into<String>,
        details: Option<Value>,
    ) -> Self {
        Self {
            kind: BackendErrorKind::Application,
            code: code.into(),
            message: message.into(),
            details,
        }
    }
}

#[async_trait]
pub trait ClusterBackend: Send + Sync + 'static {
    async fn initialize(
        &self,
        context: &ConnectionContext,
        params: InitializeParams,
    ) -> Result<InitializeResult, BackendError>;

    async fn plan(
        &self,
        _context: &ConnectionContext,
        _params: PlanParams,
    ) -> Result<PlanResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not admit graphs",
            None,
        ))
    }

    async fn apply(
        &self,
        _context: &ConnectionContext,
        _params: ApplyParams,
    ) -> Result<ApplyResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not admit graphs",
            None,
        ))
    }

    async fn get(
        &self,
        context: &ConnectionContext,
        params: GetParams,
    ) -> Result<GetResult, BackendError>;

    async fn update(
        &self,
        _context: &ConnectionContext,
        _params: UpdateParams,
    ) -> Result<UpdateResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support lifecycle updates",
            None,
        ))
    }

    async fn stop(
        &self,
        _context: &ConnectionContext,
        _params: StopParams,
    ) -> Result<StopResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support lifecycle stop",
            None,
        ))
    }

    async fn retry(
        &self,
        _context: &ConnectionContext,
        _params: RetryParams,
    ) -> Result<RetryResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support lifecycle retry",
            None,
        ))
    }

    async fn resubmit(
        &self,
        _context: &ConnectionContext,
        _params: ResubmitParams,
    ) -> Result<ResubmitResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support lifecycle resubmit",
            None,
        ))
    }

    async fn delete(
        &self,
        _context: &ConnectionContext,
        _params: DeleteParams,
    ) -> Result<DeleteResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support lifecycle delete",
            None,
        ))
    }

    async fn watch(
        &self,
        _context: &ConnectionContext,
        _params: WatchParams,
        _queue_capacity: usize,
    ) -> Result<(WatchResult, WatchEventStream, WatchHandle), BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support watch",
            None,
        ))
    }

    async fn logs(
        &self,
        _context: &ConnectionContext,
        _params: LogsParams,
        _queue_capacity: usize,
    ) -> Result<(LogsResult, LogEventStream, LogsHandle), BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support logs",
            None,
        ))
    }

    async fn agent_attach(
        &self,
        _context: &ConnectionContext,
        _params: AgentAttachParams,
        _queue_capacity: usize,
    ) -> Result<(AgentAttachResult, AgentAttachEventStream, AgentAttachHandle), BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support agent attach",
            None,
        ))
    }

    async fn run_submit(
        &self,
        _context: &ConnectionContext,
        _params: RunSubmitParams,
    ) -> Result<RunSubmitResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support native-v2 submission",
            None,
        ))
    }

    async fn run_list(
        &self,
        _context: &ConnectionContext,
        _params: RunListParams,
    ) -> Result<RunListResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support native-v2 run inventory",
            None,
        ))
    }

    async fn run_status(
        &self,
        _context: &ConnectionContext,
        _params: RunStatusParams,
    ) -> Result<RunStatusResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support native-v2 run status",
            None,
        ))
    }

    async fn run_watch(
        &self,
        _context: &ConnectionContext,
        _params: RunWatchParams,
    ) -> Result<(RunWatchResult, RunWatchEventStream), BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support native-v2 run watch",
            None,
        ))
    }

    async fn run_logs(
        &self,
        _context: &ConnectionContext,
        _params: RunLogsParams,
    ) -> Result<(RunLogsResult, RunLogEventStream), BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support native-v2 run logs",
            None,
        ))
    }

    async fn run_attach(
        &self,
        _context: &ConnectionContext,
        _params: RunAttachParams,
    ) -> Result<(RunAttachResult, RunAttachEventStream), BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support native-v2 read-only attach",
            None,
        ))
    }

    async fn run_force(
        &self,
        _context: &ConnectionContext,
        _params: RunForceParams,
    ) -> Result<RunForceResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support native-v2 force stop",
            None,
        ))
    }

    async fn run_steer(
        &self,
        _context: &ConnectionContext,
        _params: openengine_cluster_protocol::RunSteerParams,
    ) -> Result<openengine_cluster_protocol::RunSteerResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support steering",
            None,
        ))
    }

    async fn run_suspend(
        &self,
        _context: &ConnectionContext,
        _params: openengine_cluster_protocol::RunSuspendParams,
    ) -> Result<openengine_cluster_protocol::RunSuspendResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support suspend",
            None,
        ))
    }

    async fn run_vectors(
        &self,
        _context: &ConnectionContext,
        _params: openengine_cluster_protocol::RunVectorsParams,
    ) -> Result<openengine_cluster_protocol::RunVectorsResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support vectors",
            None,
        ))
    }

    async fn inbox_show(
        &self,
        _context: &ConnectionContext,
        _params: openengine_cluster_protocol::InboxShowParams,
    ) -> Result<openengine_cluster_protocol::InboxShowResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support vectors",
            None,
        ))
    }

    async fn inbox_list(
        &self,
        _context: &ConnectionContext,
        _params: openengine_cluster_protocol::InboxListParams,
    ) -> Result<openengine_cluster_protocol::InboxListResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support vectors",
            None,
        ))
    }

    async fn run_vector(
        &self,
        _context: &ConnectionContext,
        _params: openengine_cluster_protocol::RunVectorParams,
    ) -> Result<openengine_cluster_protocol::RunVectorResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support vector",
            None,
        ))
    }

    async fn run_checkpoints(
        &self,
        _context: &ConnectionContext,
        _params: openengine_cluster_protocol::RunCheckpointsParams,
    ) -> Result<openengine_cluster_protocol::RunCheckpointsResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support native-v2 workspace checkpoints",
            None,
        ))
    }

    async fn run_resume_requirements(
        &self,
        _context: &ConnectionContext,
        _params: openengine_cluster_protocol::RunResumeRequirementsParams,
    ) -> Result<openengine_cluster_protocol::RunResumeRequirementsResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support runtime replacement",
            None,
        ))
    }

    async fn run_resume(
        &self,
        _context: &ConnectionContext,
        _params: openengine_cluster_protocol::RunResumeParams,
    ) -> Result<openengine_cluster_protocol::RunResumeResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support native-v2 workspace recovery",
            None,
        ))
    }

    async fn run_discard_workspace(
        &self,
        _context: &ConnectionContext,
        _params: openengine_cluster_protocol::RunDiscardWorkspaceParams,
    ) -> Result<openengine_cluster_protocol::RunDiscardWorkspaceResult, BackendError> {
        Err(BackendError::application(
            INVALID_PHASE,
            "Backend does not support native-v2 workspace recovery",
            None,
        ))
    }
}

pub struct Dispatcher<B> {
    initialized: Arc<std::sync::atomic::AtomicBool>,
    backend: Arc<B>,
    context: ConnectionContext,
}

impl<B> Clone for Dispatcher<B> {
    fn clone(&self) -> Self {
        Self {
            backend: Arc::clone(&self.backend),
            context: self.context.clone(),
            initialized: Arc::clone(&self.initialized),
        }
    }
}
