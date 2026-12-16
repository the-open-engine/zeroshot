//! Headless CLI render orchestration: ephemeral server + managed headless Chrome + clean teardown.
pub mod config;
pub mod remote;
mod server;
pub mod subdir;
pub mod tags;
#[cfg(test)]
mod tests;

use crate::{
    error::{Result, WorldError},
    host,
};
use axum::body::Bytes;
pub use config::{
    CameraPose, ReleaseTarget, RenderCamera, RenderConfig, RenderFormat, RenderHudConfig,
    RenderPace, ShotEase, ShotKeyframe, load_config_file, load_shots_file, parse_pose,
    parse_size_preset, resolve_custom_skin_path, validate_config, validate_hex_color,
};
pub use remote::{
    CloneOptions, OrgSpec, PreparedPaths, RemoteSpec, discover_repos_in_dir, fetch_org_repos,
    parse_org_spec, parse_remote_spec, prepare_render_paths, prepare_render_paths_with_status,
};
use serde_json::Value;
pub use server::ProgressEvent;
use server::{ServerStart, sanitize_snapshot_for_render, start_render_server};
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::Child,
    sync::Arc,
    time::Duration,
};
pub use subdir::{apply_subdir_scope, normalize_subdir};
pub use tags::{collect_git_tag_markers, merge_markers_file};
use tokio::sync::oneshot;

pub struct RenderRequest {
    pub skin_dir: Option<PathBuf>,
    pub snapshot: Value,
    /// Optional unsanitized local snapshot used strictly server-side for `/api/village`
    /// when `snapshot` has already been sanitized for public display.
    pub village_snapshot: Option<Value>,
    pub config: RenderConfig,
    pub out_path: Option<PathBuf>,
    pub thumbnail_path: Option<PathBuf>,
    pub logo_path: Option<PathBuf>,
    pub chrome_bin: Option<PathBuf>,
    pub timeout_secs: u64,
}

#[derive(Debug, Clone)]
pub struct RenderOutcome {
    pub out_path: Option<PathBuf>,
    pub ext: Option<String>,
    pub frames_written: usize,
    pub plan: Option<Value>,
}

fn load_custom_skin(config: &mut RenderConfig) -> Result<Option<Bytes>> {
    let Some(skin) = config.skin.clone() else {
        return Ok(None);
    };
    let Some(path) = resolve_custom_skin_path(&skin) else {
        return Ok(None);
    };
    if !path.is_file() {
        return Err(WorldError::InvalidInput(format!(
            "Custom skin file not found: {}",
            path.display()
        )));
    }
    let bytes = std::fs::read(&path)?;
    config.skin_url = Some("/api/render/skin.js".into());
    Ok(Some(Bytes::from(bytes)))
}

fn chrome_args(chrome: &Path, profile: &Path, url: &str, cfg: &RenderConfig) -> Vec<String> {
    let mut args = vec![
        chrome.to_string_lossy().into_owned(),
        "--headless=new".into(),
        format!("--user-data-dir={}", profile.display()),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        format!("--window-size={},{}", cfg.width, cfg.height),
        "--disable-background-timer-throttling".into(),
        "--disable-renderer-backgrounding".into(),
        "--disable-backgrounding-occluded-windows".into(),
        "--autoplay-policy=no-user-gesture-required".into(),
    ];
    if cfg!(target_os = "macos") {
        args.push("--use-mock-keychain".into());
    }
    if cfg!(target_os = "linux") {
        args.extend([
            "--no-sandbox".into(),
            "--disable-gpu".into(),
            "--disable-dev-shm-usage".into(),
        ]);
    }
    args.push(url.into());
    args
}

fn drain_stderr(child: &mut Child) -> std::thread::JoinHandle<String> {
    let stderr = child.stderr.take();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stderr {
            let _ = s.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    })
}

fn stderr_tail(text: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let start = lines.len().saturating_sub(8);
    lines[start..].join("\n")
}

enum RenderFailure {
    App(String),
    Browser(String),
}

async fn wait_render_result(
    done_rx: oneshot::Receiver<std::result::Result<(), String>>,
    child: &mut Child,
    timeout: Duration,
) -> std::result::Result<(), RenderFailure> {
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    let mut poll = tokio::time::interval(Duration::from_millis(200));
    tokio::pin!(done_rx);
    loop {
        tokio::select! {
            res = &mut done_rx => {
                return match res {
                    Ok(Ok(())) => Ok(()),
                    Ok(Err(msg)) => Err(RenderFailure::App(msg)),
                    Err(_) => Err(RenderFailure::Browser("Render server shut down before completion.".into())),
                };
            }
            _ = &mut deadline => {
                return Err(RenderFailure::Browser(format!("Render timed out after {} seconds.", timeout.as_secs())));
            }
            _ = tokio::signal::ctrl_c() => {
                return Err(RenderFailure::App("Render cancelled.".into()));
            }
            _ = poll.tick() => {
                if let Ok(Some(status)) = child.try_wait() {
                    return Err(RenderFailure::Browser(format!("Headless Chrome exited unexpectedly ({status}).")));
                }
            }
        }
    }
}

fn format_render_error(err: RenderFailure, err_log: &str) -> WorldError {
    match err {
        RenderFailure::App(message) => WorldError::InvalidInput(message),
        RenderFailure::Browser(message) => {
            let tail = stderr_tail(err_log);
            let full = if tail.is_empty() {
                message
            } else {
                format!("{message}\nChrome stderr:\n{tail}")
            };
            WorldError::External(full)
        }
    }
}

fn logo_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("svg") => "image/svg+xml",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        _ => "image/png",
    }
}

fn load_custom_logo(
    logo_path: Option<&Path>,
    config: &mut RenderConfig,
) -> Result<Option<(Bytes, &'static str)>> {
    let Some(path) = logo_path else {
        return Ok(None);
    };
    if !path.is_file() {
        return Err(WorldError::InvalidInput(format!(
            "Logo image not found: {}",
            path.display()
        )));
    }
    let bytes = std::fs::read(path)?;
    config.hud.logo_url = Some("/api/render/logo".into());
    Ok(Some((Bytes::from(bytes), logo_mime(path))))
}

fn has_village_source(data: &Value) -> bool {
    data["factories"].as_array().is_some_and(|factories| {
        factories.iter().any(|entry| {
            let root = crate::repo::checkouts::working_root(entry)
                .or_else(|| entry["repoRoot"].as_str())
                .is_some_and(|r| !r.is_empty());
            let head = entry["settlement"]["head"]
                .as_str()
                .is_some_and(|h| !h.is_empty() && h != "public");
            root && head
        })
    })
}

fn build_server_start(
    req: &mut RenderRequest,
    on_progress: Arc<dyn Fn(ProgressEvent) + Send + Sync>,
) -> Result<(PathBuf, ServerStart)> {
    validate_config(&req.config)?;
    let chrome = host::find_chrome(req.chrome_bin.as_deref())?;
    let skin_js = load_custom_skin(&mut req.config)?;
    let logo_asset = load_custom_logo(req.logo_path.as_deref(), &mut req.config)?;
    if req.thumbnail_path.is_some() {
        req.config.capture_thumbnail = true;
    }
    let raw = std::mem::take(&mut req.snapshot);
    let village_snapshot = req
        .village_snapshot
        .take()
        .filter(has_village_source)
        .or_else(|| has_village_source(&raw).then(|| raw.clone()));
    let snapshot = sanitize_snapshot_for_render(raw, village_snapshot.is_some())?;
    Ok((
        chrome,
        ServerStart {
            skin_dir: req.skin_dir.clone(),
            snapshot,
            config: req.config.clone(),
            skin_js,
            logo_asset,
            out_path: req.out_path.clone(),
            thumbnail_path: req.thumbnail_path.clone(),
            on_progress,
            village_snapshot,
        },
    ))
}

/// Run a headless render job end-to-end and guarantee Chrome + temp profile teardown.
pub async fn run_render(
    mut req: RenderRequest,
    on_progress: impl Fn(ProgressEvent) + Send + Sync + 'static,
) -> Result<RenderOutcome> {
    let (chrome, start) = build_server_start(&mut req, Arc::new(on_progress))?;
    let handle = start_render_server(start).await?;

    let profile = tempfile::Builder::new().prefix("zsw-render-").tempdir()?;
    let cmd = chrome_args(&chrome, profile.path(), &handle.url, &req.config);
    let mut child = host::spawn_headless_browser(&cmd).map_err(|err| {
        WorldError::External(format!("Could not launch {}: {err}", chrome.display()))
    })?;
    let stderr_join = drain_stderr(&mut child);

    let timeout = Duration::from_secs(req.timeout_secs.max(10));
    let outcome = wait_render_result(handle.done_rx, &mut child, timeout).await;

    host::terminate_process_group(&mut child, Duration::from_secs(2));
    let err_log = stderr_join.join().unwrap_or_default();
    let data = handle.shutdown.result_data();
    handle.shutdown.shutdown().await;
    drop(profile);

    outcome.map_err(|msg| format_render_error(msg, &err_log))?;
    Ok(RenderOutcome {
        out_path: req.out_path,
        ext: data.output_ext,
        frames_written: data.frames_written,
        plan: data.plan,
    })
}
