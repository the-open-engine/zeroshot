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
        self.inner
            .steer(params)
            .await
            .map_err(crate::native_v2_platform::platform_backend_error)
    }

    async fn run_resume(
        &self,
        context: &ConnectionContext,
        mut params: openengine_cluster_protocol::RunResumeParams,
    ) -> Result<openengine_cluster_protocol::RunResumeResult, BackendError> {
        params.answer_actor = crate::native_v2_request::actor(context);
        if let Some(root) = context
            .identity()
            .binding_attributes()
            .get("zeroshot.local.input-root")
        {
            self.inner
                .normalize_local_answer(&mut params, std::path::Path::new(root))
                .await
                .map_err(crate::native_v2_platform::platform_backend_error)?;
        }

        self.require_run(&params.run_id)?;
        params.part_id = params.run_id.clone();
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
                crate::native_v2_platform::platform_backend_error(
                    crate::native_v2_platform::NativeV2PlatformError::NeedsContinuation,
                )
            })
    }

    async fn run_suspend(
        &self,
        context: &ConnectionContext,
        params: openengine_cluster_protocol::RunSuspendParams,
    ) -> Result<openengine_cluster_protocol::RunSuspendResult, BackendError> {
        self.require_run(&params.run_id)?;
        let _ = context;
        self.inner
            .suspend(params)
            .await
            .map_err(crate::native_v2_platform::platform_backend_error)
    }

    async fn run_vectors(
        &self,
        context: &ConnectionContext,
        params: openengine_cluster_protocol::RunVectorsParams,
    ) -> Result<openengine_cluster_protocol::RunVectorsResult, BackendError> {
        self.require_run(&params.run_id)?;
        let _ = context;
        self.inner
            .vectors(params)
            .await
            .map_err(crate::native_v2_platform::platform_backend_error)
    }

    async fn run_vector(
        &self,
        context: &ConnectionContext,
        params: openengine_cluster_protocol::RunVectorParams,
    ) -> Result<openengine_cluster_protocol::RunVectorResult, BackendError> {
        self.require_run(&params.run_id)?;
        let _ = context;
        self.inner
            .vector(params)
            .await
            .map_err(crate::native_v2_platform::platform_backend_error)
    }

    async fn run_checkpoints(
        &self,
        context: &ConnectionContext,
        params: openengine_cluster_protocol::RunCheckpointsParams,
    ) -> Result<openengine_cluster_protocol::RunCheckpointsResult, BackendError> {
        self.require_run(&params.run_id)?;
        let _ = context;
        self.inner
            .checkpoints(params)
            .await
            .map_err(crate::native_v2_platform::platform_backend_error)
    }

    async fn run_status(
        &self,
        context: &ConnectionContext,
        params: RunStatusParams,
    ) -> Result<RunStatusResult, BackendError> {
        self.require_run(&params.run_id)?;
        let _ = context;
        self.inner
            .status(params)
            .await
            .map_err(crate::native_v2_platform::platform_backend_error)
    }

    async fn run_watch(
        &self,
        context: &ConnectionContext,
        params: RunWatchParams,
    ) -> Result<(RunWatchResult, RunWatchEventStream), BackendError> {
        self.require_run(&params.run_id)?;
        let _ = context;
        self.inner.watch_private(params).await
    }

    async fn run_logs(
        &self,
        context: &ConnectionContext,
        params: RunLogsParams,
    ) -> Result<(RunLogsResult, RunLogEventStream), BackendError> {
        self.require_run(&params.run_id)?;
        let _ = context;
        self.inner.logs_private(params).await
    }

    async fn run_attach(
        &self,
        context: &ConnectionContext,
        params: RunAttachParams,
    ) -> Result<(RunAttachResult, RunAttachEventStream), BackendError> {
        self.require_run(&params.run_id)?;
        let _ = context;
        self.inner.attach_private(params).await
    }

    async fn run_force(
        &self,
        context: &ConnectionContext,
        params: RunForceParams,
    ) -> Result<RunForceResult, BackendError> {
        self.require_run(&params.run_id)?;
        let _ = context;
        self.inner
            .force(params)
            .await
            .map_err(crate::native_v2_platform::platform_backend_error)
    }
}
