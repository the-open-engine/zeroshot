//! Target-wide native-v2 control authority and its public network boundary.
//!
//! Source selection is immutable before this boundary. HTTP submission is the only creation seam;
//! OECP observes and controls runs already admitted to the target's ledger namespace.

pub(crate) mod browser;
mod operator_diagnostics;
mod private_access;
mod transport;

use std::sync::Arc;

use async_trait::async_trait;
pub use openengine_cluster_protocol::{
    TargetAuthentication, TargetDiscoveryDocument, TargetHttpProblem, TargetOecpSession,
    TargetOecpSessionRequest, TargetOperatorDiagnostic, TargetOperatorDiagnostics,
    TargetRunReceipt, TargetRunRequest, TARGET_RUN_REJECTED_CODE,
};
pub use openengine_cluster_protocol::{
    TARGET_CONTROLLER_AUDIENCE as CONTROLLER_AUDIENCE, TARGET_DISCOVERY_KIND as DISCOVERY_KIND,
    TARGET_DISCOVERY_PATH as DISCOVERY_PATH, TARGET_OECP_PATH as OECP_PATH,
    TARGET_OPERATOR_DIAGNOSTICS_PATH_PREFIX as OPERATOR_DIAGNOSTICS_PATH_PREFIX,
    TARGET_PRIVATE_BOOTSTRAP_PATH, TARGET_RUN_PATH as RUN_PATH,
    TARGET_SESSION_PATH as SESSION_PATH,
};
use openengine_cluster_server::identity::ConnectionIdentity;
use thiserror::Error;
use tokio::sync::Mutex;

use crate::native_v2_platform::NativeV2PlatformController;
pub use operator_diagnostics::{OperatorDiagnosticJsonLines, OperatorDiagnosticOutput};
pub(crate) use operator_diagnostics::{
    MAX_OPERATOR_DIAGNOSTIC_TEXT_BYTES, NewOperatorDiagnostic, OperatorDiagnosticStore,
};
pub use transport::{NativeV2TargetServer, TargetFilesMount};
pub use private_access::TargetBootstrapKey;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TargetAuthorityErrorKind {
    Invalid,
    Unauthorized,
    Conflict,
    Busy,
    Unavailable,
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
#[error("{message}")]
pub struct TargetAuthorityError {
    kind: TargetAuthorityErrorKind,
    message: String,
}

impl TargetAuthorityError {
    #[must_use]
    pub fn new(kind: TargetAuthorityErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    #[must_use]
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(TargetAuthorityErrorKind::Invalid, message)
    }

    #[must_use]
    pub fn unauthorized() -> Self {
        Self::new(TargetAuthorityErrorKind::Unauthorized, "unauthorized")
    }

    #[must_use]
    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(TargetAuthorityErrorKind::Conflict, message)
    }

    #[must_use]
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new(TargetAuthorityErrorKind::Unavailable, message)
    }

    #[must_use]
    pub const fn kind(&self) -> TargetAuthorityErrorKind {
        self.kind
    }

    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

/// Production composition port. Its implementation owns the durable ledger, controller
/// environment, exact source checkout, and private capsule allocator for this target process.
#[async_trait]
pub trait TargetControllerFactory: Send + Sync {
    /// Workload facts the operator makes available to the submitting controller.
    fn execution_capabilities(
        &self,
    ) -> Result<
        Option<openengine_cluster_protocol::TargetExecutionCapabilities>,
        TargetAuthorityError,
    > {
        Ok(None)
    }

    fn publication_store(&self) -> Option<crate::native_v2_files::captures::CaptureStore> {
        None
    }

    fn exposes_history(&self) -> bool {
        true
    }

    fn supports_memory_export(&self) -> bool {
        false
    }

    /// The standalone listener exports only the host's explicitly configured store.
    async fn export_memory(
        &self,
        _request: openengine_cluster_protocol::MemoryExportRequest,
    ) -> Result<
        openengine_cluster_protocol::MemoryExportResponse,
        crate::active_memory::ActiveMemoryError,
    > {
        Err(crate::active_memory::ActiveMemoryError::Unavailable)
    }

    /// Read the diagnostics recorded by this host for one run. The private HTTP route
    /// authenticates the operator before calling this method.
    fn operator_diagnostics(
        &self,
        _run_id: &openengine_cluster_protocol::RunId,
    ) -> TargetOperatorDiagnostics {
        TargetOperatorDiagnostics {
            diagnostics: Vec::new(),
        }
    }

    /// An operator may explicitly advertise machine sizes supported by this target.
    fn run_sizes(&self) -> Option<openengine_cluster_protocol::TargetRunSizesDiscovery> {
        None
    }

    fn managed_mcp(&self) -> Option<openengine_cluster_protocol::TargetMcpDiscovery> {
        None
    }

    /// Host-enabled lanes; absent only for older or custom factories without a catalog.
    fn runtime_harnesses(
        &self,
    ) -> Option<openengine_cluster_protocol::TargetRuntimeHarnessesDiscovery> {
        None
    }

    fn supports_issue_delivery(&self) -> bool {
        false
    }

    fn supports_comment_delivery(&self) -> bool {
        false
    }

    fn supports_script_bindings(&self) -> bool {
        false
    }

    fn supports_postmortem_runtime(&self) -> bool {
        false
    }

    fn supports_resource_delivery(&self) -> bool {
        false
    }

    /// A hosted resolver selects credentials from its own authenticated owner scope.
    fn supports_resource_resolution(&self, _authentication: TargetAuthentication) -> bool {
        false
    }

    async fn resolve_resource(
        &self,
        _identity: &openengine_cluster_server::identity::ConnectionIdentity,
        _request: openengine_cluster_protocol::ResourceRequest,
    ) -> Result<openengine_cluster_protocol::PreparedResource, TargetAuthorityError> {
        Err(TargetAuthorityError::unavailable(
            "resource resolution is unsupported",
        ))
    }

    fn supports_task_resolution(&self, _authentication: TargetAuthentication) -> bool {
        false
    }

    async fn resolve_task(
        &self,
        _request: crate::native_v2_review::ReviewResolutionRequest,
        _github_token: Option<String>,
    ) -> Result<crate::native_v2_review::PreparedReview, TargetAuthorityError> {
        Err(TargetAuthorityError::unavailable(
            "task resolution is unsupported",
        ))
    }

    /// Reports whether controllers from this factory can recover retained workspaces.
    fn supports_request_inbox(&self) -> bool {
        false
    }

    fn supports_request_ask(&self) -> bool {
        false
    }

    fn supports_run_suspension(&self) -> bool {
        false
    }

    fn supports_workspace_recovery(&self) -> bool {
        false
    }

    /// Reports whether controllers can list checkpoints and resume their saved graph boundaries.
    fn supports_workspace_checkpoints(&self) -> bool {
        false
    }

    /// Explicit host support for per-run workspace checkpoint opt-out. Defaults to refusal.
    fn supports_workspace_checkpoint_opt_out(&self) -> bool {
        false
    }

    fn supports_run_workspaces(&self) -> bool {
        false
    }

    /// Reports support for generic source metadata and private HTTPS/SSH authority.
    fn supports_git_transport(&self) -> bool {
        false
    }

    /// The standalone profile route requires the same durable retry path as exact submissions.
    fn supports_profile_submissions(&self) -> bool {
        false
    }

    async fn submit_profile(
        &self,
        _controller: &NativeV2PlatformController,
        _request: TargetRunRequest,
        _digest: openengine_cluster_protocol::Sha256Digest,
    ) -> Result<TargetRunReceipt, TargetAuthorityError> {
        Err(TargetAuthorityError::unavailable(
            "profile submission is unsupported",
        ))
    }

    async fn create(&self) -> Result<Arc<NativeV2PlatformController>, TargetAuthorityError>;

    async fn submit(
        &self,
        controller: &NativeV2PlatformController,
        request: TargetRunRequest,
    ) -> Result<TargetRunReceipt, TargetAuthorityError>;
}

/// Existing host authentication plugs into this narrow boundary. The target server neither
/// stores provider credentials nor interprets access tokens.
#[async_trait]
pub trait TargetSessionAuthority: Send + Sync {
    async fn authenticate_control(
        &self,
        bearer_token: &str,
    ) -> Result<ConnectionIdentity, TargetAuthorityError>;

    async fn issue_oecp(
        &self,
        identity: &ConnectionIdentity,
        request: &TargetOecpSessionRequest,
    ) -> Result<String, TargetAuthorityError>;

    async fn authenticate_oecp(
        &self,
        bearer_token: &str,
    ) -> Result<ConnectionIdentity, TargetAuthorityError>;
}

struct AuthorityState {
    controller: Option<Arc<NativeV2PlatformController>>,
}

/// One target-wide state machine shared by every HTTP and OECP connection.
pub struct NativeV2TargetAuthority {
    #[cfg(feature = "kubernetes")]
    pub(crate) kubernetes: Option<Arc<crate::native_v2_kubernetes::Coordinator>>,
    factory: Arc<dyn TargetControllerFactory>,
    state: Mutex<AuthorityState>,
    submission_turn: Arc<Mutex<()>>,
}

impl NativeV2TargetAuthority {
    pub(crate) fn execution_capabilities(
        &self,
    ) -> Result<
        Option<openengine_cluster_protocol::TargetExecutionCapabilities>,
        TargetAuthorityError,
    > {
        let facts = self.factory.execution_capabilities()?;
        #[cfg(feature = "kubernetes")]
        if let Some(coordinator) = &self.kubernetes {
            return Ok(facts.map(|c| coordinator.capabilities(c)));
        }
        Ok(facts)
    }

    fn run_sizes(&self) -> Option<openengine_cluster_protocol::TargetRunSizesDiscovery> {
        self.factory.run_sizes()
    }

    fn runtime_harnesses(
        &self,
    ) -> Option<openengine_cluster_protocol::TargetRuntimeHarnessesDiscovery> {
        self.factory.runtime_harnesses()
    }

    fn supports_issue_delivery(&self) -> bool {
        self.factory.supports_issue_delivery()
    }

    fn supports_comment_delivery(&self) -> bool {
        self.factory.supports_comment_delivery()
    }

    fn supports_task_resolution(&self, authentication: TargetAuthentication) -> bool {
        self.factory.supports_task_resolution(authentication)
    }

    async fn resolve_task(
        &self,
        request: crate::native_v2_review::ReviewResolutionRequest,
        github_token: Option<String>,
    ) -> Result<crate::native_v2_review::PreparedReview, TargetAuthorityError> {
        self.factory.resolve_task(request, github_token).await
    }

    #[must_use]
    pub fn new(factory: Arc<dyn TargetControllerFactory>) -> Self {
        Self {
            factory,
            #[cfg(feature = "kubernetes")]
            kubernetes: None,
            state: Mutex::new(AuthorityState { controller: None }),
            submission_turn: Arc::default(),
        }
    }

    fn supports_request_inbox(&self) -> bool {
        self.factory.supports_request_inbox()
    }

    fn supports_request_ask(&self) -> bool {
        self.factory.supports_request_ask()
    }

    fn supports_run_suspension(&self) -> bool {
        self.factory.supports_run_suspension()
    }

    fn supports_workspace_recovery(&self) -> bool {
        #[cfg(feature = "kubernetes")]
        if let Some(coordinator) = &self.kubernetes {
            return coordinator.checkpoints() && self.supports_workspace_checkpoints();
        }
        self.factory.supports_workspace_recovery()
    }

    fn supports_workspace_checkpoints(&self) -> bool {
        #[cfg(feature = "kubernetes")]
        if self.kubernetes.as_ref().is_some_and(|k| !k.checkpoints()) {
            return false;
        }
        self.factory.supports_workspace_checkpoints()
    }

    fn supports_workspace_checkpoint_opt_out(&self) -> bool {
        self.factory.supports_workspace_checkpoint_opt_out()
    }

    fn supports_run_workspaces(&self) -> bool {
        self.factory.supports_run_workspaces()
    }

    fn supports_git_transport(&self) -> bool {
        self.factory.supports_git_transport()
    }

    /// Reads only an existing controller. History must never trigger reconciliation or recovery.
    async fn history(&self) -> Option<crate::native_v2_observability::history::RunHistoryService> {
        if !self.factory.exposes_history() {
            return None;
        }
        self.state
            .lock()
            .await
            .controller
            .as_ref()
            .map(|controller| controller.observations().history())
    }

    /// Activates exactly one controller and returns the same authority for every target session.
    pub async fn controller(
        &self,
    ) -> Result<Arc<NativeV2PlatformController>, TargetAuthorityError> {
        let mut state = self.state.lock().await;
        if let Some(controller) = &state.controller {
            return Ok(controller.clone());
        }
        let controller = self.factory.create().await?;
        state.controller = Some(controller.clone());
        Ok(controller)
    }

    /// Validates and accepts one caller-assigned exact run under the target's durable authority.
    pub async fn submit(
        &self,
        request: TargetRunRequest,
    ) -> Result<TargetRunReceipt, TargetAuthorityError> {
        self.submit_in_turn(request, self.submission_turn().await)
            .await
    }

    // Serialize staging cleanup with the entire admission, including any pending proxy setup.
    pub(crate) async fn submission_turn(&self) -> tokio::sync::OwnedMutexGuard<()> {
        self.submission_turn.clone().lock_owned().await
    }

    async fn submit_in_turn(
        &self,
        request: TargetRunRequest,
        _turn: tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<TargetRunReceipt, TargetAuthorityError> {
        if !request.submission.runtime.workspace_checkpoints
            && !self.factory.supports_workspace_checkpoint_opt_out()
        {
            return Err(TargetAuthorityError::invalid(
                "this target does not support disabling workspace checkpoints",
            ));
        }
        require_binding_support(
            &request.submission.runtime,
            self.factory.supports_script_bindings(),
            self.factory.supports_postmortem_runtime(),
        )?;
        if !self.factory.supports_resource_delivery()
            && request
                .submission
                .runtime
                .nodes()
                .values()
                .any(openengine_cluster_protocol::NodeRuntimeBinding::uses_resource_connection)
        {
            return Err(TargetAuthorityError::invalid(
                "destination-bound publication requires openengine.resource-delivery/v1",
            ));
        }
        require_issue_records(&request, self.factory.supports_issue_delivery())?;
        #[cfg(feature = "kubernetes")]
        if let Some(coordinator) = &self.kubernetes {
            drop(_turn);
            return coordinator.submit(request).await;
        }
        // The target factory's durable retry preflight, mutable source resolution, and ledger
        // create must be one host turn. Otherwise two identical retries can resolve different
        // branch heads and turn the losing retry into a false submission conflict.
        let controller = self.controller().await?;
        let receipt = self.factory.submit(&controller, request).await?;
        Self::public_receipt(&controller, &receipt.run_id).await
    }

    async fn public_receipt(
        controller: &NativeV2PlatformController,
        run_id: &openengine_cluster_protocol::RunId,
    ) -> Result<TargetRunReceipt, TargetAuthorityError> {
        let family = controller
            .run_lineage(run_id)
            .await
            .map_err(|_| TargetAuthorityError::unavailable("run lineage is unavailable"))?;
        Ok(TargetRunReceipt {
            run_id: family.root().clone(),
            current_part_id: family.current().clone(),
        })
    }
}

fn require_binding_support(
    runtime: &openengine_cluster_protocol::RuntimePlan,
    scripts: bool,
    postmortem: bool,
) -> Result<(), TargetAuthorityError> {
    if runtime.has_script_effects() {
        return Err(TargetAuthorityError::invalid(
            openengine_cluster_protocol::SCRIPT_EFFECTS_LOCAL_ONLY,
        ));
    }
    if !scripts && runtime.has_scripts() {
        return Err(TargetAuthorityError::invalid(
            "target does not advertise openengine.script-bindings/v1",
        ));
    }
    require_postmortem_support(runtime.global_agents(), postmortem)
}

fn require_postmortem_support(
    agents: &openengine_cluster_protocol::GlobalAgentsConfig,
    supported: bool,
) -> Result<(), TargetAuthorityError> {
    if !supported && agents.postmortem.runtime.is_some() {
        return Err(TargetAuthorityError::invalid(
            "target does not advertise openengine.postmortem-runtime/v1",
        ));
    }
    Ok(())
}

pub(crate) fn require_issue_records(
    request: &TargetRunRequest,
    supported: bool,
) -> Result<(), TargetAuthorityError> {
    if !supported
        && request.submission.runtime.nodes().values().any(|binding| {
            matches!(
                binding,
                openengine_cluster_protocol::NodeRuntimeBinding::IssueDelivery { .. }
            )
        })
    {
        return Err(TargetAuthorityError::invalid(
            "target cannot retain issue delivery records (openengine.issue-delivery/v1)",
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "native_v2_target_authority/tests.rs"]
mod tests;
