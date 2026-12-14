//! Lets a second local process recognize a World that already serves this version, so it can
//! show that map instead of scanning the same repositories again, and tells deploys and sync
//! whether this World can see runs (`/healthz`).
use axum::{
    http::{StatusCode, header},
    response::{IntoResponse, Json, Response},
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    time::Duration,
};

const NAME: &str = "zeroshot-world";
const VERSION: &str = env!("CARGO_PKG_VERSION");

pub(super) async fn version() -> Response {
    Json(json!({ "name": NAME, "version": VERSION })).into_response()
}

/// Readiness for deploys and sync: 200 only after a fresh, compatible run listing, even when it
/// lists zero jobs. Otherwise 503 with one fixed reason code. Reads cached health only.
pub(super) fn healthz(code: String) -> Response {
    let ready = code == "ready";
    let status = if ready {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    let headers = [
        (header::CONTENT_TYPE, "application/json"),
        (header::CACHE_CONTROL, "no-store"),
    ];
    let json = json!({"ok": ready, "runDiscovery": code}).to_string();
    (status, headers, json).into_response()
}

/// The map URL of a World serving this exact version on a loopback port, if one answers within
/// about a second. Another version would show a different interface than the one installed.
pub fn running_local(port: u16) -> Option<String> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(250)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(1))).ok()?;
    stream
        .write_all(b"GET /api/version HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n")
        .ok()?;
    let mut reply = String::new();
    stream.take(4096).read_to_string(&mut reply).ok()?;
    let (head, body) = reply.split_once("\r\n\r\n")?;
    let found: Value = serde_json::from_str(body).ok()?;
    let ok = head.split_whitespace().nth(1) == Some("200");
    (ok && found["name"] == NAME && found["version"] == VERSION).then(|| format!("http://{addr}/"))
}
