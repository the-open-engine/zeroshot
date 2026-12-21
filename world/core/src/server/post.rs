use super::{
    http::{App, blocking, reply},
    targets,
};
use axum::{
    body::{Bytes, to_bytes},
    extract::{Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::json;

const MAX_BODY_BYTES: usize = 65536;

fn oversized(req: &Request) -> bool {
    req.headers()
        .get(header::CONTENT_LENGTH)
        .is_some_and(|value| {
            value
                .to_str()
                .ok()
                .and_then(|s| s.parse::<usize>().ok())
                .is_none_or(|length| length > MAX_BODY_BYTES)
        })
}

pub(super) async fn post_request(State(app): State<App>, req: Request) -> Response {
    let body_limit_error = || reply(413, json!({"error": "request body too large or invalid"}));
    if oversized(&req) {
        return body_limit_error();
    }
    let path = req.uri().path().to_owned();
    let Ok(bytes) = to_bytes(req.into_body(), MAX_BODY_BYTES).await else {
        return body_limit_error();
    };
    blocking(move || dispatch_post(&app, &path, bytes)).await
}

fn dispatch_post(app: &App, path: &str, bytes: Bytes) -> Response {
    if path == "/api/markers" {
        return match app.store.push_marker(&bytes) {
            Ok(()) => reply(200, json!({"ok": true})),
            Err(error) => reply(400, json!({"error": error})),
        };
    }
    if path == "/api/refresh" {
        app.store.request_refresh();
        return reply(202, json!({"ok":true}));
    }
    if let Some(action) = path.strip_prefix("/api/targets/") {
        return targets::handle_post(app, action, bytes);
    }
    StatusCode::NOT_FOUND.into_response()
}
