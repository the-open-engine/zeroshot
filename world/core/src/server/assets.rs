//! The web bundle (embedded, or `ZEROSHOT_WORLD_WEB_DIST` when set), the skin catalog and user
//! drop-in skins.
use std::borrow::Cow;
use std::path::{Path as FsPath, PathBuf};

use axum::{
    Router,
    extract::Path,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use include_dir::{Dir, include_dir};
use serde_json::json;

use super::http::{HTML, JS, blocking, body, reply};
use crate::world;

pub(super) static DIST: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/../web/dist");

pub(crate) fn asset_routes<S: Clone + Send + Sync + 'static>(
    skin_dir: Option<PathBuf>,
) -> Router<S> {
    let catalog_dir = skin_dir.clone();
    Router::new()
        .route("/favicon.ico", get(|| async { StatusCode::NO_CONTENT }))
        .route(
            "/embed.html",
            get(|| async { dist_response("embed.html", HTML) }),
        )
        .route(
            "/assets/{*path}",
            get(|Path(path): Path<String>| async move { asset("assets", &path) }),
        )
        .route(
            "/ui/{*path}",
            get(|Path(path): Path<String>| async move { asset("ui", &path) }),
        )
        .route("/skins.json", get(move || skins(catalog_dir.clone())))
        .route(
            "/user-skins/{file}",
            get(move |file| user_skin(file, skin_dir.clone())),
        )
}

pub(super) fn dist_response(path: &str, mime: &'static str) -> Response {
    match dist_bytes(path) {
        Some(Cow::Borrowed(bytes)) => body(bytes, mime),
        Some(Cow::Owned(bytes)) => body(bytes, mime),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

fn valid_segment(segment: &str) -> bool {
    segment
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// Reads a web bundle asset from `ZEROSHOT_WORLD_WEB_DIST` when set (used by web-only CI E2E
/// to pair a prebuilt CLI with a freshly bundled `web/dist`), or falls back to the embedded dir.
pub(super) fn dist_bytes(path: &str) -> Option<Cow<'static, [u8]>> {
    let override_dir = std::env::var_os("ZEROSHOT_WORLD_WEB_DIST")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    dist_bytes_from(override_dir.as_deref(), path)
}

fn dist_bytes_from(override_dir: Option<&FsPath>, path: &str) -> Option<Cow<'static, [u8]>> {
    if !path.split('/').all(valid_segment) {
        return None;
    }
    if let Some(dir) = override_dir {
        return std::fs::read(dir.join(path)).ok().map(Cow::Owned);
    }
    DIST.get_file(path)
        .map(|file| Cow::Borrowed(file.contents()))
}

fn asset(prefix: &str, path: &str) -> Response {
    if !path.split('/').all(valid_segment) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mime = match path.rsplit('.').next() {
        Some("js" | "mjs") => JS,
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("woff2") => "font/woff2",
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let mut response = dist_response(&format!("{prefix}/{path}"), mime);
    // Vite content-hashes everything under assets/. Public ui/ entry points have stable names.
    if prefix == "assets" && response.status().is_success() {
        let immutable = header::HeaderValue::from_static("public, max-age=31536000, immutable");
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, immutable);
    }
    response
}

async fn skins(directory: Option<PathBuf>) -> Response {
    blocking(move || {
        reply(
            200,
            json!({"skins": world::skin_catalog(directory.as_deref())}),
        )
    })
    .await
}

async fn user_skin(Path(file): Path<String>, directory: Option<PathBuf>) -> Response {
    blocking(move || {
        world::user_skin_asset(&file, directory.as_deref())
            .map(|data| body(data, JS))
            .unwrap_or_else(|| StatusCode::NOT_FOUND.into_response())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_dir_serves_valid_paths_and_rejects_traversal() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("assets")).unwrap();
        std::fs::write(dir.path().join("index.html"), b"<html>override</html>").unwrap();
        std::fs::write(dir.path().join("assets/app.js"), b"console.log(1)").unwrap();

        assert_eq!(
            dist_bytes_from(Some(dir.path()), "index.html").as_deref(),
            Some(b"<html>override</html>".as_slice())
        );
        assert_eq!(
            dist_bytes_from(Some(dir.path()), "assets/app.js").as_deref(),
            Some(b"console.log(1)".as_slice())
        );
        assert!(dist_bytes_from(Some(dir.path()), "../secret").is_none());
        assert!(dist_bytes_from(Some(dir.path()), "/etc/passwd").is_none());
        assert!(dist_bytes_from(Some(dir.path()), "missing.html").is_none());
        assert!(dist_bytes_from(None, "index.html").is_some());
    }
}
