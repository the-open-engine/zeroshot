//! Private controller-to-capsule node execution boundary for native v2.
//!
//! The public OECP protocol remains run-oriented. This transport-neutral seam is deliberately
//! private to the allocated capsule: one start produces a safe output stream and exactly one
//! normalized terminal event. A broken stream is terminal and is never retried or replaced.

use std::fs;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use openengine_cluster_protocol::{FailureDiagnosticKind, RunId, UnixTimestampMillis};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, mpsc, oneshot, watch};

use crate::execution::process::{
    CONTAINED_PROCESS_CLEANUP_BUDGET, HostedProcessPool, HostedProcessScope,
};
use crate::native_v2_contract::{ExecutionRef, NodeCompletion, TokenUsageDelta};
use crate::native_v2_runner::{
    DURABLE_OUTPUT_CAPACITY, DurableNodeEvent, LiveOutput, LiveOutputStream, NodeHandle,
    NodeRunRequest, NodeRunner, NodeRunnerError, RemoteNodeHandleBridge, remote_node_handle,
};

const CONTROL_RPC_TIMEOUT: Duration = Duration::from_secs(5);
const CLOSE_RPC_TRANSPORT_MARGIN: Duration = Duration::from_secs(60);
const CLOSE_RPC_TIMEOUT: Duration =
    CONTAINED_PROCESS_CLEANUP_BUDGET.saturating_add(CLOSE_RPC_TRANSPORT_MARGIN);

async fn wait_for_signal(signal: &mut watch::Receiver<bool>) {
    while !*signal.borrow_and_update() {
        if signal.changed().await.is_err() {
            return;
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CapsuleOutputStream {
    ProviderRetry(Option<openengine_cluster_protocol::UnixTimestampMillis>),
    Output,
    Error,
    System,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CapsuleOutput {
    pub stream: CapsuleOutputStream,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic: Option<FailureDiagnosticKind>,
}

impl CapsuleOutput {
    fn into_live(self) -> Result<LiveOutput, NodeRunnerError> {
        let stream = match self.stream {
            CapsuleOutputStream::Output => LiveOutputStream::Output,
            CapsuleOutputStream::Error => LiveOutputStream::Error,
            CapsuleOutputStream::System => LiveOutputStream::System,
            CapsuleOutputStream::ProviderRetry(at) => LiveOutputStream::ProviderRetry(at),
        };
        if self.diagnostic.is_some_and(|kind| match kind {
            FailureDiagnosticKind::Verifier => stream != LiveOutputStream::System,
            FailureDiagnosticKind::Failure | FailureDiagnosticKind::Incomplete => {
                stream != LiveOutputStream::Error
            }
        }) {
            return Err(NodeRunnerError::UnsafeOutput);
        }
        let mut output = LiveOutput::new(stream, self.text)?;
        output.diagnostic = self.diagnostic;
        Ok(output)
    }
}

impl From<LiveOutput> for CapsuleOutput {
    fn from(value: LiveOutput) -> Self {
        let stream = match value.stream {
            LiveOutputStream::Output => CapsuleOutputStream::Output,
            LiveOutputStream::Error => CapsuleOutputStream::Error,
            LiveOutputStream::System => CapsuleOutputStream::System,
            LiveOutputStream::ProviderRetry(at) => CapsuleOutputStream::ProviderRetry(at),
        };
        Self {
            stream,
            text: value.text,
            diagnostic: value.diagnostic,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CapsuleNodeFailure {
    CleanupUnconfirmed,
    Cancelled,
    SessionLost,
    RunClosed,
    ExecutionActive,
    ExecutionFailed,
    AuthenticationRequired,
    ModelUnavailable,
    QuotaExhausted,
    ProviderRejected,
}

impl CapsuleNodeFailure {
    fn from_runner(error: &NodeRunnerError) -> Self {
        match error {
            NodeRunnerError::AuthenticationRequired(_) => Self::AuthenticationRequired,
            NodeRunnerError::ModelUnavailable(_) => Self::ModelUnavailable,
            NodeRunnerError::ProviderFailure(..) => Self::ProviderRejected,
            NodeRunnerError::QuotaExhausted(_) => Self::QuotaExhausted,
            NodeRunnerError::CleanupUnconfirmed => Self::CleanupUnconfirmed,
            NodeRunnerError::Cancelled => Self::Cancelled,
            NodeRunnerError::SessionLost => Self::SessionLost,
            NodeRunnerError::RunClosed => Self::RunClosed,
            NodeRunnerError::ExecutionActive => Self::ExecutionActive,
            NodeRunnerError::Driver | NodeRunnerError::DriverDetail(_) => Self::ExecutionFailed,
            _ => Self::ExecutionFailed,
        }
    }

    fn into_runner(self) -> NodeRunnerError {
        match self {
            Self::CleanupUnconfirmed => NodeRunnerError::CleanupUnconfirmed,
            Self::Cancelled => NodeRunnerError::Cancelled,
            Self::SessionLost => NodeRunnerError::SessionLost,
            Self::RunClosed => NodeRunnerError::RunClosed,
            Self::ExecutionActive => NodeRunnerError::ExecutionActive,
            Self::ExecutionFailed => NodeRunnerError::Driver,
            Self::AuthenticationRequired => NodeRunnerError::AuthenticationRequired(
                "remote provider rejected authentication; see node diagnostics".to_owned(),
            ),
            Self::ModelUnavailable => NodeRunnerError::ModelUnavailable(
                "remote provider rejected the model; see node diagnostics".to_owned(),
            ),
            Self::ProviderRejected => NodeRunnerError::provider_stopped("remote provider retry stopped. See node diagnostics for the cause"),
            Self::QuotaExhausted => NodeRunnerError::QuotaExhausted(
                "remote provider usage exhausted; see node diagnostics for reset and resume guidance"
                    .to_owned(),
            ),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub enum CapsuleNodeEvent {
    DeliveryProgress {
        status: Box<openengine_cluster_protocol::DeliveryStatus>,
    },
    DeliveryState {
        state: crate::native_v2_contract::DeliveryCheckpoint,
    },
    Output {
        output: CapsuleOutput,
        timestamp: UnixTimestampMillis,
    },
    TokenUsage {
        usage: Option<TokenUsageDelta>,
    },
    Completed {
        completion: NodeCompletion,
    },
    Failed {
        failure: CapsuleNodeFailure,
    },
}

pub struct CapsuleExecutionStream {
    events: mpsc::Receiver<CapsuleNodeEvent>,
    terminal: Option<oneshot::Receiver<Vec<CapsuleNodeEvent>>>,
    terminal_events: std::vec::IntoIter<CapsuleNodeEvent>,
}

impl CapsuleExecutionStream {
    #[must_use]
    pub fn from_receiver(events: mpsc::Receiver<CapsuleNodeEvent>) -> Self {
        Self {
            events,
            terminal: None,
            terminal_events: Vec::new().into_iter(),
        }
    }

    fn from_bounded_receiver(
        events: mpsc::Receiver<CapsuleNodeEvent>,
        terminal: oneshot::Receiver<Vec<CapsuleNodeEvent>>,
    ) -> Self {
        Self {
            events,
            terminal: Some(terminal),
            terminal_events: Vec::new().into_iter(),
        }
    }

    pub async fn recv(&mut self) -> Option<CapsuleNodeEvent> {
        if let Some(event) = self.terminal_events.next() {
            return Some(event);
        }
        let event = self.events.recv().await;
        if event.is_some() {
            return event;
        }
        let terminal = self.terminal.as_mut()?.await.ok()?;
        self.terminal = None;
        self.terminal_events = terminal.into_iter();
        self.terminal_events.next()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum CapsuleConnectionError {
    #[error("the capsule connection was lost")]
    Lost,
    #[error("the capsule rejected node execution")]
    Rejected(CapsuleNodeFailure),
}

#[async_trait]
pub trait CapsuleNodeChannel: Send + Sync {
    fn replace_file_inputs(&self, _roots: Vec<std::path::PathBuf>) {}

    fn file_inputs(&self) -> Vec<std::path::PathBuf> {
        Vec::new()
    }

    fn delivery_hooks(&self) -> Option<Arc<crate::active_memory::hooks::ActiveMemoryHooks>> {
        None
    }

    async fn capture_conversations(
        &self,
        _run_id: &RunId,
    ) -> crate::native_v2_runner::conversations::ConversationCapture {
        crate::native_v2_runner::conversations::ConversationCapture::default()
    }
    /// Capture observes a controller stop and drains blocking copies before releasing sessions.
    /// Existing embedders retain their previous optional capture implementation.
    async fn capture_conversations_until_stopped(
        &self,
        run_id: &RunId,
        _cancellation: crate::execution::driver::DriverCancellation,
    ) -> crate::native_v2_runner::conversations::ConversationCapture {
        self.capture_conversations(run_id).await
    }

    async fn restore_conversations(
        &self,
        _history: &[crate::full_v1_reducer::DurableExecution],
        _files: Option<crate::native_v2_runner::conversations::ConversationFiles>,
    ) {
    }

    /// Reserves execution and returns its stream before starting provider work.
    /// Dropping a pending start must leave no work or reservation behind. Once returned,
    /// the stream carries startup failures and terminal metadata through cancellation.
    async fn start(
        &self,
        request: NodeRunRequest,
    ) -> Result<CapsuleExecutionStream, CapsuleConnectionError>;

    /// Confirms that the host durably stored a delivered receipt generation. Capsule-side
    /// delivery must not resolve a conversation before this acknowledgement returns.
    async fn acknowledge_delivery_state(
        &self,
        _reference: &ExecutionRef,
        _generation: u64,
    ) -> Result<(), CapsuleConnectionError> {
        Err(CapsuleConnectionError::Rejected(
            CapsuleNodeFailure::ExecutionFailed,
        ))
    }

    async fn cancel(&self, reference: &ExecutionRef) -> Result<(), CapsuleConnectionError>;

    /// Closes the run and returns only after capsule-side node cleanup has completed.
    async fn close_run(&self, run_id: &RunId) -> Result<(), CapsuleConnectionError>;

    fn connection_loss(&self) -> watch::Receiver<bool>;
}

mod endpoint;
pub(crate) mod foundry;
pub(crate) mod gateway;
pub(crate) mod process_environment;
pub(crate) mod provider_json_lines;
pub(crate) mod provider_process;
pub use process_environment::{HarnessProcessEnvironment, ProcessEnvironmentError};
mod remote;

pub use endpoint::NativeCapsuleNodeEndpoint;
pub use remote::RemoteCapsuleNodeRunner;

pub struct CapsuleFilesystemSpec<'a> {
    pub workspace: &'a Path,
    pub runtime_home: &'a Path,
    pub process_pool: HostedProcessPool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CapsuleFilesystem {
    pub workspace: PathBuf,
    pub runtime_home: PathBuf,
}

/// Establishes the capsule's role-aware Linux filesystem boundary.
///
/// All agents share the run's workspace owner identity and candidate. The runtime root remains
/// root-owned and non-writable; provider-specific private homes are created beneath it by
/// [`HostedProcessPool`] identities.
pub fn prepare_capsule_filesystem(
    specification: CapsuleFilesystemSpec<'_>,
) -> Result<CapsuleFilesystem, CapsuleFilesystemError> {
    if specification.workspace == specification.runtime_home {
        return Err(CapsuleFilesystemError::InvalidLayout);
    }
    prepare_directory(specification.workspace)?;
    prepare_directory(specification.runtime_home)?;
    let workspace =
        fs::canonicalize(specification.workspace).map_err(CapsuleFilesystemError::Prepare)?;
    let runtime_home =
        fs::canonicalize(specification.runtime_home).map_err(CapsuleFilesystemError::Prepare)?;
    if paths_overlap(&workspace, &runtime_home) {
        return Err(CapsuleFilesystemError::InvalidLayout);
    }
    let writer = specification
        .process_pool
        .identity(HostedProcessScope::Writer)
        .map_err(|_| CapsuleFilesystemError::InvalidIdentity)?;
    set_directory_boundary(&workspace, 0o700, writer.uid(), writer.gid())?;
    set_directory_boundary(&runtime_home, 0o711, 0, 0)?;
    Ok(CapsuleFilesystem {
        workspace,
        runtime_home,
    })
}

fn paths_overlap(left: &Path, right: &Path) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

#[derive(Debug, thiserror::Error)]
pub enum CapsuleFilesystemError {
    #[error("capsule filesystem paths must be disjoint directories")]
    InvalidLayout,
    #[error("capsule process identities are invalid")]
    InvalidIdentity,
    #[error("capsule filesystem boundary could not be prepared")]
    Prepare(#[source] io::Error),
    #[error("capsule filesystem preparation requires Linux")]
    Unsupported,
}

fn prepare_directory(path: &Path) -> Result<(), CapsuleFilesystemError> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(CapsuleFilesystemError::Prepare(error)),
    }
    let metadata = fs::symlink_metadata(path).map_err(CapsuleFilesystemError::Prepare)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(CapsuleFilesystemError::InvalidLayout);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn set_directory_boundary(
    path: &Path,
    mode: u32,
    uid: u32,
    gid: u32,
) -> Result<(), CapsuleFilesystemError> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;

    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| CapsuleFilesystemError::InvalidLayout)?;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(CapsuleFilesystemError::Prepare)?;
    // SAFETY: `path` is a live NUL-free C string and the IDs come from the validated pool.
    if unsafe { libc::chown(c_path.as_ptr(), uid, gid) } != 0 {
        return Err(CapsuleFilesystemError::Prepare(io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn set_directory_boundary(
    _path: &Path,
    _mode: u32,
    _uid: u32,
    _gid: u32,
) -> Result<(), CapsuleFilesystemError> {
    Err(CapsuleFilesystemError::Unsupported)
}

#[cfg(test)]
#[path = "native_v2_capsule/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "native_v2_capsule/permission_tests.rs"]
mod permission_tests;
