use axum::{
    extract::Request,
    http::{HeaderMap, Method},
    middleware::Next,
    response::Response,
};
use serde_json::json;

fn text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

fn single_headers(headers: &HeaderMap) -> Option<String> {
    unique_headers(
        headers,
        &[
            "host",
            "origin",
            "content-type",
            "sec-fetch-site",
            "tailscale-user-login",
            "tailscale-user-name",
            "tailscale-user-profile-pic",
        ],
    )
}

fn proxy_context(headers: &HeaderMap) -> bool {
    headers.keys().any(|name| {
        let name = name.as_str();
        name == "forwarded" || name.starts_with("x-forwarded-") || name.starts_with("tailscale-")
    })
}

pub(super) async fn guard(req: Request, next: Next) -> Response {
    guard_with_type(req, next, "application/json").await
}

/// The renderer also sends PNGs and encoded video, with the same local request policy.
pub(super) async fn render_guard(req: Request, next: Next) -> Response {
    let expected = match req.uri().path() {
        "/api/render/output" => "application/octet-stream",
        "/api/render/thumbnail" => "image/png",
        path if path.starts_with("/api/render/frame/") => "image/png",
        _ => "application/json",
    };
    guard_with_type(req, next, expected).await
}

async fn guard_with_type(req: Request, next: Next, expected: &str) -> Response {
    let headers = req.headers();
    let error = single_headers(headers).or_else(|| {
        if proxy_context(headers) || text(headers, "host").is_some_and(|s| local_port(s).is_none())
        {
            return Some("only local requests are allowed".into());
        }
        (req.method() == Method::POST)
            .then(|| post_guard(headers, expected))
            .flatten()
    });
    if let Some(error) = error {
        return super::reply(403, json!({"error":error}));
    }
    next.run(req).await
}

// Loopback POST guards: a Host on localhost, the expected body type, and no cross-site or cross-origin caller.
fn local_port(raw: &str) -> Option<Option<u16>> {
    let s = raw.trim().to_ascii_lowercase();
    let (name, port) = if s.starts_with('[') {
        let end = s.find(']')?;
        (&s[..=end], &s[end + 1..])
    } else {
        s.find(':').map_or((s.as_str(), ""), |i| s.split_at(i))
    };
    if !matches!(name, "localhost" | "127.0.0.1" | "[::1]") {
        return None;
    }
    if port.is_empty() {
        return Some(None);
    }
    let digits = port.strip_prefix(':')?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(Some(digits.parse().ok()?))
}

fn origin_port(origin: &str) -> Option<Option<u16>> {
    let (scheme, authority) = origin.trim().split_once("://")?;
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    local_port(authority)
}

fn validate_post_headers(
    host: Option<&str>,
    content_type: Option<&str>,
    sec_fetch_site: Option<&str>,
    origin: Option<&str>,
    expected: &str,
) -> Option<String> {
    let Some(port) = host.and_then(local_port) else {
        return Some("forbidden Host header".into());
    };
    let mime = content_type
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default();
    if !mime.trim().eq_ignore_ascii_case(expected) {
        return Some(format!("Content-Type must be {expected}"));
    }
    if !matches!(
        sec_fetch_site
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "" | "same-origin" | "none"
    ) {
        return Some("cross-site request blocked".into());
    }
    origin
        .filter(|s| !s.is_empty() && origin_port(s) != Some(port))
        .map(|_| "cross-origin request blocked".into())
}

fn unique_headers(headers: &HeaderMap, names: &[&str]) -> Option<String> {
    for &name in names {
        let mut values = headers.get_all(name).iter();
        if values.next().is_some_and(|v| v.to_str().is_err()) || values.next().is_some() {
            return Some(format!("invalid or repeated {name} header"));
        }
    }
    None
}

fn post_guard(headers: &HeaderMap, expected: &str) -> Option<String> {
    let names = ["host", "content-type", "sec-fetch-site", "origin"];
    if let Some(error) = unique_headers(headers, &names) {
        return Some(error);
    }
    let [host, mime, site, origin] =
        names.map(|key| headers.get(key).and_then(|v| v.to_str().ok()));
    validate_post_headers(host, mime, site, origin, expected)
}
