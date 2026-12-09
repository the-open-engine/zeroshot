//! OECP client adapter for the CLI.

use std::sync::Arc;

use async_trait::async_trait;
use openengine_cluster_client::{
    ClusterClient, RunSubscriptionClient, RunSubscriptionEvent, SubscriptionTransport,
};
use openengine_cluster_protocol::{
    ConnectionDeleteRequest, ConnectionDeleteResult, ConnectionListRequest, ConnectionListResult,
    ConnectionMutationResult, ConnectionSetRequest, Stack, StackId, RunAttachEventNotification,
    RunAttachParams, RunForceParams, RunListParams, RunConnectionRequirements,
    RunLogEventNotification, RunLogsParams, RunProfile, RunProfileDefaultRequest,
    RunProfileDefaultResult, RunProfileDeleteResult, RunProfileListRequest, RunProfileListResult,
    RunProfileMutationResult, RunProfileSelector, RunProfileSetRequest, RunStatus, RunStatusParams,
    RunSubmitResult, RunWatchParams,
};
use tokio::sync::{mpsc, oneshot};

use super::{
    CliRunForceResult, CliRunListResult, CliRunStatus, CliRunStatusResult,
    CliRunWatchEventNotification, CliSubscription, CliSubscriptionItem, NativeV2CliBackend,
    NativeV2CliError, PreparedStackRequest, PreparedRunRequest, TargetAdd,
};

#[path = "oecp/errors.rs"]
mod errors;
use errors::{protocol as protocol_error, require_named_target, subscription as subscription_error};

#[path = "oecp/target_connector.rs"]
mod target_connector;
pub use target_connector::TargetConnector;

pub struct BoxedSubscription<E> {
    inner: Box<dyn CliSubscription<E>>,
}

impl<E> BoxedSubscription<E> {
    pub fn new(subscription: impl CliSubscription<E> + 'static) -> Self {
        Self {
            inner: Box::new(subscription),
        }
    }
}

#[async_trait]
impl<E> CliSubscription<E> for BoxedSubscription<E>
where
    E: Send,
{
    async fn next(&mut self) -> Result<Option<CliSubscriptionItem<E>>, NativeV2CliError> {
        self.inner.next().await
    }
}

pub struct NamedTargetCliBackend<C> {
    connector: C,
}

impl<C> NamedTargetCliBackend<C> {
    #[must_use]
    pub const fn new(connector: C) -> Self {
        Self { connector }
    }
}

impl<C: TargetConnector> NamedTargetCliBackend<C> {
    async fn capsule_status(
        &self,
        target: &str,
        run_id: &openengine_cluster_protocol::RunId,
        part_id: Option<&openengine_cluster_protocol::RunId>,
    ) -> Result<Option<CliRunStatusResult>, NativeV2CliError> {
        let selected = RunStatusParams {
            run_id: run_id.clone(),
            part_id: part_id.cloned(),
        };
        let status = self.connector.hosted_run_status(target, selected).await?;
        if let Some(status) = &status
            && part_id.is_some_and(|part| part != &status.part_id)
        {
            return Err(NativeV2CliError::Protocol(
                "hosted status returned a different part".to_owned(),
            ));
        }
        Ok(status)
    }
}

pub struct ChannelSubscription<E> {
    receiver: mpsc::Receiver<Result<CliSubscriptionItem<E>, NativeV2CliError>>,
    task: tokio::task::JoinHandle<()>,
    established: oneshot::Receiver<()>,
}

impl<E> ChannelSubscription<E> {
    pub(super) fn recorded<F, Fut>(produce: F) -> Self
    where
        E: Send + 'static,
        F: FnOnce(mpsc::Sender<Result<CliSubscriptionItem<E>, NativeV2CliError>>) -> Fut,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let (sender, receiver) = mpsc::channel(32);
        let (ready, established) = oneshot::channel();
        let _ = ready.send(());
        Self {
            receiver,
            task: tokio::spawn(produce(sender)),
            established,
        }
    }

    /// A connected transport alone does not establish observation. Keep setup owned by this
    /// subscription so cancellation aborts it, and return only after the OECP acknowledgement.
    pub(super) async fn established(mut self) -> Result<Self, NativeV2CliError> {
        if (&mut self.established).await.is_ok() {
            return Ok(self);
        }
        match self.receiver.recv().await {
            Some(Err(error)) => Err(error),
            _ => Err(NativeV2CliError::Disconnected),
        }
    }
}

impl<E> Drop for ChannelSubscription<E> {
    fn drop(&mut self) {
        // Aborting drops the OECP subscription stream. It deliberately does not send a run stop.
        self.task.abort();
    }
}

#[async_trait]
impl<E> CliSubscription<E> for ChannelSubscription<E>
where
    E: Send,
{
    async fn next(&mut self) -> Result<Option<CliSubscriptionItem<E>>, NativeV2CliError> {
        self.receiver.recv().await.transpose()
    }
}

#[async_trait]
impl<C> NativeV2CliBackend for NamedTargetCliBackend<C>
where
    C: TargetConnector,
{
    type Watch = BoxedSubscription<CliRunWatchEventNotification>;
    type Logs = BoxedSubscription<RunLogEventNotification>;
    type Attach = BoxedSubscription<RunAttachEventNotification>;

    async fn profile_retry_namespace(
        &self,
        target: &str,
    ) -> Result<Option<String>, NativeV2CliError> {
        self.connector.profile_retry_namespace(target).await
    }

    async fn review_cache_namespace(
        &self,
        target: Option<&str>,
        github_token: Option<&str>,
    ) -> Result<Option<String>, NativeV2CliError> {
        self.connector
            .review_cache_namespace(require_named_target(target)?, github_token)
            .await
    }

    async fn resolve_resource(
        &self,
        target: Option<&str>,
        request: openengine_cluster_protocol::ResourceRequest,
        runtime: &openengine_cluster_protocol::RuntimePlan,
    ) -> Result<Option<openengine_cluster_protocol::PreparedResource>, NativeV2CliError> {
        self.connector
            .resolve_resource(require_named_target(target)?, request, runtime)
            .await
    }

    async fn resolve_review(
        &self,
        target: Option<&str>,
        request: crate::native_v2_review::ReviewResolutionRequest,
        access: crate::native_v2_review::ReviewResolutionAccess<'_>,
    ) -> Result<crate::native_v2_review::PreparedReview, NativeV2CliError> {
        self.connector
            .resolve_review(require_named_target(target)?, request, access)
            .await
    }

    async fn target_add(&self, request: TargetAdd) -> Result<(), NativeV2CliError> {
        self.connector.add(request).await
    }

    async fn target_login(&self, name: &str) -> Result<(), NativeV2CliError> {
        self.connector.login(name).await
    }

    async fn target_list(&self) -> Result<Vec<super::NamedTarget>, NativeV2CliError> {
        self.connector.list().await
    }

    async fn target_remove(
        &self,
        name: &str,
    ) -> Result<super::TargetRemoveResult, NativeV2CliError> {
        self.connector.remove(name).await
    }

    async fn target_sizes(
        &self,
        name: &str,
    ) -> Result<openengine_cluster_protocol::TargetRunSizesDiscovery, NativeV2CliError> {
        self.connector.sizes(name).await
    }

    async fn default_resource_scope(
        &self,
        target: Option<&str>,
    ) -> Result<openengine_cluster_protocol::ConnectionScope, NativeV2CliError> {
        self.connector
            .default_resource_scope(require_named_target(target)?)
            .await
    }

    async fn delegation(
        &self,
        command: crate::native_v2_cli::DelegationCommand,
    ) -> Result<crate::native_v2_cli::DelegationResult, NativeV2CliError> {
        self.connector.delegation(command).await
    }

    async fn connection_list(
        &self,
        target: Option<&str>,
        request: ConnectionListRequest,
    ) -> Result<ConnectionListResult, NativeV2CliError> {
        self.connector
            .connection_list(require_named_target(target)?, request)
            .await
    }

    async fn connection_set(
        &self,
        target: Option<&str>,
        request: ConnectionSetRequest,
    ) -> Result<ConnectionMutationResult, NativeV2CliError> {
        self.connector
            .connection_set(require_named_target(target)?, request)
            .await
    }

    async fn connection_delete(
        &self,
        target: Option<&str>,
        request: ConnectionDeleteRequest,
    ) -> Result<ConnectionDeleteResult, NativeV2CliError> {
        self.connector
            .connection_delete(require_named_target(target)?, request)
            .await
    }

    async fn profile_list(
        &self,
        target: Option<&str>,
        request: RunProfileListRequest,
    ) -> Result<RunProfileListResult, NativeV2CliError> {
        self.connector
            .profile_list(require_named_target(target)?, request)
            .await
    }

    async fn validate_profile_imports(&self, target: &str) -> Result<(), NativeV2CliError> {
        self.connector.validate_profile_imports(target).await
    }

    async fn profile_show(
        &self,
        target: Option<&str>,
        selector: RunProfileSelector,
    ) -> Result<RunProfile, NativeV2CliError> {
        self.connector
            .profile_show(require_named_target(target)?, selector)
            .await
    }

    async fn profile_set(
        &self,
        target: Option<&str>,
        request: RunProfileSetRequest,
    ) -> Result<RunProfileMutationResult, NativeV2CliError> {
        self.connector
            .profile_set(require_named_target(target)?, request)
            .await
    }

    async fn profile_delete(
        &self,
        target: Option<&str>,
        selector: RunProfileSelector,
    ) -> Result<RunProfileDeleteResult, NativeV2CliError> {
        self.connector
            .profile_delete(require_named_target(target)?, selector)
            .await
    }

    async fn profile_default(
        &self,
        target: Option<&str>,
        request: RunProfileDefaultRequest,
    ) -> Result<RunProfileDefaultResult, NativeV2CliError> {
        self.connector
            .profile_default(require_named_target(target)?, request)
            .await
    }

    async fn stack_submit(
        &self,
        target: &str,
        request: PreparedStackRequest,
    ) -> Result<Stack, NativeV2CliError> {
        self.connector.stack_submit(target, request).await
    }

    async fn stack_status(
        &self,
        target: &str,
        stack_id: StackId,
    ) -> Result<Stack, NativeV2CliError> {
        self.connector.stack_status(target, stack_id).await
    }

    async fn stack_force(
        &self,
        target: &str,
        stack_id: StackId,
    ) -> Result<Stack, NativeV2CliError> {
        self.connector.stack_force(target, stack_id).await
    }

    async fn run_submit(
        &self,
        target: Option<&str>,
        request: PreparedRunRequest,
    ) -> Result<RunSubmitResult, NativeV2CliError> {
        self.connector
            .submit(require_named_target(target)?, request)
            .await
    }

    async fn run_list(
        &self,
        target: Option<&str>,
        params: RunListParams,
    ) -> Result<CliRunListResult, NativeV2CliError> {
        let target = require_named_target(target)?;
        if let Some(result) = self
            .connector
            .hosted_run_list(target, params.clone())
            .await?
        {
            return Ok(result);
        }
        let transport = self.connector.connect(target, None).await?;
        ClusterClient::new(transport.as_ref())
            .run_list(params)
            .await
            .map(Into::into)
            .map_err(protocol_error)
    }

    async fn run_status(
        &self,
        target: Option<&str>,
        params: RunStatusParams,
    ) -> Result<CliRunStatusResult, NativeV2CliError> {
        let target = require_named_target(target)?;
        if let Some(result) = self
            .connector
            .hosted_run_status(target, params.clone())
            .await?
        {
            return Ok(result);
        }
        let transport = self
            .connector
            .connect(target, Some(params.run_id.clone()))
            .await?;
        ClusterClient::new(transport.as_ref())
            .run_status(params)
            .await
            .map(Into::into)
            .map_err(protocol_error)
    }

    async fn run_watch(
        &self,
        target: Option<&str>,
        params: RunWatchParams,
    ) -> Result<Self::Watch, NativeV2CliError> {
        let target = require_named_target(target)?;
        if let Some(result) = self
            .connector
            .hosted_run_watch(target, params.clone())
            .await?
        {
            return Ok(result);
        }
        let transport = self
            .connector
            .connect(target, Some(params.run_id.clone()))
            .await?;
        Ok(BoxedSubscription::new(
            spawn_watch(transport, params).established().await?,
        ))
    }

    async fn run_logs(
        &self,
        target: Option<&str>,
        params: RunLogsParams,
    ) -> Result<Self::Logs, NativeV2CliError> {
        let target = require_named_target(target)?;
        if let Some(result) = self
            .connector
            .hosted_run_logs(target, params.clone())
            .await?
        {
            return Ok(result);
        }
        let transport = self
            .connector
            .connect(target, Some(params.run_id.clone()))
            .await?;
        Ok(BoxedSubscription::new(
            spawn_logs(transport, params).established().await?,
        ))
    }

    async fn run_attach(
        &self,
        target: Option<&str>,
        mut params: RunAttachParams,
    ) -> Result<Self::Attach, NativeV2CliError> {
        let target = require_named_target(target)?;
        let status = self
            .capsule_status(target, &params.run_id, params.part_id.as_ref())
            .await?;
        let logical_run = status.map(|status| {
            params.run_id = status.part_id.clone();
            params.part_id = Some(status.part_id);
            status.run_id
        });
        let transport = self
            .connector
            .connect(target, Some(params.run_id.clone()))
            .await?;
        Ok(BoxedSubscription::new(
            spawn_attach(transport, params, logical_run)
                .established()
                .await?,
        ))
    }

    async fn run_force(
        &self,
        target: Option<&str>,
        params: RunForceParams,
    ) -> Result<CliRunForceResult, NativeV2CliError> {
        let target = require_named_target(target)?;
        if let Some(result) = self
            .connector
            .hosted_run_force(target, params.clone())
            .await?
        {
            return Ok(result);
        }
        let transport = self
            .connector
            .connect(target, Some(params.run_id.clone()))
            .await?;
        ClusterClient::new(transport.as_ref())
            .run_force(params)
            .await
            .map(Into::into)
            .map_err(protocol_error)
    }

    async fn validate_resume_runtime(
        &self,
        run: &super::RunSelector,
        runtime: &openengine_cluster_protocol::RunResumeRuntime,
        _github_token: bool,
    ) -> Result<(), NativeV2CliError> {
        self.connector
            .validate_resume_runtime(require_named_target(run.target.as_deref())?, runtime)
            .await
    }
    async fn replacement_resume_requirements(
        &self,
        run: &super::RunSelector,
        runtime: &openengine_cluster_protocol::RunResumeRuntime,
        _github_token: bool,
    ) -> Result<RunConnectionRequirements, NativeV2CliError> {
        self.connector
            .replacement_workspace_recovery_requirements(
                require_named_target(run.target.as_deref())?,
                &run.run_id,
                runtime,
            )
            .await
    }
    async fn authorize_resume_connection_requirements(
        &self,
        target: Option<&str>,
        run_id: &openengine_cluster_protocol::RunId,
        requirements: RunConnectionRequirements,
    ) -> Result<RunConnectionRequirements, NativeV2CliError> {
        self.connector.authorize_workspace_recovery_requirements(
            require_named_target(target)?,
            run_id,
            requirements,
        )
    }

    async fn run_export_workspace(
        &self,
        target: &str,
        params: openengine_cluster_protocol::RunExportWorkspaceParams,
    ) -> Result<super::WorkspaceExportStream, NativeV2CliError> {
        self.connector
            .hosted_run_export_workspace(target, params)
            .await
    }

    async fn run_steer(
        &self,
        target: Option<&str>,
        mut params: openengine_cluster_protocol::RunSteerParams,
    ) -> Result<openengine_cluster_protocol::RunSteerResult, NativeV2CliError> {
        let target = require_named_target(target)?;
        let status = self
            .capsule_status(target, &params.run_id, params.part_id.as_ref())
            .await?;
        if let Some(status) = &status {
            if status.part_id != status.current_part_id {
                return Err(super::execution::stale_part(&status.current_part_id));
            }
            params.run_id = status.part_id.clone();
            params.part_id = Some(status.part_id.clone());
        }
        let transport = self
            .connector
            .connect_steering(target, params.run_id.clone())
            .await?;
        let mut result = ClusterClient::new(transport.as_ref())
            .run_steer(params)
            .await
            .map_err(protocol_error)?;
        if let Some(status) = status {
            if result.part_id != status.part_id {
                return Err(NativeV2CliError::Protocol(
                    "hosted steer returned a different part".to_owned(),
                ));
            }
            result.run_id = status.run_id;
        }
        Ok(result)
    }

    async fn run_suspend(
        &self,
        target: Option<&str>,
        params: openengine_cluster_protocol::RunSuspendParams,
    ) -> Result<CliRunStatusResult, NativeV2CliError> {
        let target = require_named_target(target)?;
        self.connector.validate_run_suspension(target).await?;
        if let Some(status) = self
            .connector
            .hosted_run_status(target, params.clone())
            .await?
            && !matches!(
                status.status,
                CliRunStatus::Target(RunStatus::Running { .. })
            )
        {
            return Err(NativeV2CliError::Remote {
                code: "invalid_request".to_owned(),
                message: "suspend requires a running run".to_owned(),
                details: None,
            });
        }
        if let Some(result) = self
            .connector
            .hosted_run_suspend(target, params.clone())
            .await?
        {
            return Ok(result);
        }
        let transport = self
            .connector
            .connect_run_suspension(target, params.run_id.clone())
            .await?;
        ClusterClient::new(transport.as_ref())
            .run_suspend(params)
            .await
            .map(Into::into)
            .map_err(protocol_error)
    }

    async fn validate_request_ask(&self, target: Option<&str>) -> Result<(), NativeV2CliError> {
        self.connector
            .validate_request_ask(require_named_target(target)?)
            .await
    }
    async fn release_rejected_answer_uploads(
        &self,
        run: &super::RunSelector,
        request_id: Option<&openengine_cluster_protocol::VectorId>,
        output: &serde_json::Value,
    ) -> Result<(), NativeV2CliError> {
        let schema = self.selected_request_schema(run, request_id).await?;
        let uploads = crate::native_v2_files::inputs::staged_uploads(&schema, output)?;
        if !uploads.is_empty() {
            self.connector
                .release_staged_uploads(require_named_target(run.target.as_deref())?, &uploads)
                .await?;
        }
        Ok(())
    }
    async fn run_vectors(
        &self,
        target: Option<&str>,
        params: openengine_cluster_protocol::RunVectorsParams,
    ) -> Result<openengine_cluster_protocol::RunVectorsResult, NativeV2CliError> {
        let target = require_named_target(target)?;
        if let Some(result) = self
            .connector
            .hosted_run_vectors(target, params.clone())
            .await?
        {
            return Ok(result);
        }
        let transport = self
            .connector
            .connect_run_vectors(target, params.run_id.clone())
            .await?;
        ClusterClient::new(transport.as_ref())
            .run_vectors(params)
            .await
            .map_err(protocol_error)
    }

    async fn inbox_show(
        &self,
        target: Option<&str>,
        params: openengine_cluster_protocol::InboxShowParams,
    ) -> Result<openengine_cluster_protocol::InboxShowResult, NativeV2CliError> {
        let target = require_named_target(target)?;
        if let Some(result) = self
            .connector
            .hosted_inbox_show(target, params.clone())
            .await?
        {
            return Ok(result);
        }
        let transport = self
            .connector
            .connect_request_ask(target, Some(params.run_id.clone()))
            .await?;
        ClusterClient::new(transport.as_ref())
            .inbox_show(params)
            .await
            .map_err(protocol_error)
    }

    async fn inbox_list(
        &self,
        target: Option<&str>,
        params: openengine_cluster_protocol::InboxListParams,
    ) -> Result<openengine_cluster_protocol::InboxListResult, NativeV2CliError> {
        let target = require_named_target(target)?;
        if let Some(result) = self
            .connector
            .hosted_inbox_list(target, params.clone())
            .await?
        {
            return Ok(result);
        }
        let transport = self.connector.connect_request_ask(target, None).await?;
        ClusterClient::new(transport.as_ref())
            .inbox_list(params)
            .await
            .map_err(protocol_error)
    }

    async fn run_vector(
        &self,
        target: Option<&str>,
        params: openengine_cluster_protocol::RunVectorParams,
    ) -> Result<openengine_cluster_protocol::RunVectorResult, NativeV2CliError> {
        let target = require_named_target(target)?;
        if let Some(result) = self
            .connector
            .hosted_run_vector(target, params.clone())
            .await?
        {
            return Ok(result);
        }
        let transport = self
            .connector
            .connect_run_vectors(target, params.run_id.clone())
            .await?;
        ClusterClient::new(transport.as_ref())
            .run_vector(params)
            .await
            .map_err(protocol_error)
    }

    async fn run_checkpoints(
        &self,
        target: Option<&str>,
        params: openengine_cluster_protocol::RunCheckpointsParams,
    ) -> Result<openengine_cluster_protocol::RunCheckpointsResult, NativeV2CliError> {
        let target = require_named_target(target)?;
        if let Some(result) = self
            .connector
            .hosted_run_checkpoints(target, params.clone())
            .await?
        {
            return Ok(result);
        }
        let transport = self
            .connector
            .connect_workspace_checkpoints(target, params.run_id.clone())
            .await?;
        ClusterClient::new(transport.as_ref())
            .run_checkpoints(params)
            .await
            .map_err(protocol_error)
    }

    async fn resume_workspace_choice(
        &self,
        target: Option<&str>,
        discard: bool,
        continuation: bool,
    ) -> Result<Option<bool>, NativeV2CliError> {
        if self
            .connector
            .workspace_preservation(require_named_target(target)?)
            .await?
        {
            return Ok(Some(discard));
        }
        if discard || continuation {
            return Ok(None);
        }
        Err(NativeV2CliError::Usage("target cannot preserve the current workspace during recovery; no recovery was submitted".into()))
    }

    async fn hosted_recovery_version(
        &self,
        target: Option<&str>,
    ) -> Result<Option<openengine_cluster_protocol::HostedRecoveryVersion>, NativeV2CliError> {
        self.connector
            .hosted_recovery_version(require_named_target(target)?)
            .await
    }
    async fn hosted_resume_v2(
        &self,
        target: Option<&str>,
        params: openengine_cluster_protocol::HostedRunResumeParams,
    ) -> Result<openengine_cluster_protocol::HostedRunResumeResult, NativeV2CliError> {
        self.connector
            .hosted_resume_v2(require_named_target(target)?, params)
            .await
    }
    async fn hosted_checkpoints_v2(
        &self,
        target: Option<&str>,
        params: openengine_cluster_protocol::RunCheckpointsParams,
    ) -> Result<openengine_cluster_protocol::HostedRunCheckpointsResult, NativeV2CliError> {
        self.connector
            .hosted_checkpoints_v2(require_named_target(target)?, params)
            .await
    }
    async fn run_resume(
        &self,
        target: Option<&str>,
        params: openengine_cluster_protocol::RunResumeParams,
        _discard_workspace_changes: bool,
    ) -> Result<openengine_cluster_protocol::RunResumeResult, NativeV2CliError> {
        let target = require_named_target(target)?;
        if let Some(runtime) = &params.runtime {
            self.connector
                .validate_resume_runtime(target, runtime)
                .await?;
        }

        if matches!(
            params.from,
            Some(
                openengine_cluster_protocol::RunResumeFrom::Answer { .. }
                    | openengine_cluster_protocol::RunResumeFrom::Expiry { .. }
            )
        ) {
            self.connector.validate_request_ask(target).await?;
        }

        if let Some(result) = self
            .connector
            .hosted_run_resume(target, params.clone())
            .await?
        {
            return Ok(result);
        }
        let transport = if matches!(
            params.from.as_ref(),
            Some(openengine_cluster_protocol::RunResumeFrom::Checkpoint { .. })
        ) {
            self.connector
                .connect_workspace_checkpoints(target, params.run_id.clone())
                .await?
        } else {
            self.connector
                .connect_workspace_recovery(target, params.run_id.clone())
                .await?
        };
        self.connector
            .prepare_workspace_recovery_resume(target, &params)
            .await?;
        let successor = params.successor_run_id.clone();
        let proposed = params
            .from
            .as_ref()
            .and_then(|from| from.request_id())
            .is_some()
            && successor != params.part_id;
        let result = ClusterClient::new(transport.as_ref())
            .run_resume(params)
            .await
            .map_err(protocol_error);
        // The target identified a different current part, so this proposed successor never
        // received the workspace. Keep authorization when the transport outcome is unknown.
        if proposed
            && let Err(error) = &result
            && error
                .conflicting_part()
                .is_some_and(|part| part != successor.as_str())
        {
            self.connector
                .revoke_workspace_recovery(target, &successor)?;
        }
        result
    }

    async fn run_discard_workspace(
        &self,
        target: Option<&str>,
        params: openengine_cluster_protocol::RunDiscardWorkspaceParams,
    ) -> Result<openengine_cluster_protocol::RunDiscardWorkspaceResult, NativeV2CliError> {
        let target = require_named_target(target)?;
        let run_id = params.run_id.clone();
        let result = if let Some(result) = self
            .connector
            .hosted_run_discard_workspace(target, params.clone())
            .await?
        {
            result
        } else {
            let transport = self
                .connector
                .connect_workspace_recovery(target, run_id.clone())
                .await?;
            ClusterClient::new(transport.as_ref())
                .run_discard_workspace(params)
                .await
                .map_err(protocol_error)?
        };
        if result.run_id != run_id
            && self
                .run_status(Some(target), RunStatusParams::new(run_id))
                .await?
                .run_id
                != result.run_id
        {
            return Err(NativeV2CliError::Protocol(
                "workspace discard returned a different run ID".to_owned(),
            ));
        }
        self.connector
            .revoke_workspace_recovery(target, &result.part_id)?;
        Ok(result)
    }
}

pub(super) fn spawn_watch<T>(
    transport: Arc<T>,
    params: RunWatchParams,
) -> ChannelSubscription<CliRunWatchEventNotification>
where
    T: SubscriptionTransport + Send + Sync + 'static,
{
    let (sender, receiver) = mpsc::channel(32);
    let (ready, established) = oneshot::channel();
    let task = tokio::spawn(async move {
        match RunSubscriptionClient::new(transport.as_ref())
            .run_watch(params)
            .await
        {
            Ok((_result, mut stream)) => {
                let _ = ready.send(());
                forward(&mut stream, sender, |event| Ok(event.into())).await;
            }
            Err(error) => {
                let _ = sender.send(Err(subscription_error(error))).await;
            }
        }
    });
    ChannelSubscription {
        receiver,
        task,
        established,
    }
}

pub(super) fn spawn_logs<T>(
    transport: Arc<T>,
    params: RunLogsParams,
) -> ChannelSubscription<RunLogEventNotification>
where
    T: SubscriptionTransport + Send + Sync + 'static,
{
    let (sender, receiver) = mpsc::channel(32);
    let (ready, established) = oneshot::channel();
    let task = tokio::spawn(async move {
        match RunSubscriptionClient::new(transport.as_ref())
            .run_logs(params)
            .await
        {
            Ok((_result, mut stream)) => {
                let _ = ready.send(());
                forward(&mut stream, sender, Ok).await;
            }
            Err(error) => {
                let _ = sender.send(Err(subscription_error(error))).await;
            }
        }
    });
    ChannelSubscription {
        receiver,
        task,
        established,
    }
}

pub(super) fn spawn_attach<T>(
    transport: Arc<T>,
    params: RunAttachParams,
    logical_run: Option<openengine_cluster_protocol::RunId>,
) -> ChannelSubscription<RunAttachEventNotification>
where
    T: SubscriptionTransport + Send + Sync + 'static,
{
    let (sender, receiver) = mpsc::channel(32);
    let (ready, established) = oneshot::channel();
    let task = tokio::spawn(async move {
        match RunSubscriptionClient::new(transport.as_ref())
            .run_attach(params.clone())
            .await
        {
            Ok((result, mut stream)) => {
                if logical_run.is_some()
                    && (result.part_id != params.run_id || result.execution != params.execution)
                {
                    let _ = sender
                        .send(Err(NativeV2CliError::Protocol(
                            "unexpected hosted attachment identity".to_owned(),
                        )))
                        .await;
                    return;
                }
                let _ = ready.send(());
                forward(
                    &mut stream,
                    sender,
                    move |mut event: RunAttachEventNotification| {
                        if let Some(run_id) = &logical_run {
                            if event.part_id != params.run_id || event.execution != params.execution
                            {
                                return Err(NativeV2CliError::Protocol(
                                    "unexpected hosted attachment identity".to_owned(),
                                ));
                            }
                            event.run_id = run_id.clone();
                        }
                        Ok(event)
                    },
                )
                .await;
            }
            Err(error) => {
                let _ = sender.send(Err(subscription_error(error))).await;
            }
        }
    });
    ChannelSubscription {
        receiver,
        task,
        established,
    }
}

async fn forward<T, E, O>(
    stream: &mut openengine_cluster_client::RunSubscriptionEventStream<'_, T, E>,
    sender: mpsc::Sender<Result<CliSubscriptionItem<O>, NativeV2CliError>>,
    project: impl Fn(E) -> Result<O, NativeV2CliError>,
) where
    T: SubscriptionTransport,
    E: serde::de::DeserializeOwned + Send,
{
    while let Some(item) = stream.next().await {
        let item = match item {
            Ok(RunSubscriptionEvent::Event(event)) => {
                project(event).map(CliSubscriptionItem::Event)
            }
            Ok(RunSubscriptionEvent::Closed { reason, .. }) => {
                Ok(CliSubscriptionItem::Closed { reason })
            }
            Err(error) => Err(subscription_error(error)),
        };
        let closed = !matches!(&item, Ok(CliSubscriptionItem::Event(_)));
        if sender.send(item).await.is_err() || closed {
            return;
        }
    }
}

#[cfg(test)]
#[path = "oecp/tests.rs"]
mod tests;
