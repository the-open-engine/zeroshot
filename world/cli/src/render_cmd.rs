//! `zeroshot-world render` subcommand execution: config merging, snapshot loading, and progress.
pub use crate::render_args::RenderArgs;
use serde_json::{Value, json};
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};
use zeroshot_world_core::{
    error::{Result, WorldError},
    host::find_chrome,
    server::render::{
        CloneOptions, ProgressEvent, ReleaseTarget, RenderCamera, RenderConfig, RenderFormat,
        RenderRequest, apply_subdir_scope, collect_git_tag_markers, discover_repos_in_dir,
        load_config_file, load_shots_file, merge_markers_file, parse_org_spec, parse_pose,
        parse_remote_spec, parse_size_preset, prepare_render_paths_with_status, run_render,
        validate_config, validate_hex_color,
    },
    world,
};

fn infer_format_from_out(out: Option<&Path>) -> Option<RenderFormat> {
    let ext = out?.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "mp4" => Some(RenderFormat::Mp4),
        "webm" => Some(RenderFormat::Webm),
        "gif" => Some(RenderFormat::Gif),
        "png" => Some(RenderFormat::Png),
        _ => None,
    }
}

fn apply_format_arg(args: &RenderArgs, cfg: &mut RenderConfig) {
    if let Some(fmt) = args.format {
        cfg.format = fmt.into();
    } else if let Some(inferred) = infer_format_from_out(args.out.as_deref()) {
        cfg.format = inferred;
    }
    if cfg.format == RenderFormat::Gif && args.fps.is_none() && args.config.is_none() {
        cfg.fps = 15;
    }
}

fn apply_video_args(args: &RenderArgs, cfg: &mut RenderConfig) -> Result<()> {
    if let Some(size) = &args.size {
        let (w, h, dpr) = parse_size_preset(size)?;
        cfg.width = w;
        cfg.height = h;
        cfg.dpr = dpr;
    }
    cfg.width = args.width.unwrap_or(cfg.width);
    cfg.height = args.height.unwrap_or(cfg.height);
    cfg.dpr = args.dpr.unwrap_or(cfg.dpr);
    cfg.fps = args.fps.unwrap_or(cfg.fps);
    cfg.duration_s = args.duration.unwrap_or(cfg.duration_s);
    cfg.bitrate = args.bitrate.or(cfg.bitrate);
    apply_format_arg(args, cfg);
    Ok(())
}

fn apply_time_args(args: &RenderArgs, cfg: &mut RenderConfig) {
    cfg.from = args.from.clone().or(cfg.from.take());
    cfg.to = args.to.clone().or(cfg.to.take());
    cfg.days = args.days.or(cfg.days);
    if let Some(rel) = &args.release {
        cfg.release = Some(if rel.is_empty() {
            ReleaseTarget::Enabled(true)
        } else {
            ReleaseTarget::Repo(rel.clone())
        });
    }
    if let Some(pace) = args.pace {
        cfg.pace = pace.into();
    }
    cfg.quiet_share = args.quiet_share.or(cfg.quiet_share);
    cfg.end_hold_s = args.end_hold.unwrap_or(cfg.end_hold_s);
    cfg.exposure_s = args.exposure.unwrap_or(cfg.exposure_s);
}

fn apply_camera_args(args: &RenderArgs, cfg: &mut RenderConfig) -> Result<()> {
    if let Some(cam) = args.camera {
        cfg.camera = cam.into();
    }
    if args.no_follow_action {
        cfg.follow_action = Some(false);
    }
    cfg.focus = args.focus.clone().or(cfg.focus.take());
    if let Some(raw_pose) = &args.pose {
        cfg.pose = Some(parse_pose(raw_pose)?);
        cfg.camera = args.camera.map(Into::into).unwrap_or(RenderCamera::Static);
    }
    if let Some(shots_path) = &args.shots {
        cfg.shots = Some(load_shots_file(shots_path)?);
        cfg.camera = args.camera.map(Into::into).unwrap_or(RenderCamera::Script);
    }
    Ok(())
}

fn apply_visual_args(args: &RenderArgs, cfg: &mut RenderConfig) {
    cfg.skin = args.skin.clone().or(cfg.skin.take());
    cfg.lighting = args
        .lighting
        .map(|l| l.as_str().to_owned())
        .or(cfg.lighting.take());
    cfg.labels = args
        .labels
        .map(|l| l.as_str().to_owned())
        .or(cfg.labels.take());
    cfg.village_layout = args.village_layout.clone().or(cfg.village_layout.take());
    if args.reduced_motion {
        cfg.reduced_motion = Some(true);
    }
    if args.no_dissolve {
        cfg.dissolve = Some(false);
    }
    if args.plan_json {
        cfg.plan_only = true;
    }
}

fn apply_hud_toggles(args: &RenderArgs, cfg: &mut RenderConfig) {
    if args.no_hud {
        cfg.hud.disable_all();
    }
    let set_false = |flag: bool, slot: &mut Option<bool>| {
        if flag {
            *slot = Some(false);
        }
    };
    if args.counters {
        cfg.hud.counters = Some(true);
    }
    set_false(args.no_date, &mut cfg.hud.date);
    set_false(args.no_floaters, &mut cfg.hud.floaters);
    set_false(args.no_locator, &mut cfg.hud.locator);
    set_false(args.no_place, &mut cfg.hud.place);
    set_false(args.no_opening_card, &mut cfg.hud.opening_card);
    set_false(args.no_closing_card, &mut cfg.hud.closing_card);
}

fn apply_hud_copy(args: &RenderArgs, cfg: &mut RenderConfig) -> Result<()> {
    cfg.hud.title = args.title.clone().or(cfg.hud.title.take());
    cfg.hud.subtitle = args.subtitle.clone().or(cfg.hud.subtitle.take());
    cfg.hud.end_title = args.end_title.clone().or(cfg.hud.end_title.take());
    cfg.hud.watermark = args.watermark.clone().or(cfg.hud.watermark.take());
    if let Some(accent) = &args.accent {
        cfg.hud.accent = Some(validate_hex_color(accent)?);
    }
    if let Some(at) = args.at {
        if !at.is_finite() || !(0.0..=1.0).contains(&at) {
            return Err(WorldError::InvalidInput(
                "--at must be a number between 0 and 1.".into(),
            ));
        }
        cfg.at = Some(at);
    }
    if args.thumbnail.is_some() {
        cfg.capture_thumbnail = true;
    }
    Ok(())
}

pub fn build_render_config(args: &RenderArgs) -> Result<RenderConfig> {
    let mut cfg = match &args.config {
        Some(path) => load_config_file(path)?,
        None => RenderConfig::default(),
    };
    apply_video_args(args, &mut cfg)?;
    apply_time_args(args, &mut cfg);
    apply_camera_args(args, &mut cfg)?;
    apply_visual_args(args, &mut cfg);
    apply_hud_toggles(args, &mut cfg);
    apply_hud_copy(args, &mut cfg)?;
    validate_config(&cfg)?;
    Ok(cfg)
}

fn slugify_name(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = clean.trim_matches('-');
    if trimmed.is_empty() {
        "zeroshot-world-render".into()
    } else {
        trimmed.chars().take(64).collect()
    }
}

fn default_stem(args: &RenderArgs) -> String {
    let cwd = std::env::current_dir().unwrap_or_default();
    let base = if let Some(first) = args.paths.first() {
        if let Some(org) = parse_org_spec(first, &cwd) {
            org.name
        } else if let Some(spec) = parse_remote_spec(first, &cwd) {
            spec.repo_name
        } else {
            let p = cwd.join(first);
            let canon = p.canonicalize().unwrap_or(p);
            canon
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("world")
                .to_owned()
        }
    } else if let Some(dir) = args.dirs.first() {
        dir.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace")
            .to_owned()
    } else if let Some(snap) = &args.snapshot {
        snap.file_stem()
            .and_then(|n| n.to_str())
            .unwrap_or("snapshot")
            .to_owned()
    } else {
        "zeroshot-world-render".into()
    };
    let stem = match &args.subdir {
        Some(sub) => {
            let leaf = sub.trim_matches('/').rsplit('/').next().unwrap_or(sub);
            format!("{base}-{leaf}")
        }
        None => base,
    };
    slugify_name(&stem)
}

fn resolve_out_path(args: &RenderArgs, cfg: &RenderConfig) -> Option<PathBuf> {
    if cfg.plan_only {
        return None;
    }
    if let Some(out) = &args.out {
        return Some(out.clone());
    }
    let stem = default_stem(args);
    let default_name = match cfg.format {
        RenderFormat::Mp4 => format!("{stem}.mp4"),
        RenderFormat::Webm => format!("{stem}.webm"),
        RenderFormat::Gif => format!("{stem}.gif"),
        RenderFormat::Png => format!("{stem}.png"),
        RenderFormat::Frames => format!("{stem}-frames"),
    };
    Some(PathBuf::from(default_name))
}

fn scan_paths(
    paths: &[String],
    unlisted: bool,
    focus: Option<usize>,
    git_only: bool,
) -> Result<Value> {
    let config = world::WorldConfig::new(zeroshot_world_cli::default_config_dir())
        .paths(std::sync::Arc::new({
            let paths = paths.to_vec();
            move || paths.clone()
        }))
        .unlisted(unlisted)
        .focus(focus);
    if git_only {
        let raw = world::snapshot_public_once(&config);
        let snap = world::WorldSnapshot::from_value(raw.clone())?;
        if snap.has_errors() {
            return Err(WorldError::InvalidInput(
                "One or more target repositories could not be read.".into(),
            ));
        }
        return Ok(raw);
    }
    let (snap, _) = world::snapshot_typed(
        &config
            .run_feeds(zeroshot_world_core::feeds::RunFeedSet::new(vec![
                std::sync::Arc::new(zeroshot_world_core::feeds::CliRunFeed::default()),
            ]))
            .factory_feeds(zeroshot_world_cli::factory_feeds_from_cli(&[])?),
        None,
    )?;
    if snap.has_errors() {
        return Err(WorldError::InvalidInput(
            "One or more target repositories could not be read.".into(),
        ));
    }
    Ok(snap.to_value())
}

struct SnapshotInputs {
    snapshot_path: Option<PathBuf>,
    markers_path: Option<PathBuf>,
    paths: Vec<String>,
    dirs: Vec<PathBuf>,
    subdir: Option<String>,
    include_tags: bool,
    git_only: bool,
    preserve_release: bool,
    clone_opts: CloneOptions,
}

fn collect_target_paths(paths: &[String], dirs: &[PathBuf]) -> Result<Vec<String>> {
    let mut combined = paths.to_vec();
    for dir in dirs {
        combined.extend(discover_repos_in_dir(dir)?);
    }
    Ok(combined)
}

fn emit_stage(msg: &str, progress_json: bool, quiet: bool) {
    if quiet {
        return;
    }
    if progress_json {
        let _ = writeln!(
            io::stderr(),
            "{}",
            json!({"phase": "prepare", "message": msg})
        );
    } else {
        let _ = writeln!(io::stderr(), "zeroshot-world render: {msg}");
    }
}

fn load_raw_snapshot(
    input: &SnapshotInputs,
    on_status: &(dyn Fn(&str) + Sync),
) -> Result<(
    Value,
    Option<zeroshot_world_core::server::render::PreparedPaths>,
)> {
    if let Some(path) = &input.snapshot_path {
        on_status(&format!("loading snapshot {}...", path.display()));
        let raw = std::fs::read_to_string(path).map_err(|err| {
            WorldError::InvalidInput(format!("Could not read snapshot {}: {err}", path.display()))
        })?;
        return Ok((serde_json::from_str(&raw)?, None));
    }
    let combined = collect_target_paths(&input.paths, &input.dirs)?;
    if combined.is_empty() {
        on_status("discovering workspace repositories...");
        let value = scan_paths(
            &zeroshot_world_cli::discover_paths(),
            true,
            None,
            input.git_only,
        )?;
        return Ok((value, None));
    }
    let prep = prepare_render_paths_with_status(&combined, &input.clone_opts, on_status)?;
    let n = prep.paths.len();
    on_status(&format!(
        "scanning git history ({n} {})...",
        if n == 1 { "repo" } else { "repos" }
    ));
    let focus = (n == 1).then_some(0);
    let value = scan_paths(&prep.paths, false, focus, input.git_only)?;
    Ok((value, Some(prep)))
}

fn sanitize_git_only(snapshot: Value, preserve_release: bool) -> Result<Value> {
    let mut typed = world::WorldSnapshot::from_value(snapshot)?;
    let releases: Vec<_> = if preserve_release {
        typed
            .factories
            .iter()
            .map(|f| f.settlement.as_ref().and_then(|s| s.release_replay.clone()))
            .collect()
    } else {
        Vec::new()
    };
    let factory_names: std::collections::BTreeMap<String, String> = typed
        .factories
        .iter()
        .filter_map(|f| Some((f.repo_root.as_ref()?.clone(), f.factory.clone())))
        .collect();
    let git_tag_markers: Vec<_> = typed
        .markers
        .take()
        .unwrap_or_default()
        .into_iter()
        .filter(|m| m.source == "git-tags")
        .map(|mut m| {
            if let Some(name) = factory_names.get(&m.repo) {
                m.repo = name.clone();
            }
            if let Some(name) = factory_names.get(&m.repo_id) {
                m.repo_id = name.clone();
            }
            m
        })
        .collect();
    typed.sanitize_public();
    if !git_tag_markers.is_empty() {
        typed.markers = Some(git_tag_markers);
    }
    if preserve_release {
        for (factory, release) in typed.factories.iter_mut().zip(releases) {
            if let Some(settlement) = factory.settlement.as_deref_mut() {
                settlement.release_replay = release;
            }
        }
    }
    Ok(typed.to_value())
}

/// The snapshot, and the temporary clones it was scanned from. A dependency layout reads those checkouts while the
/// render runs, so the caller keeps them until it ends.
fn load_snapshot(
    input: &SnapshotInputs,
    on_status: &(dyn Fn(&str) + Sync),
) -> Result<(
    Value,
    Option<Value>,
    Option<zeroshot_world_core::server::render::PreparedPaths>,
)> {
    let (mut snapshot, prepared) = load_raw_snapshot(input, on_status)?;
    // Apply --subdir, tags, and markers on the raw snapshot before public sanitization strips repoRoot.
    if let Some(subdir) = &input.subdir {
        on_status(&format!("scoping history to {subdir}..."));
        apply_subdir_scope(&mut snapshot, subdir)?;
    }
    if input.include_tags && input.snapshot_path.is_none() {
        collect_git_tag_markers(&mut snapshot);
    }
    let village = (input.git_only && input.subdir.is_none()).then(|| snapshot.clone());
    if input.git_only && input.snapshot_path.is_none() {
        snapshot = sanitize_git_only(snapshot, input.preserve_release)?;
    }
    if let Some(markers) = &input.markers_path {
        merge_markers_file(markers, &mut snapshot)?;
    }
    Ok((snapshot, village, prepared))
}

fn make_progress_printer(progress_json: bool, quiet: bool) -> impl Fn(ProgressEvent) + Send + Sync {
    move |ev: ProgressEvent| {
        if quiet {
            return;
        }
        if progress_json {
            let _ = writeln!(
                io::stderr(),
                "{}",
                serde_json::to_string(&ev).unwrap_or_default()
            );
            return;
        }
        let pct = (ev.frame * 100).checked_div(ev.total_frames).unwrap_or(0);
        let _ = write!(
            io::stderr(),
            "\rzeroshot-world render: {} {}/{} ({pct}%)",
            ev.phase,
            ev.frame,
            ev.total_frames
        );
        let _ = io::stderr().flush();
    }
}

/// Validate the config and find Chrome before any clone or history scan, so a bad setup fails in
/// milliseconds rather than after minutes of cloning.
fn preflight(args: &RenderArgs) -> Result<(RenderConfig, PathBuf)> {
    let cfg = build_render_config(args)?;
    let chrome = find_chrome(args.chrome.as_deref())?;
    Ok((cfg, chrome))
}

pub async fn run(args: RenderArgs) -> Result<ExitCode> {
    let (cfg, chrome) = preflight(&args)?;
    let out_path = resolve_out_path(&args, &cfg);
    let git_only = cfg.camera == RenderCamera::Reveal || cfg.hud.summary == Some(true);
    let inputs = SnapshotInputs {
        snapshot_path: args.snapshot.clone(),
        markers_path: args.markers.clone(),
        paths: args.paths.clone(),
        dirs: args.dirs.clone(),
        subdir: args.subdir.clone(),
        include_tags: !args.no_tags,
        git_only,
        preserve_release: cfg.release.is_some(),
        clone_opts: CloneOptions {
            branch: args.branch.clone(),
            depth: args.clone_depth,
            max_repos: args.max_repos,
        },
    };
    let progress_json = args.progress_json;
    let quiet = args.quiet;
    let (snapshot, village_snapshot, _clones) = tokio::task::spawn_blocking(move || {
        load_snapshot(&inputs, &|msg| emit_stage(msg, progress_json, quiet))
    })
    .await
    .map_err(|err| WorldError::External(err.to_string()))??;
    emit_stage("starting renderer...", progress_json, quiet);

    let outcome = run_render(
        RenderRequest {
            skin_dir: Some(zeroshot_world_cli::default_config_dir().join("skins")),
            snapshot,
            village_snapshot,
            config: cfg.clone(),
            out_path,
            thumbnail_path: args.thumbnail.clone(),
            logo_path: args.logo.clone(),
            chrome_bin: Some(chrome),
            timeout_secs: args.timeout,
        },
        make_progress_printer(args.progress_json, args.quiet),
    )
    .await?;

    if !args.quiet && !args.progress_json {
        let _ = writeln!(io::stderr());
    }
    if cfg.plan_only {
        println!(
            "{}",
            serde_json::to_string_pretty(&outcome.plan.unwrap_or_else(|| json!({})))?
        );
    } else if args.progress_json {
        println!(
            "{}",
            json!({
                "out": outcome.out_path,
                "format": cfg.format,
                "ext": outcome.ext,
                "frames": outcome.frames_written,
            })
        );
    } else if let Some(path) = outcome.out_path {
        println!("{}", path.display());
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_git_only_strips_agents_keeps_git_tags_and_preserves_release_when_requested() {
        let raw = json!({
            "schemaVersion": 1,
            "at": "2026-12-16T00:00:00Z",
            "expeditions": [{"run": "r1"}],
            "externalAgents": [{"id": "a1", "state": "working"}],
            "markers": [
                {
                    "id": "git-tag:org/demo:v1.1.0",
                    "kind": "release",
                    "repo": "/tmp/demo",
                    "repoId": "org/demo",
                    "at": "2026-12-15T00:00:00Z",
                    "label": "v1.1.0",
                    "severity": "ok",
                    "source": "git-tags"
                },
                {
                    "id": "private:1",
                    "kind": "note",
                    "repo": "/tmp/demo",
                    "at": "2026-12-15T01:00:00Z",
                    "label": "internal incident",
                    "source": "local"
                }
            ],
            "factories": [{
                "factory": "demo",
                "repoId": "org/demo",
                "repoRoot": "/tmp/demo",
                "kind": "repo",
                "settlement": {
                    "head": "deadbeef",
                    "totalCommits": 10,
                    "totalLoc": 5000,
                    "releaseReplay": {
                        "previousTag": "v1.0.0",
                        "latestTag": "v1.1.0",
                        "commits": []
                    }
                }
            }]
        });

        let stripped = sanitize_git_only(raw.clone(), false).unwrap();
        assert_eq!(stripped["externalAgents"], json!([]));
        assert_eq!(stripped["expeditions"], json!([]));
        assert!(stripped["factories"][0].get("repoRoot").is_none());
        assert!(
            stripped["factories"][0]["settlement"]
                .get("releaseReplay")
                .is_none()
        );
        let markers = stripped["markers"]
            .as_array()
            .expect("git-tag markers preserved");
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0]["label"], "v1.1.0");
        assert_eq!(markers[0]["repo"], "demo");
        assert_eq!(markers[0]["repoId"], "org/demo");

        let with_release = sanitize_git_only(raw, true).unwrap();
        assert_eq!(with_release["externalAgents"], json!([]));
        assert!(with_release["factories"][0].get("repoRoot").is_none());
        assert_eq!(
            with_release["factories"][0]["settlement"]["releaseReplay"]["latestTag"],
            "v1.1.0"
        );
        assert_eq!(with_release["markers"].as_array().unwrap().len(), 1);
    }
}
