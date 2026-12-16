use super::*;
use crate::world::WorldConfig;
use crate::{
    repo::connections::imports::fixture::{Fixture, Held, Reply, git, graph, ready},
    server,
};
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::Request,
};
use opcore::api::DependencyKind;

async fn get(router: &Router, path: &str) -> (u16, Value) {
    let response = crate::server::test_call(
        router.clone(),
        Request::get(path).body(Body::empty()).unwrap(),
    )
    .await;
    let status = response.status().as_u16();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let data = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, data)
}

/// Status and import requests must answer from memory while a graph build is in progress. The build
/// is held until the end, so a handler that waited on it would never answer within the bound.
#[tokio::test]
async fn imports_http_uses_canonical_snapshot_head_and_never_waits_for_the_graph() {
    let mut f = Fixture::new();
    let (store, canonical) = fixture_store(&mut f);
    let service = f.service();
    let (stop, rx) = tokio::sync::watch::channel(false);
    let router =
        server::router_with_imports(store.clone(), rx, server::DEFAULT_PORT, service.clone());
    assert_eq!(get(&router, "/api/imports").await.0, 400);
    assert_eq!(get(&router, "/api/imports?repoId=unknown").await.0, 404);
    assert_eq!(get(&router, "/api/imports?repoId=%2Ftmp").await.0, 404);
    let held = Held::new(&f);
    let before = store.get();
    let answer =
        |path: &'static str| tokio::time::timeout(Duration::from_secs(5), get(&router, path));
    assert_eq!(
        answer("/api/imports?repoId=fixture").await.unwrap(),
        (200, json!({"loading":true}))
    );
    let held = tokio::task::spawn_blocking(move || {
        held.wait();
        held
    })
    .await
    .unwrap();
    let (status, data) = answer("/status.json")
        .await
        .expect("status waited for opcore");
    assert_eq!(status, 200);
    assert_eq!(data["loading"], true);
    assert_eq!(store.get(), before);
    assert_eq!(
        answer("/api/imports?repoId=fixture").await.unwrap(),
        (200, json!({"loading":true}))
    );
    drop(held);
    let result = finished(&router, service.clone(), &f.root, &canonical).await;
    assert_eq!(result["commit"], canonical);
    assert_eq!(f.calls(), [(f.root.clone(), canonical)]);
    stop.send_replace(true);
    drop(router);
    drop(service);
    store.stop();
}

async fn finished(
    router: &Router,
    service: Arc<crate::repo::connections::imports::Imports>,
    root: &str,
    head: &str,
) -> Value {
    let (root, head) = (root.to_owned(), head.to_owned());
    tokio::task::spawn_blocking(move || ready(&service, &root, &head))
        .await
        .unwrap();
    get(router, "/api/imports?repoId=fixture").await.1
}

fn fixture_store(f: &mut Fixture) -> (Arc<WorldStore>, String) {
    let canonical = f.head.clone();
    git(
        &f.root,
        &["update-ref", "refs/remotes/origin/main", &canonical],
    );
    f.commit();
    let linked = f.dir.path().join("linked");
    git(
        &f.root,
        &[
            "worktree",
            "add",
            "--detach",
            linked.to_str().unwrap(),
            "HEAD",
        ],
    );
    let store = WorldStore::new(
        WorldConfig::new(f.dir.path().join("config"))
            .paths(Arc::new(|| panic!("request scanned repositories"))),
    );
    let mut initial = snapshot::empty_snapshot(None, store.config_dir()).to_value();
    initial["loading"] = json!(true);
    initial["factories"] = json!([{"factory":"fixture", "repoId":"fixture", "repoRoot":f.root,
        "checkoutRoot":linked, "settlement":crate::repo::settlement::local_settlement(&f.root)}]);
    let mut second = initial["factories"][0].clone();
    second["factory"] = json!("another factory in the same repository");
    initial["factories"].as_array_mut().unwrap().push(second);
    *store.cache.write() = Cached::new(initial).unwrap();
    (store, canonical)
}

#[tokio::test]
async fn dependencies_http_uses_import_service_and_preserves_folders_on_failure() {
    let mut f = Fixture::new();
    let (store, canonical) = fixture_store(&mut f);
    f.reply(Reply::Fail("revision is unreadable".into()));
    let service = f.service();
    let router = village_router(store.clone(), service.clone());
    assert_eq!(
        get(
            &router,
            "/api/village?repoId=fixture&repo=fixture&grouping=unknown"
        )
        .await
        .0,
        400
    );
    let path = "/api/village?repoId=fixture&repo=fixture&grouping=dependencies";
    let (status, _) = get(&router, path).await;
    assert_eq!(status, 200);
    let unavailable = finished(&router, service.clone(), &f.root, &canonical).await;
    assert!(unavailable["unavailable"].is_string());
    assert_eq!(get(&router, path).await, (200, unavailable));
    let page = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let (status, page) = get(
                &router,
                "/api/village?repoId=fixture&repo=fixture&grouping=folders",
            )
            .await;
            assert_eq!(status, 200);
            if page["version"].is_string() {
                break page;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(page["grouping"], "folders");
    assert_eq!(page["root"]["count"], 3);
    let mut empty = (*store.cache.read().data).clone();
    for entry in empty["factories"].as_array_mut().unwrap() {
        entry["settlement"]["head"] = Value::Null;
    }
    *store.cache.write() = Cached::new(empty).unwrap();
    assert_eq!(
        get(&router, path).await.1,
        json!({"unavailable":"repository has no canonical commit"})
    );
    store.stop();
}

async fn village_ready(router: &Router, path: &str, head: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let (status, page) = get(router, path).await;
            assert_eq!(status, 200);
            if page["version"]
                .as_str()
                .is_some_and(|v| v.starts_with(head) && !v.contains("-head-"))
            {
                break page;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn dependencies_http_reuses_canonical_graph_and_versions_each_head() {
    let mut f = Fixture::new();
    f.reply(Reply::Graph(graph(
        &["a.ts", "b.ts", "alone.ts"],
        &[
            ("a.ts", "b.ts", DependencyKind::TypeOnly),
            ("b.ts", "alone.ts", DependencyKind::Structural),
        ],
    )));
    let (store, canonical) = fixture_store(&mut f);
    let service = f.service();
    let router = village_router(store.clone(), service.clone());
    let path = "/api/village?repoId=fixture&repo=fixture&grouping=dependencies";
    assert_eq!(get(&router, path).await.1["loading"], true);
    finished(&router, service.clone(), &f.root, &canonical).await;
    let page = village_ready(&router, path, &canonical).await;
    assert_eq!(page["grouping"], "dependencies");
    assert_eq!(page["root"]["count"], 3);
    assert_eq!(
        f.runs(),
        1,
        "village and import endpoint must share one canonical graph"
    );
    assert_eq!(f.calls(), [(f.root.clone(), canonical.clone())]);
    let (version, located) = check_dependency_tiles(&router, path, &page).await;
    check_complete_tree(&router, path, &version).await;
    assert_folders_version_is_not_dependencies(&router, path, &canonical).await;

    // Change the canonical head and graph. The prior version still serves its own tree.
    f.reply(Reply::Graph(graph(&["a.ts", "b.ts", "alone.ts"], &[])));
    publish_head(&store, &f.head);
    assert_eq!(get(&router, path).await.1["loading"], true);
    finished(&router, service.clone(), &f.root, &f.head).await;
    let next = village_ready(&router, path, &f.head).await;
    // Without imports no file joins a community, so all three keep their root plots.
    let root = next["root"]["id"].as_u64().unwrap();
    let tile = &next["tiles"][root.to_string()];
    assert_eq!(tile["wards"].as_array().unwrap().len(), 0);
    assert_eq!(tile["lots"].as_array().unwrap().len(), 3);
    assert_ne!(next["version"], version);
    assert_eq!(f.runs(), 2);
    let (_, old) = get(
        &router,
        &format!("{path}&version={version}&paths=%5B%22alone.ts%22%5D"),
    )
    .await;
    assert_eq!(old["locations"], located["locations"]);
    store.stop();
}

async fn check_complete_tree(router: &Router, path: &str, version: &str) {
    // A single layout transfer must include every tile's lots, with their history.
    let (_, tree) = get(router, &format!("{path}&version={version}&view=tree")).await;
    let tiles = tree["tiles"].as_object().unwrap();
    let lots: Vec<_> = tiles
        .values()
        .flat_map(|tile| tile["lots"].as_array().unwrap())
        .collect();
    assert_eq!(lots.len(), 3);
    assert!(
        lots.iter()
            .any(|l| l["path"] == "alone.ts" && l["importers"] == 1 && l["states"][0].is_array())
    );
}

/// The folders grouping has its own version, and asking the dependencies page for it is a conflict.
async fn assert_folders_version_is_not_dependencies(router: &Router, path: &str, head: &str) {
    let folders = village_ready(router, "/api/village?repoId=fixture&repo=fixture", head).await;
    assert_eq!(folders["grouping"], "folders");
    let stale = format!("{path}&version={}", folders["version"].as_str().unwrap());
    assert_eq!(get(router, &stale).await.0, 409);
}

fn publish_head(store: &WorldStore, head: &str) {
    let mut next = (*store.cache.read().data).clone();
    for entry in next["factories"].as_array_mut().unwrap() {
        entry["settlement"]["head"] = json!(head);
    }
    *store.cache.write() = Cached::new(next).unwrap();
}

fn village_router(
    store: Arc<WorldStore>,
    service: Arc<crate::repo::connections::imports::Imports>,
) -> Router {
    let (_stop, rx) = tokio::sync::watch::channel(false);
    server::router_with_imports(store, rx, server::DEFAULT_PORT, service)
}

async fn check_dependency_tiles(router: &Router, path: &str, page: &Value) -> (String, Value) {
    let version = page["version"].as_str().unwrap();
    let root = page["root"]["id"].as_u64().unwrap();
    // The import chain is one community, named after its local center. Its
    // name is no folder, so the wire marks it or agents get scoped to `b/`.
    let wards = page["tiles"][root.to_string()]["wards"].as_array().unwrap();
    assert_eq!(wards.len(), 1);
    let owner = &wards[0];
    assert_eq!(
        (
            &owner["path"],
            owner.get("file"),
            &owner["count"],
            &owner["cluster"]
        ),
        (&json!("b"), None, &json!(3), &json!(true))
    );
    let owner_id = owner["id"].as_u64().unwrap();
    let (_, located) = get(
        router,
        &format!("{path}&version={version}&paths=%5B%22alone.ts%22%5D"),
    )
    .await;
    let route = located["locations"]["alone.ts"].as_array().unwrap();
    assert_eq!(route[..], [json!(owner_id), json!(root)]);
    let (_, tile) = get(
        router,
        &format!("{path}&version={version}&tiles={}", route[0]),
    )
    .await;
    let lots = tile["tiles"][route[0].to_string()]["lots"]
        .as_array()
        .unwrap();
    let alone = lots.iter().find(|lot| lot["path"] == "alone.ts").unwrap();
    assert_eq!(alone["importers"], 1);
    (version.to_owned(), located)
}
