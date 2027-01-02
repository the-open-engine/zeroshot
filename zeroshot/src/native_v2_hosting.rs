//! Production composition for one native-v2 target.
//!
//! The target authority owns one SQLite ledger and one controller. Each admitted run receives one
//! disposable directory containing its repository checkout and provider-private runtime homes.
//! The allocator constructs only the existing native candidate and private capsule boundary; it
//! has no retry, credential-store, or Node compatibility path.

mod allocator;
mod capabilities;
mod connections;
mod delivery_validation;
mod environment;
pub(crate) mod remote_proxy;
mod repository;
mod workspaces;

pub use crate::active_memory::export_memory;
pub use crate::active_memory::{
    ActiveMemoryBackend, ActiveMemoryError, ActiveMemoryStore, Lesson, LessonDraft, LessonEvidence,
    LessonMutation, LessonScope, LessonVersion, MemorySnapshot, MemoryPublication,
    MemoryPublicationControl, ScopeQuery, MAX_STORE_BYTES, MAX_LESSONS, MAX_RECORD_BYTES,
    MAX_TOMBSTONES,
};
pub use crate::active_memory::runtime::{repository_key, authored_graph_hash, github_repository_keys};

pub use workspaces::{
    ConversationFiles, HostedRequestContinuation, HostedWakeAnswers, HostedWorkspace,
    HostedWorkspaceRequest, HostedWorkspaceStorage,
};
pub use delivery_validation::{HostedDeliveryValidationFactory, HostedDeliveryValidationRequest};

#[cfg(all(test, target_os = "linux"))]
pub(crate) use allocator::test_workspace_paths;
#[cfg(test)]
mod authority_tests;
#[cfg(test)]
mod input_size_tests;
#[cfg(test)]
mod tests;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use openengine_cluster_protocol::{
    RunId, RunSize, RunSizeDescriptor, RunSubmission, RunSubmitParams, RuntimePlan,
    TargetRunSizesDiscovery,
};
use thiserror::Error;

use crate::execution::process::HostedProcessPool;
use crate::native_v2_admission::DeliveryPolicy;
use crate::native_v2_candidate::{ProviderAccessPlacement, materialize_provider_access_with_registry};
use crate::native_v2_claude::ClaudeProcessEnvironment;
use crate::native_v2_platform::{NativeV2PlatformController, NativeV2PlatformError};
use crate::native_v2_pi::PiProcessEnvironment;
use crate::native_v2_platform::submission_digest;
use crate::native_v2_target_authority::{
    NativeV2TargetAuthority, OperatorDiagnosticOutput, OperatorDiagnosticStore,
    TargetAuthorityError, TargetControllerFactory, TargetRunReceipt, TargetRunRequest,
};
use crate::v2_run_ledger::RunLedger;
use crate::v2_run_ledger::RunLedgerError;
use crate::v2_run_ledger::sqlite::SqliteRunLedger;
use crate::native_v2_supervisor::RunEnvironment;

use allocator::ProductionCapsuleAllocator;
pub(crate) use connections::build_connection_resolver;

/// Adds missing provider connection requirements for each agent's effective lane.
///
/// Hosts call this before storing remote profiles or resolving run credentials.
/// Compatible authored connection fields are preserved; repeated calls are idempotent.
/// This updates declarations only and never reads or resolves credential values.
pub fn materialize_contained_provider_access(
    runtime: &mut RuntimePlan,
) -> Result<(), crate::harnesses::HarnessError> {
    materialize_contained_provider_access_with_registry(
        runtime,
        &crate::harnesses::HarnessRegistry::core(),
    )
}

pub(crate) fn materialize_contained_provider_access_with_registry(
    runtime: &mut RuntimePlan,
    registry: &crate::harnesses::HarnessRegistry,
) -> Result<(), crate::harnesses::HarnessError> {
    registry.validate_runtime(runtime)?;
    materialize_provider_access_with_registry(runtime, ProviderAccessPlacement::Contained, registry)
}

/// Composes repository and explicitly source-free workspace runs through ordinary allocation.
pub async fn build_production_target_authority(
    config: ProductionHostingConfig,
) -> Result<NativeV2TargetAuthority, ProductionHostingError> {
    build_target_with_policy(config, Default::default())
}

pub(crate) fn build_target_with_policy(
    config: ProductionHostingConfig,
    policy: crate::native_v2_cli::TargetPolicy,
) -> Result<NativeV2TargetAuthority, ProductionHostingError> {
    if let Some(catalog) = &config.run_sizes {
        catalog
            .validate()
            .map_err(|_| ProductionHostingError::CapsuleConfiguration)?;
    }
    prepare_storage_root(&config.storage_root)?;
    Ok(ProductionTargetControllerFactory::new(config)
        .with_target_policy(policy)
        .target_authority())
}

/// Host-owned non-secret capabilities used to compose one installed target.
#[derive(Clone)]
pub struct ProductionHostingConfig {
    /// Allow in-place waits on verified subscription resets. Disabled for embedded hosts by default.
    pub subscription_wait: bool,
    /// Authenticated store for both managed breakpoint capture and post-restart receipt lookup.
    pub file_store: Option<(
        Arc<dyn crate::native_v2_files::publication::ManagedPublicationStore>,
        openengine_cluster_server::identity::ConnectionIdentity,
    )>,
    /// User-facing size choices. Private capsules retain sizes already admitted by their host.
    pub run_sizes: Option<TargetRunSizesDiscovery>,
    /// Authenticated lookup for task-scoped MCP bindings. Absent on standalone targets.
    pub mcp_resolver: Option<Arc<dyn crate::harnesses::mcp::McpResolver>>,
    /// Optional host facts sampled for each agent execution, including resumed attempts.
    pub agent_context: Option<Arc<dyn crate::native_v2_runner::AgentContextProvider>>,
    /// A host-owned namespace. Platform embedders select their own tenant-scoped storage.
    pub memory_storage: Option<PathBuf>,
    /// Explicit host-owned remote memory storage, scoped by accepted run identity.
    pub memory_backend: Option<Arc<dyn ActiveMemoryBackend>>,
    /// Private diagnostics collection; the host owns the receiver and durable storage.
    pub operator_diagnostic_output: Option<OperatorDiagnosticOutput>,
    pub workspace_storage: Option<Arc<dyn HostedWorkspaceStorage>>,
    /// Authenticated file store used to freeze managed workspace inputs before acknowledgement.
    pub workspace_files: Option<crate::native_v2_files::WorkspaceFiles>,
    /// Allow per-run workspace checkpoint opt-out with host-owned storage. Defaults to false.
    /// The storage callback must honor `HostedWorkspaceRequest::workspace_checkpoints` while
    /// retaining durable histories and delivery state independently of workspace snapshots.
    pub workspace_checkpoint_opt_out: bool,
    /// Enables wait, suspension and vectors together for host-owned storage. The store must
    /// publish suspended history and vectors before returning its checkpoint acknowledgement.
    pub suspension: Option<crate::native_v2_wait::WaitPolicy>,
    /// Enables human requests for host-owned storage. A configured wait threshold also
    /// keeps newly issued questions answerable in place for that duration.
    pub request_ask: bool,
    /// Optional private delivery authority installed by the host, never selected by run input.
    pub delivery_validation: Option<Arc<dyn HostedDeliveryValidationFactory>>,
    /// Proxy and CA settings (`HTTPS_PROXY`, `NO_PROXY`, `SSL_CERT_FILE`, ...) for the trusted
    /// forge HTTP clients of delivery and comments. Empty means direct connections; the target's
    /// own process environment is consulted only through [`process_forge_network`].
    pub forge_network: std::collections::BTreeMap<String, String>,
    /// Public proxy and CA defaults for untrusted scripts. Never copy the host environment
    /// or the private forge client settings here. Leave empty for direct execution.
    pub script_transport: std::collections::BTreeMap<String, String>,
    pub storage_root: PathBuf,
    pub copilot_executable: PathBuf,
    pub codex_executable: PathBuf,
    /// The standalone target image provides one shared Codex login for direct runs.
    pub direct_chatgpt: Option<Arc<crate::native_v2_codex::DirectChatGpt>>,
    pub claude_executable: String,
    pub claude_prefix_arguments: Vec<String>,
    pub claude_process_environment: ClaudeProcessEnvironment,
    pub pi_executable: String,
    pub pi_prefix_arguments: Vec<String>,
    pub pi_process_environment: PiProcessEnvironment,
    pub antigravity_executable: PathBuf,
    pub executable_search_path: String,
    pub git_program: PathBuf,
    pub gh_program: PathBuf,
    pub process_pool: HostedProcessPool,
}

impl ProductionHostingConfig {
    fn mcp_inventory(
        &self,
        run: &RunId,
        runtime: &openengine_cluster_protocol::RuntimePlan,
    ) -> Result<crate::harnesses::mcp::Inventory, String> {
        crate::harnesses::mcp::Inventory::resolve(run, runtime, self.mcp_resolver.as_deref())
    }

    pub(crate) fn harnesses(&self) -> crate::harnesses::HarnessRegistry {
        crate::harnesses::HarnessRegistry::direct(self.direct_chatgpt.is_some())
    }

    fn supports_request_ask(&self) -> bool {
        self.workspace_storage.is_none() || (self.suspension.is_some() && self.request_ask)
    }

    fn request_grace(&self) -> std::time::Duration {
        if self.workspace_storage.is_none() || !self.request_ask {
            return std::time::Duration::ZERO;
        }
        self.suspension
            .as_ref()
            .and_then(|policy| policy.in_place_threshold)
            .unwrap_or_default()
    }

    pub(crate) fn file_publisher(
        &self,
        workspace: &Path,
    ) -> Option<Arc<dyn crate::native_v2_files::publication::RunFilePublisher>> {
        self.file_store.as_ref().map(|(store, identity)| {
            Arc::new(crate::native_v2_files::publication::ManagedFilePublisher {
                workspace: workspace.to_owned(),
                store: store.clone(),
                identity: identity.clone(),
            }) as Arc<dyn crate::native_v2_files::publication::RunFilePublisher>
        })
    }
}

impl fmt::Debug for ProductionHostingConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProductionHostingConfig")
            .field("storage_root", &self.storage_root)
            .field("codex_executable", &self.codex_executable)
            .field("claude_executable", &self.claude_executable)
            .field("git_program", &self.git_program)
            .field("gh_program", &self.gh_program)
            .finish_non_exhaustive()
    }
}

/// Each contained attempt needs a disjoint range of process identities.
pub(crate) fn supports_contained_capacity(limit: u16) -> bool {
    limit.checked_sub(1).is_some_and(|last| {
        HostedProcessPool::hosted_default()
            .active_run_slot(u32::from(last), crate::native_v2_runner::MAX_PROCESS_SLOTS)
            .is_ok()
    })
}

/// Factory installed behind [`crate::native_v2_target_authority::NativeV2TargetAuthority`].
#[derive(Clone, Debug)]
pub struct ProductionTargetControllerFactory {
    config: Arc<ProductionHostingConfig>,
    registered_contained: Option<bool>,
    target_policy: crate::native_v2_cli::TargetPolicy,
    operator_diagnostics: Arc<OperatorDiagnosticStore>,
}

impl ProductionTargetControllerFactory {
    #[must_use]
    pub fn new(config: ProductionHostingConfig) -> Self {
        let operator_diagnostics = Arc::new(OperatorDiagnosticStore::new(
            config.operator_diagnostic_output.clone(),
        ));
        Self {
            config: Arc::new(config),
            registered_contained: None,
            target_policy: Default::default(),
            operator_diagnostics,
        }
    }

    pub(crate) fn registered(mut self, contained: bool) -> Self {
        self.registered_contained = Some(contained);
        Arc::make_mut(&mut self.config).mcp_resolver =
            Some(Arc::new(remote_proxy::mcp::Registered));
        self
    }

    pub(crate) fn with_target_policy(mut self, policy: crate::native_v2_cli::TargetPolicy) -> Self {
        self.target_policy = policy;
        self
    }

    fn harnesses(&self) -> crate::harnesses::HarnessRegistry {
        if self.registered_contained == Some(false) {
            crate::harnesses::HarnessRegistry::local()
        } else {
            self.config.harnesses()
        }
    }

    /// Compose an authority sharing this factory's admission state and private diagnostic store.
    ///
    /// A trusted host can retain the factory for [`Self::submit_hosted_with_origin`] and obtain
    /// its controller through [`NativeV2TargetAuthority::controller`]. Diagnostic reads still
    /// require the private server's operator capability; this does not expose the store.
    #[must_use]
    pub fn target_authority(&self) -> NativeV2TargetAuthority {
        NativeV2TargetAuthority::new(Arc::new(self.clone()))
    }

    /// Admit a private hosted task under its authenticated original public run ID.
    ///
    /// Pass `(request, profile_digest, original_run_id)`. Use `None` for an exact submission's
    /// digest, or the host's frozen selector digest for a resolved profile. The host must prove
    /// the original ID independently of submission JSON. `request.run_id` still owns task
    /// routing, credentials and file pins; the returned receipt retains that private routing.
    /// The factory captures author-facing input before hydration and uses the same credential,
    /// validation, retry and cleanup path as [`TargetControllerFactory::submit`]. Identical keyed
    /// retries keep the first admitted origin.
    pub async fn submit_hosted_with_origin(
        &self,
        controller: &NativeV2PlatformController,
        request: (
            TargetRunRequest,
            Option<openengine_cluster_protocol::Sha256Digest>,
            RunId,
        ),
    ) -> Result<TargetRunReceipt, TargetAuthorityError> {
        self.submit_with_files(controller, (request.0, request.1, Some(request.2)))
            .await
    }

    pub async fn create_controller(
        &self,
    ) -> Result<Arc<NativeV2PlatformController>, ProductionHostingError> {
        let root = prepare_storage_root(&self.config.storage_root)?;
        let ledger_path = root.join("runs.sqlite3");
        prepare_production_ledger(&ledger_path)?;
        let ledger: Arc<dyn RunLedger> = Arc::new(
            SqliteRunLedger::open(ledger_path).map_err(|_| ProductionHostingError::Ledger)?,
        );
        let mut capsule_config = self.config.as_ref().clone();
        capsule_config.storage_root = root;
        let mut allocator = ProductionCapsuleAllocator::new(
            Arc::new(capsule_config),
            self.operator_diagnostics.clone(),
        )?;
        allocator.registered |= self.registered_contained.is_some();
        let allocator: Arc<dyn crate::native_v2_platform::CapsuleAllocator> =
            if self.registered_contained == Some(false) {
                Arc::new(allocator::NativeAllocator::new(allocator))
            } else {
                Arc::new(allocator)
            };
        let mut controller = NativeV2PlatformController::new_with_delivery_policy(
            ledger,
            allocator,
            DeliveryPolicy::Optional,
        )
        .await
        .map_err(|_| ProductionHostingError::Controller)?
        .with_target_policy(self.target_policy.clone(), self.registered_contained)
        .with_harness_registry(self.harnesses())
        .with_operator_diagnostics(self.operator_diagnostics.clone())
        .with_hosted_workspace_checkpoint_opt_out(self.supports_workspace_checkpoint_opt_out());
        if let Some(catalog) = &self.config.run_sizes {
            controller = controller.with_run_sizes(catalog.clone());
        }
        Ok(Arc::new(controller))
    }
}

#[async_trait]
impl TargetControllerFactory for ProductionTargetControllerFactory {
    fn execution_capabilities(
        &self,
    ) -> Result<
        Option<openengine_cluster_protocol::TargetExecutionCapabilities>,
        TargetAuthorityError,
    > {
        self.capabilities().map(Some)
    }

    fn publication_store(&self) -> Option<crate::native_v2_files::captures::CaptureStore> {
        self.registered_contained
            .map(|_| crate::native_v2_files::captures::CaptureStore::new(&self.config.storage_root))
    }

    fn operator_diagnostics(
        &self,
        run_id: &RunId,
    ) -> openengine_cluster_protocol::TargetOperatorDiagnostics {
        self.operator_diagnostics.snapshot(run_id)
    }

    fn run_sizes(&self) -> Option<TargetRunSizesDiscovery> {
        self.config.run_sizes.clone()
    }

    fn managed_mcp(&self) -> Option<openengine_cluster_protocol::TargetMcpDiscovery> {
        self.config
            .mcp_resolver
            .as_deref()
            .filter(|_| !kubernetes_coordinator())
            .filter(|_| {
                self.target_policy
                    .offers(crate::native_v2_cli::OptionalCapability::ManagedMcp)
            })
            .map(crate::harnesses::mcp::discovery)
    }

    fn runtime_harnesses(
        &self,
    ) -> Option<openengine_cluster_protocol::TargetRuntimeHarnessesDiscovery> {
        Some(
            openengine_cluster_protocol::TargetRuntimeHarnessesDiscovery::new(
                crate::harnesses::HarnessRegistry::core().lanes(),
            )
            .expect("product registry supplies unique bounded runtime lanes"),
        )
    }

    fn supports_request_ask(&self) -> bool {
        !kubernetes_coordinator()
            && self.supports_workspace_recovery()
            && self.config.supports_request_ask()
    }

    fn supports_request_inbox(&self) -> bool {
        self.config.suspension.is_some()
            && self.config.supports_request_ask()
            && self
                .config
                .workspace_storage
                .as_ref()
                .is_some_and(|storage| storage.supports_request_inbox())
    }

    fn supports_run_suspension(&self) -> bool {
        !kubernetes_coordinator()
            && self.supports_workspace_recovery()
            && (self.config.workspace_storage.is_none() || self.config.suspension.is_some())
    }

    fn supports_issue_delivery(&self) -> bool {
        self.config
            .workspace_storage
            .as_ref()
            .is_none_or(|storage| storage.supports_issue_delivery())
    }

    fn supports_comment_delivery(&self) -> bool {
        true
    }

    fn supports_script_bindings(&self) -> bool {
        cfg!(target_os = "linux")
    }

    fn supports_postmortem_runtime(&self) -> bool {
        self.config.memory_storage.is_some() || self.config.memory_backend.is_some()
    }

    fn supports_resource_delivery(&self) -> bool {
        true
    }

    fn supports_resource_resolution(
        &self,
        authentication: openengine_cluster_protocol::TargetAuthentication,
    ) -> bool {
        self.target_policy
            .offers(crate::native_v2_cli::OptionalCapability::Connections)
            && !matches!(
                authentication,
                openengine_cluster_protocol::TargetAuthentication::HostedOauth
            )
    }

    async fn resolve_resource(
        &self,
        identity: &openengine_cluster_server::identity::ConnectionIdentity,
        request: openengine_cluster_protocol::ResourceRequest,
    ) -> Result<openengine_cluster_protocol::PreparedResource, TargetAuthorityError> {
        let key = request.connection.as_ref().ok_or_else(|| {
            TargetAuthorityError::invalid("select a target read connection with --task-connection")
        })?;
        if !self.target_policy.connection(key.as_str()) {
            return Err(TargetAuthorityError::invalid(
                "resource connection is unavailable",
            ));
        }
        let values = crate::native_v2_cli::local::connections::read_named(
            &self.config.storage_root.join("resource-connections"),
            key,
        )
        .map_err(|_| TargetAuthorityError::invalid("resource connection is unavailable"))?;
        crate::native_v2_cli::snapshot::resolve_named(
            &self.config.storage_root,
            (identity.tenant().as_str(), identity.principal().as_str()),
            &request,
            (&values, &self.config.forge_network),
        )
        .await
        .map_err(|e| TargetAuthorityError::invalid(e.to_string()))
    }

    fn supports_task_resolution(
        &self,
        authentication: openengine_cluster_protocol::TargetAuthentication,
    ) -> bool {
        !matches!(
            authentication,
            openengine_cluster_protocol::TargetAuthentication::HostedOauth
        )
    }

    async fn resolve_task(
        &self,
        request: crate::native_v2_review::ReviewResolutionRequest,
        github_token: Option<String>,
    ) -> Result<crate::native_v2_review::PreparedReview, TargetAuthorityError> {
        let token = github_token.ok_or_else(|| {
            TargetAuthorityError::invalid(
                "review resolution requires an explicit GitHub credential",
            )
        })?;
        crate::native_v2_review::resolve_review(request, &token)
            .await
            .map_err(|error| match error {
                crate::native_v2_review::ReviewResolveError::Transport => {
                    TargetAuthorityError::unavailable(error.to_string())
                }
                _ => TargetAuthorityError::invalid(error.to_string()),
            })
    }

    fn supports_workspace_recovery(&self) -> bool {
        self.registered_contained.is_none() && self.supports_workspace_checkpoints()
    }

    fn supports_workspace_checkpoints(&self) -> bool {
        self.target_policy
            .offers(crate::native_v2_cli::OptionalCapability::Checkpoints)
            && (self.registered_contained.is_none()
                || crate::native_v2_supervisor::checkpoints::restic::ResticProgram::discover()
                    .is_ok())
    }

    fn supports_workspace_checkpoint_opt_out(&self) -> bool {
        kubernetes_worker()
            || kubernetes_coordinator()
            || self.registered_contained.is_some()
            || !self
                .target_policy
                .offers(crate::native_v2_cli::OptionalCapability::Checkpoints)
            || (self.config.workspace_checkpoint_opt_out && self.config.workspace_storage.is_some())
    }

    fn supports_run_workspaces(&self) -> bool {
        !kubernetes_coordinator()
            && self.registered_contained != Some(true)
            && self
                .target_policy
                .offers(crate::native_v2_cli::OptionalCapability::RunWorkspaces)
    }

    fn supports_git_transport(&self) -> bool {
        true
    }

    async fn create(&self) -> Result<Arc<NativeV2PlatformController>, TargetAuthorityError> {
        self.create_controller()
            .await
            .map_err(|error| TargetAuthorityError::unavailable(error.to_string()))
    }

    async fn submit(
        &self,
        controller: &NativeV2PlatformController,
        request: TargetRunRequest,
    ) -> Result<TargetRunReceipt, TargetAuthorityError> {
        self.submit_with_files(controller, (request, None, None))
            .await
    }

    fn exposes_history(&self) -> bool {
        self.target_policy
            .offers(crate::native_v2_cli::OptionalCapability::History)
    }

    fn supports_memory_export(&self) -> bool {
        self.config.memory_storage.is_some() && self.config.memory_backend.is_none()
    }

    async fn export_memory(
        &self,
        request: openengine_cluster_protocol::MemoryExportRequest,
    ) -> Result<
        openengine_cluster_protocol::MemoryExportResponse,
        crate::active_memory::ActiveMemoryError,
    > {
        if self.config.memory_backend.is_some() {
            return Err(crate::active_memory::ActiveMemoryError::Unavailable);
        }
        let path = self
            .config
            .memory_storage
            .clone()
            .ok_or(crate::active_memory::ActiveMemoryError::Unavailable)?;
        tokio::task::spawn_blocking(move || export_memory(&path, &request))
            .await
            .map_err(|_| crate::active_memory::ActiveMemoryError::Unavailable)?
    }

    fn supports_profile_submissions(&self) -> bool {
        true
    }

    async fn submit_profile(
        &self,
        controller: &NativeV2PlatformController,
        request: TargetRunRequest,
        digest: openengine_cluster_protocol::Sha256Digest,
    ) -> Result<TargetRunReceipt, TargetAuthorityError> {
        self.submit_with_files(controller, (request, Some(digest), None))
            .await
    }
}

impl ProductionTargetControllerFactory {
    async fn submit_with_files(
        &self,
        controller: &NativeV2PlatformController,
        request: (
            TargetRunRequest,
            Option<openengine_cluster_protocol::Sha256Digest>,
            Option<RunId>,
        ),
    ) -> Result<TargetRunReceipt, TargetAuthorityError> {
        if let Some(contained) = self.registered_contained {
            crate::native_v2_files::registered::RunnerFiles::new(&self.target_policy, contained)
                .validate(&request.0)
                .map_err(TargetAuthorityError::invalid)?;
            // Registered requests reference named copies, never local CLI private uploads.
            return self.submit_prepared_with_files(controller, request).await;
        }
        let uploads = request.0.submission.initial_input.clone();
        let schema = request.0.submission.graph.initial_input.clone();
        let result = self.submit_prepared_with_files(controller, request).await;
        if let Some(files) = &self.config.workspace_files {
            let _ = files.release_staged_inputs(&schema, &uploads);
        }
        result
    }
}

impl ProductionTargetControllerFactory {
    fn prepare_submission_files(
        &self,
        request: &mut TargetRunRequest,
    ) -> Result<(), TargetAuthorityError> {
        if (self.registered_contained.is_some() || kubernetes_worker())
            && (!request.submission.runtime.workspace_checkpoints
                || !self.supports_workspace_checkpoints())
            && crate::native_v2_admission::suspension_node(&request.submission.graph.root).is_some()
        {
            return Err(TargetAuthorityError::invalid(
                "registered workflow nodes require workspace checkpoints",
            ));
        }
        if crate::native_v2_request::inbox::required_by(&request.submission.graph.root)
            && ((self.registered_contained.is_none()
                && !kubernetes_worker()
                && !self.supports_request_inbox())
                || !request.submission.runtime.workspace_checkpoints)
        {
            return Err(TargetAuthorityError::invalid(
                "inbox waits require host request-inbox support and workspaceCheckpoints: true",
            ));
        }
        crate::native_v2_target_authority::require_issue_records(
            request,
            self.supports_issue_delivery(),
        )?;
        if request.submission.workspace.is_some()
            && (request.github_token.is_some()
                || request.git_credentials.is_some()
                || request.commit_identity.is_some()
                || request.commit_co_author.is_some()
                || request
                    .connection_resolver
                    .as_ref()
                    .is_some_and(|resolver| resolver.source_connection.is_some()))
        {
            return Err(TargetAuthorityError::invalid(
                "workspace mode rejects Git source credentials and commit identities",
            ));
        }
        if self.registered_contained == Some(false) {
            crate::native_v2_local::validate_local_environment(
                request.submission.environment.as_ref(),
            )
            .map_err(|error| TargetAuthorityError::invalid(error.to_string()))?;
            prepare_target_submission(
                &mut request.submission,
                self.supports_workspace_checkpoint_opt_out(),
                &self.harnesses(),
                ProviderAccessPlacement::Local,
            )?;
        } else {
            if self.registered_contained == Some(true)
                && self
                    .config
                    .direct_chatgpt
                    .as_ref()
                    .is_some_and(|login| login.has_credentials())
            {
                select_image_login(&mut request.submission.runtime)?;
            }
            prepare_contained_submission(
                &mut request.submission,
                self.supports_workspace_checkpoint_opt_out(),
                &self.harnesses(),
            )?;
        }
        Ok(())
    }

    fn project_submission_files(
        &self,
        run_id: &RunId,
        submission: &mut RunSubmission,
    ) -> Result<serde_json::Value, TargetAuthorityError> {
        use crate::native_v2_cli::OptionalCapability as Cap;
        if self.registered_contained.is_none() {
            let files = self.target_policy.offers(Cap::Files);
            if !files
                && submission
                    .workspace
                    .as_ref()
                    .is_some_and(|workspace| !workspace.seeds.is_empty())
            {
                return Err(TargetAuthorityError::invalid(
                    "target file library disabled",
                ));
            }
            if (!files || !self.target_policy.offers(Cap::FileInputs))
                && crate::native_v2_files::inputs::has_file_inputs(
                    &submission.graph.initial_input,
                    &submission.initial_input,
                )
            {
                return Err(TargetAuthorityError::invalid("target file inputs disabled"));
            }
        }
        let original_input = submission.initial_input.clone();
        if let Some(files) = &self.config.workspace_files {
            submission.initial_input = files
                .project_input_value(&crate::native_v2_files::inputs::InputAdmission {
                    run_id,
                    owner: run_id,
                    key: &submission.submission_key,
                    schema: &submission.graph.initial_input,
                    value: &original_input,
                    local_root: None,
                })
                .map_err(|error| TargetAuthorityError::invalid(error.to_string()))?;
        } else {
            crate::native_v2_files::inputs::visit(
                &submission.graph.initial_input,
                &mut submission.initial_input,
                "",
                &mut |_, _| Err("this host has no authenticated input file store".to_owned()),
            )
            .map_err(TargetAuthorityError::invalid)?;
        }
        Ok(original_input)
    }

    fn freeze_submission_files(
        &self,
        run_id: RunId,
        submission: &mut RunSubmission,
        original_input: &serde_json::Value,
    ) -> Result<RunId, TargetAuthorityError> {
        let accepted = if let Some(files) = &self.config.workspace_files {
            let frozen = files
                .freeze_file_inputs(crate::native_v2_files::inputs::InputAdmission {
                    run_id: &run_id,
                    owner: &run_id,
                    key: &submission.submission_key,
                    schema: &submission.graph.initial_input,
                    value: original_input,
                    local_root: None,
                })
                .map_err(|error| TargetAuthorityError::invalid(error.to_string()))?;
            files
                .release_staged_inputs(&submission.graph.initial_input, original_input)
                .map_err(|_| TargetAuthorityError::unavailable("upload release failed"))?;
            submission.initial_input = frozen.value;
            frozen.run_id
        } else {
            run_id
        };
        Ok(accepted)
    }

    async fn freeze_workspace(
        &self,
        run_id: RunId,
        submission: &RunSubmission,
    ) -> Result<RunId, TargetAuthorityError> {
        let workspace_files = self.config.workspace_files.as_ref();
        let run_id = if let Some(workspace) = &submission.workspace {
            if let Some(files) = &self.config.workspace_files {
                let files = files.clone();
                let workspace = workspace.clone();
                let key = submission.submission_key.clone();
                let seed_run = run_id.clone();
                let frozen = tokio::task::spawn_blocking(move || {
                    files.freeze(crate::native_v2_files::FreezeWorkspace {
                        run_id: &seed_run,
                        submission_key: &key,
                        workspace: &workspace,
                        local_root: None,
                    })
                })
                .await
                .map_err(|_| {
                    TargetAuthorityError::unavailable("workspace input preparation failed")
                })?
                .map_err(|error| TargetAuthorityError::invalid(error.to_string()));
                match frozen {
                    Ok(id) => id,
                    Err(error) => {
                        if let Some(files) = workspace_files {
                            let _ = files.release_file_input_part(&run_id);
                        }
                        return Err(error);
                    }
                }
            } else if workspace.seeds.is_empty() {
                run_id
            } else {
                return Err(TargetAuthorityError::invalid(
                    "this host has no authenticated workspace file store",
                ));
            }
        } else {
            run_id
        };
        Ok(run_id)
    }

    fn prepare_target_access(
        &self,
        request: &mut TargetRunRequest,
    ) -> Result<(), TargetAuthorityError> {
        if request.checkout_connection.is_some() && self.registered_contained != Some(false) {
            return Err(TargetAuthorityError::invalid(
                "target cannot resolve checkout credentials",
            ));
        }
        self.target_policy.validate(request)?;
        let Some(contained) = self.registered_contained else {
            return Ok(());
        };
        if !contained {
            crate::native_v2_local::validate_registered_logins(
                &request.submission.runtime,
                &self.target_policy,
            )?;
            if let Some(token) =
                crate::native_v2_cli::local::connections::registered_github_token(request)
                    .map_err(|error| TargetAuthorityError::invalid(error.to_string()))?
            {
                request.github_token = Some(token);
                request.github_token_checkout_only = true;
            }
        }
        if request.submission.runtime.workspace_checkpoints
            && !self.supports_workspace_checkpoints()
        {
            return Err(TargetAuthorityError::invalid(
                "workspace checkpoints require Restic on this target. Install Restic or explicitly disable workspace checkpoints",
            ));
        }
        Ok(())
    }

    fn prepare_mcp(
        &self,
        request: &mut TargetRunRequest,
    ) -> Result<Option<remote_proxy::mcp::Bindings>, TargetAuthorityError> {
        let runtime = &request.submission.runtime;
        if self.registered_contained.is_some() || kubernetes_worker() {
            return remote_proxy::mcp::bind(
                &request.run_id,
                runtime,
                request.upstream_proxy.as_mut(),
            )
            .map_err(TargetAuthorityError::invalid);
        }
        if request.upstream_proxy.is_some() {
            return Err(TargetAuthorityError::invalid(
                "an upstream proxy requires an authenticated runner",
            ));
        }
        self.config
            .mcp_inventory(&request.run_id, runtime)
            .map_err(TargetAuthorityError::invalid)?;
        Ok(None)
    }

    fn authored_digest(
        &self,
        request: &TargetRunRequest,
        digest: Option<openengine_cluster_protocol::Sha256Digest>,
    ) -> Result<Option<openengine_cluster_protocol::Sha256Digest>, TargetAuthorityError> {
        // Bind replay to the authored request before selecting any runner-local login.
        if (self.registered_contained.is_none() && !kubernetes_worker()) || digest.is_some() {
            return Ok(digest);
        }
        submission_digest(&request.submission)
            .map(Some)
            .map_err(|error| TargetAuthorityError::invalid(error.to_string()))
    }

    async fn submit_prepared_with_files(
        &self,
        controller: &NativeV2PlatformController,
        request: (
            TargetRunRequest,
            Option<openengine_cluster_protocol::Sha256Digest>,
            Option<RunId>,
        ),
    ) -> Result<TargetRunReceipt, TargetAuthorityError> {
        let (mut request, profile_digest, public_run_id) = request;
        if request.requests.is_some() {
            return Err(TargetAuthorityError::invalid(
                "private request routing must be bound by the authenticated hosted launch authority",
            ));
        }
        let profile_digest = self.authored_digest(&request, profile_digest)?;
        self.prepare_submission_files(&mut request)?;
        let workspace_files = self.config.workspace_files.as_ref();
        let admission = controller.admission_turn().await;
        let original_input =
            self.project_submission_files(&request.run_id, &mut request.submission)?;
        let digest = match &profile_digest {
            Some(digest) => digest.clone(),
            None => submission_digest(&request.submission)
                .map_err(|error| TargetAuthorityError::invalid(error.to_string()))?,
        };
        if let Some(receipt) = admission
            .resolve(&request.submission.submission_key, &digest)
            .await
            .map_err(project_platform_error)?
        {
            return Ok(TargetRunReceipt {
                current_part_id: receipt.run_id.clone(),
                run_id: receipt.run_id,
            });
        }
        // Resolve a lost acknowledgement before considering the slot or any mutable secrets.
        self.prepare_target_access(&mut request)?;
        let mcp = self.prepare_mcp(&mut request)?;
        let TargetRunRequest {
            upstream_proxy,
            checkout_connection: _,
            github_token_checkout_only,
            requests: _,
            run_id,
            mut submission,
            connections,
            connection_resolver,
            github_token,
            git_credentials,
            commit_identity,
            commit_co_author,
        } = request;
        controller
            .require_unused_run_id(&run_id)
            .await
            .map_err(project_platform_error)?;
        // Proxy preparation can fail transiently. Do it before pinning files:
        // releasing a frozen workspace would retire the key and prevent retry.
        // A pending listener is dropped automatically on any subsequent refusal.
        let (pending_proxy, requires_activation) =
            remote_proxy::prepare_submission(&run_id, upstream_proxy, mcp)
                .await
                .map_err(|()| {
                    TargetAuthorityError::unavailable("upstream credential proxy unavailable")
                })?;
        let run_id = self.freeze_submission_files(run_id, &mut submission, &original_input)?;
        let original_input = (original_input != submission.initial_input).then_some(original_input);
        let run_id = self.freeze_workspace(run_id, &submission).await?;
        let environment = (|| {
            if self.registered_contained == Some(false) && connection_resolver.is_none() {
                return crate::native_v2_cli::local::connections::resolve_registered(
                    &submission,
                    &connections,
                )
                .map_err(|error| TargetAuthorityError::invalid(error.to_string()));
            }
            match connection_resolver {
                Some(wire) => {
                    let resolution = build_connection_resolver(run_id.clone(), wire)?;
                    RunEnvironment::with_resolver_for_submission(
                        &submission,
                        connections,
                        resolution,
                    )
                }
                None => RunEnvironment::exact_for_submission(&submission, connections),
            }
            .map_err(|error| TargetAuthorityError::invalid(error.to_string()))
        })();
        let mut environment = match environment {
            Ok(environment) => environment,
            Err(error) => {
                if let Some(files) = workspace_files {
                    files.release_file_inputs(&run_id).map_err(|_| {
                        TargetAuthorityError::unavailable("file input release failed")
                    })?;
                    files.release(&run_id).map_err(|_| {
                        TargetAuthorityError::unavailable("workspace input release failed")
                    })?;
                }
                return Err(error);
            }
        };
        let params = RunSubmitParams {
            run_id: run_id.clone(),
            submission,
        };
        let credentials = crate::native_v2_platform::RunSourceCredentials {
            github_token: environment.scope_github_token(github_token, github_token_checkout_only),
            git_credentials,
            commit_identity,
            commit_co_author,
        };
        if let Some(proxy) = pending_proxy {
            proxy.activate(&run_id).map_err(|()| {
                TargetAuthorityError::invalid("upstream proxy belongs to another attempt")
            })?;
        }
        if requires_activation {
            controller.registered.stage(&run_id, None)?;
        }
        let receipt = admission
            .submit_hosted(
                (
                    params,
                    digest,
                    crate::native_v2_platform::RunAdmissionOrigin {
                        run_id: public_run_id.unwrap_or_else(|| run_id.clone()),
                        original_input,
                    },
                ),
                environment,
                credentials,
            )
            .await;
        // These refusals precede durable acceptance. Ambiguous storage/runtime failures retain
        // pins so that lost-ack replay and accepted-run recovery never depend on mutable inputs.
        if let Err(
            crate::native_v2_platform::NativeV2PlatformError::Admission(_)
            | crate::native_v2_platform::NativeV2PlatformError::Environment(_)
            | crate::native_v2_platform::NativeV2PlatformError::PreparationTimeout
            | crate::native_v2_platform::NativeV2PlatformError::InvalidRequest(_)
            | crate::native_v2_platform::NativeV2PlatformError::Ledger(
                crate::v2_run_ledger::RunLedgerError::RunIdConflict
                | crate::v2_run_ledger::RunLedgerError::SubmissionConflict { .. }
                | crate::v2_run_ledger::RunLedgerError::AdmittedRunTooLarge { .. },
            ),
        ) = &receipt
        {
            controller.registered.remove(&run_id);
            crate::native_v2_hosting::remote_proxy::finish(&run_id);
            if let Some(files) = workspace_files {
                files.release(&run_id).map_err(|_| {
                    TargetAuthorityError::unavailable("workspace input release failed")
                })?;
                files
                    .release_file_inputs(&run_id)
                    .map_err(|_| TargetAuthorityError::unavailable("file input release failed"))?;
            }
        }
        let receipt = receipt.map_err(project_platform_error)?;
        Ok(TargetRunReceipt {
            current_part_id: receipt.run_id.clone(),
            run_id: receipt.run_id,
        })
    }
}

fn select_image_login(runtime: &mut RuntimePlan) -> Result<(), TargetAuthorityError> {
    let default = runtime.lane();
    for binding in runtime.execution_bindings_mut() {
        if !crate::native_v2_cli::image_login_compatible(binding, &default) {
            continue;
        }
        let openengine_cluster_protocol::NodeRuntimeBinding::Agent { harness_config, .. } = binding
        else {
            continue;
        };
        *harness_config = Some(
            openengine_cluster_protocol::HarnessConfiguration::new(
                serde_json::json!({"options":{"auth":"chatgpt"}}),
            )
            .map_err(|error| TargetAuthorityError::invalid(error.to_string()))?,
        );
    }
    Ok(())
}

fn prepare_contained_submission(
    submission: &mut openengine_cluster_protocol::RunSubmission,
    workspace_checkpoint_opt_out: bool,
    registry: &crate::harnesses::HarnessRegistry,
) -> Result<(), TargetAuthorityError> {
    prepare_target_submission(
        submission,
        workspace_checkpoint_opt_out,
        registry,
        ProviderAccessPlacement::Contained,
    )
}

fn prepare_target_submission(
    submission: &mut openengine_cluster_protocol::RunSubmission,
    workspace_checkpoint_opt_out: bool,
    registry: &crate::harnesses::HarnessRegistry,
    placement: ProviderAccessPlacement,
) -> Result<(), TargetAuthorityError> {
    validate_contained_runtime(&submission.runtime, workspace_checkpoint_opt_out, registry)?;
    crate::native_v2_admission::validate_workspace_mode(
        submission.workspace.as_ref(),
        &submission.graph,
        submission.environment.as_ref(),
    )
    .map_err(|error| TargetAuthorityError::invalid(error.to_string()))?;
    if let Some(workspace) = &submission.workspace {
        if workspace.is_in_place()
            || workspace.copy_root
            || workspace.local_directory.is_some()
            || submission.source.is_some()
            || !submission.context_sources.is_empty()
        {
            return Err(TargetAuthorityError::invalid(
                "target workspace mode requires managed placement without a Git source or local copyRoot",
            ));
        }
    }
    if submission.source.is_none() && submission.workspace.is_none() {
        return Err(TargetAuthorityError::invalid(
            "contained runs require a resolved Git source",
        ));
    }
    crate::native_v2_admission::materialize_delivery_access(submission)
        .map_err(|error| TargetAuthorityError::invalid(error.to_string()))?;
    materialize_provider_access_with_registry(&mut submission.runtime, placement, registry)
        .map_err(|error| TargetAuthorityError::invalid(error.to_string()))
}

fn validate_contained_runtime(
    runtime: &RuntimePlan,
    workspace_checkpoint_opt_out: bool,
    registry: &crate::harnesses::HarnessRegistry,
) -> Result<(), TargetAuthorityError> {
    if !runtime.workspace_checkpoints && !workspace_checkpoint_opt_out {
        return Err(TargetAuthorityError::invalid(
            "this target does not support disabling workspace checkpoints",
        ));
    }
    if runtime.has_script_effects() {
        return Err(TargetAuthorityError::invalid(
            openengine_cluster_protocol::SCRIPT_EFFECTS_LOCAL_ONLY,
        ));
    }
    registry
        .validate_runtime(runtime)
        .map_err(|error| TargetAuthorityError::invalid(error.to_string()))
}

pub(crate) fn prepare_contained_resume_runtime(
    runtime: &mut openengine_cluster_protocol::RunResumeRuntime,
    workspace_checkpoint_opt_out: bool,
    registry: &crate::harnesses::HarnessRegistry,
) -> Result<(), TargetAuthorityError> {
    let plan = match runtime {
        openengine_cluster_protocol::RunResumeRuntime::Exact { runtime } => runtime.clone(),
        openengine_cluster_protocol::RunResumeRuntime::Uniform { runtime } => {
            crate::native_v2_runtime_config::uniform_access_plan(runtime)
        }
    };
    validate_contained_runtime(&plan, workspace_checkpoint_opt_out, registry)?;
    crate::native_v2_runtime_config::materialize_access(runtime, ProviderAccessPlacement::Contained)
        .map_err(|error| TargetAuthorityError::invalid(error.to_string()))
}

pub(crate) fn project_platform_error(error: NativeV2PlatformError) -> TargetAuthorityError {
    let message = error.to_string();
    match error {
        NativeV2PlatformError::Busy => TargetAuthorityError::new(
            crate::native_v2_target_authority::TargetAuthorityErrorKind::Busy,
            message,
        ),
        NativeV2PlatformError::Admission(_)
        | NativeV2PlatformError::Environment(_)
        | NativeV2PlatformError::SubmissionIdentity
        | NativeV2PlatformError::Ledger(RunLedgerError::AdmittedRunTooLarge { .. }) => {
            TargetAuthorityError::invalid(message)
        }
        NativeV2PlatformError::Ledger(
            RunLedgerError::SubmissionConflict { .. } | RunLedgerError::RunIdConflict,
        ) => TargetAuthorityError::conflict(message),
        _ => TargetAuthorityError::unavailable(message),
    }
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum ProductionHostingError {
    #[error("native-v2 target storage could not be prepared")]
    Storage,
    #[error("native-v2 target ledger could not be opened")]
    Ledger,
    #[error("native-v2 capsule configuration is invalid")]
    CapsuleConfiguration,
    #[error("native-v2 target controller could not be started")]
    Controller,
}

fn prepare_storage_root(path: &std::path::Path) -> Result<PathBuf, ProductionHostingError> {
    let root = prepare_storage_parent(path)?;
    let runs = prepare_runs_directory(&root)?;
    set_traversable_directory(&runs).map_err(|_| ProductionHostingError::Storage)?;
    Ok(root)
}

pub(crate) fn prepare_storage_parent(
    path: &std::path::Path,
) -> Result<PathBuf, ProductionHostingError> {
    std::fs::create_dir_all(path).map_err(|_| ProductionHostingError::Storage)?;
    let root = canonical_directory(path)?;
    // The direct target's UI profile store shares this root.
    #[cfg(unix)]
    crate::native_v2_cli::secure_existing_profile_store(&root)
        .map_err(|_| ProductionHostingError::Storage)?;
    set_traversable_directory(&root).map_err(|_| ProductionHostingError::Storage)?;
    Ok(root)
}

fn prepare_runs_directory(root: &std::path::Path) -> Result<PathBuf, ProductionHostingError> {
    let runs = root.join("runs");
    std::fs::create_dir(&runs)
        .or_else(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                Ok(())
            } else {
                Err(error)
            }
        })
        .map_err(|_| ProductionHostingError::Storage)?;
    canonical_directory(&runs)?;
    Ok(runs)
}

fn canonical_directory(path: &std::path::Path) -> Result<PathBuf, ProductionHostingError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|_| ProductionHostingError::Storage)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(ProductionHostingError::Storage);
    }
    std::fs::canonicalize(path).map_err(|_| ProductionHostingError::Storage)
}

#[cfg(unix)]
fn prepare_production_ledger(path: &std::path::Path) -> Result<(), ProductionHostingError> {
    use std::ffi::OsString;
    use std::fs::OpenOptions;
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};

    fn secure_file(path: &std::path::Path, create: bool) -> Result<(), ProductionHostingError> {
        let mut options = OpenOptions::new();
        options
            .read(true)
            .mode(0o600)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK);
        if create {
            options.write(true).create(true);
        }
        let file = match options.open(path) {
            Ok(file) => file,
            Err(error) if !create && error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(ProductionHostingError::Ledger),
        };
        let metadata = file
            .metadata()
            .map_err(|_| ProductionHostingError::Ledger)?;
        if !metadata.is_file() || metadata.uid() != unsafe { libc::geteuid() } {
            return Err(ProductionHostingError::Ledger);
        }
        file.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|_| ProductionHostingError::Ledger)
    }

    secure_file(path, true)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar: OsString = path.as_os_str().to_owned();
        sidecar.push(suffix);
        secure_file(std::path::Path::new(&sidecar), false)?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn prepare_production_ledger(_path: &std::path::Path) -> Result<(), ProductionHostingError> {
    Ok(())
}

#[cfg(unix)]
fn set_traversable_directory(path: &std::path::Path) -> Result<(), std::io::Error> {
    use std::os::unix::fs::PermissionsExt as _;

    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o711))
}

#[cfg(not(unix))]
fn set_traversable_directory(_path: &std::path::Path) -> Result<(), std::io::Error> {
    Ok(())
}

impl Default for ProductionHostingConfig {
    fn default() -> Self {
        Self {
            subscription_wait: false,
            file_store: None,
            run_sizes: None,
            agent_context: None,
            mcp_resolver: None,
            memory_storage: None,
            memory_backend: None,
            operator_diagnostic_output: None,
            workspace_storage: None,
            workspace_files: None,
            workspace_checkpoint_opt_out: false,
            suspension: None,
            request_ask: false,
            delivery_validation: None,
            forge_network: std::collections::BTreeMap::new(),
            script_transport: std::collections::BTreeMap::new(),
            storage_root: PathBuf::from("/var/lib/zeroshot/native-v2"),
            copilot_executable: PathBuf::from("/usr/local/bin/copilot"),
            direct_chatgpt: None,
            codex_executable: PathBuf::from("/usr/local/bin/codex"),
            claude_executable: "/usr/local/bin/claude".to_owned(),
            claude_prefix_arguments: Vec::new(),
            claude_process_environment: ClaudeProcessEnvironment::default(),
            pi_executable: "/usr/local/bin/pi".to_owned(),
            pi_prefix_arguments: Vec::new(),
            pi_process_environment: PiProcessEnvironment::default(),
            antigravity_executable: PathBuf::from("/usr/local/bin/agy"),
            executable_search_path: "/usr/local/bin:/usr/bin:/bin".to_owned(),
            git_program: PathBuf::from("/usr/bin/git"),
            gh_program: PathBuf::from("/usr/bin/gh"),
            process_pool: HostedProcessPool::hosted_default(),
        }
    }
}

/// This process's forge proxy and CA settings, for a host whose forge HTTP follows the same
/// environment as its Git children.
#[must_use]
pub fn process_forge_network() -> std::collections::BTreeMap<String, String> {
    crate::source_code_provider::adapters::core::network::NETWORK_FIELDS
        .iter()
        .filter_map(|name| Some(((*name).to_owned(), std::env::var(name).ok()?)))
        .collect()
}

/// The local/direct host runs on its current resources rather than emulating machine shapes.
#[must_use]
pub fn host_run_sizes() -> TargetRunSizesDiscovery {
    let id = RunSize::new("host").expect("the host size ID is bounded");
    let descriptor = RunSizeDescriptor::new(
        id.clone(),
        "Uses the current host's CPU, memory and storage.",
    )
    .expect("the host size description is bounded");
    TargetRunSizesDiscovery::new(Some(id), vec![descriptor])
        .expect("the host catalog contains its unique default")
}

#[cfg(feature = "kubernetes")]
pub(crate) fn worker_index(root: &std::path::Path, id: &RunId) -> PathBuf {
    allocator::checkpoint_directory(root, id)
}

pub(crate) fn kubernetes_coordinator() -> bool {
    cfg!(feature = "kubernetes") && std::env::var_os("ZEROSHOT_KUBERNETES_CONFIG").is_some()
}

pub(crate) fn kubernetes_worker() -> bool {
    cfg!(feature = "kubernetes") && std::env::var_os("ZEROSHOT_KUBERNETES_WORKER").is_some()
}
