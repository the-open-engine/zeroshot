//! Per-method request routing: decode typed params, invoke the backend, serialize the response.

use std::sync::Arc;

use openengine_cluster_protocol::{
    ApplyParams, DeleteParams, DomainErrorData, GetParams, InitializeParams, PlanParams, RequestId,
    ResubmitParams, RetryParams, RunCheckpointsParams, RunDiscardWorkspaceParams, RunResumeParams,
    RunSubmitParams, StopParams, UpdateParams, APPLICATION_ERROR, INTERNAL_ERROR_CODE,
    INVALID_PARAMS, METHOD_NOT_FOUND, PROTOCOL_VERSION, RUN_CHECKPOINTS_METHOD,
    RUN_DISCARD_WORKSPACE_METHOD, RUN_FORCE_METHOD, RUN_LIST_METHOD, RUN_RESUME_METHOD,
    RUN_STATUS_METHOD, RUN_SUBMIT_METHOD, SCHEMA_VIOLATION, UNSUPPORTED_PROTOCOL_VERSION,
};
use serde_json::{json, Value};

use crate::connection::{DecodedRequest, ObservationOptions};
use crate::method_registry::{method_descriptor, MethodDescriptor, MethodKind};
use crate::{
    serialize_backend_error, serialize_error, serialize_success, BackendError, ClusterBackend,
    ConnectionContext, Dispatcher,
};

impl<B> Dispatcher<B>
where
    B: ClusterBackend,
{
    #[must_use]
    pub fn new(backend: B, context: ConnectionContext) -> Self {
        Self {
            initialized: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            backend: Arc::new(backend),
            context,
        }
    }

    #[must_use]
    pub fn from_shared(backend: Arc<B>, context: ConnectionContext) -> Self {
        Self {
            backend,
            context,
            initialized: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    pub(crate) fn backend(&self) -> &Arc<B> {
        &self.backend
    }

    pub(crate) fn context(&self) -> &ConnectionContext {
        &self.context
    }

    pub async fn dispatch(&self, input: &str) -> String {
        let request = match DecodedRequest::decode(input) {
            Ok(request) => request,
            Err(response) => return response,
        };
        self.dispatch_request(request).await
    }

    pub async fn dispatch_decoded(&self, id: RequestId, method: &str, params: Value) -> String {
        self.dispatch_request(DecodedRequest {
            id,
            method: method.to_owned(),
            params,
            observations: Default::default(),
        })
        .await
    }

    pub(crate) async fn dispatch_request(&self, request: DecodedRequest) -> String {
        let Some(descriptor) = method_descriptor(&request.method) else {
            return serialize_error(Some(request.id), METHOD_NOT_FOUND, "Method not found", None);
        };
        match descriptor.kind {
            MethodKind::Unary => {}
            MethodKind::Subscription(_) => {
                return serialize_error(
                    Some(request.id),
                    METHOD_NOT_FOUND,
                    "Method not found",
                    None,
                );
            }
        }
        if !request.params.is_object() {
            return serialize_error(Some(request.id), INVALID_PARAMS, "Invalid params", None);
        }
        if descriptor.name != "initialize" {
            if let Err(error) = self.require_initialized() {
                return serialize_backend_error(request.id, error);
            }
        }
        match descriptor.name {
            RUN_LIST_METHOD => {
                dispatch_observation(
                    request,
                    |params| self.run_list(params),
                    |list, options| {
                        for run in &mut list.runs {
                            options.apply(&mut run.status, &mut run.delivery_status);
                        }
                    },
                )
                .await
            }
            RUN_STATUS_METHOD => {
                dispatch_observation(
                    request,
                    |params| self.run_status(params),
                    |run, options| options.apply(&mut run.status, &mut run.delivery_status),
                )
                .await
            }
            RUN_FORCE_METHOD => {
                dispatch_observation(
                    request,
                    |params| self.run_force(params),
                    |run, options| options.apply(&mut run.status, &mut run.delivery_status),
                )
                .await
            }
            openengine_cluster_protocol::RUN_SUSPEND_METHOD => {
                dispatch_observation(
                    request,
                    |params| self.run_suspend(params),
                    |run, options| options.apply(&mut run.status, &mut run.delivery_status),
                )
                .await
            }
            _ => self.route(descriptor, request.id, request.params).await,
        }
    }

    pub(crate) fn require_initialized(&self) -> Result<(), BackendError> {
        if self.initialized.load(std::sync::atomic::Ordering::Acquire) {
            Ok(())
        } else {
            Err(BackendError::application(
                UNSUPPORTED_PROTOCOL_VERSION,
                "Upgrade and initialize with openengine.cluster/v6 before using this connection",
                None,
            ))
        }
    }

    async fn route(&self, descriptor: &MethodDescriptor, id: RequestId, params: Value) -> String {
        match descriptor.name {
            "initialize" => self.dispatch_initialize(id, params).await,
            "plan" => self.dispatch_plan(id, params).await,
            "apply" => self.dispatch_apply(id, params).await,
            "get" => self.dispatch_get(id, params).await,
            _ => {
                self.route_lifecycle_or_native(descriptor.name, id, params)
                    .await
            }
        }
    }

    async fn route_lifecycle_or_native(
        &self,
        method: &str,
        id: RequestId,
        params: Value,
    ) -> String {
        match method {
            "update" => self.dispatch_update(id, params).await,
            "stop" => self.dispatch_stop(id, params).await,
            "retry" => self.dispatch_retry(id, params).await,
            "resubmit" => self.dispatch_resubmit(id, params).await,
            "delete" => self.dispatch_delete(id, params).await,
            _ => self.route_native_v2(method, id, params).await,
        }
    }

    async fn route_native_v2(&self, method: &str, id: RequestId, params: Value) -> String {
        match method {
            RUN_SUBMIT_METHOD => self.dispatch_run_submit(id, params).await,
            openengine_cluster_protocol::RUN_STEER_METHOD => {
                self.dispatch_run_steer(id, params).await
            }
            openengine_cluster_protocol::INBOX_LIST_METHOD => {
                self.dispatch_inbox_list(id, params).await
            }
            openengine_cluster_protocol::INBOX_SHOW_METHOD => {
                self.dispatch_inbox_show(id, params).await
            }
            openengine_cluster_protocol::RUN_VECTORS_METHOD => {
                self.dispatch_run_vectors(id, params).await
            }
            openengine_cluster_protocol::RUN_VECTOR_METHOD => {
                self.dispatch_run_vector(id, params).await
            }
            RUN_CHECKPOINTS_METHOD => self.dispatch_run_checkpoints(id, params).await,
            openengine_cluster_protocol::RUN_RESUME_REQUIREMENTS_METHOD => {
                self.dispatch_run_resume_requirements(id, params).await
            }
            RUN_RESUME_METHOD => self.dispatch_run_resume(id, params).await,
            RUN_DISCARD_WORKSPACE_METHOD => self.dispatch_run_discard_workspace(id, params).await,
            _ => serialize_error(Some(id), METHOD_NOT_FOUND, "Method not found", None),
        }
    }

    async fn dispatch_plan(&self, id: RequestId, params: Value) -> String {
        let params = match serde_json::from_value::<PlanParams>(params) {
            Ok(params) => params,
            Err(_) => {
                return serialize_error(
                    Some(id),
                    INVALID_PARAMS,
                    "Invalid params",
                    Some(DomainErrorData::new(SCHEMA_VIOLATION)),
                );
            }
        };
        match self.backend.plan(&self.context, params).await {
            Ok(result) => serialize_success(id, result),
            Err(error) => serialize_backend_error(id, error),
        }
    }

    async fn dispatch_apply(&self, id: RequestId, params: Value) -> String {
        let params = match serde_json::from_value::<ApplyParams>(params) {
            Ok(params) => params,
            Err(_) => {
                return serialize_error(
                    Some(id),
                    INVALID_PARAMS,
                    "Invalid params",
                    Some(DomainErrorData::new(SCHEMA_VIOLATION)),
                );
            }
        };
        match self.backend.apply(&self.context, params).await {
            Ok(result) => serialize_success(id, result),
            Err(error) => serialize_backend_error(id, error),
        }
    }

    async fn dispatch_initialize(&self, id: RequestId, params: Value) -> String {
        let params = match serde_json::from_value::<InitializeParams>(params) {
            Ok(params) => params,
            Err(_) => {
                self.initialized
                    .store(false, std::sync::atomic::Ordering::Release);
                return serialize_error(Some(id), INVALID_PARAMS, "Invalid params", None);
            }
        };
        if params.protocol_version != PROTOCOL_VERSION {
            self.initialized
                .store(false, std::sync::atomic::Ordering::Release);
            return serialize_error(
                Some(id),
                APPLICATION_ERROR,
                "Unsupported protocol version",
                Some(DomainErrorData {
                    code: UNSUPPORTED_PROTOCOL_VERSION.to_owned(),
                    details: Some(json!({
                        "requestedProtocolVersion": params.protocol_version,
                        "supportedProtocolVersion": PROTOCOL_VERSION,
                    })),
                }),
            );
        }

        // Independent clients can initialize on one connection. Keep its established
        // admission usable while a compatible handshake is pending; a failure revokes it.
        let result = self
            .backend
            .initialize(&self.context, params)
            .await
            .and_then(|result| {
                result
                    .validate_protocol_version()
                    .map_err(|error| BackendError::new(INTERNAL_ERROR_CODE, error.to_string()))?;
                Ok(result)
            });
        self.initialized
            .store(result.is_ok(), std::sync::atomic::Ordering::Release);
        match result {
            Ok(result) => serialize_success(id, result),
            Err(error) => serialize_backend_error(id, error),
        }
    }

    async fn dispatch_get(&self, id: RequestId, params: Value) -> String {
        let params = match serde_json::from_value::<GetParams>(params) {
            Ok(params) => params,
            Err(_) => {
                return serialize_error(Some(id), INVALID_PARAMS, "Invalid params", None);
            }
        };

        match self.backend.get(&self.context, params).await {
            Ok(result) => serialize_success(id, result),
            Err(error) => serialize_backend_error(id, error),
        }
    }

    async fn dispatch_update(&self, id: RequestId, params: Value) -> String {
        let params = match serde_json::from_value::<UpdateParams>(params) {
            Ok(params) => params,
            Err(error) => {
                return serialize_error(
                    Some(id),
                    INVALID_PARAMS,
                    "Invalid params",
                    Some(DomainErrorData {
                        code: SCHEMA_VIOLATION.to_owned(),
                        details: Some(json!({ "reason": error.to_string() })),
                    }),
                );
            }
        };
        match self.backend.update(&self.context, params).await {
            Ok(result) => serialize_success(id, result),
            Err(error) => serialize_backend_error(id, error),
        }
    }

    async fn dispatch_stop(&self, id: RequestId, params: Value) -> String {
        let params = match serde_json::from_value::<StopParams>(params) {
            Ok(params) => params,
            Err(error) => {
                return serialize_error(
                    Some(id),
                    INVALID_PARAMS,
                    "Invalid params",
                    Some(DomainErrorData {
                        code: SCHEMA_VIOLATION.to_owned(),
                        details: Some(json!({ "reason": error.to_string() })),
                    }),
                );
            }
        };
        match self.backend.stop(&self.context, params).await {
            Ok(result) => serialize_success(id, result),
            Err(error) => serialize_backend_error(id, error),
        }
    }

    async fn dispatch_retry(&self, id: RequestId, params: Value) -> String {
        let params = match serde_json::from_value::<RetryParams>(params) {
            Ok(params) => params,
            Err(error) => {
                return serialize_error(
                    Some(id),
                    INVALID_PARAMS,
                    "Invalid params",
                    Some(DomainErrorData {
                        code: SCHEMA_VIOLATION.to_owned(),
                        details: Some(json!({ "reason": error.to_string() })),
                    }),
                );
            }
        };
        match self.backend.retry(&self.context, params).await {
            Ok(result) => serialize_success(id, result),
            Err(error) => serialize_backend_error(id, error),
        }
    }

    async fn dispatch_resubmit(&self, id: RequestId, params: Value) -> String {
        let params = match serde_json::from_value::<ResubmitParams>(params) {
            Ok(params) => params,
            Err(error) => {
                return serialize_error(
                    Some(id),
                    INVALID_PARAMS,
                    "Invalid params",
                    Some(DomainErrorData {
                        code: SCHEMA_VIOLATION.to_owned(),
                        details: Some(json!({ "reason": error.to_string() })),
                    }),
                );
            }
        };
        match self.backend.resubmit(&self.context, params).await {
            Ok(result) => serialize_success(id, result),
            Err(error) => serialize_backend_error(id, error),
        }
    }

    async fn dispatch_delete(&self, id: RequestId, params: Value) -> String {
        let params = match serde_json::from_value::<DeleteParams>(params) {
            Ok(params) => params,
            Err(error) => {
                return serialize_error(
                    Some(id),
                    INVALID_PARAMS,
                    "Invalid params",
                    Some(DomainErrorData {
                        code: SCHEMA_VIOLATION.to_owned(),
                        details: Some(json!({ "reason": error.to_string() })),
                    }),
                );
            }
        };
        match self.backend.delete(&self.context, params).await {
            Ok(result) => serialize_success(id, result),
            Err(error) => serialize_backend_error(id, error),
        }
    }

    async fn dispatch_run_submit(&self, id: RequestId, params: Value) -> String {
        let params = match serde_json::from_value::<RunSubmitParams>(params) {
            Ok(params) => params,
            Err(_) => return native_v2_invalid_params(id),
        };
        match self.run_submit(params).await {
            Ok(result) => serialize_success(id, result),
            Err(error) => serialize_backend_error(id, error),
        }
    }

    async fn dispatch_run_steer(&self, id: RequestId, params: Value) -> String {
        let params =
            match serde_json::from_value::<openengine_cluster_protocol::RunSteerParams>(params) {
                Ok(params) => params,
                Err(_) => return native_v2_invalid_params(id),
            };
        match self.run_steer(params).await {
            Ok(result) => serialize_success(id, result),
            Err(error) => serialize_backend_error(id, error),
        }
    }

    async fn dispatch_run_vectors(&self, id: RequestId, params: Value) -> String {
        let params =
            match serde_json::from_value::<openengine_cluster_protocol::RunVectorsParams>(params) {
                Ok(params) => params,
                Err(_) => return native_v2_invalid_params(id),
            };
        match self.run_vectors(params).await {
            Ok(result) => serialize_success(id, result),
            Err(error) => serialize_backend_error(id, error),
        }
    }

    async fn dispatch_inbox_show(&self, id: RequestId, params: Value) -> String {
        let params =
            match serde_json::from_value::<openengine_cluster_protocol::InboxShowParams>(params) {
                Ok(params) => params,
                Err(_) => return native_v2_invalid_params(id),
            };
        match self.inbox_show(params).await {
            Ok(result) => serialize_success(id, result),
            Err(error) => serialize_backend_error(id, error),
        }
    }

    async fn dispatch_inbox_list(&self, id: RequestId, params: Value) -> String {
        let params =
            match serde_json::from_value::<openengine_cluster_protocol::InboxListParams>(params) {
                Ok(params) => params,
                Err(_) => return native_v2_invalid_params(id),
            };
        match self.inbox_list(params).await {
            Ok(result) => serialize_success(id, result),
            Err(error) => serialize_backend_error(id, error),
        }
    }

    async fn dispatch_run_vector(&self, id: RequestId, params: Value) -> String {
        let params =
            match serde_json::from_value::<openengine_cluster_protocol::RunVectorParams>(params) {
                Ok(params) => params,
                Err(_) => return native_v2_invalid_params(id),
            };
        match self.run_vector(params).await {
            Ok(result) => serialize_success(id, result),
            Err(error) => serialize_backend_error(id, error),
        }
    }

    async fn dispatch_run_checkpoints(&self, id: RequestId, params: Value) -> String {
        let params = match serde_json::from_value::<RunCheckpointsParams>(params) {
            Ok(params) => params,
            Err(_) => return native_v2_invalid_params(id),
        };
        match self.run_checkpoints(params).await {
            Ok(result) => serialize_success(id, result),
            Err(error) => serialize_backend_error(id, error),
        }
    }

    async fn dispatch_run_resume_requirements(&self, id: RequestId, params: Value) -> String {
        let params = match serde_json::from_value::<
            openengine_cluster_protocol::RunResumeRequirementsParams,
        >(params)
        {
            Ok(params) => params,
            Err(_) => return native_v2_invalid_params(id),
        };
        match self.run_resume_requirements(params).await {
            Ok(result) => serialize_success(id, result),
            Err(error) => serialize_backend_error(id, error),
        }
    }

    async fn dispatch_run_resume(&self, id: RequestId, params: Value) -> String {
        let params = match serde_json::from_value::<RunResumeParams>(params) {
            Ok(params) => params,
            Err(_) => return native_v2_invalid_params(id),
        };
        match self.run_resume(params).await {
            Ok(result) => serialize_success(id, result),
            Err(error) => serialize_backend_error(id, error),
        }
    }

    async fn dispatch_run_discard_workspace(&self, id: RequestId, params: Value) -> String {
        let params = match serde_json::from_value::<RunDiscardWorkspaceParams>(params) {
            Ok(params) => params,
            Err(_) => return native_v2_invalid_params(id),
        };
        match self.run_discard_workspace(params).await {
            Ok(result) => serialize_success(id, result),
            Err(error) => serialize_backend_error(id, error),
        }
    }
}

// Apply request-scoped observation flags to a typed
// result so nested user output and the backend's stored state are never altered.
async fn dispatch_observation<P, T, F>(
    request: DecodedRequest,
    call: impl FnOnce(P) -> F,
    project: impl FnOnce(&mut T, ObservationOptions),
) -> String
where
    P: serde::de::DeserializeOwned,
    T: serde::Serialize,
    F: std::future::Future<Output = Result<T, BackendError>>,
{
    let Ok(params) = serde_json::from_value(request.params) else {
        return native_v2_invalid_params(request.id);
    };
    match call(params).await {
        Ok(mut result) => {
            project(&mut result, request.observations);
            serialize_success(request.id, result)
        }
        Err(error) => serialize_backend_error(request.id, error),
    }
}

fn native_v2_invalid_params(id: RequestId) -> String {
    serialize_error(
        Some(id),
        INVALID_PARAMS,
        "Invalid params",
        Some(DomainErrorData::new(SCHEMA_VIOLATION)),
    )
}
