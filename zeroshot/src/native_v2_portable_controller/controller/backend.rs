use async_trait::async_trait;
use openengine_cluster_protocol::{
    GetParams, GetResult, InitializeParams, InitializeResult, RUN_CONFLICT, RunAttachParams,
    RunAttachResult, RunForceParams, RunForceResult, RunListParams, RunListResult, RunLogsParams,
    RunLogsResult, RunStatusParams, RunStatusResult, RunSubmitParams, RunSubmitResult,
    RunWatchParams, RunWatchResult,
};
use openengine_cluster_server::native_v2::{
    RunAttachEventStream, RunLogEventStream, RunWatchEventStream,
};
use openengine_cluster_server::{BackendError, ClusterBackend, ConnectionContext};

use super::PortableRunController;

#[async_trait]
impl ClusterBackend for PortableRunController {
    async fn initialize(
        &self,
        context: &ConnectionContext,
        params: InitializeParams,
    ) -> Result<InitializeResult, BackendError> {
        ClusterBackend::initialize(self.inner.as_ref(), context, params).await
    }

    async fn get(
        &self,
        context: &ConnectionContext,
        params: GetParams,
    ) -> Result<GetResult, BackendError> {
        ClusterBackend::get(self.inner.as_ref(), context, params).await
    }

    async fn run_submit(
        &self,
        _context: &ConnectionContext,
        _params: RunSubmitParams,
    ) -> Result<RunSubmitResult, BackendError> {
        Err(BackendError::application(
            RUN_CONFLICT,
            "portable controller already owns one immutable run",
            Some(serde_json::json!({ "runId": self.run_id })),
        ))
    }

    async fn run_list(
        &self,
        context: &ConnectionContext,
        params: RunListParams,
    ) -> Result<RunListResult, BackendError> {
        ClusterBackend::run_list(self.inner.as_ref(), context, params).await
    }

    async fn run_steer(
        &self,
        context: &ConnectionContext,
        params: openengine_cluster_protocol::RunSteerParams,
    ) -> Result<openengine_cluster_protocol::RunSteerResult, BackendError> {
        if context
            .identity()
            .binding_attributes()
            .get(crate::execution::process::authority::HUMAN_STEERING_ATTRIBUTE)
            != Some("true")
        {
            return Err(BackendError::application(
                RUN_CONFLICT,
                crate::execution::process::authority::MANDATE_REQUIRED,
                None,
            ));
        }
        self.require_run(&params.run_id)?;
        ClusterBackend::run_steer(self.inner.as_ref(), context, params).await
    }

    async fn run_resume(
        &self,
        _context: &ConnectionContext,
        params: openengine_cluster_protocol::RunResumeParams,
    ) -> Result<openengine_cluster_protocol::RunResumeResult, BackendError> {
        self.require_run(&params.run_id)?;
        self.require_run(&params.part_id)?;
        if params
            .from
            .as_ref()
            .and_then(|from| from.request_id())
            .is_none()
        {
            return Err(BackendError::application(
                RUN_CONFLICT,
                "live answers require a request ID",
                None,
            ));
        }
        self.inner
            .try_live_answer(&params)
            .await
            .map_err(crate::native_v2_platform::platform_backend_error)?
            .ok_or_else(|| {
                BackendError::application(
                    RUN_CONFLICT,
                    "request needs a suspended continuation",
                    None,
                )
            })
    }

    async fn run_suspend(
        &self,
        context: &ConnectionContext,
        params: openengine_cluster_protocol::RunSuspendParams,
    ) -> Result<openengine_cluster_protocol::RunSuspendResult, BackendError> {
        self.require_run(&params.run_id)?;
        ClusterBackend::run_suspend(self.inner.as_ref(), context, params).await
    }

    async fn run_vectors(
        &self,
        context: &ConnectionContext,
        params: openengine_cluster_protocol::RunVectorsParams,
    ) -> Result<openengine_cluster_protocol::RunVectorsResult, BackendError> {
        self.require_run(&params.run_id)?;
        ClusterBackend::run_vectors(self.inner.as_ref(), context, params).await
    }

    async fn run_vector(
        &self,
        context: &ConnectionContext,
        params: openengine_cluster_protocol::RunVectorParams,
    ) -> Result<openengine_cluster_protocol::RunVectorResult, BackendError> {
        self.require_run(&params.run_id)?;
        ClusterBackend::run_vector(self.inner.as_ref(), context, params).await
    }

    async fn run_checkpoints(
        &self,
        context: &ConnectionContext,
        params: openengine_cluster_protocol::RunCheckpointsParams,
    ) -> Result<openengine_cluster_protocol::RunCheckpointsResult, BackendError> {
        self.require_run(&params.run_id)?;
        ClusterBackend::run_checkpoints(self.inner.as_ref(), context, params).await
    }

    async fn run_status(
        &self,
        context: &ConnectionContext,
        mut params: RunStatusParams,
    ) -> Result<RunStatusResult, BackendError> {
        self.require_run(&params.run_id)?;
        // This socket owns one ledger. The local CLI follows accepted handoffs across sockets.
        params.part_id.get_or_insert_with(|| params.run_id.clone());
        ClusterBackend::run_status(self.inner.as_ref(), context, params).await
    }

    async fn run_watch(
        &self,
        context: &ConnectionContext,
        mut params: RunWatchParams,
    ) -> Result<(RunWatchResult, RunWatchEventStream), BackendError> {
        self.require_run(&params.run_id)?;
        // This socket owns one ledger. The local CLI follows accepted handoffs across sockets.
        params.part_id.get_or_insert_with(|| params.run_id.clone());
        ClusterBackend::run_watch(self.inner.as_ref(), context, params).await
    }

    async fn run_logs(
        &self,
        context: &ConnectionContext,
        mut params: RunLogsParams,
    ) -> Result<(RunLogsResult, RunLogEventStream), BackendError> {
        self.require_run(&params.run_id)?;
        // This socket owns one ledger. The local CLI follows accepted handoffs across sockets.
        params.part_id.get_or_insert_with(|| params.run_id.clone());
        ClusterBackend::run_logs(self.inner.as_ref(), context, params).await
    }

    async fn run_attach(
        &self,
        context: &ConnectionContext,
        params: RunAttachParams,
    ) -> Result<(RunAttachResult, RunAttachEventStream), BackendError> {
        self.require_run(&params.run_id)?;
        ClusterBackend::run_attach(self.inner.as_ref(), context, params).await
    }

    async fn run_force(
        &self,
        context: &ConnectionContext,
        params: RunForceParams,
    ) -> Result<RunForceResult, BackendError> {
        self.require_run(&params.run_id)?;
        ClusterBackend::run_force(self.inner.as_ref(), context, params).await
    }
}
