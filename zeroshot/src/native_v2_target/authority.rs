use async_trait::async_trait;
use openengine_cluster_protocol::{
    RunCheckpointsParams, RunCheckpointsResult, RunDiscardWorkspaceParams,
    RunDiscardWorkspaceResult, RunResumeParams, RunResumeResult,
};
use openengine_cluster_protocol::{
    ConnectionDeleteRequest, ConnectionDeleteResult, ConnectionListRequest, ConnectionListResult,
    ConnectionMutationResult, ConnectionSetRequest,
};
use openengine_cluster_protocol::{Stack, StackId, StackSubmitRequest};
use openengine_cluster_protocol::{
    RunForceParams, HostedRunListPageParams, RunLogEventNotification, RunLogsParams,
    RunStatusParams, RunSubmitResult, RunWatchParams, TargetOecpSessionRequest, TargetRunRequest,
};
use openengine_cluster_protocol::{
    RunProfile, RunProfileDefaultRequest, RunProfileDefaultResult, RunProfileDeleteResult,
    RunProfileListRequest, RunProfileListResult, RunProfileMutationResult, RunProfileRunRequest,
    RunProfileSelector, RunProfileSetRequest,
};
use zeroshot_engine::native_v2_cli::oecp::BoxedSubscription;
use zeroshot_engine::native_v2_cli::{
    CliRunForceResult, CliRunListResult, CliRunStatusResult, CliRunWatchEventNotification,
};

use super::{TargetAuthorityError, TargetOecpAccess, TargetRecord};

/// The external contract which hosting must implement before the native-v2 CLI can reach Platform.
#[async_trait]
pub trait TargetControlAuthority: Send + Sync {
    /// Bind a saved environment to one submission, including any replay of that submission.
    fn with_saved_environment(
        &self,
        _environment: zeroshot_engine::native_v2_cli::SavedEnvironment,
    ) -> Result<Self, TargetAuthorityError>
    where
        Self: Sized,
    {
        Err(TargetAuthorityError::new(
            "target does not support saved run environments",
        ))
    }

    async fn memory_export(
        &self,
        _target: &TargetRecord,
        _request: openengine_cluster_protocol::MemoryExportRequest,
    ) -> Result<openengine_cluster_protocol::MemoryExportResponse, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise openengine.memory-export/v1",
        ))
    }

    async fn release_staged_uploads(
        &self,
        _target: &TargetRecord,
        _uploads: &[zeroshot_engine::native_v2_files::FilePin],
    ) -> Result<(), TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target upload release is unavailable",
        ))
    }

    fn redact_error(&self, error: TargetAuthorityError) -> TargetAuthorityError {
        error
    }

    async fn review_cache_namespace(
        &self,
        _target: &TargetRecord,
        _github_token: Option<&str>,
    ) -> Result<Option<String>, TargetAuthorityError> {
        Ok(None)
    }

    async fn resolve_resource(
        &self,
        _target: &TargetRecord,
        _request: openengine_cluster_protocol::ResourceRequest,
        _runtime: &openengine_cluster_protocol::RuntimePlan,
    ) -> Result<Option<openengine_cluster_protocol::PreparedResource>, TargetAuthorityError> {
        Ok(None)
    }

    async fn resolve_review(
        &self,
        _target: &TargetRecord,
        _request: zeroshot_engine::native_v2_review::ReviewResolutionRequest,
        _access: zeroshot_engine::native_v2_review::ReviewResolutionAccess<'_>,
    ) -> Result<zeroshot_engine::native_v2_review::PreparedReview, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise task resolution",
        ))
    }

    async fn discover(
        &self,
        target: &TargetRecord,
    ) -> Result<
        Option<openengine_cluster_protocol::TargetExecutionCapabilities>,
        TargetAuthorityError,
    >;
    async fn run_sizes(
        &self,
        _target: &TargetRecord,
    ) -> Result<openengine_cluster_protocol::TargetRunSizesDiscovery, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise run sizes",
        ))
    }
    async fn login(&self, target: &TargetRecord) -> Result<(), TargetAuthorityError>;
    /// Delete locally stored authentication without contacting the target.
    async fn forget(&self, _target: &TargetRecord) -> Result<(), TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target credential cleanup is unavailable",
        ))
    }
    async fn default_resource_scope(
        &self,
        _target: &TargetRecord,
    ) -> Result<openengine_cluster_protocol::ConnectionScope, TargetAuthorityError> {
        Ok(openengine_cluster_protocol::ConnectionScope::User)
    }
    async fn management(
        &self,
        _target: &TargetRecord,
        _request: zeroshot_engine::native_v2_cli::ManagementRequest,
    ) -> Result<zeroshot_engine::native_v2_cli::ManagementResponse, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not support this management operation",
        ))
    }
    async fn delegation(
        &self,
        _target: &TargetRecord,
        _action: zeroshot_engine::native_v2_cli::DelegationAction,
    ) -> Result<zeroshot_engine::native_v2_cli::DelegationResult, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise delegation management",
        ))
    }
    async fn submit(
        &self,
        target: &TargetRecord,
        request: &TargetRunRequest,
    ) -> Result<RunSubmitResult, TargetAuthorityError>;
    /// Revalidate the selected direct routes against the same discovery used for submission.
    async fn submit_planned(
        &self,
        target: &TargetRecord,
        request: &TargetRunRequest,
        credentials: Option<&crate::native_v2_cli::DirectCredentials>,
    ) -> Result<RunSubmitResult, TargetAuthorityError> {
        if credentials.is_some() {
            return Err(TargetAuthorityError::new(
                "direct credential routing is unavailable",
            ));
        }
        self.submit(target, request).await
    }
    async fn oecp_session(
        &self,
        target: &TargetRecord,
        request: &TargetOecpSessionRequest,
    ) -> Result<TargetOecpAccess, TargetAuthorityError>;
    async fn workspace_recovery_session(
        &self,
        _target: &TargetRecord,
        _request: &TargetOecpSessionRequest,
    ) -> Result<TargetOecpAccess, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise workspace recovery",
        ))
    }
    async fn validate_run_suspension(
        &self,
        _target: &TargetRecord,
    ) -> Result<(), TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise openengine.run-suspension/v1",
        ))
    }

    async fn validate_resume_runtime(
        &self,
        _target: &TargetRecord,
        _runtime: &openengine_cluster_protocol::RunResumeRuntime,
    ) -> Result<(), TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise openengine.resume-runtime/v1",
        ))
    }

    async fn validate_request_ask(
        &self,
        _target: &TargetRecord,
    ) -> Result<(), TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise openengine.request-ask/v1",
        ))
    }

    async fn validate_request_inbox(
        &self,
        _target: &TargetRecord,
    ) -> Result<(), TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise openengine.request-inbox/v1",
        ))
    }

    async fn steering_session(
        &self,
        _target: &TargetRecord,
        _request: &TargetOecpSessionRequest,
    ) -> Result<TargetOecpAccess, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise steering",
        ))
    }

    async fn run_suspension_session(
        &self,
        _target: &TargetRecord,
        _request: &openengine_cluster_protocol::TargetOecpSessionRequest,
    ) -> Result<TargetOecpAccess, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise openengine.run-suspension/v1",
        ))
    }

    async fn request_ask_session(
        &self,
        _target: &TargetRecord,
        _request: &openengine_cluster_protocol::TargetOecpSessionRequest,
    ) -> Result<TargetOecpAccess, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise openengine.request-ask/v1",
        ))
    }

    async fn log_selection_session(
        &self,
        _target: &TargetRecord,
        _request: &openengine_cluster_protocol::TargetOecpSessionRequest,
    ) -> Result<TargetOecpAccess, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise openengine.log-selection/v1",
        ))
    }

    async fn run_vectors_session(
        &self,
        _target: &TargetRecord,
        _request: &openengine_cluster_protocol::TargetOecpSessionRequest,
    ) -> Result<TargetOecpAccess, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise openengine.run-vectors/v1",
        ))
    }

    async fn workspace_checkpoints_session(
        &self,
        _target: &TargetRecord,
        _request: &TargetOecpSessionRequest,
    ) -> Result<TargetOecpAccess, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise workspace checkpoints",
        ))
    }
    async fn connection_list(
        &self,
        target: &TargetRecord,
        request: ConnectionListRequest,
    ) -> Result<ConnectionListResult, TargetAuthorityError>;
    async fn connection_set(
        &self,
        target: &TargetRecord,
        request: ConnectionSetRequest,
    ) -> Result<ConnectionMutationResult, TargetAuthorityError>;
    async fn connection_delete(
        &self,
        target: &TargetRecord,
        request: ConnectionDeleteRequest,
    ) -> Result<ConnectionDeleteResult, TargetAuthorityError>;
    async fn profile_list(
        &self,
        _target: &TargetRecord,
        _request: RunProfileListRequest,
    ) -> Result<RunProfileListResult, TargetAuthorityError> {
        profile_unavailable()
    }
    async fn defers_provider_access(
        &self,
        _target: &TargetRecord,
    ) -> Result<bool, TargetAuthorityError> {
        Ok(false)
    }

    async fn validate_runtime_capabilities(
        &self,
        _target: &TargetRecord,
        runtime: &openengine_cluster_protocol::RuntimePlan,
    ) -> Result<(), TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            if runtime.global_agents().postmortem.runtime.is_some() {
                "target does not advertise openengine.postmortem-runtime/v1"
            } else {
                "target does not advertise openengine.script-bindings/v1"
            },
        ))
    }

    async fn validate_profile_imports(
        &self,
        _target: &TargetRecord,
    ) -> Result<(), TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise openengine.saved-profile-imports/v1",
        ))
    }

    async fn profile_show(
        &self,
        _target: &TargetRecord,
        _selector: RunProfileSelector,
    ) -> Result<RunProfile, TargetAuthorityError> {
        profile_unavailable()
    }
    async fn profile_set(
        &self,
        _target: &TargetRecord,
        _request: RunProfileSetRequest,
    ) -> Result<RunProfileMutationResult, TargetAuthorityError> {
        profile_unavailable()
    }
    async fn profile_delete(
        &self,
        _target: &TargetRecord,
        _selector: RunProfileSelector,
    ) -> Result<RunProfileDeleteResult, TargetAuthorityError> {
        profile_unavailable()
    }
    async fn profile_default(
        &self,
        _target: &TargetRecord,
        _request: RunProfileDefaultRequest,
    ) -> Result<RunProfileDefaultResult, TargetAuthorityError> {
        profile_unavailable()
    }
    async fn profile_run(
        &self,
        _target: &TargetRecord,
        _request: &RunProfileRunRequest,
    ) -> Result<RunSubmitResult, TargetAuthorityError> {
        Err(TargetAuthorityError::new("profile runs are unavailable"))
    }
    async fn stack_submit(
        &self,
        _target: &TargetRecord,
        _request: &StackSubmitRequest,
    ) -> Result<Stack, TargetAuthorityError> {
        stack_unavailable()
    }
    async fn stack_status(
        &self,
        _target: &TargetRecord,
        _stack_id: &StackId,
    ) -> Result<Stack, TargetAuthorityError> {
        stack_unavailable()
    }
    async fn stack_force(
        &self,
        _target: &TargetRecord,
        _stack_id: &StackId,
    ) -> Result<Stack, TargetAuthorityError> {
        stack_unavailable()
    }
    async fn workspace_preservation(
        &self,
        _target: &TargetRecord,
    ) -> Result<bool, TargetAuthorityError> {
        Ok(false)
    }

    async fn hosted_recovery_version(
        &self,
        _target: &TargetRecord,
    ) -> Result<Option<openengine_cluster_protocol::HostedRecoveryVersion>, TargetAuthorityError>
    {
        Err(TargetAuthorityError::new(
            "target does not advertise hosted recovery",
        ))
    }
    async fn hosted_resume_v2(
        &self,
        _target: &TargetRecord,
        _params: openengine_cluster_protocol::HostedRunResumeParams,
    ) -> Result<openengine_cluster_protocol::HostedRunResumeResult, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise hosted recovery",
        ))
    }
    async fn hosted_checkpoints_v2(
        &self,
        _target: &TargetRecord,
        _params: openengine_cluster_protocol::RunCheckpointsParams,
    ) -> Result<openengine_cluster_protocol::HostedRunCheckpointsResult, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise hosted recovery",
        ))
    }
    async fn hosted_run_resume(
        &self,
        _target: &TargetRecord,
        _params: RunResumeParams,
    ) -> Result<RunResumeResult, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise workspace recovery",
        ))
    }
    async fn hosted_run_export_workspace(
        &self,
        _target: &TargetRecord,
        _params: openengine_cluster_protocol::RunExportWorkspaceParams,
    ) -> Result<zeroshot_engine::native_v2_cli::WorkspaceExportStream, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise workspace export",
        ))
    }
    async fn hosted_run_suspend(
        &self,
        _target: &TargetRecord,
        _params: openengine_cluster_protocol::RunSuspendParams,
    ) -> Result<Option<CliRunStatusResult>, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise openengine.run-suspension/v1",
        ))
    }

    async fn hosted_run_vectors(
        &self,
        _target: &TargetRecord,
        _params: openengine_cluster_protocol::RunVectorsParams,
    ) -> Result<Option<openengine_cluster_protocol::RunVectorsResult>, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise openengine.run-vectors/v1",
        ))
    }

    async fn hosted_inbox_show(
        &self,
        _target: &TargetRecord,
        _params: openengine_cluster_protocol::InboxShowParams,
    ) -> Result<Option<openengine_cluster_protocol::InboxShowResult>, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise openengine.run-vectors/v1",
        ))
    }

    async fn hosted_inbox_list(
        &self,
        _target: &TargetRecord,
        _params: openengine_cluster_protocol::InboxListParams,
    ) -> Result<Option<openengine_cluster_protocol::InboxListResult>, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise openengine.run-vectors/v1",
        ))
    }

    async fn hosted_run_vector(
        &self,
        _target: &TargetRecord,
        _params: openengine_cluster_protocol::RunVectorParams,
    ) -> Result<Option<openengine_cluster_protocol::RunVectorResult>, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise openengine.run-vectors/v1",
        ))
    }

    async fn hosted_run_checkpoints(
        &self,
        _target: &TargetRecord,
        _params: RunCheckpointsParams,
    ) -> Result<RunCheckpointsResult, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise workspace checkpoints",
        ))
    }
    async fn hosted_run_discard_workspace(
        &self,
        _target: &TargetRecord,
        _params: RunDiscardWorkspaceParams,
    ) -> Result<RunDiscardWorkspaceResult, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "target does not advertise workspace recovery",
        ))
    }
    async fn hosted_run_list(
        &self,
        target: &TargetRecord,
        params: HostedRunListPageParams,
    ) -> Result<CliRunListResult, TargetAuthorityError>;
    async fn hosted_run_status(
        &self,
        target: &TargetRecord,
        params: RunStatusParams,
    ) -> Result<CliRunStatusResult, TargetAuthorityError>;
    async fn hosted_run_watch(
        &self,
        target: &TargetRecord,
        params: RunWatchParams,
    ) -> Result<BoxedSubscription<CliRunWatchEventNotification>, TargetAuthorityError>;
    async fn hosted_run_logs(
        &self,
        target: &TargetRecord,
        params: RunLogsParams,
    ) -> Result<BoxedSubscription<RunLogEventNotification>, TargetAuthorityError>;
    async fn hosted_run_force(
        &self,
        target: &TargetRecord,
        params: RunForceParams,
    ) -> Result<CliRunForceResult, TargetAuthorityError>;
}

fn stack_unavailable<T>() -> Result<T, TargetAuthorityError> {
    Err(TargetAuthorityError::new("hosted stacks are unavailable"))
}

fn profile_unavailable<T>() -> Result<T, TargetAuthorityError> {
    Err(TargetAuthorityError::new(
        "profile management is unavailable",
    ))
}
