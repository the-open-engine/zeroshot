//! Auth-free, one-run native-v2 controller and deterministic local transport.

pub(crate) mod availability;
mod controller;
mod environment_hooks;
pub(crate) use environment_hooks::{EnvironmentHooks, TEARDOWN_TIMEOUT, has_local_teardown};
mod engine;
mod lease;
pub(crate) mod process;
mod transport;

#[cfg(test)]
mod tests;

use std::fmt;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use openengine_cluster_protocol::{GitTransportCredentials, RunId, RunSubmission};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::native_v2_admission::DeliveryPolicy;
use crate::native_v2_supervisor::RunEnvironment;

pub use controller::PortableRunController;
pub(crate) use controller::WorkspaceIdentity;
pub use engine::{PortableRunEngine, PortableRunEngineBootstrap, PortableRuntime};
pub use lease::{ControllerLease, ControllerLeaseError};
pub(crate) use lease::workspace_lease_path;
pub use process::{load_bootstrap_file, read_ready, wait_ready, write_bootstrap_file};
pub use process::{
    PortableControllerServer, PortableControllerTransport, connect_transport,
    guard_controller_process, record_unloaded_startup_failure, run_controller_process,
    take_startup_failure,
};

#[cfg(test)]
use crate::native_v2_admission::NativeV2Admission;
#[cfg(test)]
use crate::native_v2_runner::NodeRunner;
#[cfg(test)]
use crate::v2_run_ledger::sqlite::SqliteRunLedger;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PortableControllerPaths {
    storage: PathBuf,
}

impl PortableControllerPaths {
    #[must_use]
    pub fn new(storage: impl Into<PathBuf>) -> Self {
        Self {
            storage: storage.into(),
        }
    }

    #[must_use]
    pub fn storage(&self) -> &Path {
        &self.storage
    }

    #[must_use]
    pub fn socket(&self) -> PathBuf {
        #[cfg(unix)]
        {
            let storage = self.storage.components().collect::<PathBuf>();
            let socket = storage.join("controller.sock");
            if socket.as_os_str().as_encoded_bytes().contains(&0)
                || std::os::unix::net::SocketAddr::from_pathname(&socket).is_ok()
            {
                return socket;
            }
            // macOS also has a long default TMPDIR; keep only the endpoint under /tmp.
            use sha2::{Digest, Sha256};
            let digest = Sha256::digest(storage.as_os_str().as_encoded_bytes());
            let user = unsafe { libc::geteuid() };
            PathBuf::from(format!("/tmp/zeroshot-{user}-{digest:x}/socket"))
        }
        #[cfg(windows)]
        {
            use sha2::{Digest, Sha256};
            let digest = Sha256::digest(self.storage.as_os_str().as_encoded_bytes());
            PathBuf::from(format!(r"\\.\pipe\zeroshot-{digest:x}"))
        }
    }

    #[must_use]
    pub fn ready(&self) -> PathBuf {
        self.storage.join("controller.ready.json")
    }

    /// Bounded reason a controller exited before readiness; the waiting CLI consumes it.
    #[must_use]
    pub fn startup_failure(&self) -> PathBuf {
        self.storage.join("controller.startup-failure.txt")
    }

    /// Retained supplemental runtime diagnostic; inspection never consumes it.
    pub(crate) fn runtime_failure(&self) -> PathBuf {
        self.storage.join("controller.failure.txt")
    }

    #[must_use]
    pub fn ledger(&self) -> PathBuf {
        self.storage.join("runs.sqlite3")
    }

    #[must_use]
    pub fn lease(&self) -> PathBuf {
        self.storage.join("controller.lock")
    }

    #[must_use]
    pub(crate) fn acp_turn_lease(&self) -> PathBuf {
        self.storage.join("acp-turn.lock")
    }

    #[must_use]
    pub fn runtime(&self) -> PathBuf {
        self.storage.join("runtime")
    }
}

/// Default bound on controller preparation, including a checkpoint restore, before readiness.
pub const DEFAULT_PREPARATION_TIMEOUT: Duration = Duration::from_secs(600);

/// One controller's remaining preparation budget and cooperative cleanup request.
#[derive(Clone)]
pub(crate) struct RuntimePreparation {
    pub(crate) deadline: tokio::time::Instant,
    pub(crate) stopping: tokio::sync::watch::Receiver<bool>,
}

pub struct PortableControllerBootstrap {
    /// Original submission identity, independent of delivery and private controller IDs.
    pub public_run_id: Option<RunId>,
    pub original_input: Option<serde_json::Value>,
    pub predecessor: Option<RunId>,
    pub request_resolution: Option<openengine_cluster_protocol::RequestResolution>,
    pub delivery_receipt: Option<serde_json::Value>,
    pub checkpoint: Option<crate::native_v2_supervisor::checkpoints::CheckpointRestore>,
    /// Bounds all preparation from controller start, including restoration and version probes.
    pub preparation_timeout: Duration,
    /// Host-owned opt-in threshold; shorter waits remain resident. None has no limit.
    pub wait_in_place_threshold: Option<Duration>,
    pub run_id: RunId,
    pub delivery_run_id: RunId,
    pub adopt_existing_delivery: bool,
    pub submission: RunSubmission,
    pub environment: RunEnvironment,
    pub native_environment: BTreeMap<String, String>,
    pub github_token: Option<String>,
    pub github_token_file: Option<crate::native_v2_delivery::TrustedGitHubTokenFile>,
    pub delivery_validator: Option<crate::native_v2_delivery::validation::TrustedDeliveryValidator>,
    pub git_credentials: Option<GitTransportCredentials>,
    pub workspace: PathBuf,
    pub local_branch: Option<String>,
    pub workspace_lease: PathBuf,
    pub checkpoint_repository: PathBuf,
    /// Host-owned shared memory; omitted by embedders that have not configured a namespace.
    pub memory_storage: Option<PathBuf>,
    pub storage: PathBuf,
    pub delivery_policy: DeliveryPolicy,
}

impl fmt::Debug for PortableControllerBootstrap {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PortableControllerBootstrap")
            .field("run_id", &self.run_id)
            .field("delivery_run_id", &self.delivery_run_id)
            .field("preparation_timeout", &self.preparation_timeout)
            .field("wait_in_place_threshold", &self.wait_in_place_threshold)
            .field("submission", &self.submission)
            .field("environment", &self.environment)
            .field("native_environment_fields", &self.native_environment.len())
            .field(
                "github_token",
                &self.github_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("github_token_file", &self.github_token_file)
            .field("delivery_validator", &self.delivery_validator)
            .field("git_credentials", &self.git_credentials)
            .field("workspace", &self.workspace)
            .field("workspace_lease", &self.workspace_lease)
            .field("checkpoint_repository", &self.checkpoint_repository)
            .field("storage", &self.storage)
            .field("delivery_policy", &self.delivery_policy)
            .finish()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PortableControllerReady {
    pub kind: String,
    pub run_id: RunId,
    pub socket: PathBuf,
    pub pid: u32,
    // Older readiness files lack this evidence and can only establish unknown availability.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) lease_identity: Option<crate::execution::platform::FileIdentity>,
}

#[derive(Debug, Error)]
pub enum PortableControllerError {
    #[error(
        "portable controller reached the preparation deadline; increase ZEROSHOT_PREPARATION_TIMEOUT to allow more preparation time"
    )]
    PreparationTimeout(#[source] Option<Box<PortableControllerError>>),
    #[error("portable controller stopped during preparation")]
    Shutdown,
    #[error("portable controller path must be absolute")]
    Path,
    #[error("portable controller bootstrap is malformed or too large")]
    Bootstrap,
    #[error("portable controller bootstrap is not private to this user")]
    BootstrapPermissions,
    #[error("portable controller bootstrap could not be removed")]
    BootstrapCleanup,
    #[error("portable controller workspace is unavailable")]
    Workspace,
    #[error("portable controller endpoint path is unsafe")]
    EndpointPath,
    #[error("portable controller ledger path is unsafe")]
    LedgerPath,
    #[error("portable controller readiness is unavailable")]
    Readiness,
    #[error("portable controller durable identity does not match bootstrap")]
    DurableIdentity,
    #[error("workspace checkpoint restore did not complete")]
    Restore(#[source] io::Error),
    #[error("portable runtime could not be constructed")]
    RuntimeUnavailable,
    /// The runtime factory's own reason, such as a lane executable missing after a restore.
    #[error(transparent)]
    RuntimeComposition(Box<dyn std::error::Error + Send + Sync>),
    #[error("portable controller could not install its console control guard")]
    ConsoleGuard(#[source] io::Error),
    #[error(transparent)]
    Admission(#[from] crate::native_v2_admission::NativeV2AdmissionError),
    #[error(transparent)]
    Environment(#[from] crate::native_v2_supervisor::RunEnvironmentError),
    #[error(transparent)]
    Lease(#[from] ControllerLeaseError),
    #[error(transparent)]
    Ledger(#[from] crate::v2_run_ledger::RunLedgerError),
    #[error(transparent)]
    Controller(#[from] crate::native_v2_platform::NativeV2PlatformError),
    #[error("portable controller I/O failed")]
    Io(#[source] io::Error),
}
