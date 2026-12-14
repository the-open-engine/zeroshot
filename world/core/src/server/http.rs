//! Shared HTTP primitives for every loopback server: app state, responses, SSE and lifecycle.
use crate::{error::WorldError, world::WorldStore};
use axum::{
    body::Body,
    http::{StatusCode, header},
    response::{
        IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
};
use futures_util::{Stream, StreamExt};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    convert::Infallible,
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::watch,
    task::{self, JoinHandle},
};

pub(super) const HTML: &str = "text/html; charset=utf-8";
pub(super) const JS: &str = "text/javascript; charset=utf-8";
pub(super) type Params = BTreeMap<String, String>;
/// The loopback port the CLI, the local service and the desktop app share by default.
pub const DEFAULT_PORT: u16 = 4180;

#[derive(Clone)]
pub(super) struct App {
    pub(super) store: Arc<WorldStore>,
    pub(super) villages: Arc<crate::repo::village::Villages>,
    pub(super) imports: Arc<crate::repo::connections::imports::Imports>,
    pub(super) stop: watch::Receiver<bool>,
}

pub struct ServerHandle<S = Arc<WorldStore>> {
    pub addr: SocketAddr,
    pub url: String,
    pub store: S,
    pub(super) shutdown_tx: watch::Sender<bool>,
    pub(super) join: JoinHandle<()>,
}

impl<S> ServerHandle<S> {
    pub async fn shutdown(self) {
        self.shutdown_tx.send_replace(true);
        let _ = self.join.await;
    }
}

pub(crate) async fn stopping(mut stop: watch::Receiver<bool>) {
    let _ = stop.wait_for(|stopped| *stopped).await;
}

pub(crate) async fn bind_loopback(port: Option<u16>) -> io::Result<TcpListener> {
    let preferred = (Ipv4Addr::LOCALHOST, port.unwrap_or(DEFAULT_PORT));
    match TcpListener::bind(preferred).await {
        Err(e) if port.is_none() && e.kind() == io::ErrorKind::AddrInUse => {
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await
        }
        result => result,
    }
}

pub(crate) fn body(bytes: impl Into<Body>, mime: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes.into(),
    )
        .into_response()
}

pub(crate) fn reply(code: u16, value: Value) -> Response {
    let mut result = body(value.to_string(), "application/json");
    *result.status_mut() = StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    result
}

pub(super) async fn blocking(f: impl FnOnce() -> Response + Send + 'static) -> Response {
    task::spawn_blocking(f)
        .await
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

pub(crate) fn sse(
    events: impl Stream<Item = Event> + Send + 'static,
    stop: watch::Receiver<bool>,
) -> Response {
    let stream = events.map(Ok::<_, Infallible>).take_until(stopping(stop));
    let keepalive = KeepAlive::new()
        .interval(Duration::from_secs(15))
        .text("ping");
    (
        [(header::CACHE_CONTROL, "no-store")],
        Sse::new(stream).keep_alive(keepalive),
    )
        .into_response()
}

pub(super) fn error_code(err: &WorldError) -> u16 {
    match err {
        WorldError::InvalidInput(_) | WorldError::Json(_) => 400,
        WorldError::Forbidden(_) => 403,
        WorldError::NotFound(_) => 404,
        WorldError::Conflict(_) => 409,
        WorldError::External(_) => 502,
        WorldError::Io(_) => 500,
    }
}

#[cfg(test)]
pub(crate) async fn test_call<S: axum::ServiceExt<axum::extract::Request, Response = Response>>(
    mut service: S,
    request: axum::extract::Request,
) -> Response {
    service.call(request).await.ok().unwrap()
}
