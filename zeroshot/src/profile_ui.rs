//! Shared browser workspace services. Local and target hosts supply their storage and origin;
//! graph admission stays in Rust. Observation never owns a controller or starts a run.
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    middleware,
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
    Json, Router,
};
use openengine_cluster_protocol::{
    GraphDiagnostic, GraphSpec, RunProfile, RunProfileListRequest, RunProfileName, RunProfileScope,
    RunProfileSelector, RunProfileSetRequest, RuntimePlan,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use crate::workspace;
use crate::native_v2_cli::{
    profile_revision, LocalRunProfileStore, NativeV2CliError, ProfileSaveConflict,
};

mod run_history_transport;
mod runs;
mod server;
pub use run_history_transport::{
    RunHistoryRequest, RunHistoryResponse, RunHistoryTransport, RunHistoryTransportError,
};
pub use server::{serve, serve_with_target, RunHistoryTarget, UiService};

const MAX_BODY: usize = 2 * 1024 * 1024;

#[derive(Clone)]
struct UiState {
    store: LocalRunProfileStore,
    runs: runs::NativeRunHistory,
    origin: server::BrowserOrigin,
    shutdown: server::Shutdown,
    workspace: UiWorkspace,
    run_sizes: openengine_cluster_protocol::TargetRunSizesDiscovery,
}

#[derive(Clone, Serialize)]
struct UiWorkspace {
    kind: &'static str,
    id: String,
}

impl UiState {
    fn new(
        store: LocalRunProfileStore,
        runs: runs::NativeRunHistory,
        origin: &str,
        kind: &'static str,
    ) -> Result<Self, NativeV2CliError> {
        let origin = server::BrowserOrigin::new(origin)?;
        let id = store.workspace_id()?;
        Ok(Self {
            store,
            runs,
            origin,
            shutdown: server::Shutdown::default(),
            workspace: UiWorkspace { kind, id },
            run_sizes: crate::native_v2_hosting::host_run_sizes(),
        })
    }
}

fn router(state: UiState, target_history: bool) -> Router {
    let router = Router::new()
        .route("/", get(|| async { Redirect::temporary("/ui/") }))
        .route("/ui", get(|| async { Redirect::temporary("/ui/") }))
        .route("/ui/", get(server::index))
        .route("/ui/api/bootstrap", get(bootstrap))
        .route("/ui/api/profiles", get(list).post(save))
        .route("/ui/api/profiles/{name}", get(show))
        .route(
            "/ui/api/profiles/{name}/summary",
            get(runs::profile_timing_summary),
        )
        .route("/ui/api/runs", get(runs::list))
        .route("/ui/api/runs/{id}", get(runs::show))
        .route("/ui/api/runs/{id}/history", get(runs::history))
        .route("/ui/api/runs/{id}/summary", get(runs::timing_summary))
        .route("/ui/api/runs/{id}/events", get(runs::events))
        .route("/ui/api/validate", post(validate))
        .route("/ui/api/setup", post(setup))
        .route("/ui/api/authoring", post(author))
        .route("/ui/api/data", post(data_author))
        .route("/ui/api/profile-outputs", post(profile_outputs))
        .route("/ui/{*asset}", get(server::asset));
    let router = if target_history {
        router
            .route("/native-v2/run-timeline", get(runs::list))
            .route("/native-v2/run-timeline/{id}", get(runs::show))
            .route("/native-v2/run-timeline/{id}/page", get(runs::history))
            .route(
                server::TARGET_RUN_HISTORY_LIST_PATH,
                get(runs::archive_list),
            )
            .route(
                server::TARGET_RUN_HISTORY_DETAIL_PATH,
                get(runs::archive_show),
            )
            .route(
                server::TARGET_RUN_HISTORY_PAGE_PATH,
                get(runs::archive_history),
            )
    } else {
        router
    };
    router
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            server::browser_boundary,
        ))
        .with_state(state)
}

async fn bootstrap(State(state): State<UiState>) -> Result<Json<Value>, ApiError> {
    let mut catalog = workspace::catalog_with_harnesses(&harness_registry(&state))?;
    catalog["runSizes"] = serde_json::to_value(&state.run_sizes)
        .map_err(|error| ApiError::internal(error.to_string()))?;
    catalog["workspace"] = serde_json::to_value(state.workspace)
        .map_err(|error| ApiError::internal(error.to_string()))?;
    Ok(Json(catalog))
}
async fn list(State(state): State<UiState>) -> Result<Json<Value>, ApiError> {
    blocking(move || {
        state.store.list(RunProfileListRequest {
            scope: RunProfileScope::User,
        })
    })
    .await
    .and_then(encoded)
}
async fn show(
    State(state): State<UiState>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let name = RunProfileName::new(name).map_err(|e| ApiError::invalid(e.to_string()))?;
    let profile = blocking(move || {
        state.store.show(RunProfileSelector {
            name,
            scope: RunProfileScope::User,
        })
    })
    .await?;
    envelope(profile)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ProfileDocument<R = RuntimePlan> {
    graph: GraphSpec,
    runtime: R,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SaveRequest {
    name: RunProfileName,
    graph: GraphSpec,
    runtime: RuntimePlan,
    expected_revision: Option<String>,
}

async fn validate(
    State(state): State<UiState>,
    bytes: Result<Bytes, axum::extract::rejection::BytesRejection>,
) -> Result<Json<Value>, ApiError> {
    let document: ProfileDocument = decode(bytes)?;
    admit(&state, &document.graph, &document.runtime, None).await?;
    Ok(Json(json!({"valid":true})))
}
async fn setup(
    State(state): State<UiState>,
    bytes: Result<Bytes, axum::extract::rejection::BytesRejection>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(workspace::profile_setup_with_harnesses(
        decode(bytes)?,
        &harness_registry(&state),
    )?))
}
async fn author(
    bytes: Result<Bytes, axum::extract::rejection::BytesRejection>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(workspace::author(decode(bytes)?)?))
}
async fn data_author(
    State(state): State<UiState>,
    bytes: Result<Bytes, axum::extract::rejection::BytesRejection>,
) -> Result<Json<Value>, ApiError> {
    let request: Value = decode(bytes)?;
    if !workspace::data_needs_profile_results(&request)? {
        return Ok(Json(workspace::data(request)?));
    }
    let document: ProfileDocument<Value> = serde_json::from_value(json!({
        "graph":request["graph"],"runtime":request["runtime"]
    }))
    .map_err(|error| ApiError::invalid(error.to_string()))?;
    let graph = resolve_profile_graph(&state, document.graph).await?;
    Ok(Json(workspace::data_with_resolved_profiles(
        request, &graph,
    )?))
}

async fn profile_outputs(
    State(state): State<UiState>,
    bytes: Result<Bytes, axum::extract::rejection::BytesRejection>,
) -> Result<Json<Value>, ApiError> {
    let document: ProfileDocument<Value> = decode(bytes)?;
    let graph = resolve_profile_graph(&state, document.graph).await?;
    Ok(Json(workspace::profile_outputs(&graph)?))
}

async fn resolve_profile_graph(state: &UiState, graph: GraphSpec) -> Result<GraphSpec, ApiError> {
    if !LocalRunProfileStore::has_imports(&graph) {
        return Ok(graph);
    }
    if state.workspace.kind != "local" {
        return Err(ApiError::invalid(
            "Saved profile references require a local workspace.".into(),
        ));
    }
    let store = state.store.clone();
    tokio::task::spawn_blocking(move || store.expand_graph(graph))
        .await
        .map_err(|error| ApiError::internal(error.to_string()))?
        .map_err(|error| ApiError::invalid(error.to_string()))
}

async fn resolve_profiles(
    state: &UiState,
    document: ProfileDocument,
    name: Option<RunProfileName>,
) -> Result<(GraphSpec, RuntimePlan), ApiError> {
    if !LocalRunProfileStore::has_imports(&document.graph) {
        return Ok((document.graph, document.runtime));
    }
    if state.workspace.kind != "local" {
        return Err(ApiError::invalid(
            "Saved profile references require a local workspace.".into(),
        ));
    }
    let store = state.store.clone();
    tokio::task::spawn_blocking(move || {
        store.expand(document.graph, document.runtime, name.as_ref())
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))?
    .map_err(|error| ApiError::invalid(error.to_string()))
}
async fn save(
    State(state): State<UiState>,
    headers: HeaderMap,
    bytes: Result<Bytes, axum::extract::rejection::BytesRejection>,
) -> Result<Json<Value>, ApiError> {
    let mut workspace = headers.get_all("x-zeroshot-workspace").iter();
    if workspace.next().and_then(|value| value.to_str().ok()) != Some(state.workspace.id.as_str())
        || workspace.next().is_some()
    {
        return Err(workspace_changed());
    }
    let request: SaveRequest = decode(bytes)?;
    admit(
        &state,
        &request.graph,
        &request.runtime,
        Some(&request.name),
    )
    .await?;
    let result = blocking(move || {
        state.store.set_checked(
            RunProfileSetRequest {
                name: request.name,
                scope: RunProfileScope::User,
                graph: request.graph,
                runtime: request.runtime,
                set_default: false,
            },
            request.expected_revision.as_deref(),
            &state.workspace.id,
        )
    })
    .await?;
    match result {
        Ok(result) => envelope(result.profile),
        Err(ProfileSaveConflict::Workspace) => Err(workspace_changed()),
        Err(ProfileSaveConflict::Revision) => Err(ApiError { status: StatusCode::CONFLICT, code:"profile_conflict", message:"This profile changed elsewhere, or the name is already taken. Reload it or save a copy with another name.".into(), diagnostics: Vec::new() }),
    }
}
fn workspace_changed() -> ApiError {
    ApiError {
        status: StatusCode::CONFLICT,
        code: "workspace_changed",
        message: "This workspace changed. Reload before saving. Your draft is unchanged.".into(),
        diagnostics: Vec::new(),
    }
}
fn harness_registry(state: &UiState) -> crate::harnesses::HarnessRegistry {
    if state.workspace.kind == "target" {
        crate::harnesses::HarnessRegistry::core()
    } else {
        crate::harnesses::HarnessRegistry::local()
    }
}
async fn admit(
    state: &UiState,
    graph: &GraphSpec,
    runtime: &RuntimePlan,
    name: Option<&RunProfileName>,
) -> Result<(), ApiError> {
    let registry = harness_registry(state);
    let (graph, runtime) = resolve_profiles(
        state,
        ProfileDocument {
            graph: graph.clone(),
            runtime: runtime.clone(),
        },
        name.cloned(),
    )
    .await?;
    workspace::check_profile_with_harnesses(&graph, &runtime, &registry)
        .await
        .map_err(Into::into)
}
fn decode<T: serde::de::DeserializeOwned>(
    bytes: Result<Bytes, axum::extract::rejection::BytesRejection>,
) -> Result<T, ApiError> {
    let bytes = bytes
        .map_err(|_| ApiError::invalid("The profile exceeds the 2 MiB request limit.".into()))?;
    openengine_cluster_protocol::bounded_json_from_slice(&bytes)
        .map_err(|e| ApiError::invalid(format!("Invalid profile JSON: {e}")))
}
fn envelope(profile: RunProfile) -> Result<Json<Value>, ApiError> {
    let revision = profile_revision(&profile).map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(json!({"profile":profile,"revision":revision})))
}
fn encoded<T: serde::Serialize>(value: T) -> Result<Json<Value>, ApiError> {
    serde_json::to_value(value)
        .map(Json)
        .map_err(|e| ApiError::internal(e.to_string()))
}
async fn blocking<T: Send + 'static>(
    operation: impl FnOnce() -> Result<T, NativeV2CliError> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map_err(|e| ApiError::internal(e.to_string()))
}
fn local_error(error: std::io::Error) -> NativeV2CliError {
    NativeV2CliError::Local(error.to_string())
}
struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
    /// Every problem the graph check found. The message names only the first.
    diagnostics: Vec<GraphDiagnostic>,
}
impl ApiError {
    fn invalid(message: String) -> Self {
        Self {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: "invalid_profile",
            message,
            diagnostics: Vec::new(),
        }
    }
    fn internal(message: String) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: "profile_store_error",
            message,
            diagnostics: Vec::new(),
        }
    }
}
impl From<workspace::WorkspaceError> for ApiError {
    fn from(error: workspace::WorkspaceError) -> Self {
        Self {
            status: StatusCode::from_u16(error.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            code: error.code,
            message: error.message,
            diagnostics: Vec::new(),
        }
    }
}
impl From<workspace::ProfileRejection> for ApiError {
    fn from(rejection: workspace::ProfileRejection) -> Self {
        Self {
            diagnostics: rejection.diagnostics,
            ..rejection.error.into()
        }
    }
}
/// The most problems one refusal lists. The rest are counted in `omitted`.
const LISTED_DIAGNOSTICS: usize = 50;
impl IntoResponse for ApiError {
    fn into_response(mut self) -> Response {
        if self.diagnostics.is_empty() {
            return problem(self.status, self.code, &self.message);
        }
        let omitted = self.diagnostics.len().saturating_sub(LISTED_DIAGNOSTICS);
        self.diagnostics.truncate(LISTED_DIAGNOSTICS);
        let mut details = json!({"diagnostics": self.diagnostics});
        if omitted > 0 {
            details["omitted"] = json!(omitted);
        }
        let body = json!({"code": self.code, "message": self.message, "details": details});
        (self.status, Json(body)).into_response()
    }
}
fn problem(status: StatusCode, code: &str, message: &str) -> Response {
    (status, Json(json!({"code":code,"message":message}))).into_response()
}

#[cfg(test)]
#[path = "profile_ui/tests.rs"]
mod tests;
