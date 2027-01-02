//! Run operations on one target, using the same hosted HTTP or direct OECP routes as the CLI.
//!
//! Keep the [TargetEndpoint] alive while using its client. Import
//! [CliSubscription](crate::native_v2_cli::CliSubscription) to read a stream.
//!
//! ```no_run
//! use openengine_cluster_protocol::{RunId, RunWatchParams};
//! use zeroshot_engine::native_v2_cli::{CliSubscription, NativeV2CliError};
//! use zeroshot_engine::target_client::TargetEndpoint;
//!
//! # async fn example() -> Result<(), NativeV2CliError> {
//! let endpoint = TargetEndpoint::direct("http://127.0.0.1:8080")?;
//! let client = endpoint.client();
//! let mut events = client.watch(RunWatchParams::new(RunId::new("run-1"))).await?;
//! let first = events.next().await?;
//! # Ok(())
//! # }
//! ```

#[path = "target_client/advertisement.rs"]
mod advertisement;
pub use advertisement::{
    RunnerAdvertisement, RunnerCapabilities, RunnerTransport, DEFAULT_RUNNER_STREAMS,
    RUNNER_ADVERTISEMENT_VERSION, RUNNER_FRAME_BYTES,
};
pub use crate::native_v2_target::TargetEndpoint;

use openengine_cluster_client::ClusterClient;
use openengine_cluster_protocol::{
    HostedRunListPageParams, RunAttachEventNotification, RunAttachParams, RunForceParams,
    RunLogEventNotification, RunLogsParams, RunStatus, RunStatusParams, RunWatchParams,
};
use crate::native_v2_cli::{
    CliRunForceResult, CliRunListResult, CliRunStatus, CliRunStatusResult,
    CliRunWatchEventNotification, NativeV2CliError, WorkspaceExportStream,
};
use super::{BoxedSubscription, TargetConnector, protocol_error, spawn_attach, spawn_logs, spawn_watch};

/// A borrowed run client. Binding a name performs no I/O and does not cache a registry entry.
/// The connector resolves access at the same points as it would for an individual CLI command.
pub struct TargetClient<'a, C> {
    connector: &'a C,
    target: &'a str,
}

impl<'a, C: TargetConnector> TargetClient<'a, C> {
    #[must_use]
    pub(crate) const fn new(connector: &'a C, target: &'a str) -> Self {
        Self { connector, target }
    }

    async fn run_transport(
        &self,
        run_id: &openengine_cluster_protocol::RunId,
    ) -> Result<std::sync::Arc<C::Transport>, NativeV2CliError> {
        self.connector
            .connect(self.target, Some(run_id.clone()))
            .await
    }

    async fn vector_transport(
        &self,
        run_id: &openengine_cluster_protocol::RunId,
    ) -> Result<std::sync::Arc<C::Transport>, NativeV2CliError> {
        self.connector
            .connect_run_vectors(self.target, run_id.clone())
            .await
    }

    async fn capsule_status(
        &self,
        run_id: &openengine_cluster_protocol::RunId,
        part_id: Option<&openengine_cluster_protocol::RunId>,
    ) -> Result<Option<CliRunStatusResult>, NativeV2CliError> {
        let selected = RunStatusParams {
            run_id: run_id.clone(),
            part_id: part_id.cloned(),
        };
        let status = self
            .connector
            .hosted_run_status(self.target, selected)
            .await?;
        if status
            .as_ref()
            .is_some_and(|status| &status.run_id != run_id)
        {
            return Err(NativeV2CliError::Protocol(
                "hosted status returned a different run".to_owned(),
            ));
        }
        Ok(status)
    }

    /// Send an already prepared native request once. The caller owns submission keys,
    /// replay decisions and any local recovery authorization.
    pub async fn submit(
        &self,
        request: &openengine_cluster_protocol::TargetRunRequest,
    ) -> Result<openengine_cluster_protocol::RunSubmitResult, NativeV2CliError> {
        self.connector.submit_once(self.target, request).await
    }

    pub async fn list(
        &self,
        params: HostedRunListPageParams,
    ) -> Result<CliRunListResult, NativeV2CliError> {
        params
            .validate()
            .map_err(|error| NativeV2CliError::Usage(error.to_owned()))?;
        if let Some(result) = self
            .connector
            .hosted_run_list(self.target, params.clone())
            .await?
        {
            return Ok(result);
        }
        if params.is_explicit() {
            return Err(NativeV2CliError::Usage(
                "--limit and --cursor require a hosted target".to_owned(),
            ));
        }
        let transport = self.connector.connect(self.target, None).await?;
        ClusterClient::new(transport.as_ref())
            .run_list(openengine_cluster_protocol::RunListParams::default())
            .await
            .map(Into::into)
            .map_err(protocol_error)
    }

    pub async fn status(
        &self,
        params: RunStatusParams,
    ) -> Result<CliRunStatusResult, NativeV2CliError> {
        if let Some(result) = self
            .connector
            .hosted_run_status(self.target, params.clone())
            .await?
        {
            return Ok(result);
        }
        ClusterClient::new(self.run_transport(&params.run_id).await?.as_ref())
            .run_status(params)
            .await
            .map(Into::into)
            .map_err(protocol_error)
    }

    pub async fn watch(
        &self,
        params: RunWatchParams,
    ) -> Result<BoxedSubscription<CliRunWatchEventNotification>, NativeV2CliError> {
        if let Some(result) = self
            .connector
            .hosted_run_watch(self.target, params.clone())
            .await?
        {
            return Ok(result);
        }
        let transport = self.run_transport(&params.run_id).await?;
        Ok(BoxedSubscription::new(
            spawn_watch(transport, params).established().await?,
        ))
    }

    pub async fn logs(
        &self,
        params: RunLogsParams,
    ) -> Result<BoxedSubscription<RunLogEventNotification>, NativeV2CliError> {
        params
            .validate()
            .map_err(|message| NativeV2CliError::Usage(message.into()))?;
        if params.selects_history() {
            let transport = self
                .connector
                .connect_log_selection(self.target, params.run_id.clone())
                .await?;
            return Ok(BoxedSubscription::new(
                spawn_logs(transport, params).established().await?,
            ));
        }
        if let Some(result) = self
            .connector
            .hosted_run_logs(self.target, params.clone())
            .await?
        {
            return Ok(result);
        }
        let transport = self.run_transport(&params.run_id).await?;
        Ok(BoxedSubscription::new(
            spawn_logs(transport, params).established().await?,
        ))
    }

    pub async fn attach(
        &self,
        params: RunAttachParams,
    ) -> Result<BoxedSubscription<RunAttachEventNotification>, NativeV2CliError> {
        self.capsule_status(&params.run_id, params.part_id.as_ref())
            .await?;
        let transport = self.run_transport(&params.run_id).await?;
        Ok(BoxedSubscription::new(
            spawn_attach(transport, params).established().await?,
        ))
    }

    pub async fn force(
        &self,
        params: RunForceParams,
    ) -> Result<CliRunForceResult, NativeV2CliError> {
        if let Some(result) = self
            .connector
            .hosted_run_force(self.target, params.clone())
            .await?
        {
            return Ok(result);
        }
        ClusterClient::new(self.run_transport(&params.run_id).await?.as_ref())
            .run_force(params)
            .await
            .map(Into::into)
            .map_err(protocol_error)
    }

    pub async fn export_workspace(
        &self,
        params: openengine_cluster_protocol::RunExportWorkspaceParams,
    ) -> Result<WorkspaceExportStream, NativeV2CliError> {
        self.connector
            .hosted_run_export_workspace(self.target, params)
            .await
    }

    pub async fn steer(
        &self,
        params: openengine_cluster_protocol::RunSteerParams,
    ) -> Result<openengine_cluster_protocol::RunSteerResult, NativeV2CliError> {
        self.capsule_status(&params.run_id, params.part_id.as_ref())
            .await?;
        let transport = self
            .connector
            .connect_steering(self.target, params.run_id.clone())
            .await?;
        ClusterClient::new(transport.as_ref())
            .run_steer(params)
            .await
            .map_err(protocol_error)
    }

    pub async fn suspend(
        &self,
        params: openengine_cluster_protocol::RunSuspendParams,
    ) -> Result<CliRunStatusResult, NativeV2CliError> {
        self.connector.validate_run_suspension(self.target).await?;
        if let Some(status) = self
            .connector
            .hosted_run_status(self.target, params.clone())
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
            .hosted_run_suspend(self.target, params.clone())
            .await?
        {
            return Ok(result);
        }
        let transport = self
            .connector
            .connect_run_suspension(self.target, params.run_id.clone())
            .await?;
        ClusterClient::new(transport.as_ref())
            .run_suspend(params)
            .await
            .map(Into::into)
            .map_err(protocol_error)
    }

    pub async fn vectors(
        &self,
        params: openengine_cluster_protocol::RunVectorsParams,
    ) -> Result<openengine_cluster_protocol::RunVectorsResult, NativeV2CliError> {
        if let Some(result) = self
            .connector
            .hosted_run_vectors(self.target, params.clone())
            .await?
        {
            return Ok(result);
        }
        ClusterClient::new(self.vector_transport(&params.run_id).await?.as_ref())
            .run_vectors(params)
            .await
            .map_err(protocol_error)
    }

    pub async fn inbox_show(
        &self,
        params: openengine_cluster_protocol::InboxShowParams,
    ) -> Result<openengine_cluster_protocol::InboxShowResult, NativeV2CliError> {
        if let Some(result) = self
            .connector
            .hosted_inbox_show(self.target, params.clone())
            .await?
        {
            return Ok(result);
        }
        let transport = self
            .connector
            .connect_request_ask(self.target, Some(params.run_id.clone()))
            .await?;
        ClusterClient::new(transport.as_ref())
            .inbox_show(params)
            .await
            .map_err(protocol_error)
    }

    pub async fn inbox_list(
        &self,
        params: openengine_cluster_protocol::InboxListParams,
    ) -> Result<openengine_cluster_protocol::InboxListResult, NativeV2CliError> {
        if let Some(result) = self
            .connector
            .hosted_inbox_list(self.target, params.clone())
            .await?
        {
            return Ok(result);
        }
        let transport = self
            .connector
            .connect_request_ask(self.target, None)
            .await?;
        ClusterClient::new(transport.as_ref())
            .inbox_list(params)
            .await
            .map_err(protocol_error)
    }

    pub async fn vector(
        &self,
        params: openengine_cluster_protocol::RunVectorParams,
    ) -> Result<openengine_cluster_protocol::RunVectorResult, NativeV2CliError> {
        if let Some(result) = self
            .connector
            .hosted_run_vector(self.target, params.clone())
            .await?
        {
            return Ok(result);
        }
        ClusterClient::new(self.vector_transport(&params.run_id).await?.as_ref())
            .run_vector(params)
            .await
            .map_err(protocol_error)
    }

    /// Read direct or v1 hosted checkpoints. Check [Self::hosted_recovery_version] first
    /// and use [Self::hosted_checkpoints_v2] when the target advertises v2.
    pub async fn checkpoints(
        &self,
        params: openengine_cluster_protocol::RunCheckpointsParams,
    ) -> Result<openengine_cluster_protocol::RunCheckpointsResult, NativeV2CliError> {
        if let Some(result) = self
            .connector
            .hosted_run_checkpoints(self.target, params.clone())
            .await?
        {
            return Ok(result);
        }
        let transport = self
            .connector
            .connect_workspace_checkpoints(self.target, params.run_id.clone())
            .await?;
        ClusterClient::new(transport.as_ref())
            .run_checkpoints(params)
            .await
            .map_err(protocol_error)
    }

    pub async fn hosted_recovery_version(
        &self,
    ) -> Result<Option<openengine_cluster_protocol::HostedRecoveryVersion>, NativeV2CliError> {
        self.connector.hosted_recovery_version(self.target).await
    }

    pub async fn hosted_resume_v2(
        &self,
        params: openengine_cluster_protocol::HostedRunResumeParams,
    ) -> Result<openengine_cluster_protocol::HostedRunResumeResult, NativeV2CliError> {
        self.connector.hosted_resume_v2(self.target, params).await
    }

    pub async fn hosted_checkpoints_v2(
        &self,
        params: openengine_cluster_protocol::RunCheckpointsParams,
    ) -> Result<openengine_cluster_protocol::HostedRunCheckpointsResult, NativeV2CliError> {
        self.connector
            .hosted_checkpoints_v2(self.target, params)
            .await
    }

    pub(crate) async fn resume_registered(
        &self,
        params: openengine_cluster_protocol::RunResumeParams,
    ) -> Result<openengine_cluster_protocol::RunResumeResult, NativeV2CliError> {
        let transport = self
            .connector
            .connect(self.target, Some(params.run_id.clone()))
            .await?;
        ClusterClient::new(transport.as_ref())
            .run_resume(params)
            .await
            .map_err(protocol_error)
    }

    /// Use the direct or v1 hosted recovery route. For hosted v2 use [Self::hosted_resume_v2].
    /// A direct successor requires the caller's stored recovery authorization, even when it
    /// needs no secrets. [TargetEndpoint::direct] has no such store and refuses that operation.
    /// Addressed answers with no successor configuration reuse the active authority.
    pub async fn resume(
        &self,
        params: openengine_cluster_protocol::RunResumeParams,
    ) -> Result<openengine_cluster_protocol::RunResumeResult, NativeV2CliError> {
        if let Some(runtime) = &params.runtime {
            self.connector
                .validate_resume_runtime(self.target, runtime)
                .await?;
        }

        if matches!(
            params.from,
            Some(
                openengine_cluster_protocol::RunResumeFrom::Answer { .. }
                    | openengine_cluster_protocol::RunResumeFrom::Expiry { .. }
            )
        ) {
            self.connector.validate_request_ask(self.target).await?;
        }

        if let Some(result) = self
            .connector
            .hosted_run_resume(self.target, params.clone())
            .await?
        {
            return Ok(result);
        }
        let transport = if matches!(
            params.from.as_ref(),
            Some(openengine_cluster_protocol::RunResumeFrom::Checkpoint { .. })
        ) {
            self.connector
                .connect_workspace_checkpoints(self.target, params.run_id.clone())
                .await?
        } else {
            self.connector
                .connect_workspace_recovery(self.target, params.run_id.clone())
                .await?
        };
        // Persist the authorized transition before dispatch. Any missing/invalid reply leaves it
        // available for reconciliation with the next status, including after a client restart.
        let previous_connections = self
            .connector
            .prepare_workspace_recovery_resume(self.target, &params)
            .await?;
        let result = ClusterClient::new(transport.as_ref())
            .run_resume(params.clone())
            .await
            .map_err(protocol_error)?;
        self.connector
            .workspace_recovery_resumed(self.target, &params, previous_connections)
            .await?;
        Ok(result)
    }

    pub async fn discard_workspace(
        &self,
        params: openengine_cluster_protocol::RunDiscardWorkspaceParams,
    ) -> Result<openengine_cluster_protocol::RunDiscardWorkspaceResult, NativeV2CliError> {
        let run_id = params.run_id.clone();
        let result = if let Some(result) = self
            .connector
            .hosted_run_discard_workspace(self.target, params.clone())
            .await?
        {
            result
        } else {
            let transport = self
                .connector
                .connect_workspace_recovery(self.target, run_id.clone())
                .await?;
            ClusterClient::new(transport.as_ref())
                .run_discard_workspace(params)
                .await
                .map_err(protocol_error)?
        };
        if result.run_id != run_id {
            return Err(NativeV2CliError::Protocol(
                "workspace discard returned a different run ID".to_owned(),
            ));
        }
        self.connector
            .revoke_workspace_recovery(self.target, &result.run_id)?;
        Ok(result)
    }
}
