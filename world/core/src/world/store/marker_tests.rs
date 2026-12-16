use super::*;
use crate::world::WorldConfig;
use axum::{ServiceExt, body::Body, extract::Request};

async fn post(app: axum::Router, body: &str) -> axum::response::Response {
    let req = Request::post("/api/markers")
        .header("Host", "127.0.0.1:4180")
        .header("Content-Type", "application/json");
    async fn call<S: ServiceExt<Request>>(mut service: S, request: Request) -> S::Response {
        match service.call(request).await {
            Ok(response) => response,
            Err(_) => panic!("marker request failed to reach the router"),
        }
    }
    call(app, req.body(Body::from(body.to_owned())).unwrap()).await
}
#[tokio::test]
async fn markers_sample_files_and_accept_posts_without_request_discovery() {
    let dir = tempfile::tempdir().unwrap();
    let store = WorldStore::new(
        WorldConfig::new(dir.path()).paths(Arc::new(|| panic!("request ran discovery"))),
    );
    let data = json!({"schemaVersion":1,"at":"2026-12-11T10:00:00Z","factories":[{"factory":"demo","repoId":"demo","repoRoot":"/demo"}],"externalAgents":[],"expeditions":[],"externalAgentTimeline":[],"expeditionTimeline":[]});
    let marker = json!({"id":"a","kind":"deploy","repo":"demo","at":"2026-12-11T10:00:00Z"});
    let folder = dir.path().join("markers");
    std::fs::create_dir(&folder).unwrap();
    let path = folder.join("a.jsonl");
    std::fs::write(&path, format!("{marker}\n")).unwrap();
    store.publish_history(SnapshotData::from_value(data.clone()).unwrap());
    assert_eq!(store.snapshot_data()["markers"][0]["id"], "a");
    std::fs::remove_file(path).unwrap();
    // A status read uses the last sample, even after the producer file disappears.
    assert_eq!(store.snapshot_data()["markers"][0]["id"], "a");
    store.publish_history(SnapshotData::from_value(data.clone()).unwrap());
    assert_eq!(store.snapshot_data()["markers"], json!([]));
    let (_stop, rx) = tokio::sync::watch::channel(false);
    let app = crate::server::router(store.clone(), rx);
    assert_eq!(post(app.clone(), "{}").await.status(), 400);
    assert_eq!(post(app.clone(), &marker.to_string()).await.status(), 200);
    assert_eq!(
        store.snapshot_data()["markers"][0]["source"],
        "POST /api/markers"
    );
    assert_eq!(post(app, &marker.to_string()).await.status(), 200);
    assert_eq!(
        store.snapshot_data()["markers"].as_array().unwrap().len(),
        1
    );
    store.stop();
}
