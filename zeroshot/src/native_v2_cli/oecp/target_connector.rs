use std::sync::Arc;

use async_trait::async_trait;
use openengine_cluster_client::SubscriptionTransport;
use openengine_cluster_protocol::{
    ConnectionDeleteRequest, ConnectionDeleteResult, ConnectionListRequest, ConnectionListResult,
    ConnectionMutationResult, ConnectionSetRequest, Stack, StackId, RunForceParams,
    RunConnectionRequirements, HostedRunListPageParams, RunLogEventNotification, RunLogsParams,
    RunProfile, RunProfileDefaultRequest, RunProfileDefaultResult, RunProfileDeleteResult,
    RunProfileListRequest, RunProfileListResult, RunProfileMutationResult, RunProfileSelector,
    RuntimePlan, RunProfileSetRequest, RunResumeParams, RunStatusParams, RunSubmitResult,
    RunWatchParams,
};

use super::BoxedSubscription;
use crate::native_v2_cli::{
    CliRunForceResult, CliRunListResult, CliRunStatusResult, CliRunWatchEventNotification,
    NativeV2CliError, PreparedStackRequest, PreparedRunRequest, TargetAdd,
};

/// Exact declarations staged before a recovery request. Some are owned by the
/// target and consequently absent from the transient credential payload.
pub struct RecoveryTransition {
    pub registration_id: String,
    pub previous: RunConnectionRequirements,
    pub replacement: RunConnectionRequirements,
}

/// Named-target authority. The CLI does not interpret login credentials or runtime configuration.
#[async_trait]
pub trait TargetConnector: Send + Sync {
    async fn memory_export(
        &self,
        _target: &str,
        _request: openengine_cluster_protocol::MemoryExportRequest,
    ) -> Result<openengine_cluster_protocol::MemoryExportResponse, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise openengine.memory-export/v1".into(),
        ))
    }

    type Transport: SubscriptionTransport + Send + Sync + 'static;

    async fn connect_log_selection(
        &self,
        _name: &str,
        _run_id: openengine_cluster_protocol::RunId,
    ) -> Result<Arc<Self::Transport>, NativeV2CliError> {
        Err(NativeV2CliError::Target("--no-follow and --tail require a direct target advertising openengine.log-selection/v1".into()))
    }

    async fn release_staged_uploads(
        &self,
        _name: &str,
        _uploads: &[crate::native_v2_files::FilePin],
    ) -> Result<(), NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target upload release is unavailable".into(),
        ))
    }

    async fn profile_retry_namespace(
        &self,
        _name: &str,
    ) -> Result<Option<String>, NativeV2CliError> {
        Ok(None)
    }

    async fn review_cache_namespace(
        &self,
        _name: &str,
        _github_token: Option<&str>,
    ) -> Result<Option<String>, NativeV2CliError> {
        Ok(None)
    }

    async fn resolve_resource(
        &self,
        _name: &str,
        _request: openengine_cluster_protocol::ResourceRequest,
        _runtime: &openengine_cluster_protocol::RuntimePlan,
    ) -> Result<Option<openengine_cluster_protocol::PreparedResource>, NativeV2CliError> {
        Ok(None)
    }

    async fn resolve_review(
        &self,
        _name: &str,
        _request: crate::native_v2_review::ReviewResolutionRequest,
        _access: crate::native_v2_review::ReviewResolutionAccess<'_>,
    ) -> Result<crate::native_v2_review::PreparedReview, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise task resolution".to_owned(),
        ))
    }

    async fn add(&self, request: TargetAdd) -> Result<(), NativeV2CliError>;
    async fn login(&self, name: &str) -> Result<(), NativeV2CliError>;
    async fn list(&self) -> Result<Vec<crate::native_v2_cli::NamedTarget>, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target inventory is unavailable".to_owned(),
        ))
    }
    async fn remove(
        &self,
        _name: &str,
    ) -> Result<crate::native_v2_cli::TargetRemoveResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target removal is unavailable".to_owned(),
        ))
    }
    async fn sizes(
        &self,
        _name: &str,
    ) -> Result<openengine_cluster_protocol::TargetRunSizesDiscovery, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise run sizes".to_owned(),
        ))
    }
    async fn default_resource_scope(
        &self,
        _name: &str,
    ) -> Result<openengine_cluster_protocol::ConnectionScope, NativeV2CliError> {
        Ok(openengine_cluster_protocol::ConnectionScope::User)
    }
    async fn management(
        &self,
        _target: &str,
        _request: crate::native_v2_cli::ManagementRequest,
    ) -> Result<crate::native_v2_cli::ManagementResponse, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not support this management operation".to_owned(),
        ))
    }

    async fn delegation(
        &self,
        _command: crate::native_v2_cli::DelegationCommand,
    ) -> Result<crate::native_v2_cli::DelegationResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise delegation management".to_owned(),
        ))
    }
    async fn connection_list(
        &self,
        name: &str,
        request: ConnectionListRequest,
    ) -> Result<ConnectionListResult, NativeV2CliError>;
    async fn connection_set(
        &self,
        name: &str,
        request: ConnectionSetRequest,
    ) -> Result<ConnectionMutationResult, NativeV2CliError>;
    async fn connection_delete(
        &self,
        name: &str,
        request: ConnectionDeleteRequest,
    ) -> Result<ConnectionDeleteResult, NativeV2CliError>;
    async fn profile_list(
        &self,
        name: &str,
        request: RunProfileListRequest,
    ) -> Result<RunProfileListResult, NativeV2CliError>;
    async fn defers_provider_access(&self, _target: &str) -> Result<bool, NativeV2CliError> {
        Ok(false)
    }

    async fn validate_runtime_capabilities(
        &self,
        _target: &str,
        runtime: &RuntimePlan,
    ) -> Result<(), NativeV2CliError> {
        Err(crate::native_v2_cli::unsupported_runtime(runtime))
    }

    async fn validate_profile_imports(&self, _name: &str) -> Result<(), NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise openengine.saved-profile-imports/v1".into(),
        ))
    }

    async fn profile_show(
        &self,
        name: &str,
        selector: RunProfileSelector,
    ) -> Result<RunProfile, NativeV2CliError>;
    async fn profile_set(
        &self,
        name: &str,
        request: RunProfileSetRequest,
    ) -> Result<RunProfileMutationResult, NativeV2CliError>;
    async fn profile_delete(
        &self,
        name: &str,
        selector: RunProfileSelector,
    ) -> Result<RunProfileDeleteResult, NativeV2CliError>;
    async fn profile_default(
        &self,
        name: &str,
        request: RunProfileDefaultRequest,
    ) -> Result<RunProfileDefaultResult, NativeV2CliError>;
    async fn stack_submit(
        &self,
        _name: &str,
        _request: PreparedStackRequest,
    ) -> Result<Stack, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise stacks".to_owned(),
        ))
    }
    async fn stack_status(
        &self,
        _name: &str,
        _stack_id: StackId,
    ) -> Result<Stack, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise stacks".to_owned(),
        ))
    }
    async fn stack_force(
        &self,
        _name: &str,
        _stack_id: StackId,
    ) -> Result<Stack, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise stacks".to_owned(),
        ))
    }
    /// One native run request. The CLI's prepared submission path owns keyed replays.
    async fn submit_once(
        &self,
        _name: &str,
        _request: &openengine_cluster_protocol::TargetRunRequest,
    ) -> Result<RunSubmitResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "native submission is unavailable".to_owned(),
        ))
    }

    async fn submit(
        &self,
        name: &str,
        request: PreparedRunRequest,
    ) -> Result<RunSubmitResult, NativeV2CliError>;
    async fn connect(
        &self,
        name: &str,
        run_id: Option<openengine_cluster_protocol::RunId>,
    ) -> Result<Arc<Self::Transport>, NativeV2CliError>;
    async fn validate_run_suspension(&self, _name: &str) -> Result<(), NativeV2CliError> {
        Ok(())
    }

    async fn connect_steering(
        &self,
        _name: &str,
        _run_id: openengine_cluster_protocol::RunId,
    ) -> Result<Arc<Self::Transport>, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise steering".to_owned(),
        ))
    }

    async fn connect_run_suspension(
        &self,
        _name: &str,
        _run_id: openengine_cluster_protocol::RunId,
    ) -> Result<Arc<Self::Transport>, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise RUN_SUSPENSION".to_owned(),
        ))
    }

    async fn validate_request_ask(&self, _name: &str) -> Result<(), NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise openengine.request-ask/v1".to_owned(),
        ))
    }
    async fn connect_request_ask(
        &self,
        _name: &str,
        _run_id: Option<openengine_cluster_protocol::RunId>,
    ) -> Result<Arc<Self::Transport>, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise openengine.request-ask/v1".to_owned(),
        ))
    }
    async fn connect_run_vectors(
        &self,
        _name: &str,
        _run_id: openengine_cluster_protocol::RunId,
    ) -> Result<Arc<Self::Transport>, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise RUN_VECTORS".to_owned(),
        ))
    }

    async fn connect_workspace_checkpoints(
        &self,
        _name: &str,
        _run_id: openengine_cluster_protocol::RunId,
    ) -> Result<Arc<Self::Transport>, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise workspace checkpoints".to_owned(),
        ))
    }
    async fn connect_workspace_recovery(
        &self,
        _name: &str,
        _run_id: openengine_cluster_protocol::RunId,
    ) -> Result<Arc<Self::Transport>, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise workspace recovery".to_owned(),
        ))
    }
    fn direct_credentials_for_resume(
        &self,
        _target: &str,
        _run_id: &openengine_cluster_protocol::RunId,
    ) -> Result<Option<crate::native_v2_cli::DirectCredentials>, NativeV2CliError> {
        Ok(None)
    }

    async fn execution_capabilities(
        &self,
        _target: &str,
    ) -> Result<Option<crate::native_v2_cli::DirectTarget>, NativeV2CliError> {
        Ok(None)
    }

    fn authorize_workspace_recovery_requirements(
        &self,
        _name: &str,
        _run_id: &openengine_cluster_protocol::RunId,
        _requirements: RunConnectionRequirements,
    ) -> Result<RunConnectionRequirements, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "local authorization for workspace recovery is unavailable".to_owned(),
        ))
    }
    async fn validate_resume_runtime(
        &self,
        _name: &str,
        _runtime: &openengine_cluster_protocol::RunResumeRuntime,
    ) -> Result<(), NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise openengine.resume-runtime/v1".to_owned(),
        ))
    }
    async fn replacement_workspace_recovery_requirements(
        &self,
        _name: &str,
        _run_id: &openengine_cluster_protocol::RunId,
        _runtime: &openengine_cluster_protocol::RunResumeRuntime,
    ) -> Result<RunConnectionRequirements, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "runtime replacement authorization is unavailable".to_owned(),
        ))
    }
    async fn prepare_workspace_recovery_resume(
        &self,
        _name: &str,
        _params: &RunResumeParams,
    ) -> Result<Option<RecoveryTransition>, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "local authorization for workspace recovery is unavailable".to_owned(),
        ))
    }
    async fn workspace_recovery_resumed(
        &self,
        _name: &str,
        _params: &RunResumeParams,
        _transition: Option<RecoveryTransition>,
    ) -> Result<(), NativeV2CliError> {
        Ok(())
    }
    fn revoke_workspace_recovery(
        &self,
        _name: &str,
        _run_id: &openengine_cluster_protocol::RunId,
    ) -> Result<(), NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "local authorization for workspace recovery is unavailable".to_owned(),
        ))
    }
    async fn workspace_preservation(&self, _name: &str) -> Result<bool, NativeV2CliError> {
        Ok(false)
    }

    async fn hosted_recovery_version(
        &self,
        _name: &str,
    ) -> Result<Option<openengine_cluster_protocol::HostedRecoveryVersion>, NativeV2CliError> {
        Ok(None)
    }
    async fn hosted_resume_v2(
        &self,
        _name: &str,
        _params: openengine_cluster_protocol::HostedRunResumeParams,
    ) -> Result<openengine_cluster_protocol::HostedRunResumeResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise hosted recovery v2".into(),
        ))
    }
    async fn hosted_checkpoints_v2(
        &self,
        _name: &str,
        _params: openengine_cluster_protocol::RunCheckpointsParams,
    ) -> Result<openengine_cluster_protocol::HostedRunCheckpointsResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise hosted recovery v2".into(),
        ))
    }
    async fn hosted_run_resume(
        &self,
        _name: &str,
        _params: openengine_cluster_protocol::RunResumeParams,
    ) -> Result<Option<openengine_cluster_protocol::RunResumeResult>, NativeV2CliError> {
        Ok(None)
    }
    async fn hosted_run_export_workspace(
        &self,
        _name: &str,
        _params: openengine_cluster_protocol::RunExportWorkspaceParams,
    ) -> Result<crate::native_v2_cli::WorkspaceExportStream, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise workspace export".to_owned(),
        ))
    }
    async fn hosted_run_suspend(
        &self,
        _name: &str,
        _params: openengine_cluster_protocol::RunSuspendParams,
    ) -> Result<Option<CliRunStatusResult>, NativeV2CliError> {
        Ok(None)
    }

    async fn hosted_run_vectors(
        &self,
        _name: &str,
        _params: openengine_cluster_protocol::RunVectorsParams,
    ) -> Result<Option<openengine_cluster_protocol::RunVectorsResult>, NativeV2CliError> {
        Ok(None)
    }

    async fn hosted_inbox_show(
        &self,
        _name: &str,
        _params: openengine_cluster_protocol::InboxShowParams,
    ) -> Result<Option<openengine_cluster_protocol::InboxShowResult>, NativeV2CliError> {
        Ok(None)
    }

    async fn hosted_inbox_list(
        &self,
        _name: &str,
        _params: openengine_cluster_protocol::InboxListParams,
    ) -> Result<Option<openengine_cluster_protocol::InboxListResult>, NativeV2CliError> {
        Ok(None)
    }

    async fn hosted_run_vector(
        &self,
        _name: &str,
        _params: openengine_cluster_protocol::RunVectorParams,
    ) -> Result<Option<openengine_cluster_protocol::RunVectorResult>, NativeV2CliError> {
        Ok(None)
    }

    async fn hosted_run_checkpoints(
        &self,
        _name: &str,
        _params: openengine_cluster_protocol::RunCheckpointsParams,
    ) -> Result<Option<openengine_cluster_protocol::RunCheckpointsResult>, NativeV2CliError> {
        Ok(None)
    }
    async fn hosted_run_discard_workspace(
        &self,
        _name: &str,
        _params: openengine_cluster_protocol::RunDiscardWorkspaceParams,
    ) -> Result<Option<openengine_cluster_protocol::RunDiscardWorkspaceResult>, NativeV2CliError>
    {
        Ok(None)
    }
    async fn hosted_run_list(
        &self,
        name: &str,
        params: HostedRunListPageParams,
    ) -> Result<Option<CliRunListResult>, NativeV2CliError>;
    async fn hosted_run_status(
        &self,
        name: &str,
        params: RunStatusParams,
    ) -> Result<Option<CliRunStatusResult>, NativeV2CliError>;
    async fn hosted_run_watch(
        &self,
        name: &str,
        params: RunWatchParams,
    ) -> Result<Option<BoxedSubscription<CliRunWatchEventNotification>>, NativeV2CliError>;
    async fn hosted_run_logs(
        &self,
        name: &str,
        params: RunLogsParams,
    ) -> Result<Option<BoxedSubscription<RunLogEventNotification>>, NativeV2CliError>;
    async fn hosted_run_force(
        &self,
        name: &str,
        params: RunForceParams,
    ) -> Result<Option<CliRunForceResult>, NativeV2CliError>;
}
