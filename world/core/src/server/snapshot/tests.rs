use super::{load::parse, *};
use crate::{host, server::assets::DIST};
use axum::{
    body::{Body, to_bytes},
    extract::Request,
};
use serde_json::Value;
use std::{collections::BTreeMap, fs};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

const FIXTURE: &[u8] = include_bytes!("../../../../web/tests/fixtures/agent-collisions.json");

async fn request(router: Router, method: &str, path: &str) -> Response {
    crate::server::test_call(
        router,
        Request::builder()
            .method(method)
            .header("host", "localhost")
            .header("origin", "http://localhost")
            .header("content-type", "application/json")
            .uri(path)
            .body(Body::from("{}"))
            .unwrap(),
    )
    .await
}

async fn value(response: Response) -> Value {
    serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap()
}

fn write(path: &PathBuf, data: &[u8], seconds: u64) {
    fs::write(path, data).unwrap();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(
            fs::FileTimes::new()
                .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)),
        )
        .unwrap();
}

#[test]
fn rejects_invalid_files_and_preserves_history() {
    for data in [
        b"null".as_slice(),
        b"[]",
        b"{}",
        b"{",
        br#"{"factories":[]}"#,
        br#"{"factories":[],"schemaVersion":null}"#,
        br#"{"factories":[],"schemaVersion":"1"}"#,
        br#"{"factories":[],"schemaVersion":2}"#,
        br#"{"factories":[],"externalAgentTimeline":{}}"#,
    ] {
        assert!(parse(data).is_err());
    }
    let mut original: Value = serde_json::from_slice(FIXTURE).unwrap();
    original["markers"] = json!([{
        "id":"saved-deploy", "kind":"deploy", "repo":"fixture", "repoId":"fixture",
        "at":"2026-12-11T10:00:00Z", "severity":"ok", "source":"saved.jsonl"
    }]);
    original["markerDiagnostics"] = json!({"skipped":1,"unmatched":2});
    let mut saved: Value =
        serde_json::from_slice(&parse(&serde_json::to_vec(&original).unwrap()).unwrap()).unwrap();
    assert_eq!(
        saved.as_object_mut().unwrap().remove("host").unwrap(),
        json!({"localActions":false,"chat":false,"village":false})
    );
    assert_eq!(saved, original);
}

#[test]
fn snapshot_server_never_spawns() {
    // Run the fake in its own test process so unrelated parallel live tests keep their real host.
    const MARKER: &str = "ZEROSHOT_SNAPSHOT_HOST_TEST";
    if std::env::var_os(MARKER).is_none() {
        let exe = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let mut env: BTreeMap<String, String> = std::env::vars().collect();
        env.insert(MARKER.into(), "1".into());
        let result = host::run_subprocess_env(
            &[
                exe,
                "--exact".into(),
                "server::snapshot::tests::snapshot_server_never_spawns".into(),
                "--nocapture".into(),
            ],
            None,
            Some(&env),
            15,
            None,
        );
        assert_eq!(result.code, 0, "{}\n{}", result.out, result.err);
        return;
    }
    host::spawn_check::forbid_subprocesses();
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(exercise_server());
    host::spawn_check::assert_unused();
}

async fn exercise_server() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("map.json");
    assert!(
        start_snapshot_loopback(path.clone(), Some(0), None)
            .await
            .is_err()
    );
    write(&path, FIXTURE, 1);
    let handle = start_snapshot_loopback(path.clone(), Some(0), None)
        .await
        .unwrap();
    let app = router(handle.store.clone());
    let original = value(request(app.clone(), "GET", "/status.json").await).await;
    assert_eq!(
        original["host"],
        json!({"localActions":false,"chat":false,"village":false})
    );
    let page = request(app.clone(), "GET", "/").await;
    assert_eq!(page.status(), 200);
    let html = to_bytes(page.into_body(), usize::MAX).await.unwrap();
    // Rust-only CI uses an empty stand-in page; browser CI embeds the actual HTML slot.
    if !DIST.get_file("index.html").unwrap().contents().is_empty() {
        assert!(
            std::str::from_utf8(&html)
                .unwrap()
                .contains(&original.to_string()),
            "the page must disable live UI requests before the first SSE event"
        );
    }
    assert_eq!(
        request(app.clone(), "GET", "/skins.json").await.status(),
        200
    );
    let mut connection = tokio::net::TcpStream::connect(handle.addr).await.unwrap();
    connection
        .write_all(b"GET /status.json HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut http = String::new();
    connection.read_to_string(&mut http).await.unwrap();
    assert!(http.starts_with("HTTP/1.1 200"));
    check_read_only_routes(app.clone()).await;
    check_updates(handle, path, original).await;
}

async fn check_read_only_routes(app: Router) {
    for route in [
        "/api/open",
        "/api/markers",
        "/api/chat/capabilities",
        "/api/chat/messages",
        "/api/chat/stream",
        "/api/chat/send",
        "/api/chat/stop",
        "/api/targets",
        "/api/targets/suggest",
        "/api/targets/add",
        "/api/targets/remove",
        "/api/targets/visibility",
        "/api/targets/clear-hidden",
        "/api/targets/browse",
        "/api/village",
        "/api/connections",
        "/api/tailnet",
        "/api/version",
    ] {
        for method in ["GET", "POST"] {
            assert_eq!(
                request(app.clone(), method, route).await.status(),
                403,
                "{method} {route}"
            );
        }
    }
}

async fn check_updates(handle: ServerHandle<Arc<SnapshotFile>>, path: PathBuf, original: Value) {
    let app = router(handle.store.clone());
    let mut stream = request(app.clone(), "GET", "/api/events")
        .await
        .into_body()
        .into_data_stream();
    let mut initial = String::new();
    while !initial.contains("event: status") {
        let chunk = timeout(Duration::from_secs(2), stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        initial.push_str(std::str::from_utf8(&chunk).unwrap());
    }
    assert!(initial.contains(&original.to_string()));
    let mut updates = handle.store.updates.subscribe();
    let mut checks = handle.store.checks.subscribe();
    write(&path, b"{", 2);
    // A check may have started before the write. The one after it read the invalid file.
    let seen = *checks.borrow_and_update();
    timeout(Duration::from_secs(2), checks.wait_for(|n| *n >= seen + 2))
        .await
        .unwrap()
        .unwrap();
    assert!(
        !updates.has_changed().unwrap(),
        "an invalid file must not publish"
    );
    assert_eq!(
        value(request(app.clone(), "GET", "/status.json").await).await,
        original
    );
    let mut edited = original.clone();
    edited["at"] = json!("2026-12-08T10:01:00Z");
    edited["host"] = json!({"localActions":true,"chat":true,"village":true});
    write(&path, edited.to_string().as_bytes(), 3);
    timeout(Duration::from_secs(2), updates.changed())
        .await
        .unwrap()
        .unwrap();
    let changed = value(request(app.clone(), "GET", "/status.json").await).await;
    assert_eq!(changed["at"], edited["at"]);
    assert_eq!(changed["host"], original["host"]);
    let event = timeout(Duration::from_secs(2), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(
        std::str::from_utf8(&event)
            .unwrap()
            .contains(&changed.to_string())
    );
    // Replacing the file is supported as well as in-place writes, including recovery after removal.
    fs::remove_file(&path).unwrap();
    let replacement = path.with_file_name("replacement.json");
    write(&replacement, FIXTURE, 4);
    fs::rename(replacement, path).unwrap();
    timeout(Duration::from_secs(2), updates.changed())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        value(request(app, "GET", "/status.json").await).await,
        original
    );
    timeout(Duration::from_secs(2), handle.shutdown())
        .await
        .unwrap();
    while timeout(Duration::from_secs(2), stream.next())
        .await
        .unwrap()
        .is_some()
    {}
}
