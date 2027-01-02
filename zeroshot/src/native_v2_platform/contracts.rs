use super::*;

/// Host-proven public admission facts, separate from a private worker's runtime input.
/// Only the authenticating host may construct these facts; never populate them from public
/// submission fields. `run_id` does not replace the private task or its file ownership.
pub struct RunAdmissionOrigin {
    pub run_id: RunId,
    pub original_input: Option<serde_json::Value>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlatformRunReceipt {
    pub run_id: RunId,
    pub deduped: bool,
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum CapsuleAllocationUnavailable {
    #[error("capsule allocation is unavailable")]
    Runtime,
    #[error("source checkout failed: repository access, branch, or revision is unavailable")]
    SourceCheckout,
    #[error(
        "GitHub repository access unavailable. Check the repository name and grant the target access to private repositories."
    )]
    GitHubAccess,
    #[error("context repository checkout failed; inspect the operator diagnostic")]
    ContextCheckout,
    #[error("environment setup failed; inspect the preparation log")]
    EnvironmentSetup,
    #[error("environment startup failed; inspect the preparation log")]
    EnvironmentStartup,
}

impl CapsuleAllocationUnavailable {
    #[must_use]
    pub const fn failure_code(self) -> &'static str {
        match self {
            Self::Runtime => "runtime_unavailable",
            Self::SourceCheckout => "source_checkout_unavailable",
            Self::GitHubAccess => "github_repository_access_unavailable",
            Self::ContextCheckout => "context_checkout_unavailable",
            Self::EnvironmentSetup => "environment_setup_failed",
            Self::EnvironmentStartup => "environment_startup_failed",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
#[error("exclusive controller authority is unavailable")]
pub struct ControllerClaimUnavailable;

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
#[error("capsule destruction could not be confirmed")]
pub struct CapsuleCleanupUnavailable;

/// Distinguishes a safely settled retained allocation failure from unconfirmed cleanup.
///
/// A settled failure leaves no live capsule and one durable recovery owner for the workspace.
/// Cleanup failure keeps the successor nonterminal so replacement-controller reconciliation can
/// confirm runtime cleanup before recording a terminal result.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum RetainedAllocationUnavailable {
    #[error(transparent)]
    Settled(#[from] CapsuleAllocationUnavailable),
    #[error(transparent)]
    CleanupUnconfirmed(#[from] CapsuleCleanupUnavailable),
}

/// Opaque acknowledgement from allocator authority that the disposable runtime no longer exists.
///
/// For a live capsule this follows successful destruction. After an observed connection loss the
/// same receipt confirms that allocator authority observes the capsule absent; loss therefore
/// cannot strand an otherwise terminalizable run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CapsuleDestroyed {
    _closed: (),
}

impl CapsuleDestroyed {
    #[must_use]
    pub const fn confirmed() -> Self {
        Self { _closed: () }
    }
}

#[async_trait]
pub trait CapsuleCleanup: Send + Sync {
    async fn destroy_or_confirm_absent(
        &self,
        exit: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable>;
}

pub struct AllocatedCapsule {
    /// Private, allocation-scoped operations used by the supervisor for run invocations.
    pub launch_controller: Option<Arc<dyn crate::native_v2_request::launch::RunLaunchController>>,
    /// Private acceptance context for the host-restored answer in `vector_seed`.
    pub request_continuation: Option<crate::native_v2_hosting::HostedRequestContinuation>,
    pub file_publisher: Option<Arc<dyn crate::native_v2_files::publication::RunFilePublisher>>,
    pub vector_seed: Vec<openengine_cluster_protocol::RunVector>,
    pub checkpoints: Option<Arc<dyn crate::native_v2_supervisor::checkpoints::RunCheckpointStore>>,
    pub execution_seed: Vec<crate::full_v1_reducer::DurableExecution>,
    pub runner: Arc<dyn NodeRunner>,
    pub loss: watch::Receiver<bool>,
    pub node_instance_floor: u64,
    pub cleanup: Arc<dyn CapsuleCleanup>,
}

impl AllocatedCapsule {
    #[must_use]
    pub fn new(
        runner: Arc<dyn NodeRunner>,
        loss: watch::Receiver<bool>,
        cleanup: Arc<dyn CapsuleCleanup>,
    ) -> Self {
        Self {
            launch_controller: None,
            request_continuation: None,
            runner,
            file_publisher: None,
            loss,
            cleanup,
            checkpoints: None,
            execution_seed: Vec::new(),
            node_instance_floor: Default::default(),
            vector_seed: Vec::new(),
        }
    }
}

/// Existing workspace checkpoint authority held exclusively for the recovery handoff.
pub struct RecoveredBranchCheckpoints {
    pub checkpoints: Arc<dyn crate::native_v2_supervisor::checkpoints::RunCheckpointStore>,
    pub workspace_claim: Option<Box<dyn ExclusiveControllerClaim>>,
}

/// Host-confirmed committed files and the existing checkpoint authority for startup replay.
/// No provider session, source checkout or replacement capsule is allocated.
pub struct RecoveredFilePublication {
    pub files: openengine_cluster_protocol::PublishedFiles,
    pub checkpoints: Arc<dyn crate::native_v2_supervisor::checkpoints::RunCheckpointStore>,
}

/// Run-owned preparation output. Implementations persist safe lines before returning.
#[async_trait]
pub trait PreparationProgress: Send + Sync {
    async fn log(&self, line: &str) -> Result<(), CapsuleAllocationUnavailable>;
}

#[derive(Clone)]
pub struct CapsulePreparation {
    pub environment: RunEnvironment,
    pub progress: Arc<dyn PreparationProgress>,
}

impl CapsulePreparation {
    pub fn quiet(
        runtime: &crate::native_v2_contract::RuntimePlan,
    ) -> Result<Self, crate::native_v2_supervisor::RunEnvironmentError> {
        Ok(Self {
            environment: RunEnvironment::exact(runtime, None, Default::default())?,
            progress: Arc::new(QuietPreparation),
        })
    }
}

struct QuietPreparation;

#[async_trait]
impl PreparationProgress for QuietPreparation {
    async fn log(&self, _line: &str) -> Result<(), CapsuleAllocationUnavailable> {
        Ok(())
    }
}

/// Ephemeral checkout and forge authority, excluded from immutable run state, with the
/// host-selected author and co-author of commits created by delivery.
#[derive(Clone, Default)]
pub struct RunSourceCredentials {
    pub github_token: Option<String>,
    pub git_credentials: Option<openengine_cluster_protocol::GitTransportCredentials>,
    pub commit_identity: Option<openengine_cluster_protocol::CommitIdentity>,
    pub commit_co_author: Option<openengine_cluster_protocol::CommitIdentity>,
}

impl std::fmt::Debug for RunSourceCredentials {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RunSourceCredentials")
            .field(
                "github_token",
                &self.github_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("git_credentials", &self.git_credentials)
            .field("commit_identity", &self.commit_identity)
            .field("commit_co_author", &self.commit_co_author)
            .finish()
    }
}

pub struct CapsuleAllocationRequest<'a> {
    pub run_id: &'a RunId,
    pub admitted: &'a AdmittedRun,
    pub github_token: Option<&'a str>,
    pub git_credentials: Option<&'a openengine_cluster_protocol::GitTransportCredentials>,
    pub commit_identity: Option<&'a openengine_cluster_protocol::CommitIdentity>,
    pub commit_co_author: Option<&'a openengine_cluster_protocol::CommitIdentity>,
    pub preparation: CapsulePreparation,
}

/// A retained workspace handoff must validate the file choice before changing ownership.
pub struct RetainedWorkspaceReservation<'a> {
    pub source_run_id: &'a RunId,
    pub run_id: &'a RunId,
    pub selection: &'a crate::native_v2_supervisor::checkpoints::CheckpointRestoreSelection,
    pub restore_workspace: bool,
}

pub struct RetainedAllocationRequest<'a> {
    pub restore_workspace: bool,
    pub preparation: CapsulePreparation,
    pub selection: crate::native_v2_supervisor::checkpoints::CheckpointRestoreSelection,
    pub source_run_id: &'a RunId,
    pub run_id: &'a RunId,
    pub admitted: &'a AdmittedRun,
    pub github_token: Option<&'a str>,
    pub git_credentials: Option<&'a openengine_cluster_protocol::GitTransportCredentials>,
    pub commit_identity: Option<&'a openengine_cluster_protocol::CommitIdentity>,
    pub commit_co_author: Option<&'a openengine_cluster_protocol::CommitIdentity>,
}

/// Allocator-owned proof that this is the only active controller for one run.
///
/// The allocator must keep the claim exclusive until the last reference is dropped. This is a
/// hosting authority contract, not a product-local distributed lease implementation.
pub trait ExclusiveControllerClaim: Send + Sync {}

#[async_trait]
pub trait CapsuleAllocator: Send + Sync {
    /// Seal wake intake before starting the graph once the restored part has prepared all answers.
    async fn try_seal_request_answers(
        &self,
        _run_id: &RunId,
        _expected_count: usize,
    ) -> Result<crate::native_v2_hosting::HostedWakeAnswers, CapsuleAllocationUnavailable> {
        Ok(crate::native_v2_hosting::HostedWakeAnswers::Sealed)
    }

    /// Whether the allocator runs an environment teardown script as part of cleanup.
    fn supports_environment_teardown(&self) -> bool {
        false
    }

    /// Independent opt-in for human requests; requires suspension-capable checkpoint storage.
    fn supports_request_ask(&self) -> bool {
        false
    }

    /// Freeze explicit answer file selections under the already serialized winner transaction.
    async fn accept_answer_files(
        &self,
        request: crate::native_v2_files::inputs::InputAdmission<'_>,
    ) -> Result<crate::native_v2_files::inputs::FrozenFileInputs, String> {
        let mut value = request.value.clone();
        crate::native_v2_files::inputs::visit(request.schema, &mut value, "", &mut |_, _| {
            Err("host does not enable file inputs".to_owned())
        })?;
        Ok(crate::native_v2_files::inputs::FrozenFileInputs {
            run_id: request.run_id.clone(),
            value,
            claim: None,
        })
    }

    /// Make frozen answer inputs available to a branch continuing in its current workspace.
    async fn materialize_answer_files(
        &self,
        _run_id: &RunId,
    ) -> Result<Vec<std::path::PathBuf>, String> {
        Err("host does not support live file answers".into())
    }

    /// Reclaim private upload handles after acceptance or refusal; accepted bytes have own pins.
    async fn release_answer_uploads(
        &self,
        _schema: &openengine_cluster_protocol::PayloadType,
        _value: &serde_json::Value,
    ) {
    }

    /// Confirmed refusal before successor admission releases only that attempt's private pins.
    async fn release_unadmitted_answer(
        &self,
        _claim: &crate::native_v2_files::inputs::FileInputClaim,
    ) {
    }

    /// A refused same-part answer may already have transferred its input root to a live writer.
    async fn release_live_answer(
        &self,
        _part: &RunId,
        claim: &crate::native_v2_files::inputs::FileInputClaim,
    ) {
        self.release_unadmitted_answer(claim).await;
    }

    /// None refuses suspension and wait plans; hosts with remote storage explicitly opt in.
    fn suspension_policy(&self) -> Option<crate::native_v2_wait::WaitPolicy> {
        None
    }

    /// Authenticated, unsupported-by-default inbox matching port for this allocation.
    fn request_inbox_storage(
        &self,
    ) -> Option<Arc<dyn crate::native_v2_hosting::HostedWorkspaceStorage>> {
        None
    }

    /// How long a newly issued human request can keep an otherwise idle capsule running.
    fn request_grace(&self) -> std::time::Duration {
        std::time::Duration::ZERO
    }

    /// Whether suspension leaves this controller's ledger authoritative for continuation.
    /// Only stores whose `suspend` publishes nothing may retain suspended steering admission.
    /// This policy also applies after the live engine is removed or the controller restarts.
    fn retains_suspended_ledger(&self) -> bool {
        false
    }

    /// Acquires exclusive controller authority for the supplied public run identity.
    async fn claim_controller(
        &self,
        run_id: &RunId,
    ) -> Result<Arc<dyn ExclusiveControllerClaim>, ControllerClaimUnavailable>;

    /// Retains cleanup authority by run identity before starting runtime processes, including
    /// when this future is cancelled or returns an error. The caller must confirm destruction
    /// through [`Self::destroy_or_confirm_absent`] before recording a terminal allocation failure.
    /// Once allocation succeeds, cleanup authority is also carried by [`AllocatedCapsule`].
    async fn allocate(
        &self,
        request: CapsuleAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, CapsuleAllocationUnavailable>;

    /// Destroys an allocator-known capsule for a controller-reconstructed run, or confirms that
    /// it is already absent. This operation never allocates a replacement.
    async fn destroy_or_confirm_absent(
        &self,
        run_id: &RunId,
        exit: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable>;

    /// Reopen the workspace of an exclusively claimed, provably parked run without
    /// launching workers. The caller keeps the workspace claim through durable suspension.
    async fn recover_parked_checkpoints(
        &self,
        _stored: &crate::v2_run_ledger::StoredRun,
    ) -> Result<Option<RecoveredBranchCheckpoints>, CapsuleAllocationUnavailable> {
        Ok(None)
    }

    /// Recover only an already committed logical breakpoint, without recapturing current bytes.
    async fn recover_file_publication(
        &self,
        _stored: &crate::v2_run_ledger::StoredRun,
        _request: &crate::native_v2_files::publication::FilePublication,
    ) -> Result<Option<RecoveredFilePublication>, CapsuleAllocationUnavailable> {
        Ok(None)
    }

    /// Check host-managed MCP bindings before admitting a successor or moving its workspace.
    /// Local harnesses manage their own logins. Errors must be safe to show to the caller.
    fn preflight_resume_mcp(
        &self,
        _successor: &RunId,
        _admitted: &AdmittedRun,
    ) -> Result<(), String> {
        Ok(())
    }

    /// Durably reserves the retained workspace for one successor before resume is acknowledged.
    /// This performs the existing ownership handoff without credentials or runtime preparation.
    async fn reserve_retained_workspace(
        &self,
        _request: RetainedWorkspaceReservation<'_>,
    ) -> Result<(), RetainedAllocationUnavailable> {
        Err(CapsuleAllocationUnavailable::Runtime.into())
    }

    /// Prepares the successor using its reserved retained workspace.
    async fn allocate_from_retained(
        &self,
        _request: RetainedAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, RetainedAllocationUnavailable> {
        Err(CapsuleAllocationUnavailable::Runtime.into())
    }

    async fn workspace_recovery(
        &self,
        _run_id: &RunId,
    ) -> openengine_cluster_protocol::WorkspaceRecovery {
        Default::default()
    }

    /// Recovery links after the workspace handoff commits. Storage adapters that
    /// publish a provisional claim override this separately from control fencing.
    async fn committed_recovery(
        &self,
        id: &RunId,
    ) -> openengine_cluster_protocol::WorkspaceRecovery {
        self.workspace_recovery(id).await
    }

    /// Reconcile predecessor ledger facts into the existing lineage before any successor claim.
    /// This must not capture workspace bytes or restore graph execution history.
    async fn retain_delivery_state(
        &self,
        _run_id: &RunId,
        _state: &crate::native_v2_contract::DeliveryCheckpoint,
    ) -> Result<(), crate::native_v2_supervisor::checkpoints::CheckpointError> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "delivery recovery storage is unavailable",
        )
        .into())
    }

    async fn surviving_checkpoints(
        &self,
        _timeline: &crate::native_v2_observability::history::timeline::RunHistoryTimeline,
        params: openengine_cluster_protocol::RunCheckpointsParams,
    ) -> Result<
        openengine_cluster_protocol::RunCheckpointsResult,
        crate::native_v2_supervisor::checkpoints::CheckpointError,
    > {
        self.checkpoints(params).await
    }

    async fn checkpoint_history_through(
        &self,
        _run_id: &RunId,
        _id: &openengine_cluster_protocol::CheckpointId,
    ) -> Result<
        openengine_cluster_protocol::Cursor,
        crate::native_v2_supervisor::checkpoints::CheckpointError,
    > {
        Err(std::io::Error::other("exact checkpoint history is unavailable").into())
    }

    async fn checkpoints(
        &self,
        _params: openengine_cluster_protocol::RunCheckpointsParams,
    ) -> Result<
        openengine_cluster_protocol::RunCheckpointsResult,
        crate::native_v2_supervisor::checkpoints::CheckpointError,
    > {
        Err(crate::native_v2_supervisor::checkpoints::CheckpointError(
            std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "workspace checkpoints are unavailable",
            ),
        ))
    }

    async fn discard_workspace(&self, _run_id: &RunId) -> Result<bool, CapsuleCleanupUnavailable> {
        Ok(false)
    }
}
