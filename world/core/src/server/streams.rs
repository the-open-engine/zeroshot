//! Coalesce progressive snapshots and refreshes for slow players.
use super::http::{App, sse};
use axum::{
    extract::State,
    response::{Response, sse::Event},
};
use futures_util::StreamExt;

pub(super) async fn events(State(app): State<App>) -> Response {
    let status = tokio_stream::wrappers::WatchStream::new(app.store.subscribe()).map(|body| {
        Event::default()
            .event("status")
            .data(String::from_utf8_lossy(&body))
    });
    sse(status, app.stop)
}
