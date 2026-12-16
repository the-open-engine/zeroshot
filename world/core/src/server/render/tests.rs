//! Offline unit tests for render config parsing, remote specs, markers, and the loopback server.
use super::{
    config::{
        RenderCamera, RenderConfig, RenderFormat, parse_pose, parse_size_preset, validate_config,
        validate_hex_color,
    },
    remote::{discover_repos_in_dir, extract_org_repos, parse_org_spec, parse_remote_spec},
    server::{ServerStart, sanitize_snapshot_for_render, start_render_server},
    subdir::{apply_subdir_scope, normalize_subdir},
    tags::{collect_git_tag_markers, merge_markers_file},
};
use crate::host::{self, Host};
use axum::body::Bytes;
use serde_json::json;
use std::sync::Arc;
use tempfile::tempdir;

#[test]
fn size_presets_and_dimensions_parse_and_validate() {
    assert_eq!(parse_size_preset("1080p").unwrap(), (1920, 1080, 1));
    assert_eq!(parse_size_preset("4k").unwrap(), (1920, 1080, 2));
    assert_eq!(parse_size_preset("square").unwrap(), (1080, 1080, 1));
    assert_eq!(parse_size_preset("1:1").unwrap(), (1080, 1080, 1));
    assert_eq!(parse_size_preset("vertical").unwrap(), (1080, 1920, 1));
    assert_eq!(parse_size_preset("9:16").unwrap(), (1080, 1920, 1));
    assert_eq!(parse_size_preset("1600x900").unwrap(), (1600, 900, 1));
    assert!(parse_size_preset("1601x900").is_err());
    assert!(parse_size_preset("0x0").is_err());
    assert!(parse_size_preset("tiny").is_err());
}

#[test]
fn pose_and_config_validation_reject_bad_inputs() {
    let pose = parse_pose("-12.5, 40, 1.75").unwrap();
    assert_eq!((pose.x, pose.y, pose.scale), (-12.5, 40.0, 1.75));
    assert!(parse_pose("1,2,0").is_err());
    assert!(parse_pose("1,2").is_err());

    let mut cfg = RenderConfig::default();
    assert!(validate_config(&cfg).is_ok());
    cfg.camera = RenderCamera::Script;
    assert!(validate_config(&cfg).is_err());
    cfg.camera = RenderCamera::Auto;
    cfg.fps = 0;
    assert!(validate_config(&cfg).is_err());
}

#[test]
fn remote_spec_detects_urls_and_github_shorthand_without_shadowing_local_dirs() {
    let dir = tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("local/repo")).unwrap();

    assert!(parse_remote_spec("local/repo", dir.path()).is_none());
    assert!(parse_remote_spec("./owner/repo", dir.path()).is_none());
    assert!(parse_remote_spec("/abs/path", dir.path()).is_none());

    let gh = parse_remote_spec("the-open-engine/zeroshot", dir.path()).unwrap();
    assert_eq!(gh.url, "https://github.com/the-open-engine/zeroshot.git");
    assert_eq!(gh.repo_name, "zeroshot");
    assert_eq!(gh.branch, None);

    let tree = parse_remote_spec(
        "https://github.com/the-open-engine/zeroshot/tree/release-v2",
        dir.path(),
    )
    .unwrap();
    assert_eq!(tree.url, "https://github.com/the-open-engine/zeroshot");
    assert_eq!(tree.repo_name, "zeroshot");
    assert_eq!(tree.branch.as_deref(), Some("release-v2"));

    let host = parse_remote_spec("gitlab.com/org/project", dir.path()).unwrap();
    assert_eq!(host.url, "https://gitlab.com/org/project");
    assert_eq!(host.repo_name, "project");

    let ssh = parse_remote_spec("git@github.com:org/tool.git", dir.path()).unwrap();
    assert_eq!(ssh.repo_name, "tool");
}

#[test]
fn merge_markers_file_supports_json_array_and_jsonl_and_resolves_repo_name() {
    let dir = tempdir().unwrap();
    let arr_path = dir.path().join("markers.json");
    std::fs::write(
        &arr_path,
        r#"[{"id":"d1","kind":"deploy","repo":"app","at":"2026-01-02T00:00:00Z","label":"v1"}]"#,
    )
    .unwrap();
    let jsonl_path = dir.path().join("markers.jsonl");
    std::fs::write(
        &jsonl_path,
        "{\"id\":\"d2\",\"kind\":\"deploy\",\"repo\":\"app\",\"at\":\"2026-01-03T00:00:00Z\"}\n",
    )
    .unwrap();

    let mut snap = json!({
        "factories": [{ "factory": "app", "repoId": "github.com/org/app", "repoRoot": "/repos/app" }]
    });
    assert_eq!(merge_markers_file(&arr_path, &mut snap).unwrap(), 1);
    assert_eq!(merge_markers_file(&jsonl_path, &mut snap).unwrap(), 1);
    let markers = snap["markers"].as_array().unwrap();
    assert_eq!(markers.len(), 2);
    assert_eq!(markers[0]["repo"], "/repos/app");
    assert_eq!(markers[0]["repoId"], "github.com/org/app");
}

#[tokio::test]
async fn render_server_enforces_token_and_writes_frames_and_plan() {
    let dir = tempdir().unwrap();
    let frames_dir = dir.path().join("out-frames");
    let thumb_path = dir.path().join("thumb.png");
    let snapshot =
        sanitize_snapshot_for_render(json!({ "schemaVersion": 1, "factories": [] }), false)
            .unwrap();
    let cfg = RenderConfig {
        format: RenderFormat::Frames,
        ..RenderConfig::default()
    };
    let handle = start_render_server(ServerStart {
        skin_dir: None,
        snapshot,
        config: cfg,
        skin_js: Some(Bytes::from_static(b"export default { id: 'custom' };")),
        logo_asset: Some((Bytes::from_static(b"LOGOPNG"), "image/png")),
        out_path: Some(frames_dir.clone()),
        thumbnail_path: Some(thumb_path.clone()),
        on_progress: Arc::new(|_| {}),
        village_snapshot: None,
    })
    .await
    .unwrap();

    let (base, token) = handle.url.split_once("/?render=").unwrap();
    let client = reqwest_free_post_get(base, token, &frames_dir).await;
    assert!(client.is_ok(), "{client:?}");
    let done = handle.done_rx.await.unwrap();
    assert!(done.is_ok());
    let data = handle.shutdown.result_data();
    assert_eq!(data.frames_written, 1);
    assert_eq!(data.plan.unwrap()["frames"], 1);
    assert_eq!(
        std::fs::read(frames_dir.join("frame-000001.png")).unwrap(),
        b"PNGDATA"
    );
    assert_eq!(std::fs::read(&thumb_path).unwrap(), b"THUMBPNG");
    handle.shutdown.shutdown().await;
}

/// `@org` renders an account's best-known repositories, not its most recently pushed ones
/// (the API returns them in pushed order).
#[test]
fn org_repos_rank_by_stars_and_skip_forks_and_archives() {
    let repo = |name: &str, stars: u64, fork: bool, archived: bool| {
        json!({"name": name, "clone_url": format!("https://github.com/acme/{name}.git"),
               "stargazers_count": stars, "fork": fork, "archived": archived})
    };
    let pushed_order = json!([
        repo("fresh-demo", 3, false, false),
        repo("famous-fork", 90_000, true, false),
        repo("old-archive", 80_000, false, true),
        repo("flagship", 50_000, false, false),
        repo("tool", 900, false, false),
    ]);
    let names = |payload: &serde_json::Value| -> Vec<String> {
        extract_org_repos(payload, 2)
            .into_iter()
            .map(|r| r.repo_name)
            .collect()
    };
    assert_eq!(names(&pushed_order), ["flagship", "tool"]);
    assert_eq!(names(&json!({"items": pushed_order})), ["flagship", "tool"]);
}

#[test]
fn org_spec_dir_discovery_and_hex_color_validate_cleanly() {
    let dir = tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("alpha/.git")).unwrap();
    std::fs::create_dir_all(dir.path().join("beta/.git")).unwrap();
    std::fs::create_dir_all(dir.path().join(".hidden/.git")).unwrap();
    std::fs::create_dir_all(dir.path().join("not-a-repo")).unwrap();

    let repos = discover_repos_in_dir(dir.path()).unwrap();
    assert_eq!(repos.len(), 2);
    assert!(repos[0].ends_with("alpha"));
    assert!(repos[1].ends_with("beta"));

    assert_eq!(
        parse_org_spec("@the-open-engine", dir.path()).as_deref(),
        Some("the-open-engine")
    );
    assert_eq!(
        parse_org_spec("github.com/vercel", dir.path()).as_deref(),
        Some("vercel")
    );
    assert_eq!(
        parse_org_spec("https://github.com/vercel/", dir.path()).as_deref(),
        Some("vercel")
    );
    assert!(parse_org_spec("vercel/next.js", dir.path()).is_none());

    assert_eq!(validate_hex_color("#ff5500").unwrap(), "#ff5500");
    assert_eq!(validate_hex_color("f50").unwrap(), "#f50");
    assert!(validate_hex_color("orange").is_err());
    assert!(normalize_subdir("../escape").is_err());
}

#[test]
fn subdir_scope_and_git_tag_markers_read_real_git_repo() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let git = |args: &[&str]| {
        let mut cmd = host::run_strings(&["git", "-C", &root.to_string_lossy()]);
        cmd.extend(args.iter().map(|s| (*s).to_owned()));
        let res = host::default_host().run(&cmd, None, 15, None);
        assert_eq!(res.code, 0, "git {args:?} failed: {}", res.err);
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Tester"]);
    std::fs::create_dir_all(root.join("packages/core/src")).unwrap();
    std::fs::create_dir_all(root.join("packages/web")).unwrap();
    std::fs::write(root.join("packages/core/src/lib.rs"), "pub fn a() {}\n").unwrap();
    std::fs::write(root.join("packages/web/index.ts"), "export const x = 1;\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "initial"]);
    git(&["tag", "-a", "v0.1.0", "-m", "first"]);
    std::fs::write(
        root.join("packages/core/src/lib.rs"),
        "pub fn a() {}\npub fn b() {}\n",
    )
    .unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "second"]);
    git(&["tag", "-a", "v0.2.0", "-m", "second"]);

    let mut snap = json!({
        "factories": [{
            "factory": "mono",
            "repoId": "local/mono",
            "repoRoot": root.to_string_lossy(),
        }]
    });
    apply_subdir_scope(&mut snap, "packages/core").unwrap();
    assert_eq!(snap["factories"][0]["factory"], "mono/packages/core");
    assert_eq!(snap["factories"][0]["settlement"]["totalCommits"], 2);
    assert_eq!(snap["factories"][0]["folders"][0]["name"], "src");

    assert_eq!(collect_git_tag_markers(&mut snap), 2);
    assert_eq!(collect_git_tag_markers(&mut snap), 0);
    let labels: Vec<&str> = snap["markers"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["label"].as_str())
        .collect();
    assert_eq!(labels, vec!["v0.1.0", "v0.2.0"]);
}

async fn reqwest_free_post_get(
    base: &str,
    token: &str,
    _dir: &std::path::Path,
) -> std::io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;
    let addr = base.trim_start_matches("http://");

    async fn send(addr: &str, req: &[u8]) -> std::io::Result<String> {
        let mut s = TcpStream::connect(addr).await?;
        s.write_all(req).await?;
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).await?;
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    let local = send(
        addr,
        b"GET /status.json HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await?;
    assert!(local.starts_with("HTTP/1.1 200"));
    let rejected = send(
        addr,
        b"GET /status.json HTTP/1.1\r\nHost: example.invalid\r\nConnection: close\r\n\r\n",
    )
    .await?;
    assert!(rejected.starts_with("HTTP/1.1 403"));

    let unauth = send(
        addr,
        b"GET /api/render/job HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await?;
    assert!(unauth.starts_with("HTTP/1.1 403"));

    let job = send(addr, format!("GET /api/render/job?token={token} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").as_bytes()).await?;
    assert!(job.starts_with("HTTP/1.1 200"));

    let skin = send(
        addr,
        b"GET /api/render/skin.js HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await?;
    assert!(skin.starts_with("HTTP/1.1 200") && skin.contains("custom"));

    let logo = send(
        addr,
        b"GET /api/render/logo HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await?;
    assert!(logo.starts_with("HTTP/1.1 200") && logo.contains("LOGOPNG"));

    let thumb = send(addr, format!("POST /api/render/thumbnail?token={token} HTTP/1.1\r\nHost: localhost\r\nContent-Type: image/png\r\nContent-Length: 8\r\nConnection: close\r\n\r\nTHUMBPNG").as_bytes()).await?;
    assert!(thumb.starts_with("HTTP/1.1 200"));

    let plan_body = r#"{"frames":1}"#;
    let plan = send(addr, format!("POST /api/render/plan?token={token} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{plan_body}", plan_body.len()).as_bytes()).await?;
    assert!(plan.starts_with("HTTP/1.1 200"));

    let frame = send(addr, format!("POST /api/render/frame/0?token={token} HTTP/1.1\r\nHost: localhost\r\nContent-Type: image/png\r\nContent-Length: 7\r\nConnection: close\r\n\r\nPNGDATA").as_bytes()).await?;
    assert!(frame.starts_with("HTTP/1.1 200"));

    let complete = send(addr, format!("POST /api/render/complete?token={token} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}").as_bytes()).await?;
    assert!(complete.starts_with("HTTP/1.1 200"));
    Ok(())
}

/// A render laid out by dependencies once served no `/api/village`, so its page quietly filmed folders instead.
#[tokio::test]
async fn dependency_layout_render_serves_the_villages_of_its_snapshot() {
    let repo = tempdir().unwrap();
    let git = |args: &[&str]| {
        let mut cmd = host::run_strings(&[
            "git",
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
        ]);
        cmd.extend(host::run_strings(args));
        let res = host::default_host().run(&cmd, Some(repo.path()), 15, None);
        assert!(res.ok(), "{}", res.err);
        res.out
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::create_dir(repo.path().join("src")).unwrap();
    std::fs::write(repo.path().join("src/main.rs"), "fn main() {}\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "init"]);
    let head = git(&["rev-parse", "HEAD"]).trim().to_owned();
    let root = repo.path().to_string_lossy().into_owned();
    let snapshot = json!({"schemaVersion":1,"factories": [{"factory": "app", "repoRoot": root, "settlement": {"head": head}}]});
    let start = |village_snapshot: Option<serde_json::Value>| ServerStart {
        skin_dir: None,
        snapshot: sanitize_snapshot_for_render(snapshot.clone(), village_snapshot.is_some())
            .unwrap(),
        config: RenderConfig::default(),
        skin_js: None,
        logo_asset: None,
        out_path: None,
        thumbnail_path: None,
        on_progress: Arc::new(|_| {}),
        village_snapshot,
    };
    let get = |url: String| async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let addr = url
            .trim_start_matches("http://")
            .split('/')
            .next()
            .unwrap()
            .to_owned();
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let req = "GET /api/village?repo=app&grouping=folders HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
        s.write_all(req.as_bytes()).await.unwrap();
        let mut buf = String::new();
        s.read_to_string(&mut buf).await.unwrap();
        buf
    };
    let on = start_render_server(start(Some(snapshot.clone())))
        .await
        .unwrap();
    let page = get(on.url.clone()).await;
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    // An unknown repository answers 404, so a village page (loading at first) proves the snapshot resolved it.
    assert!(page.contains("\"grouping\":\"folders\""), "{page}");
    on.shutdown.shutdown().await;
    let off = start_render_server(start(None)).await.unwrap();
    assert!(get(off.url.clone()).await.starts_with("HTTP/1.1 404"));
    off.shutdown.shutdown().await;
}

#[test]
fn render_rejects_unversioned_and_unsupported_snapshots() {
    assert!(sanitize_snapshot_for_render(json!({"factories": []}), false).is_err());
    for version in [json!(null), json!(0), json!(2), json!("1")] {
        assert!(
            sanitize_snapshot_for_render(json!({"schemaVersion":version,"factories":[]}), false)
                .is_err()
        );
    }
}
