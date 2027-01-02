use std::io;
use std::future::Future;
use std::sync::Arc;

use async_trait::async_trait;
use openengine_cluster_protocol::{
    GetParams, GetResult, InitializeParams, InitializeResult, RunAttachParams, RunAttachResult,
    RunCheckpointsParams, RunCheckpointsResult, RunDiscardWorkspaceParams,
    RunDiscardWorkspaceResult, RunForceParams, RunForceResult, RunListParams, RunListResult, RunId,
    RunLogsParams, RunLogsResult, RunResumeFrom, RunResumeParams, RunResumeResult, RunStatusParams,
    RunStatusResult, RunSubmitParams, RunSubmitResult, RunWatchParams, RunWatchResult,
    TargetOecpSessionRequest, TargetPrivateBootstrapRequest, INVALID_PHASE, RUN_CONFLICT,
    SCHEMA_VIOLATION, TARGET_PRIVATE_BOOTSTRAP_PATH, is_canonical_uuid_v7,
};
use openengine_cluster_server::admission::CancellationSignal;
use openengine_cluster_server::identity::{
    ConnectionBinding, ConnectionIdentity, StaticConnectionIdentityResolver, SystemConnectionTime,
};
use openengine_cluster_server::native_v2::{
    RunAttachEventStream, RunLogEventStream, RunWatchEventStream,
};
use openengine_cluster_server::{BackendError, ClusterBackend, ConnectionContext};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio_tungstenite::accept_async_with_config;
use url::Url;

use super::{
    DISCOVERY_PATH, NativeV2TargetAuthority, OECP_PATH, OPERATOR_DIAGNOSTICS_PATH_PREFIX, RUN_PATH,
    SESSION_PATH, TargetAuthentication, TargetAuthorityError, TargetDiscoveryDocument,
    TargetOecpSession, TargetRunRequest, TargetSessionAuthority,
};
use crate::native_v2_platform::{NativeV2PlatformController, platform_backend_error};
use super::private_access::{PrivateTargetAccess, TargetBootstrapKey};

#[path = "transport_files.rs"]
mod files;
#[path = "transport_memory.rs"]
mod memory;
pub use files::TargetFilesMount;

#[path = "transport_history.rs"]
mod history;
#[path = "transport_http.rs"]
mod http;
#[cfg(feature = "ui")]
#[path = "transport_profiles.rs"]
mod profiles;
use http::{
    HttpRequest, HttpResponse, RequestHead, authority_error_response, peek_request_head,
    invalid_request_response, not_found_response, read_http_request, request_timeout_response,
    run_error_response, unavailable_response, write_and_close, write_http_response,
};

const MAX_HEADER_BYTES: usize = 32 * 1024;
const MAX_PRIVATE_REQUEST_BYTES: usize = 4 * 1024 * 1024;
const MAX_BEARER_BYTES: usize = 16 * 1024;
const REQUEST_HEAD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const CONNECTION_DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const MAX_CONNECTIONS: usize = 256;

/// The optional forge secret is invocation-only and intentionally has no Debug implementation.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct DirectTaskResolutionRequest {
    request: crate::native_v2_review::ReviewResolutionRequest,
    #[serde(default)]
    github_token: Option<String>,
}

/// Concrete target-wide HTTP/WebSocket binding. Hosted access consumes bearer authority supplied
/// by its host. Explicit direct access uses one static target identity and no Authorization.
pub struct NativeV2TargetServer {
    files: Option<files::MountedFiles>,
    memory_export_enabled: bool,
    target: Arc<NativeV2TargetAuthority>,
    access: TargetServerAccess,
    oecp_endpoint: String,
    #[cfg(feature = "ui")]
    ui: Option<crate::profile_ui::UiService>,
}

enum TargetServerAccess {
    Hosted(Arc<dyn TargetSessionAuthority>),
    Private {
        access: Arc<PrivateTargetAccess>,
        identity: ConnectionIdentity,
    },
    Direct(ConnectionIdentity),
    Registered(ConnectionIdentity),
}

impl TargetServerAccess {
    const fn authentication(&self) -> TargetAuthentication {
        match self {
            Self::Hosted(_) => TargetAuthentication::HostedOauth,
            Self::Private { .. } => TargetAuthentication::PrivateCapability,
            Self::Direct(_) | Self::Registered(_) => TargetAuthentication::None,
        }
    }

    const fn private_tasks(&self) -> bool {
        matches!(self, Self::Private { .. })
    }

    const fn permits_workspace_recovery(&self) -> bool {
        !matches!(self, Self::Hosted(_))
    }
}

impl NativeV2TargetServer {
    pub fn new_hosted(
        target: Arc<NativeV2TargetAuthority>,
        sessions: Arc<dyn TargetSessionAuthority>,
        oecp_endpoint: impl Into<String>,
    ) -> Result<Self, TargetAuthorityError> {
        Self::new(target, TargetServerAccess::Hosted(sessions), oecp_endpoint)
    }

    pub fn new_direct(
        target: Arc<NativeV2TargetAuthority>,
        identity: ConnectionIdentity,
        oecp_endpoint: impl Into<String>,
    ) -> Result<Self, TargetAuthorityError> {
        Self::new(target, TargetServerAccess::Direct(identity), oecp_endpoint)
    }

    /// Only the authenticated outbound carrier supplies connections to this server.
    pub(crate) fn new_registered(
        target: Arc<NativeV2TargetAuthority>,
        identity: ConnectionIdentity,
        oecp_endpoint: impl Into<String>,
        staging: Option<&crate::native_v2_files::WorkspaceFiles>,
    ) -> Result<Self, TargetAuthorityError> {
        let mut server = Self::new(
            target,
            TargetServerAccess::Registered(identity),
            oecp_endpoint,
        )?;
        server.files = staging.cloned().map(files::MountedFiles::Registered);
        Ok(server)
    }

    pub fn new_private(
        target: Arc<NativeV2TargetAuthority>,
        identity: ConnectionIdentity,
        oecp_endpoint: impl Into<String>,
        bootstrap_key: TargetBootstrapKey,
    ) -> Result<Self, TargetAuthorityError> {
        Self::new(
            target,
            TargetServerAccess::Private {
                access: Arc::new(PrivateTargetAccess::new(bootstrap_key)),
                identity,
            },
            oecp_endpoint,
        )
    }

    fn new(
        target: Arc<NativeV2TargetAuthority>,
        access: TargetServerAccess,
        oecp_endpoint: impl Into<String>,
    ) -> Result<Self, TargetAuthorityError> {
        if !matches!(&access, TargetServerAccess::Private { .. }) {
            target
                .run_sizes()
                .ok_or_else(|| {
                    TargetAuthorityError::invalid(
                        "a public target must advertise its run size catalog",
                    )
                })?
                .validate()
                .map_err(|error| TargetAuthorityError::invalid(error.to_string()))?;
        }
        let endpoint = oecp_endpoint.into();
        validate_oecp_endpoint(&endpoint)?;
        Ok(Self {
            files: None,
            memory_export_enabled: false,
            target,
            access,
            oecp_endpoint: endpoint,
            #[cfg(feature = "ui")]
            ui: None,
        })
    }

    /// Mounts the standalone workspace only on an explicitly unauthenticated direct target.
    /// Private and hosted targets need their host's authenticated UI adapter instead.
    #[cfg(feature = "ui")]
    pub fn with_ui(
        mut self,
        ui: crate::profile_ui::UiService,
    ) -> Result<Self, TargetAuthorityError> {
        if !matches!(self.access, TargetServerAccess::Direct(_)) {
            return Err(TargetAuthorityError::invalid(
                "the standalone UI requires direct target access",
            ));
        }
        self.ui = Some(ui);
        Ok(self)
    }

    /// Serves a supplied listener. Platform hosting may instead call [`Self::serve_connection`] from
    /// its existing listener/TLS lifecycle.
    pub async fn serve(self: Arc<Self>, listener: TcpListener) -> io::Result<()> {
        self.serve_until(listener, std::future::pending()).await
    }

    /// Stops accepting on host shutdown, closes UI subscriptions, and bounds connection draining.
    /// These connections only observe/control the separately owned target; closing them never
    /// synthesizes a run cancellation. Dropping this future also drops its owned connection tasks.
    pub async fn serve_until(
        self: Arc<Self>,
        listener: TcpListener,
        shutdown: impl Future<Output = ()>,
    ) -> io::Result<()> {
        tokio::pin!(shutdown);
        let mut connections = JoinSet::new();
        let result = loop {
            tokio::select! {
                biased;
                () = &mut shutdown => break Ok(()),
                accepted = listener.accept(), if connections.len() < MAX_CONNECTIONS => {
                    let (stream, _) = match accepted {
                        Ok(accepted) => accepted,
                        Err(error) => break Err(error),
                    };
                    let server = self.clone();
                    connections.spawn(async move { server.serve_connection(stream).await });
                }
                _ = connections.join_next(), if !connections.is_empty() => {}
            }
        };
        drop(listener);
        #[cfg(feature = "ui")]
        if let Some(ui) = &self.ui {
            ui.shutdown();
        }
        let drained = tokio::time::timeout(CONNECTION_DRAIN_TIMEOUT, async {
            while connections.join_next().await.is_some() {}
        })
        .await;
        if drained.is_err() {
            connections.shutdown().await;
        }
        result
    }

    /// Routes one real TCP connection. WebSocket handshakes remain on the same target authority
    /// as discovery/session, and the resulting OECP backend is the shared target controller.
    pub async fn serve_connection(&self, mut stream: TcpStream) -> io::Result<()> {
        let head = match read_request_head(&stream).await {
            Ok(head) => head,
            Err(error) => return write_request_error(&mut stream, error).await,
        };
        if matches!(head.path.as_str(), "/native-v2/run" | "/native-v2/v5/run") {
            let mut headers = vec![0; head.encoded_len];
            tokio::io::AsyncReadExt::read_exact(&mut stream, &mut headers).await?;
            return write_http_response(
                &mut stream,
                HttpResponse::problem(
                    426,
                    "protocol.upgrade_required",
                    "Upgrade the Zeroshot client: hosted runs v6 is required",
                ),
            )
            .await;
        }
        #[cfg(feature = "ui")]
        if head.is_ui_route() {
            if let Some(ui) = &self.ui {
                // The UI router owns every subsequent request on this connection. Its route
                // set excludes native control endpoints, including HTTP keep-alive requests.
                return ui.serve_connection(stream).await;
            }
        }
        if head.is_websocket_upgrade() {
            return self.serve_oecp(stream, head).await;
        }
        if head.path == openengine_cluster_protocol::TARGET_FILES_PATH {
            return self.serve_files(stream, head).await;
        }
        let request = match read_http_request(&mut stream, head).await {
            Ok(request) => request,
            Err(error) => return write_request_error(&mut stream, error).await,
        };
        let response = self.handle_http(request).await;
        write_http_response(&mut stream, response).await
    }

    async fn serve_oecp(&self, stream: TcpStream, head: RequestHead) -> io::Result<()> {
        if head.method != "GET" || head.path != OECP_PATH {
            return write_and_close(stream, not_found_response()).await;
        }
        let identity = match self.authenticate_oecp(&head).await {
            Ok(identity) => identity,
            Err(error) => return write_and_close(stream, authority_error_response(error)).await,
        };
        let controller = match self.target.controller().await {
            Ok(controller) => controller,
            Err(error) => {
                return write_and_close(stream, authority_error_response(error)).await;
            }
        };
        let websocket = accept_async_with_config(
            stream,
            Some(openengine_cluster_server::websocket::websocket_config()),
        )
        .await
        .map_err(io::Error::other)?;
        let binding = ConnectionBinding::new(
            Arc::new(TargetOecpBackend {
                #[cfg(feature = "kubernetes")]
                kubernetes: self.target.kubernetes.clone(),
                controller,
                // On registered recovery the gateway is the sole public history projector.
                // It addresses each physical worker by its own ID and native cursor.
                private_tasks: self.access.private_tasks()
                    || matches!(self.access, TargetServerAccess::Registered(_)),
                workspace_recovery: self.workspace_recovery(),
                workspace_checkpoints: self.workspace_checkpoints(),
                script_bindings: self.target.factory.supports_script_bindings(),
                postmortem_runtime: self.target.factory.supports_postmortem_runtime(),
                workspace_checkpoint_opt_out: self.target.supports_workspace_checkpoint_opt_out(),
                run_suspension: self.target.supports_run_suspension(),
                request_ask: self.target.supports_request_ask(),
            }),
            StaticConnectionIdentityResolver::new(identity),
            SystemConnectionTime,
            CancellationSignal::default(),
        );
        openengine_cluster_server::websocket::serve_websocket(binding, websocket).await
    }

    async fn handle_http(&self, request: HttpRequest) -> HttpResponse {
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", DISCOVERY_PATH) if request.body.is_empty() => match self.discovery_document() {
                Ok(document) => HttpResponse::json(200, &document),
                Err(error) => authority_error_response(error),
            },
            ("GET", path) if is_operator_diagnostics_path(path) => {
                self.handle_operator_diagnostics(request).await
            }
            ("POST", _) => self.handle_post_http(request).await,
            _ => not_found_response(),
        }
    }

    async fn serve_publication(
        &self,
        store: crate::native_v2_files::captures::CaptureStore,
        request: HttpRequest,
    ) -> HttpResponse {
        use std::io::ErrorKind;
        if let Err(error) = self.authenticate_control(&request.head).await {
            return authority_error_response(error);
        }
        let Ok(command) = openengine_cluster_protocol::bounded_json_from_slice(&request.body)
        else {
            return invalid_request_response("malformed publication operation");
        };
        match tokio::task::spawn_blocking(move || store.respond(command)).await {
            Ok(Ok(bytes)) => HttpResponse::publication(bytes),
            Ok(Err(e)) => HttpResponse::empty(match e.kind() {
                ErrorKind::NotFound => 404,
                ErrorKind::InvalidData => 400,
                ErrorKind::PermissionDenied => 403,
                _ => 503,
            }),
            Err(_) => HttpResponse::empty(503),
        }
    }

    async fn registered_publication(&self, request: HttpRequest) -> HttpResponse {
        if let Some(store) = self.target.factory.publication_store() {
            return self.serve_publication(store, request).await;
        }
        not_found_response()
    }

    async fn handle_post_http(&self, request: HttpRequest) -> HttpResponse {
        if request.path == openengine_cluster_protocol::REGISTERED_PUBLICATION_PATH
            && matches!(self.access, TargetServerAccess::Registered(_))
        {
            return self.registered_publication(request).await;
        }
        if request.path == openengine_cluster_protocol::REGISTERED_RECOVERY_PATH
            && matches!(self.access, TargetServerAccess::Registered(_))
        {
            use openengine_cluster_protocol::{RegisteredRecoveryReply, bounded_json_from_slice};
            if let Err(error) = self.authenticate_control(&request.head).await {
                return authority_error_response(error);
            }
            let Ok(command) = bounded_json_from_slice(&request.body) else {
                return invalid_request_response("malformed recovery operation");
            };
            let reply = async {
                #[cfg(feature = "kubernetes")]
                if let Some(coordinator) = &self.target.kubernetes {
                    return coordinator.registered(command).await;
                }
                let controller = self.target.controller().await?;
                use openengine_cluster_protocol::RegisteredRecovery;
                if matches!(
                    command,
                    RegisteredRecovery::Wake { .. } | RegisteredRecovery::Decide { .. }
                ) {
                    // Both commands can consume staged answer files. A lost relay must not
                    // interrupt acceptance or race the next connection's staging cleanup.
                    let turn = self.target.submission_turn().await;
                    return tokio::spawn(async move {
                        let _turn = turn;
                        controller.registered_command(command).await
                    })
                    .await
                    .map_err(|_| TargetAuthorityError::unavailable("admission interrupted"))?;
                }
                controller.registered_command(command).await
            }
            .await;
            let result = match reply {
                Ok(reply) => reply,
                Err(e) => match e.kind() {
                    super::TargetAuthorityErrorKind::Busy => RegisteredRecoveryReply::Busy,
                    super::TargetAuthorityErrorKind::Unavailable => {
                        return authority_error_response(e);
                    }
                    _ => RegisteredRecoveryReply::Refused,
                },
            };
            return HttpResponse::private_json(200, &result);
        }
        if request.path == openengine_cluster_protocol::MEMORY_EXPORT_PATH {
            return self.handle_memory_export(request).await;
        }
        #[cfg(feature = "ui")]
        if profiles::is_profile_path(&request.path) {
            return self.handle_profile(request).await;
        }
        match request.path.as_str() {
            TARGET_PRIVATE_BOOTSTRAP_PATH => self.handle_private_bootstrap(request).await,
            history::DEFINITION_PATH | history::PAGE_PATH => self.handle_history(request).await,
            RUN_PATH => self.handle_run(request).await,
            openengine_cluster_protocol::TARGET_RESOURCE_RESOLUTION_PATH => {
                self.handle_resource_resolution(request).await
            }
            openengine_cluster_protocol::TARGET_TASK_RESOLUTION_PATH => {
                self.handle_task_resolution(request).await
            }
            SESSION_PATH => self.handle_session(request).await,
            _ => not_found_response(),
        }
    }

    async fn handle_resource_resolution(&self, request: HttpRequest) -> HttpResponse {
        if !self
            .target
            .factory
            .supports_resource_resolution(self.access.authentication())
        {
            return not_found_response();
        }
        let identity = match self.authenticate_control(&request.head).await {
            Ok(identity) => identity,
            Err(error) => return authority_error_response(error),
        };
        let Ok(input) = openengine_cluster_protocol::bounded_json_from_slice(&request.body) else {
            return invalid_request_response("resource resolution request is malformed");
        };
        match self.target.factory.resolve_resource(&identity, input).await {
            Ok(resource) => HttpResponse::private_json(200, &resource),
            Err(error) => authority_error_response(error),
        }
    }

    async fn handle_task_resolution(&self, request: HttpRequest) -> HttpResponse {
        if !self
            .target
            .supports_task_resolution(self.access.authentication())
        {
            return not_found_response();
        }
        if let Err(error) = self.authenticate_control(&request.head).await {
            return authority_error_response(error);
        }
        let envelope = match self.decode_task_resolution(&request.body) {
            Ok(envelope) => envelope,
            Err(_) => return invalid_request_response("task resolution request is malformed"),
        };
        match self
            .target
            .resolve_task(envelope.request, envelope.github_token)
            .await
        {
            Ok(prepared) => HttpResponse::private_json(200, &prepared),
            Err(error) => authority_error_response(error),
        }
    }

    fn decode_task_resolution(
        &self,
        body: &[u8],
    ) -> Result<DirectTaskResolutionRequest, serde_json::Error> {
        match &self.access {
            TargetServerAccess::Hosted(_) => {
                openengine_cluster_protocol::bounded_json_from_slice(body).map(|request| {
                    DirectTaskResolutionRequest {
                        request,
                        github_token: None,
                    }
                })
            }
            TargetServerAccess::Direct(_)
            | TargetServerAccess::Registered(_)
            | TargetServerAccess::Private { .. } => {
                openengine_cluster_protocol::bounded_json_from_slice(body)
            }
        }
    }

    async fn handle_operator_diagnostics(&self, request: HttpRequest) -> HttpResponse {
        if let Err(response) = self.authenticate_private_control(&request.head).await {
            return response;
        }
        if !request.body.is_empty() {
            return invalid_request_response("operator diagnostic request is malformed");
        }
        let Some(run_id) = operator_diagnostics_run_id(&request.path) else {
            return invalid_request_response("operator diagnostic request is malformed");
        };
        HttpResponse::private_json(200, &self.target.factory.operator_diagnostics(&run_id))
    }

    async fn handle_private_bootstrap(&self, request: HttpRequest) -> HttpResponse {
        let TargetServerAccess::Private { access, .. } = &self.access else {
            return not_found_response();
        };
        let request = match openengine_cluster_protocol::bounded_json_from_slice::<
            TargetPrivateBootstrapRequest,
        >(&request.body)
        {
            Ok(request) => request,
            Err(_) => return invalid_request_response("private bootstrap request is malformed"),
        };
        match access.bootstrap(&request).await {
            Ok(()) => HttpResponse::empty(204),
            Err(error) if error.kind() == super::TargetAuthorityErrorKind::Unavailable => {
                not_found_response()
            }
            Err(error) => authority_error_response(error),
        }
    }

    async fn handle_run(&self, request: HttpRequest) -> HttpResponse {
        if let Err(error) = self.authenticate_control(&request.head).await {
            return authority_error_response(error);
        }
        let submission = match openengine_cluster_protocol::bounded_json_from_slice::<
            TargetRunRequest,
        >(&request.body)
        {
            Ok(submission) => submission,
            Err(_) => return invalid_request_response("target run request is malformed"),
        };
        if submission.requests.is_some() {
            return invalid_request_response(
                "private request routing requires an authenticated hosted invoker",
            );
        }
        if !is_canonical_uuid_v7(&submission.run_id) {
            return invalid_request_response("target run ID must be a canonical UUIDv7");
        }
        let receipt = if matches!(self.access, TargetServerAccess::Registered(_)) {
            // A dropped relay may lose the receipt. Complete the admission turn independently
            // so replay of the submitted key always sees its durable result.
            let target = self.target.clone();
            let turn = target.submission_turn().await;
            tokio::spawn(async move { target.submit_in_turn(submission, turn).await })
                .await
                .unwrap_or_else(|_| Err(TargetAuthorityError::unavailable("admission interrupted")))
        } else {
            self.target.submit(submission).await
        };
        match receipt {
            Ok(receipt) => HttpResponse::private_json(200, &receipt),
            Err(error) => run_error_response(error),
        }
    }

    async fn handle_session(&self, request: HttpRequest) -> HttpResponse {
        let identity = match self.authenticate_control(&request.head).await {
            Ok(identity) => identity,
            Err(error) => return authority_error_response(error),
        };
        let session_request = match openengine_cluster_protocol::bounded_json_from_slice::<
            TargetOecpSessionRequest,
        >(&request.body)
        {
            Ok(request) if request.run_id.as_ref().is_none_or(is_canonical_uuid_v7) => request,
            _ => return invalid_request_response("target OECP session request is malformed"),
        };
        if let Err(error) = self.target.controller().await {
            return authority_error_response(error);
        }
        self.issue_session(&identity, &session_request).await
    }

    async fn issue_session(
        &self,
        identity: &openengine_cluster_server::identity::ConnectionIdentity,
        request: &TargetOecpSessionRequest,
    ) -> HttpResponse {
        match &self.access {
            TargetServerAccess::Hosted(sessions) => {
                match sessions.issue_oecp(identity, request).await {
                    Ok(bearer_token) if valid_issued_bearer(&bearer_token) => {
                        HttpResponse::private_json(
                            200,
                            &TargetOecpSession {
                                endpoint: self.oecp_endpoint.clone(),
                                bearer_token: Some(bearer_token),
                            },
                        )
                    }
                    Ok(_) => unavailable_response(),
                    Err(error) => authority_error_response(error),
                }
            }
            TargetServerAccess::Private { access, .. } => match access.token().await {
                Ok(bearer_token) => HttpResponse::private_json(
                    200,
                    &TargetOecpSession {
                        endpoint: self.oecp_endpoint.clone(),
                        bearer_token: Some(bearer_token),
                    },
                ),
                Err(error) => authority_error_response(error),
            },
            TargetServerAccess::Direct(_) | TargetServerAccess::Registered(_) => {
                HttpResponse::private_json(
                    200,
                    &TargetOecpSession {
                        endpoint: self.oecp_endpoint.clone(),
                        bearer_token: None,
                    },
                )
            }
        }
    }

    async fn authenticate_private_control(&self, head: &RequestHead) -> Result<(), HttpResponse> {
        if !matches!(self.access, TargetServerAccess::Private { .. }) {
            return Err(not_found_response());
        }
        self.authenticate_control(head)
            .await
            .map(|_| ())
            .map_err(authority_error_response)
    }

    async fn authenticate_control(
        &self,
        head: &RequestHead,
    ) -> Result<openengine_cluster_server::identity::ConnectionIdentity, TargetAuthorityError> {
        self.authenticate(head, BearerPurpose::Control).await
    }

    fn workspace_recovery(&self) -> bool {
        self.access.permits_workspace_recovery() && self.target.supports_workspace_recovery()
    }

    fn workspace_checkpoints(&self) -> bool {
        (self.workspace_recovery() || matches!(self.access, TargetServerAccess::Registered(_)))
            && self.target.supports_workspace_checkpoints()
    }

    fn discovery_document(&self) -> Result<TargetDiscoveryDocument, TargetAuthorityError> {
        let mut document = TargetDiscoveryDocument::direct(self.access.authentication())
            .with_run_launch_names()
            .with_node_runtime_lanes()
            .with_decision_models()
            .with_issue_references()
            .with_steering();
        // Registered targets carry the same facts in the authenticated v1 greeting.
        if matches!(self.access, TargetServerAccess::Direct(_)) {
            document.extensions.execution_capabilities = self.target.execution_capabilities()?;
        }
        if matches!(self.access, TargetServerAccess::Registered(_)) {
            let checkpoints = self.workspace_checkpoints();
            document.extensions.registered_workflows =
                Some(openengine_cluster_protocol::RegisteredWorkflows {
                    version: 1,
                    platform_cli: cfg!(unix),
                    artifact_storage: crate::native_v2_files::captures::artifact_storage(),
                    request_ask: checkpoints,
                    request_inbox: checkpoints,
                    wait: checkpoints,
                    answer_files: checkpoints,
                });
            document.extensions.deferred_provider_access = Some(
                openengine_cluster_protocol::TargetDeferredProviderAccessDiscovery {
                    kind: openengine_cluster_protocol::DEFERRED_PROVIDER_ACCESS_KIND.to_owned(),
                },
            );
        }
        document.extensions.log_selection =
            Some(openengine_cluster_protocol::TargetLogSelectionDiscovery {
                kind: openengine_cluster_protocol::LOG_SELECTION_KIND.to_owned(),
            });
        document.extensions.memory_export = self.memory_export_discovery();
        // Registered mounts receive staged copies only, not general library operations.
        if self.files.is_some() && !matches!(self.access, TargetServerAccess::Registered(_)) {
            document.extensions.files = Some(openengine_cluster_protocol::TargetFilesDiscovery {
                kind: openengine_cluster_protocol::TARGET_FILES_KIND.to_owned(),
            });
        }
        if let Some(catalog) = self.target.run_sizes() {
            document = document.with_run_sizes(catalog);
        }
        document.extensions.managed_mcp = self.target.factory.managed_mcp();
        if let Some(catalog) = self.target.runtime_harnesses() {
            document = document.with_runtime_harnesses(catalog);
        }
        if self.target.supports_run_workspaces() {
            document = document.with_run_workspaces();
        }
        if self.target.supports_git_transport() {
            document = document.with_git_transport();
        }
        if self.target.factory.supports_script_bindings() {
            document = document.with_script_bindings();
        }
        if self.target.factory.supports_postmortem_runtime() {
            document = document.with_postmortem_runtime();
        }
        if self.target.factory.supports_resource_delivery() {
            document = document.with_resource_delivery();
        }
        if self.target.supports_issue_delivery() {
            document = document.with_issue_delivery();
        }
        if self.target.supports_comment_delivery() {
            document = document.with_comment_delivery();
        }
        if self
            .target
            .supports_task_resolution(self.access.authentication())
        {
            document = document.with_task_resolution();
        }
        if self
            .target
            .factory
            .supports_resource_resolution(self.access.authentication())
        {
            document = document.with_resource_resolution();
        }

        if self.workspace_recovery() {
            document = document.with_workspace_recovery().with_resume_runtime();
            #[cfg(feature = "kubernetes")]
            if self.target.kubernetes.is_some()
                && matches!(self.access, TargetServerAccess::Registered(_))
            {
                document.extensions.registered_recovery = Some(
                    openengine_cluster_protocol::TargetWorkspaceRecoveryDiscovery {
                        kind: openengine_cluster_protocol::REGISTERED_RECOVERY_KIND.to_owned(),
                    },
                );
            }
        }
        if self.target.supports_request_ask() {
            document = document.with_request_ask().with_request_ids();
        }
        if self.target.supports_request_inbox() {
            document = document.with_request_inbox();
        }
        if self.target.supports_run_suspension() {
            document = document.with_run_suspension();
        }
        if self.workspace_checkpoints() {
            document = document.with_workspace_checkpoints();
        }
        if self.target.supports_workspace_checkpoint_opt_out() {
            document = document.with_workspace_checkpoint_opt_out();
        }
        #[cfg(feature = "ui")]
        if let Some(capability) = self.profile_discovery() {
            document.extensions.run_profiles = Some(capability);
        }
        #[cfg(feature = "ui")]
        if let Some(capability) = self
            .ui
            .as_ref()
            .and_then(crate::profile_ui::UiService::run_history_discovery)
        {
            let _private_history = capability;
            document.extensions.run_history_timeline = self
                .ui
                .as_ref()
                .and_then(crate::profile_ui::UiService::run_history_timeline_discovery);
        }
        Ok(document)
    }

    async fn authenticate_oecp(
        &self,
        head: &RequestHead,
    ) -> Result<ConnectionIdentity, TargetAuthorityError> {
        self.authenticate(head, BearerPurpose::Oecp).await
    }

    async fn authenticate(
        &self,
        head: &RequestHead,
        purpose: BearerPurpose,
    ) -> Result<ConnectionIdentity, TargetAuthorityError> {
        match &self.access {
            TargetServerAccess::Hosted(sessions) => {
                let bearer = head
                    .bearer()
                    .map_err(|()| TargetAuthorityError::unauthorized())?;
                match purpose {
                    BearerPurpose::Control => sessions.authenticate_control(bearer).await,
                    BearerPurpose::Oecp => sessions.authenticate_oecp(bearer).await,
                }
            }
            TargetServerAccess::Private { access, identity } => {
                let bearer = head
                    .bearer()
                    .map_err(|()| TargetAuthorityError::unauthorized())?;
                access.authenticate(bearer).await?;
                Ok(identity.clone())
            }
            TargetServerAccess::Direct(identity) | TargetServerAccess::Registered(identity) => {
                Ok(identity.clone())
            }
        }
    }
}

fn is_operator_diagnostics_path(path: &str) -> bool {
    path.starts_with(OPERATOR_DIAGNOSTICS_PATH_PREFIX)
}

fn operator_diagnostics_run_id(path: &str) -> Option<openengine_cluster_protocol::RunId> {
    let value = path.strip_prefix(OPERATOR_DIAGNOSTICS_PATH_PREFIX)?;
    let run_id = openengine_cluster_protocol::RunId::new(value);
    is_canonical_uuid_v7(&run_id).then_some(run_id)
}

async fn read_request_head(stream: &TcpStream) -> io::Result<RequestHead> {
    tokio::time::timeout(REQUEST_HEAD_TIMEOUT, peek_request_head(stream))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "request headers timed out"))?
}

async fn write_request_error(stream: &mut TcpStream, error: io::Error) -> io::Result<()> {
    match error.kind() {
        io::ErrorKind::InvalidData => {
            write_http_response(
                stream,
                invalid_request_response("target HTTP request is malformed"),
            )
            .await
        }
        io::ErrorKind::TimedOut => write_http_response(stream, request_timeout_response()).await,
        _ => Err(error),
    }
}

#[derive(Clone, Copy)]
enum BearerPurpose {
    Control,
    Oecp,
}

/// Target OECP is primarily an observation/control surface. HTTP submission is the only route that
/// accepts an initial caller-assigned run identity, exact source, and bounded environment. Recovery
/// selects a successor internally. Only the authenticated private listener addresses exact tasks.
struct TargetOecpBackend {
    #[cfg(feature = "kubernetes")]
    kubernetes: Option<Arc<crate::native_v2_kubernetes::Coordinator>>,
    controller: Arc<NativeV2PlatformController>,
    private_tasks: bool,
    workspace_recovery: bool,
    workspace_checkpoints: bool,
    script_bindings: bool,
    postmortem_runtime: bool,
    workspace_checkpoint_opt_out: bool,
    run_suspension: bool,
    request_ask: bool,
}

#[async_trait]
impl ClusterBackend for TargetOecpBackend {
    async fn initialize(
        &self,
        context: &ConnectionContext,
        params: InitializeParams,
    ) -> Result<InitializeResult, BackendError> {
        ClusterBackend::initialize(self.controller.as_ref(), context, params).await
    }

    async fn get(
        &self,
        context: &ConnectionContext,
        params: GetParams,
    ) -> Result<GetResult, BackendError> {
        ClusterBackend::get(self.controller.as_ref(), context, params).await
    }

    async fn run_submit(
        &self,
        _context: &ConnectionContext,
        _params: RunSubmitParams,
    ) -> Result<RunSubmitResult, BackendError> {
        Err(BackendError::application(
            RUN_CONFLICT,
            "target OECP does not accept run submissions",
            None,
        ))
    }

    async fn run_list(
        &self,
        context: &ConnectionContext,
        params: RunListParams,
    ) -> Result<RunListResult, BackendError> {
        if self.private_tasks {
            return self.controller.list_private().await;
        }
        ClusterBackend::run_list(self.controller.as_ref(), context, params).await
    }

    async fn run_status(
        &self,
        context: &ConnectionContext,
        params: RunStatusParams,
    ) -> Result<RunStatusResult, BackendError> {
        if self.private_tasks {
            return self
                .controller
                .status(params)
                .await
                .map_err(platform_backend_error);
        }
        ClusterBackend::run_status(self.controller.as_ref(), context, params).await
    }

    async fn run_watch(
        &self,
        context: &ConnectionContext,
        params: RunWatchParams,
    ) -> Result<(RunWatchResult, RunWatchEventStream), BackendError> {
        if self.private_tasks {
            return self.controller.watch_private(params).await;
        }
        ClusterBackend::run_watch(self.controller.as_ref(), context, params).await
    }

    async fn run_logs(
        &self,
        context: &ConnectionContext,
        params: RunLogsParams,
    ) -> Result<(RunLogsResult, RunLogEventStream), BackendError> {
        if self.private_tasks {
            return self.controller.logs_private(params).await;
        }
        ClusterBackend::run_logs(self.controller.as_ref(), context, params).await
    }

    async fn run_attach(
        &self,
        context: &ConnectionContext,
        params: RunAttachParams,
    ) -> Result<(RunAttachResult, RunAttachEventStream), BackendError> {
        if self.private_tasks {
            return self.controller.attach_private(params).await;
        }
        ClusterBackend::run_attach(self.controller.as_ref(), context, params).await
    }

    async fn run_force(
        &self,
        context: &ConnectionContext,
        params: RunForceParams,
    ) -> Result<RunForceResult, BackendError> {
        #[cfg(feature = "kubernetes")]
        let params = if let Some(k) = &self.kubernetes {
            let id = if self.private_tasks {
                params.run_id.clone()
            } else {
                self.controller
                    .current_target(&params.run_id, params.part_id.as_ref())
                    .await?
                    .1
            };
            k.stop_attempt(&id)
                .await
                .map_err(|e| BackendError::application(RUN_CONFLICT, e.to_string(), None))?;
            // Fence a concurrent handoff while the ordinary force path reads the receipt.
            RunForceParams {
                part_id: Some(id),
                ..params
            }
        } else {
            params
        };
        if self.private_tasks {
            return self
                .controller
                .force(params)
                .await
                .map_err(platform_backend_error);
        }
        ClusterBackend::run_force(self.controller.as_ref(), context, params).await
    }

    async fn run_steer(
        &self,
        context: &ConnectionContext,
        params: openengine_cluster_protocol::RunSteerParams,
    ) -> Result<openengine_cluster_protocol::RunSteerResult, BackendError> {
        #[cfg(feature = "kubernetes")]
        if let Some(k) = &self.kubernetes {
            return k
                .steer(params)
                .await
                .map_err(|e| BackendError::application(RUN_CONFLICT, e.to_string(), None));
        }
        if self.private_tasks {
            return self
                .controller
                .steer(params)
                .await
                .map_err(platform_backend_error);
        }
        ClusterBackend::run_steer(self.controller.as_ref(), context, params).await
    }

    async fn run_suspend(
        &self,
        context: &ConnectionContext,
        params: openengine_cluster_protocol::RunSuspendParams,
    ) -> Result<openengine_cluster_protocol::RunSuspendResult, BackendError> {
        if !self.run_suspension {
            return Err(BackendError::application(
                "invalid_request",
                "run suspension is unavailable",
                None,
            ));
        }
        if self.private_tasks {
            return self
                .controller
                .suspend(params)
                .await
                .map_err(platform_backend_error);
        }
        ClusterBackend::run_suspend(self.controller.as_ref(), context, params).await
    }

    async fn run_vectors(
        &self,
        context: &ConnectionContext,
        params: openengine_cluster_protocol::RunVectorsParams,
    ) -> Result<openengine_cluster_protocol::RunVectorsResult, BackendError> {
        if !self.run_suspension {
            return Err(BackendError::application(
                "invalid_request",
                "run suspension is unavailable",
                None,
            ));
        }
        if self.private_tasks {
            return self
                .controller
                .vectors(params)
                .await
                .map_err(platform_backend_error);
        }
        ClusterBackend::run_vectors(self.controller.as_ref(), context, params).await
    }

    async fn inbox_show(
        &self,
        context: &ConnectionContext,
        params: openengine_cluster_protocol::InboxShowParams,
    ) -> Result<openengine_cluster_protocol::InboxShowResult, BackendError> {
        if !self.request_ask {
            return Err(BackendError::application(
                "invalid_request",
                "openengine.request-ask/v1 is unavailable",
                None,
            ));
        }
        if self.private_tasks {
            return self.controller.inbox_show_private(params).await;
        }
        ClusterBackend::inbox_show(self.controller.as_ref(), context, params).await
    }

    async fn inbox_list(
        &self,
        context: &ConnectionContext,
        params: openengine_cluster_protocol::InboxListParams,
    ) -> Result<openengine_cluster_protocol::InboxListResult, BackendError> {
        if !self.request_ask {
            return Err(BackendError::application(
                "invalid_request",
                "openengine.request-ask/v1 is unavailable",
                None,
            ));
        }
        if self.private_tasks {
            return self.controller.inbox_list_private(params).await;
        }
        ClusterBackend::inbox_list(self.controller.as_ref(), context, params).await
    }

    async fn run_vector(
        &self,
        context: &ConnectionContext,
        params: openengine_cluster_protocol::RunVectorParams,
    ) -> Result<openengine_cluster_protocol::RunVectorResult, BackendError> {
        if !self.run_suspension {
            return Err(BackendError::application(
                "invalid_request",
                "run suspension is unavailable",
                None,
            ));
        }
        if self.private_tasks {
            return self
                .controller
                .vector(params)
                .await
                .map_err(platform_backend_error);
        }
        ClusterBackend::run_vector(self.controller.as_ref(), context, params).await
    }

    async fn run_checkpoints(
        &self,
        context: &ConnectionContext,
        params: RunCheckpointsParams,
    ) -> Result<RunCheckpointsResult, BackendError> {
        if !self.workspace_checkpoints {
            return Err(workspace_checkpoints_unavailable());
        }
        if !is_canonical_uuid_v7(&params.run_id) {
            return Err(workspace_recovery_invalid_run_id());
        }
        #[cfg(feature = "kubernetes")]
        if self.kubernetes.is_some() {
            return ClusterBackend::run_checkpoints(self.controller.as_ref(), context, params)
                .await;
        }
        if self.private_tasks {
            return self
                .controller
                .checkpoints(params)
                .await
                .map_err(platform_backend_error);
        }
        ClusterBackend::run_checkpoints(self.controller.as_ref(), context, params).await
    }

    async fn run_resume_requirements(
        &self,
        context: &ConnectionContext,
        mut params: openengine_cluster_protocol::RunResumeRequirementsParams,
    ) -> Result<openengine_cluster_protocol::RunResumeRequirementsResult, BackendError> {
        if !self.workspace_recovery {
            return Err(workspace_recovery_unavailable());
        }
        if !is_canonical_uuid_v7(&params.run_id) {
            return Err(workspace_recovery_invalid_run_id());
        }
        self.prepare_resume_runtime(&mut params.runtime)?;
        if self.private_tasks {
            return self.controller.resume_requirements_private(params).await;
        }
        ClusterBackend::run_resume_requirements(self.controller.as_ref(), context, params).await
    }

    async fn run_resume(
        &self,
        context: &ConnectionContext,
        mut params: RunResumeParams,
    ) -> Result<RunResumeResult, BackendError> {
        if !self.workspace_recovery {
            return Err(workspace_recovery_unavailable());
        }
        if matches!(
            params.from.as_ref(),
            Some(RunResumeFrom::Answer { .. } | RunResumeFrom::Expiry { .. })
        ) && !self.request_ask
        {
            return Err(BackendError::application(
                "invalid_request",
                "openengine.request-ask/v1 is unavailable",
                None,
            ));
        }
        if matches!(params.from.as_ref(), Some(RunResumeFrom::Checkpoint { .. }))
            && !self.workspace_checkpoints
        {
            return Err(workspace_checkpoints_unavailable());
        }
        if !is_canonical_uuid_v7(&params.run_id) {
            return Err(workspace_recovery_invalid_run_id());
        }
        if let Some(runtime) = &mut params.runtime {
            self.prepare_resume_runtime(runtime)?;
        }
        #[cfg(feature = "kubernetes")]
        if let Some(k) = &self.kubernetes {
            return k
                .resume(params, None, None)
                .await
                .map_err(|e| BackendError::application(RUN_CONFLICT, e.to_string(), None));
        }
        if self.private_tasks {
            let task = params.run_id.clone();
            params.answer_actor = crate::native_v2_request::actor(context);
            params.part_id = params.run_id.clone();
            params.successor_run_id = RunId::new(uuid::Uuid::now_v7().to_string());
            let mut receipt = self
                .controller
                .resume_public(params)
                .await
                .map_err(platform_backend_error)?;
            receipt.run_id = task;
            return Ok(receipt);
        }
        ClusterBackend::run_resume(self.controller.as_ref(), context, params).await
    }

    async fn run_discard_workspace(
        &self,
        context: &ConnectionContext,
        params: RunDiscardWorkspaceParams,
    ) -> Result<RunDiscardWorkspaceResult, BackendError> {
        if !self.workspace_recovery {
            return Err(workspace_recovery_unavailable());
        }
        if !is_canonical_uuid_v7(&params.run_id) {
            return Err(workspace_recovery_invalid_run_id());
        }
        #[cfg(feature = "kubernetes")]
        if let Some(k) = &self.kubernetes {
            return k
                .discard(params.run_id, None)
                .await
                .map_err(|e| BackendError::application(RUN_CONFLICT, e.to_string(), None));
        }
        if self.private_tasks {
            return self
                .controller
                .discard_workspace(params)
                .await
                .map_err(platform_backend_error);
        }
        ClusterBackend::run_discard_workspace(self.controller.as_ref(), context, params).await
    }
}

fn workspace_checkpoints_unavailable() -> BackendError {
    BackendError::application(
        INVALID_PHASE,
        "Backend does not support native-v2 workspace checkpoints",
        None,
    )
}

impl TargetOecpBackend {
    fn prepare_resume_runtime(
        &self,
        runtime: &mut openengine_cluster_protocol::RunResumeRuntime,
    ) -> Result<(), BackendError> {
        let refusal = |error: TargetAuthorityError| {
            BackendError::invalid_params(SCHEMA_VIOLATION, error.to_string(), None)
        };
        match runtime {
            openengine_cluster_protocol::RunResumeRuntime::Exact { runtime } => {
                super::require_binding_support(
                    runtime,
                    self.script_bindings,
                    self.postmortem_runtime,
                )
            }
            openengine_cluster_protocol::RunResumeRuntime::Uniform { runtime } => {
                super::require_postmortem_support(&runtime.global_agents, self.postmortem_runtime)
            }
        }
        .map_err(refusal)?;
        crate::native_v2_hosting::prepare_contained_resume_runtime(
            runtime,
            self.workspace_checkpoint_opt_out,
            &self.controller.harnesses,
        )
        .map_err(refusal)
    }
}

fn workspace_recovery_unavailable() -> BackendError {
    BackendError::application(
        INVALID_PHASE,
        "Backend does not support native-v2 workspace recovery",
        None,
    )
}

fn workspace_recovery_invalid_run_id() -> BackendError {
    BackendError::invalid_params(
        SCHEMA_VIOLATION,
        "workspace recovery run IDs must be canonical UUIDv7 values",
        None,
    )
}

fn validate_oecp_endpoint(endpoint: &str) -> Result<(), TargetAuthorityError> {
    let url = Url::parse(endpoint)
        .map_err(|_| TargetAuthorityError::invalid("OECP endpoint must be an absolute URL"))?;
    if !matches!(url.scheme(), "ws" | "wss")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != OECP_PATH
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(TargetAuthorityError::invalid(
            "OECP endpoint must be an authority URL ending in /native-v2/oecp",
        ));
    }
    Ok(())
}

fn valid_issued_bearer(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_BEARER_BYTES
        && value.bytes().all(|byte| byte.is_ascii_graphic())
}
