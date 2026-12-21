use axum::{
    Router, ServiceExt,
    body::{Body, Bytes, to_bytes},
    extract::Request,
    http::Method,
    response::Response,
};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::{fs, path::Path, sync::Arc, time::Duration};
use tempfile::tempdir;
use tokio::{sync::watch, time::timeout};
use zeroshot_world_core::{
    server,
    world::{WorldConfig, WorldStore, registry, skin_catalog, snapshot_once, user_skin_asset},
};

#[path = "world_server/targets_api.rs"]
mod targets_api;

#[test]
fn registry_preserves_order_and_ignores_comments() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("targets");
    assert!(registry(&path).is_empty());
    fs::write(
        &path,
        "   # configured targets\n /a/repo \n\n/b folder/repo\n",
    )
    .unwrap();
    assert_eq!(registry(&path), ["/a/repo", "/b folder/repo"]);
}

#[test]
fn catalog_and_skin_loader_confine_user_scripts_to_the_skin_directory() {
    let dir = tempdir().unwrap();
    let skins = dir.path().join("skins");
    fs::create_dir(&skins).unwrap();
    for name in [
        "world.js",
        "a-2_b.js",
        "Upper.js",
        "bad.name.js",
        "extra.mjs",
    ] {
        fs::write(skins.join(name), name).unwrap();
    }
    fs::write(dir.path().join("outside.js"), "outside").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.path().join("outside.js"), skins.join("escape.js")).unwrap();
    let catalog = skin_catalog(Some(&skins));
    let ids: Vec<_> = catalog
        .iter()
        .map(|skin| skin["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["world", "orbital", "blueprint", "a-2_b"]);
    assert_eq!(
        catalog[3],
        json!({"id": "a-2_b", "url": "/user-skins/a-2_b.js", "builtin": false})
    );
    assert_eq!(
        user_skin_asset("a-2_b.js", Some(&skins)).unwrap(),
        b"a-2_b.js"
    );
    for bad in [
        "../outside.js",
        "/outside.js",
        "%2e%2e/outside.js",
        "escape.js",
        "Upper.js",
        "bad.name.js",
    ] {
        assert!(user_skin_asset(bad, Some(&skins)).is_none(), "{bad}");
    }
}

#[test]
fn one_shot_preserves_focus_and_isolates_broken_targets() {
    let dir = tempdir().unwrap();
    let missing = dir.path().join("missing");
    let data = snapshot_once(
        &WorldConfig::new(dir.path())
            .paths(Arc::new(move || {
                vec![missing.to_string_lossy().into_owned()]
            }))
            .focus(Some(0)),
        Some(vec![]),
    );
    assert_eq!(data["defaultFocus"], 0);
    assert_eq!(data["factories"][0]["factory"], "missing");
    assert!(
        data["factories"][0]["error"]
            .as_str()
            .unwrap()
            .contains("not a git repository")
    );
    assert!(data.get("loading").is_none());
}

#[test]
fn a_new_store_serves_loading_bytes_before_discovery() {
    let store = WorldStore::new(
        WorldConfig::new(tempdir().unwrap().path())
            .paths(Arc::new(|| panic!("discovery ran before start")))
            .focus(Some(0)),
    );
    let data: Value = serde_json::from_slice(&store.get()).unwrap();
    assert_eq!(data["loading"], true);
    assert_eq!(data["defaultFocus"], 0);
    assert_eq!(data["factories"], json!([]));
    store.stop();
}

// Drive the production router without depending on a free TCP port or the developer's agents.
struct Fixture {
    router: Router,
    stop: watch::Sender<bool>,
}

impl Fixture {
    fn new() -> Self {
        Self::on(WorldStore::new(
            WorldConfig::new(tempdir().unwrap().path())
                .paths(Arc::new(|| panic!("HTTP handler invoked discovery"))),
        ))
    }

    fn on(store: Arc<WorldStore>) -> Self {
        let (stop, rx) = watch::channel(false);
        Self {
            router: server::router(store, rx),
            stop,
        }
    }

    async fn send(&self, request: Request) -> Response {
        async fn call<S: ServiceExt<Request, Response = Response>>(
            mut service: S,
            request: Request,
        ) -> Response {
            service.call(request).await.ok().unwrap()
        }
        call(self.router.clone(), request).await
    }

    async fn get(&self, path: &str) -> Response {
        self.send(Request::get(path).body(Body::empty()).unwrap())
            .await
    }
}

async fn read(response: Response) -> Bytes {
    to_bytes(response.into_body(), usize::MAX).await.unwrap()
}

#[tokio::test]
async fn serves_embedded_shells_assets_and_cached_json() {
    let app = Fixture::new();
    let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/dist");
    for (route, name) in [
        ("/", "index.html"),
        ("/index.html", "index.html"),
        ("/embed.html", "embed.html"),
    ] {
        let res = app.get(route).await;
        assert_eq!(res.status(), 200);
        assert_eq!(res.headers()["content-type"], "text/html; charset=utf-8");
        assert_eq!(res.headers()["cache-control"], "no-store");
        assert_eq!(read(res).await, fs::read(dist.join(name)).unwrap());
    }
    let asset = fs::read_dir(dist.join("assets"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().into_string().unwrap())
        .find(|name| name.ends_with(".js"))
        .unwrap();
    assert_eq!(
        app.get("/ui/iso-kit.js").await.headers()["cache-control"],
        "no-store"
    );
    let res = app.get(&format!("/assets/{asset}")).await;
    assert_eq!(
        res.headers()["cache-control"],
        "public, max-age=31536000, immutable"
    );
    assert_eq!(res.status(), 200);
    assert_eq!(
        res.headers()["content-type"],
        "text/javascript; charset=utf-8"
    );
    assert_eq!(
        read(res).await,
        fs::read(dist.join("assets").join(asset)).unwrap()
    );
    if let Some(font) = fs::read_dir(dist.join("assets"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().into_string().unwrap())
        .find(|name| name.ends_with(".woff2"))
    {
        let font_res = app.get(&format!("/assets/{font}")).await;
        assert_eq!(font_res.status(), 200);
        assert_eq!(font_res.headers()["content-type"], "font/woff2");
    }
    for blocked in [
        "/assets/%2e%2e/index.html",
        "/ui/sub/%2e%2e/main.js",
        "/user-skins/%2e%2e%2fexample.js",
        // Connections load only for repositories the snapshot shows, never for arbitrary paths.
        "/api/connections?repo=unknown",
        "/api/connections?repo=%2Ftmp",
    ] {
        assert_eq!(app.get(blocked).await.status(), 404);
    }
    for (route, key) in [("/status.json", "loading"), ("/skins.json", "skins")] {
        let res = app.get(route).await;
        assert_eq!(res.status(), 200);
        assert_eq!(res.headers()["content-type"], "application/json");
        assert_eq!(res.headers()["cache-control"], "no-store");
        assert!(
            serde_json::from_slice::<Value>(&read(res).await)
                .unwrap()
                .get(key)
                .is_some()
        );
    }
    // Before the first run listing, readiness is a fixed code and never a discovery request.
    let res = app.get("/healthz").await;
    assert_eq!(res.status(), 503);
    assert_eq!(
        serde_json::from_slice::<Value>(&read(res).await).unwrap(),
        json!({"ok":false,"runDiscovery":"startup"})
    );
}

fn post(path: &str, origin: &str, body: Body) -> Request {
    Request::builder()
        .method(Method::POST)
        .uri(path)
        .header("host", "127.0.0.1:4180")
        .header("content-type", "application/json")
        .header("origin", origin)
        .body(body)
        .unwrap()
}

#[tokio::test]
async fn rejects_cross_origin_posts_and_limits_the_bytes_read() {
    let app = Fixture::new();
    let local = "http://127.0.0.1:4180";
    for route in ["/api/markers", "/api/refresh"] {
        for origin in [
            "https://outside.invalid",
            "null",
            "tauri://localhost",
            "http://127.0.0.1:9999",
        ] {
            let res = app.send(post(route, origin, Body::from("{}"))).await;
            assert_eq!(res.status(), 403, "{route} {origin}");
        }
        for (name, value) in [
            ("host", "outside.invalid"),
            ("content-type", "text/plain"),
            ("sec-fetch-site", "cross-site"),
        ] {
            let mut req = post(route, local, Body::from("{}"));
            req.headers_mut().remove("origin");
            req.headers_mut().insert(name, value.parse().unwrap());
            assert_eq!(app.send(req).await.status(), 403, "{name}: {value}");
        }
        let mut declared = post(route, local, Body::empty());
        declared
            .headers_mut()
            .insert("content-length", "65537".parse().unwrap());
        assert_eq!(app.send(declared).await.status(), 413);
        let chunks = [
            Ok::<_, std::io::Error>(Bytes::from(vec![0; 65_536])),
            Ok(Bytes::from_static(b"X")),
        ];
        let oversized = Body::from_stream(futures_util::stream::iter(chunks));
        assert_eq!(
            app.send(post(route, local, oversized)).await.status(),
            413,
            "{route}"
        );
    }
    // WKWebView sends no fetch metadata and Chromium sends same-origin: both pass the guard and
    // reach the handler, which rejects the malformed body.
    for site in [None, Some("same-origin")] {
        let mut req = post("/api/markers", local, Body::from("{"));
        if let Some(site) = site {
            req.headers_mut()
                .insert("sec-fetch-site", site.parse().unwrap());
        }
        assert_eq!(app.send(req).await.status(), 400, "{site:?}");
    }
}

#[tokio::test]
async fn rejects_foreign_hosts_for_pages_data_assets_and_streams_by_default() {
    let app = Fixture::new();
    for route in [
        "/",
        "/embed.html",
        "/status.json",
        "/assets/main.js",
        "/api/events",
    ] {
        let req = Request::get(route)
            .header("host", "workstation.fixture.ts.net")
            .header("tailscale-user-login", "phone@example.test")
            .body(Body::empty())
            .unwrap();
        assert_eq!(app.send(req).await.status(), 403, "{route}");
    }
}

#[tokio::test]
async fn history_stream_sends_the_cached_snapshot_and_closes_on_shutdown() {
    let app = Fixture::new();
    let events = app.get("/api/events").await;
    assert_eq!(events.headers()["content-type"], "text/event-stream");
    let mut stream = events.into_body().into_data_stream();
    let frame = timeout(Duration::from_secs(1), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(
        std::str::from_utf8(&frame)
            .unwrap()
            .contains("event: status")
    );
    app.stop.send_replace(true);
    assert!(
        timeout(Duration::from_secs(1), stream.next())
            .await
            .unwrap()
            .is_none()
    );
}

#[cfg(unix)]
#[test]
fn stream_lines_returns_at_timeout_even_when_grandchild_holds_stdout() {
    let start = std::time::Instant::now();
    let lines = zeroshot_world_core::host::stream_subprocess_lines(
        &zeroshot_world_core::host::run_strings(&["/bin/sh", "-c", "echo ready; sleep 30 & wait"]),
        Duration::from_millis(250),
        false,
    );
    assert_eq!(lines, vec!["ready"]);
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "stream_subprocess_lines hung for {:?}",
        start.elapsed()
    );
}

#[cfg(unix)]
#[test]
fn stop_reaps_descendants_even_when_parent_exits_during_grace_period() {
    use std::io::{BufRead, BufReader, Read};
    use zeroshot_world_core::host;
    let args = host::run_strings(&[
        "/bin/sh",
        "-c",
        "(trap '' TERM; printf 'ready\\n'; while :; do sleep 1; done) & wait",
    ]);
    let mut child = host::spawn_streaming(&args, None).unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    assert_eq!(line, "ready\n");
    host::terminate_process_group(&mut child, Duration::from_millis(100));
    let (tx, rx) = std::sync::mpsc::channel();
    let drain = std::thread::spawn(move || {
        let mut tail = String::new();
        let _ = output.read_to_string(&mut tail);
        let _ = tx.send(());
    });
    let closed = rx.recv_timeout(Duration::from_secs(1)).is_ok();
    // Reap the fixture even when run against the broken implementation.
    if !closed {
        host::kill_process_group_hard(&mut child);
    }
    drain.join().unwrap();
    assert!(closed, "A descendant retained stdout after Stop returned");
}

/// Serves `reply` to every connection on a free loopback port, standing in for other local services.
fn fake_http(reply: &'static str) -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            use std::io::{Read, Write};
            let _ = stream.read(&mut [0; 1024]);
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    port
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_world_of_this_version_is_found_and_nothing_else_is() {
    let fixture = Fixture::new();
    let version: Value =
        serde_json::from_slice(&read(fixture.get("/api/version").await).await).unwrap();
    assert_eq!(
        version,
        json!({"name": "zeroshot-world", "version": env!("CARGO_PKG_VERSION")})
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let router = fixture.router.clone();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let found = tokio::task::spawn_blocking(move || server::running_local(port))
        .await
        .unwrap();
    assert_eq!(found, Some(format!("http://127.0.0.1:{port}/")));

    let other_version = fake_http(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"name\":\"zeroshot-world\",\"version\":\"0.0.1\"}",
    );
    let other_service = fake_http("HTTP/1.1 404 Not Found\r\n\r\nnot here");
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    for port in [other_version, other_service, closed] {
        let found = tokio::task::spawn_blocking(move || server::running_local(port))
            .await
            .unwrap();
        assert_eq!(found, None, "port {port}");
    }
}
