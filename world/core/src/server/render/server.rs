//! Ephemeral single-job loopback HTTP server for headless browser rendering.
use super::config::{RenderConfig, RenderFormat};
use crate::{
    error::{Result, WorldError},
    server::{asset_routes, bind_loopback, body, loopback, page, reply, sse, stopping},
};
use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode},
    middleware,
    response::{IntoResponse, Response, sse::Event},
    routing::{get, post},
};
use futures_util::stream;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    sync::{oneshot, watch},
    task::JoinHandle,
};

const MAX_VIDEO_BYTES: usize = 1024 * 1024 * 1024;
const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;
const JS: &str = "text/javascript; charset=utf-8";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressEvent {
    pub phase: String,
    pub frame: usize,
    pub total_frames: usize,
}

#[derive(Debug)]
pub(super) struct CompletedRender {
    pub plan: Option<Value>,
    pub output_ext: Option<String>,
    pub frames_written: usize,
}

type ProgressHook = Arc<dyn Fn(ProgressEvent) + Send + Sync>;
type RenderDone = std::result::Result<(), String>;
type DoneSender = Arc<Mutex<Option<oneshot::Sender<RenderDone>>>>;

#[derive(Clone)]
struct RenderState {
    skin_dir: Option<PathBuf>,
    token: String,
    snapshot: Bytes,
    config: Arc<RenderConfig>,
    skin_js: Option<Bytes>,
    logo_asset: Option<(Bytes, &'static str)>,
    out_path: Option<PathBuf>,
    thumbnail_path: Option<PathBuf>,
    stop: watch::Receiver<bool>,
    plan: Arc<Mutex<Option<Value>>>,
    output_ext: Arc<Mutex<Option<String>>>,
    frames_written: Arc<AtomicUsize>,
    done: DoneSender,
    on_progress: ProgressHook,
    village: Option<Arc<RenderVillage>>,
}

/// What `/api/village` reads while a render lays its towns out by dependencies: the unsanitized snapshot, which names
/// each repository's checkout, and the same village and import services the live map uses.
struct RenderVillage {
    snapshot: Value,
    villages: Arc<crate::repo::village::Villages>,
    imports: Arc<crate::repo::connections::imports::Imports>,
}

pub(super) struct RenderServerHandle {
    pub url: String,
    pub done_rx: oneshot::Receiver<std::result::Result<(), String>>,
    pub shutdown: RenderShutdown,
}

pub(super) struct RenderShutdown {
    state: RenderState,
    shutdown_tx: watch::Sender<bool>,
    join: JoinHandle<()>,
}

impl RenderShutdown {
    pub fn result_data(&self) -> CompletedRender {
        CompletedRender {
            plan: self.state.plan.lock().clone(),
            output_ext: self.state.output_ext.lock().clone(),
            frames_written: self.state.frames_written.load(Ordering::SeqCst),
        }
    }

    pub async fn shutdown(self) {
        self.shutdown_tx.send_replace(true);
        let _ = self.join.await;
    }
}

fn authorized(state: &RenderState, query: &BTreeMap<String, String>) -> bool {
    query.get("token").is_some_and(|t| t == &state.token)
}

fn unauthorized() -> Response {
    reply(403, json!({"error": "Invalid render token"}))
}

fn signal_done(state: &RenderState, outcome: std::result::Result<(), String>) {
    if let Some(tx) = state.done.lock().take() {
        let _ = tx.send(outcome);
    }
}

async fn index(State(state): State<RenderState>) -> Response {
    let preview = String::from_utf8_lossy(&state.snapshot).into_owned();
    page::index(Some(preview))
}

async fn events(State(state): State<RenderState>) -> Response {
    let snap = String::from_utf8_lossy(&state.snapshot).into_owned();
    let status = stream::once(async move { Event::default().event("status").data(snap) });
    let ops = stream::once(async {
        Event::default()
            .event("operations")
            .data(r#"{"at":null,"projects":{}}"#)
    });
    sse(stream::select(status, ops), state.stop.clone())
}

async fn job_config(
    State(state): State<RenderState>,
    Query(query): Query<BTreeMap<String, String>>,
) -> Response {
    if !authorized(&state, &query) {
        return unauthorized();
    }
    match serde_json::to_value(&*state.config) {
        Ok(value) => reply(200, value),
        Err(err) => reply(500, json!({"error": err.to_string()})),
    }
}

async fn custom_skin(State(state): State<RenderState>) -> Response {
    match &state.skin_js {
        Some(data) => body(data.clone(), JS),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn custom_logo(State(state): State<RenderState>) -> Response {
    match &state.logo_asset {
        Some((data, mime)) => body(data.clone(), mime),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn write_atomic(path: &std::path::Path, bytes: &Bytes) -> Response {
    let tmp = path.with_extension("zsw-render.tmp");
    if let Err(err) = tokio::fs::write(&tmp, bytes).await {
        return reply(500, json!({"error": err.to_string()}));
    }
    if let Err(err) = tokio::fs::rename(&tmp, path).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return reply(500, json!({"error": err.to_string()}));
    }
    reply(200, json!({"ok": true}))
}

async fn post_thumbnail(
    State(state): State<RenderState>,
    Query(query): Query<BTreeMap<String, String>>,
    bytes: Bytes,
) -> Response {
    if !authorized(&state, &query) {
        return unauthorized();
    }
    let Some(path) = &state.thumbnail_path else {
        return reply(400, json!({"error": "No thumbnail path configured"}));
    };
    write_atomic(path, &bytes).await
}

async fn status_json(State(state): State<RenderState>) -> Response {
    body(state.snapshot.clone(), "application/json")
}

fn handle_plan(state: &RenderState, bytes: &Bytes) -> Response {
    match serde_json::from_slice::<Value>(bytes) {
        Ok(value) => {
            *state.plan.lock() = Some(value);
            reply(200, json!({"ok": true}))
        }
        Err(err) => reply(400, json!({"error": err.to_string()})),
    }
}

fn handle_complete(state: &RenderState, bytes: &Bytes) -> Response {
    let ext = serde_json::from_slice::<Value>(bytes)
        .ok()
        .and_then(|v| v.get("ext").and_then(Value::as_str).map(str::to_owned));
    if let Some(ext) = ext {
        *state.output_ext.lock() = Some(ext);
    }
    signal_done(state, Ok(()));
    reply(200, json!({"ok": true}))
}

fn handle_error(state: &RenderState, bytes: &Bytes) -> Response {
    let msg = serde_json::from_slice::<Value>(bytes)
        .ok()
        .and_then(|v| v.get("error").and_then(Value::as_str).map(String::from))
        .unwrap_or_else(|| "Unknown browser render error".into());
    signal_done(state, Err(msg));
    reply(200, json!({"ok": true}))
}

async fn post_control(
    State(state): State<RenderState>,
    Path(action): Path<String>,
    Query(query): Query<BTreeMap<String, String>>,
    bytes: Bytes,
) -> Response {
    if !authorized(&state, &query) {
        return unauthorized();
    }
    match action.as_str() {
        "progress" => {
            if let Ok(event) = serde_json::from_slice::<ProgressEvent>(&bytes) {
                (state.on_progress)(event);
            }
            reply(200, json!({"ok": true}))
        }
        "plan" => handle_plan(&state, &bytes),
        "complete" => handle_complete(&state, &bytes),
        "error" => handle_error(&state, &bytes),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn post_frame(
    State(state): State<RenderState>,
    Path(index): Path<usize>,
    Query(query): Query<BTreeMap<String, String>>,
    bytes: Bytes,
) -> Response {
    if !authorized(&state, &query) {
        return unauthorized();
    }
    let Some(dir) = &state.out_path else {
        return reply(400, json!({"error": "No output directory configured"}));
    };
    if state.config.format != RenderFormat::Frames {
        return reply(400, json!({"error": "Not in frames export mode"}));
    }
    let file = dir.join(format!("frame-{:06}.png", index + 1));
    match tokio::fs::write(&file, &bytes).await {
        Ok(()) => {
            state.frames_written.fetch_add(1, Ordering::SeqCst);
            reply(200, json!({"ok": true}))
        }
        Err(err) => reply(500, json!({"error": err.to_string()})),
    }
}

async fn post_output(
    State(state): State<RenderState>,
    Query(query): Query<BTreeMap<String, String>>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    if !authorized(&state, &query) {
        return unauthorized();
    }
    let Some(path) = &state.out_path else {
        return reply(400, json!({"error": "No output file configured"}));
    };
    if let Some(ext) = headers.get("x-render-ext").and_then(|v| v.to_str().ok()) {
        *state.output_ext.lock() = Some(ext.to_owned());
    }
    write_atomic(path, &bytes).await
}

async fn village(
    State(state): State<RenderState>,
    Query(params): Query<BTreeMap<String, String>>,
) -> Response {
    let Some(village) = state.village.clone() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let source = crate::world::village_source_in(
        &village.snapshot,
        params.get("repoId").map(String::as_str),
        params.get("repo").map(String::as_str),
    );
    crate::server::village::page(
        village.villages.clone(),
        village.imports.clone(),
        source,
        params,
    )
    .await
}

fn router(state: RenderState) -> Router {
    asset_routes(state.skin_dir.clone())
        .route("/", get(index))
        .route("/index.html", get(index))
        .route("/status.json", get(status_json))
        .route("/api/events", get(events))
        .route("/api/village", get(village))
        .route("/api/render/job", get(job_config))
        .route("/api/render/skin.js", get(custom_skin))
        .route("/api/render/logo", get(custom_logo))
        .route(
            "/api/render/frame/{index}",
            post(post_frame).layer(DefaultBodyLimit::max(MAX_FRAME_BYTES)),
        )
        .route(
            "/api/render/thumbnail",
            post(post_thumbnail).layer(DefaultBodyLimit::max(MAX_FRAME_BYTES)),
        )
        .route(
            "/api/render/output",
            post(post_output).layer(DefaultBodyLimit::max(MAX_VIDEO_BYTES)),
        )
        .route("/api/render/{action}", post(post_control))
        .with_state(state)
        .layer(middleware::from_fn(loopback::render_guard))
}

pub(super) struct ServerStart {
    pub skin_dir: Option<PathBuf>,
    pub snapshot: Bytes,
    pub config: RenderConfig,
    pub skin_js: Option<Bytes>,
    pub logo_asset: Option<(Bytes, &'static str)>,
    pub out_path: Option<PathBuf>,
    pub thumbnail_path: Option<PathBuf>,
    pub on_progress: ProgressHook,
    /// The unsanitized snapshot, when the render lays towns out by dependencies and so serves `/api/village`.
    pub village_snapshot: Option<Value>,
}

async fn ensure_output_dir(cfg: &RenderConfig, out_path: Option<&std::path::Path>) -> Result<()> {
    if cfg.plan_only {
        return Ok(());
    }
    let Some(path) = out_path else {
        return Ok(());
    };
    let dir = if cfg.format == RenderFormat::Frames {
        Some(path)
    } else {
        path.parent().filter(|p| !p.as_os_str().is_empty())
    };
    if let Some(target) = dir {
        tokio::fs::create_dir_all(target).await?;
    }
    Ok(())
}

pub(super) async fn start_render_server(start: ServerStart) -> Result<RenderServerHandle> {
    ensure_output_dir(&start.config, start.out_path.as_deref()).await?;
    if !start.config.plan_only
        && let Some(parent) = start
            .thumbnail_path
            .as_deref()
            .and_then(|p| p.parent())
            .filter(|p| !p.as_os_str().is_empty())
    {
        tokio::fs::create_dir_all(parent).await?;
    }
    let listener = bind_loopback(Some(0)).await?;
    let addr = listener.local_addr()?;
    let token = uuid::Uuid::new_v4().to_string();
    let (shutdown_tx, stop) = watch::channel(false);
    let (done_tx, done_rx) = oneshot::channel();
    let state = RenderState {
        skin_dir: start.skin_dir,
        token: token.clone(),
        snapshot: start.snapshot,
        config: Arc::new(start.config),
        skin_js: start.skin_js,
        logo_asset: start.logo_asset,
        out_path: start.out_path,
        thumbnail_path: start.thumbnail_path,
        stop: stop.clone(),
        plan: Arc::new(Mutex::new(None)),
        output_ext: Arc::new(Mutex::new(None)),
        frames_written: Arc::new(AtomicUsize::new(0)),
        done: Arc::new(Mutex::new(Some(done_tx))),
        on_progress: start.on_progress,
        village: start.village_snapshot.map(|snapshot| {
            Arc::new(RenderVillage {
                snapshot,
                villages: Arc::default(),
                imports: Arc::default(),
            })
        }),
    };
    let app = router(state.clone());
    let join = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(stopping(stop))
            .await;
    });
    let url = format!("http://{addr}/?render={token}");
    Ok(RenderServerHandle {
        url,
        done_rx,
        shutdown: RenderShutdown {
            state,
            shutdown_tx,
            join,
        },
    })
}

/// The snapshot the render page loads. `village` lets it ask `/api/village`, for a dependency layout.
pub(super) fn sanitize_snapshot_for_render(mut value: Value, village: bool) -> Result<Bytes> {
    if !value.is_object() || !value["factories"].is_array() {
        return Err(WorldError::InvalidInput(
            "Expected a world snapshot with a factories array.".into(),
        ));
    }
    if value["schemaVersion"] != crate::world::SCHEMA_VERSION {
        return Err(WorldError::InvalidInput(
            "Unsupported world snapshot version".into(),
        ));
    }
    value["host"] = json!({"localActions": false, "chat": false, "village": village});
    value["loading"] = json!(false);
    value["hydrating"] = json!(false);
    Ok(Bytes::from(value.to_string()))
}
