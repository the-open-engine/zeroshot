use super::http::{App, Params, blocking, body, reply};
use crate::{
    repo::{connections::imports::Imports, village::Villages},
    world::VillageSource,
};
use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use std::sync::Arc;
fn known_grouping(params: &Params) -> bool {
    let name = params.get("grouping").map(String::as_str);
    name == Some("dependencies") || crate::repo::village::grouping::named(name).is_some()
}

pub(super) async fn get(State(app): State<App>, Query(params): Query<Params>) -> Response {
    let source = app.store.village_source(
        params.get("repoId").map(String::as_str),
        params.get("repo").map(String::as_str),
    );
    page(app.villages.clone(), app.imports.clone(), source, params).await
}

/// One village page of `source`. The live map and headless renders answer `/api/village` with this.
pub(super) async fn page(
    villages: Arc<Villages>,
    imports: Arc<Imports>,
    source: Option<VillageSource>,
    params: Params,
) -> Response {
    let dependencies = params
        .get("grouping")
        .is_some_and(|name| name == "dependencies");
    if !known_grouping(&params) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some(source) = source else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(head) = source.head else {
        return if dependencies {
            unavailable("repository has no canonical commit")
        } else {
            StatusCode::NOT_FOUND.into_response()
        };
    };
    let (root, canonical, files) = (source.checkout, source.canonical, source.files);
    let Some((ids, paths)) = tile_selection(&params) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if let Some(version) = layout_revision(&params) {
        return match villages.dependency_page(&root, version) {
            Some(bytes) => body(bytes, "application/json"),
            None => StatusCode::CONFLICT.into_response(),
        };
    }
    blocking(move || {
        let query = crate::repo::village::TileQuery {
            grouping: params.get("grouping").map(String::as_str),
            version: params.get("version").map(String::as_str),
            ids: &ids,
            active_files: &files,
            paths: &paths,
        };
        let (status, data) = if dependencies {
            use crate::repo::{
                connections::imports::wire::ImportResponse, village::dependencies::Dependencies,
            };
            let response = imports.graph(&canonical, &head);
            match response.as_ref() {
                ImportResponse::Ready(_) => villages.cached_grouped(
                    &root,
                    &head,
                    query,
                    std::sync::Arc::new(Dependencies(response)),
                ),
                ImportResponse::Unavailable {
                    unavailable: reason,
                } => {
                    return unavailable(reason);
                }
                ImportResponse::Loading { .. } => {
                    return reply(
                        200,
                        serde_json::json!(crate::repo::village::wire::VillagePage {
                            grouping: "dependencies",
                            loading: Some(true),
                            ..Default::default()
                        }),
                    );
                }
            }
        } else {
            villages.cached(&root, &head, query)
        };
        reply(status, data)
    })
    .await
}

// A layout needs every branch of one revision. Zoom and path lookups retain
// their bounded tile contract, including on older clients.
fn layout_revision(params: &Params) -> Option<&str> {
    if params.get("grouping")? != "dependencies"
        || params.get("view")? != "tree"
        || params.contains_key("paths")
    {
        return None;
    }
    params.get("version").map(String::as_str)
}

/// One repository's connections, loaded when the map focuses it instead of inside every snapshot.
/// `at` names the version the map already has; an unchanged repository answers 204 without a body.
pub(super) async fn connections(State(app): State<App>, Query(params): Query<Params>) -> Response {
    let Some(root) = app.store.repo_root(
        params.get("repoId").map(String::as_str),
        params.get("repo").map(String::as_str),
    ) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let seen = params.get("at").and_then(|at| at.parse::<i64>().ok());
    blocking(move || {
        let data = crate::repo::connections::snapshot(&root);
        if seen == Some(data.at) {
            return StatusCode::NO_CONTENT.into_response();
        }
        reply(200, serde_json::json!(data))
    })
    .await
}

pub(super) async fn imports(State(app): State<App>, Query(params): Query<Params>) -> Response {
    let Some(id) = params.get("repoId").filter(|id| !id.is_empty()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Some((root, head)) = app.store.import_source(id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let bytes = match head {
        Some(head) => app.imports.get(&root, &head),
        None => crate::repo::connections::imports::wire::ImportResponse::Unavailable {
            unavailable: "repository has no canonical commit".into(),
        }
        .bytes(),
    };
    body(bytes, "application/json")
}

fn tile_selection(params: &Params) -> Option<(Vec<usize>, Vec<String>)> {
    let ids: Option<Vec<usize>> = params
        .get("tiles")
        .into_iter()
        .flat_map(|s| s.split(','))
        .take(33)
        .map(|s| s.parse().ok())
        .collect();
    let ids = ids.filter(|v| v.len() <= 32)?;
    let paths: Vec<String> = match params
        .get("paths")
        .map(|s| serde_json::from_str::<Vec<String>>(s))
        .transpose()
    {
        Ok(p) if p.as_ref().is_none_or(|v| v.len() <= 32) => p.unwrap_or_default(),
        _ => return None,
    };
    Some((ids, paths))
}

fn unavailable(reason: &str) -> Response {
    reply(
        200,
        serde_json::json!(crate::repo::village::wire::VillageResponse::Unavailable {
            unavailable: reason
        }),
    )
}
