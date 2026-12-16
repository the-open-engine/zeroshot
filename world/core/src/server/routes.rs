//! The live loopback server: startup, the route table and the small cached read endpoints.
use super::{
    assets::asset_routes,
    http::{App, DEFAULT_PORT, ServerHandle, bind_loopback, blocking, body, stopping},
    identity, loopback, page,
    post::post_request,
    streams::events,
    targets, village,
};
use crate::{error::Result, world::WorldStore};
use axum::{
    Router,
    extract::State,
    middleware,
    response::Response,
    routing::{get, post},
};
use std::sync::Arc;
use tokio::{sync::watch, task};

pub async fn start_loopback(store: Arc<WorldStore>, port: Option<u16>) -> Result<ServerHandle> {
    let listener = bind_loopback(port).await?;
    let addr = listener.local_addr()?;
    let (shutdown_tx, stop) = watch::channel(false);
    let router = router_on_port(store.clone(), stop.clone(), addr.port());
    store.start();
    let worker = store.clone();
    let join = tokio::spawn(async move {
        if let Err(err) = axum::serve(listener, router)
            .with_graceful_shutdown(stopping(stop))
            .await
        {
            eprintln!("zeroshot-world: {err}");
        }
        let _ = task::spawn_blocking(move || worker.stop()).await;
    });
    Ok(ServerHandle {
        addr,
        url: format!("http://{addr}/"),
        store,
        shutdown_tx,
        join,
    })
}

/// Build the HTTP service over the current cache. The shutdown signal also ends open SSE bodies.
pub fn router(store: Arc<WorldStore>, stop: watch::Receiver<bool>) -> Router {
    router_on_port(store, stop, DEFAULT_PORT)
}

fn router_on_port(store: Arc<WorldStore>, stop: watch::Receiver<bool>, port: u16) -> Router {
    router_with_imports(store, stop, port, Arc::default())
}

pub(crate) fn router_with_imports(
    store: Arc<WorldStore>,
    stop: watch::Receiver<bool>,
    _port: u16,
    imports: Arc<crate::repo::connections::imports::Imports>,
) -> Router {
    let skin_dir = store.config_dir().join("skins");
    let app = App {
        store,
        stop,
        villages: Arc::default(),
        imports,
    };
    asset_routes(Some(skin_dir))
        .route("/", get(index))
        .route("/index.html", get(index))
        .route(
            "/status.json",
            get(|State(app): State<App>| async move { body(app.store.get(), "application/json") }),
        )
        .route("/api/refresh", post(post_request))
        .route(
            "/healthz",
            get(|State(app): State<App>| async move {
                identity::healthz(app.store.run_discovery_code())
            }),
        )
        .route("/api/version", get(identity::version))
        .route("/api/village", get(village::get))
        .route("/api/connections", get(village::connections))
        .route("/api/imports", get(village::imports))
        .route("/api/targets", get(targets::list))
        .route("/api/targets/suggest", get(targets::suggest))
        .route("/api/targets/{action}", post(post_request))
        .route("/api/events", get(events))
        .route("/api/markers", post(post_request))
        .with_state(app)
        .layer(middleware::from_fn(loopback::guard))
}

async fn index(State(app): State<App>) -> Response {
    blocking(move || page::index(app.store.startup_preview())).await
}
