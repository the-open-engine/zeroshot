//! File-only serving. No live store, chat service, tailnet discovery or repository access.
mod load;
#[path = "render/mod.rs"]
pub mod render;
use super::{
    assets::asset_routes,
    http::{ServerHandle, bind_loopback, body, reply, sse, stopping},
    loopback, page,
};
use crate::error::{Result, WorldError};
use axum::{
    Router,
    body::Bytes,
    extract::State,
    middleware,
    response::{Response, sse::Event},
    routing::get,
};
use futures_util::StreamExt;
use load::read;
use serde_json::json;
use std::{path::PathBuf, sync::Arc, time::Duration, time::SystemTime};
use tokio::sync::watch;

/// How often the file is checked. Unit tests check often, so an update does not wait half a second.
const POLL: Duration = if cfg!(test) {
    Duration::from_millis(20)
} else {
    Duration::from_millis(500)
};

pub struct SnapshotFile {
    skin_dir: Option<PathBuf>,
    updates: watch::Sender<Bytes>,
    stop: watch::Receiver<bool>,
    /// Completed checks of the file, so a test can wait for one instead of sleeping.
    #[cfg(test)]
    checks: watch::Sender<u64>,
}

impl SnapshotFile {
    async fn watch(self: Arc<Self>, path: PathBuf, mut modified: SystemTime) {
        let mut tick = tokio::time::interval(POLL);
        let mut last_error = None;
        loop {
            tokio::select! {
                _ = stopping(self.stop.clone()) => return,
                _ = tick.tick() => {},
            }
            self.check(&path, &mut modified, &mut last_error).await;
            #[cfg(test)]
            self.checks.send_modify(|n| *n += 1);
        }
    }

    /// Publish the file when it changed and parses. Otherwise keep the last valid snapshot.
    async fn check(
        &self,
        path: &PathBuf,
        modified: &mut SystemTime,
        last_error: &mut Option<String>,
    ) {
        let current = tokio::fs::metadata(path).await.and_then(|m| m.modified());
        if current.is_ok_and(|mtime| mtime == *modified) {
            return;
        }
        match read(path).await {
            Ok((mtime, bytes)) => {
                *modified = mtime;
                *last_error = None;
                if *self.updates.borrow() != bytes {
                    self.updates.send_replace(bytes);
                }
            }
            Err(err) => {
                let message = format!("{}: {err}", path.display());
                if last_error.as_ref() != Some(&message) {
                    eprintln!("zeroshot-world: keeping last valid snapshot: {message}");
                    *last_error = Some(message);
                }
            }
        }
    }
}

async fn events(State(file): State<Arc<SnapshotFile>>) -> Response {
    let stream = tokio_stream::wrappers::WatchStream::new(file.updates.subscribe()).map(|bytes| {
        Event::default()
            .event("status")
            .data(String::from_utf8_lossy(&bytes))
    });
    sse(stream, file.stop.clone())
}

async fn index(State(file): State<Arc<SnapshotFile>>) -> Response {
    // Set read-only capabilities before the UI starts any optional live endpoint requests.
    page::index(Some(
        String::from_utf8_lossy(&file.updates.borrow()).into_owned(),
    ))
}

fn router(file: Arc<SnapshotFile>) -> Router {
    asset_routes(file.skin_dir.clone())
        .route("/", get(index))
        .route("/index.html", get(index))
        .route(
            "/status.json",
            get(|State(file): State<Arc<SnapshotFile>>| async move {
                body(file.updates.borrow().clone(), "application/json")
            }),
        )
        .route("/api/events", get(events))
        .route(
            "/api/{*path}",
            axum::routing::any(|| async {
                reply(403, json!({"error": "Saved snapshots are read-only"}))
            }),
        )
        .with_state(file)
        .layer(middleware::from_fn(loopback::guard))
}

/// Start a saved map with only a cancellable file-mtime watcher.
pub async fn start_snapshot_loopback(
    path: PathBuf,
    port: Option<u16>,
    skin_dir: Option<PathBuf>,
) -> Result<ServerHandle<Arc<SnapshotFile>>> {
    let (modified, bytes) = read(&path).await.map_err(|err| {
        WorldError::InvalidInput(format!("Could not load snapshot {}: {err}", path.display()))
    })?;
    let listener = bind_loopback(port).await?;
    let addr = listener.local_addr()?;
    let (shutdown_tx, stop) = watch::channel(false);
    let store = Arc::new(SnapshotFile {
        skin_dir,
        updates: watch::channel(bytes).0,
        stop: stop.clone(),
        #[cfg(test)]
        checks: watch::channel(0).0,
    });
    let router = router(store.clone());
    let watcher = tokio::spawn(store.clone().watch(path, modified));
    let join = tokio::spawn(async move {
        if let Err(err) = axum::serve(listener, router)
            .with_graceful_shutdown(stopping(stop))
            .await
        {
            eprintln!("zeroshot-world: {err}");
        }
        watcher.abort();
        let _ = watcher.await;
    });
    Ok(ServerHandle {
        addr,
        url: format!("http://{addr}/"),
        store,
        shutdown_tx,
        join,
    })
}

#[cfg(test)]
mod tests;
