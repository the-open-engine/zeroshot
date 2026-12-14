//! The targets API through the production router.
use super::{Fixture, post, read};
use axum::{body::Body, response::Response};
use serde_json::{Value, json};
use std::{fs, path::Path, sync::Arc};
use tempfile::tempdir;
use zeroshot_world_core::{
    host::{Host, default_host, run_strings},
    target_store,
    world::WorldStore,
};

const LOCAL: &str = "http://127.0.0.1:4180";

fn init_git_repo(dir: &Path) -> String {
    fs::create_dir_all(dir).unwrap();
    assert!(
        default_host()
            .run(
                &run_strings(&["git", "init", "-q", "-b", "main"]),
                Some(dir),
                10,
                None
            )
            .ok()
    );
    dir.canonicalize().unwrap().to_string_lossy().into_owned()
}

async fn json_body(res: Response) -> Value {
    serde_json::from_slice(&read(res).await).unwrap()
}

async fn post_json(app: &Fixture, path: &str, body: Value) -> Response {
    app.send(post(path, LOCAL, Body::from(body.to_string())))
        .await
}

#[tokio::test]
async fn targets_api_lists_adds_hides_and_updates_status() {
    let tmp = tempdir().unwrap();
    let cfg = tmp.path().join("cfg");
    let repos = tmp.path().join("repos");
    let alpha = init_git_repo(&repos.join("alpha"));
    let beta = init_git_repo(&repos.join("beta"));
    let not_git = repos.join("plain-dir");
    fs::create_dir_all(&not_git).unwrap();

    target_store::add_target_in(&cfg, &alpha).unwrap();
    let cfg_read = cfg.clone();
    let store = WorldStore::with_config_dir(
        Arc::new(move || target_store::read_targets_in(&cfg_read)),
        true,
        None,
        cfg.clone(),
    );
    let app = Fixture::on(store.clone());

    let refresh = post_json(&app, "/api/refresh", json!({})).await;
    assert_eq!(refresh.status(), 202);
    let list = app.get("/api/targets").await;
    assert_eq!(list.status(), 200);
    let list_json = json_body(list).await;
    assert_eq!(list_json["editable"], true);
    assert_eq!(list_json["targets"], json!([alpha]));
    assert_eq!(list_json["hidden"], json!([]));

    let bad_dir = post_json(&app, "/api/targets/add", json!({"path": not_git})).await;
    assert_eq!(bad_dir.status(), 400);

    let added = post_json(&app, "/api/targets/add", json!({"path": beta})).await;
    assert_eq!(added.status(), 200);
    let added_json = json_body(added).await;
    assert_eq!(added_json["path"], beta);
    assert_eq!(added_json["name"], "beta");

    let hidden = post_json(
        &app,
        "/api/targets/visibility",
        json!({"target": alpha, "visible": false}),
    )
    .await;
    assert_eq!(hidden.status(), 200);
    let status = json_body(app.get("/status.json").await).await;
    assert_eq!(status["hiddenTargets"], json!([alpha]));

    let cleared = post_json(&app, "/api/targets/clear-hidden", json!({})).await;
    assert_eq!(cleared.status(), 200);
    let status = json_body(app.get("/status.json").await).await;
    assert!(status.get("hiddenTargets").is_none());

    store.stop();
}

#[tokio::test]
async fn targets_api_disables_mutations_for_explicit_cli_paths() {
    let tmp = tempdir().unwrap();
    let store =
        WorldStore::with_config_dir(Arc::new(Vec::new), false, None, tmp.path().join("cfg"));
    let app = Fixture::on(store.clone());

    assert_eq!(
        json_body(app.get("/api/targets").await).await["editable"],
        false
    );
    let denied = post_json(&app, "/api/targets/add", json!({"path": "/tmp"})).await;
    assert_eq!(denied.status(), 403);
    store.stop();
}
