//! Loopback endpoints for listing, hiding, suggesting, browsing, and adding repositories.
use axum::{
    body::Bytes,
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;

use crate::{error::WorldError, host, target_store};

use super::http::{App, Params, blocking, error_code, reply};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddRequest {
    path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoveRequest {
    target: String,
    #[serde(default)]
    also_hide: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VisibilityRequest {
    target: String,
    visible: bool,
    #[serde(default)]
    promote: bool,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct BrowseRequest {
    initial_dir: Option<String>,
}

pub(super) async fn list(State(app): State<App>) -> Response {
    blocking(move || {
        reply(
            200,
            json!({
                "targets": app.store.configured_targets(),
                "hidden": app.store.hidden_targets(),
                "editable": app.store.editable_targets(),
                "canBrowse": app.store.editable_targets() && target_store::can_browse_folder(),
            }),
        )
    })
    .await
}

pub(super) async fn suggest(State(app): State<App>, Query(params): Query<Params>) -> Response {
    if let Err(err) = require_editable(&app) {
        return err_reply(&err);
    }
    let query = params.get("q").cloned().unwrap_or_default();
    blocking(move || {
        let suggestions = app.store.suggest_targets(&query);
        reply(200, json!({ "suggestions": suggestions }))
    })
    .await
}

fn require_editable(app: &App) -> Result<(), WorldError> {
    if app.store.editable_targets() {
        Ok(())
    } else {
        Err(WorldError::Forbidden(
            "Repository management is disabled when explicit CLI paths are active".into(),
        ))
    }
}

fn err_reply(err: &WorldError) -> Response {
    reply(error_code(err), json!({ "error": err.to_string() }))
}

fn handle_add(app: &App, bytes: &Bytes) -> Response {
    let Ok(req) = serde_json::from_slice::<AddRequest>(bytes) else {
        return reply(400, json!({ "error": "invalid add request" }));
    };
    match app.store.add_target(&req.path) {
        Ok((added, hidden)) => reply(
            200,
            json!({
                "ok": true,
                "path": added.path,
                "name": added.name,
                "kind": added.kind,
                "targets": app.store.configured_targets(),
                "hidden": hidden,
            }),
        ),
        Err(err) => err_reply(&err),
    }
}

fn handle_remove(app: &App, bytes: &Bytes) -> Response {
    let Ok(req) = serde_json::from_slice::<RemoveRequest>(bytes) else {
        return reply(400, json!({ "error": "invalid remove request" }));
    };
    match app.store.remove_target(&req.target, req.also_hide) {
        Ok((removed, hidden)) => reply(
            200,
            json!({
                "ok": true,
                "removed": removed,
                "targets": app.store.configured_targets(),
                "hidden": hidden,
            }),
        ),
        Err(err) => err_reply(&err),
    }
}

fn handle_visibility(app: &App, bytes: &Bytes) -> Response {
    let Ok(req) = serde_json::from_slice::<VisibilityRequest>(bytes) else {
        return reply(400, json!({ "error": "invalid visibility request" }));
    };
    match app
        .store
        .set_target_visibility(&req.target, req.visible, req.promote)
    {
        Ok((hidden, targets_changed)) => reply(
            200,
            json!({
                "ok": true,
                "targetsChanged": targets_changed,
                "targets": app.store.configured_targets(),
                "hidden": hidden,
            }),
        ),
        Err(err) => err_reply(&err),
    }
}

fn handle_browse(bytes: &Bytes) -> Response {
    let req = if bytes.is_empty() {
        BrowseRequest::default()
    } else {
        serde_json::from_slice::<BrowseRequest>(bytes).unwrap_or_default()
    };
    match target_store::browse_folder(req.initial_dir.as_deref(), host::default_host()) {
        Ok(None) => reply(200, json!({ "cancelled": true })),
        Ok(Some(valid)) => reply(
            200,
            json!({
                "cancelled": false,
                "path": valid.path,
                "name": valid.name,
                "kind": valid.kind,
            }),
        ),
        Err(err) => err_reply(&err),
    }
}

pub(super) fn handle_post(app: &App, action: &str, bytes: Bytes) -> Response {
    if let Err(err) = require_editable(app) {
        return err_reply(&err);
    }
    match action {
        "add" => handle_add(app, &bytes),
        "remove" => handle_remove(app, &bytes),
        "visibility" => handle_visibility(app, &bytes),
        "clear-hidden" => match app.store.clear_hidden_targets() {
            Ok(hidden) => reply(200, json!({ "ok": true, "hidden": hidden })),
            Err(err) => err_reply(&err),
        },
        "browse" => handle_browse(&bytes),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}
