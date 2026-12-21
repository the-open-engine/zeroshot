//! Git-only MP4 exports for the embedded CLI. No discovery, remote cloning or agent history.
use std::{
    fs,
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
};
use zeroshot_world_core::{
    error::{Result, WorldError},
    host, repo,
    server::render::{
        RenderCamera, RenderConfig, RenderHudConfig, RenderRequest, parse_size_preset, run_render,
        validate_config,
    },
    world,
};

pub struct Clip {
    pub paths: Vec<PathBuf>,
    pub out: PathBuf,
    pub size: String,
    pub skin: String,
    pub duration: u32,
    pub fps: u32,
    pub title: Option<String>,
    pub watermark: Option<String>,
    pub chrome: Option<PathBuf>,
}

struct History {
    snapshot: serde_json::Value,
    village_snapshot: serde_json::Value,
    versions: Vec<repo::settlement::ReplayVersion>,
}

fn git_history(paths: &[PathBuf]) -> Result<History> {
    let mut roots = Vec::new();
    for path in paths {
        let root = repo::repo_root(path).ok_or_else(|| {
            WorldError::InvalidInput(format!(
                "No Git repository at {}. Pass a local checkout.",
                path.display()
            ))
        })?;
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    if roots.is_empty() {
        return Err(WorldError::InvalidInput(
            "Pass a local Git checkout.".into(),
        ));
    }
    let count = roots.len();
    let focus = (count == 1).then_some(0);
    let single = (count == 1).then(|| roots[0].clone());
    let raw = world::snapshot_public_once(
        &world::WorldConfig::new(crate::default_config_dir())
            .paths(std::sync::Arc::new(move || roots.clone()))
            .focus(focus),
    );
    let snapshot = world::WorldSnapshot::from_value(raw.clone())?;
    if snapshot.has_errors() || snapshot.factories.len() != count {
        return Err(WorldError::InvalidInput(
            "Could not read all selected repositories.".into(),
        ));
    }
    for entry in &snapshot.factories {
        if entry
            .settlement
            .as_ref()
            .and_then(|s| s.total_commits)
            .unwrap_or(0)
            == 0
        {
            return Err(WorldError::InvalidInput(format!(
                "No commits to replay in {}.",
                entry.factory
            )));
        }
    }
    // Use the exact scanned revision before the public sanitizer strips commit IDs.
    let versions = single
        .and_then(|root| {
            let head = snapshot
                .factories
                .first()?
                .settlement
                .as_ref()?
                .head
                .as_deref()?;
            repo::settlement::replay_versions(&root, head)
        })
        .unwrap_or_default();
    Ok(History {
        snapshot: snapshot.into_public().to_value(),
        village_snapshot: raw,
        versions,
    })
}

fn check_destination(out: &Path) -> Result<()> {
    if !out
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
    {
        return Err(WorldError::InvalidInput(
            "Choose a file ending in .mp4 with --out.".into(),
        ));
    }
    match fs::symlink_metadata(out) {
        Ok(_) => Err(WorldError::Conflict(format!(
            "{} already exists. Choose a new file with --out.",
            out.display()
        ))),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}

/// Render privately alongside the destination and publish only a complete, new file.
pub async fn render(clip: Clip) -> Result<PathBuf> {
    check_destination(&clip.out)?;
    if clip.duration == 1 && clip.fps == 1 {
        return Err(WorldError::InvalidInput(
            "A replay needs at least two frames. Increase --duration or --fps.".into(),
        ));
    }
    let (width, height, dpr) = parse_size_preset(&clip.size)?;
    let mut config = RenderConfig {
        width,
        height,
        dpr,
        fps: clip.fps,
        duration_s: f64::from(clip.duration),
        end_hold_s: (f64::from(clip.duration) / 6.0).min(2.0),
        skin: Some(clip.skin),
        camera: RenderCamera::Reveal,
        hud: RenderHudConfig {
            summary: Some(true),
            title: clip.title,
            date: Some(true),
            floaters: Some(false),
            watermark: Some(clip.watermark.unwrap_or_default()),
            ..Default::default()
        },
        ..Default::default()
    };
    validate_config(&config)?;
    let chrome = host::find_chrome(clip.chrome.as_deref())?;
    let terminal = io::stderr().is_terminal();
    if terminal {
        eprintln!("Reading Git history…");
    }
    let History {
        snapshot,
        village_snapshot,
        versions,
    } = tokio::task::spawn_blocking(move || git_history(&clip.paths))
        .await
        .map_err(|err| WorldError::External(err.to_string()))??;
    config.hud.versions = versions;
    let parent = clip
        .out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let staging = tempfile::Builder::new()
        .prefix(".world-")
        .tempdir_in(parent)?;
    let video = staging.path().join("replay.mp4");
    let outcome = run_render(
        RenderRequest {
            skin_dir: Some(crate::default_config_dir().join("skins")),
            config,
            snapshot,
            village_snapshot: Some(village_snapshot),
            out_path: Some(video.clone()),
            thumbnail_path: None,
            logo_path: None,
            chrome_bin: Some(chrome),
            timeout_secs: 600,
        },
        move |event| {
            if terminal {
                let _ = write!(
                    io::stderr(),
                    "\rRendering frame {} of {}    ",
                    event.frame,
                    event.total_frames
                );
            }
        },
    )
    .await;
    if terminal {
        eprintln!();
    }
    if outcome?.ext.as_deref() != Some("mp4") {
        return Err(WorldError::External(
            "Chrome did not produce an MP4. Try a Chrome build with H.264 support.".into(),
        ));
    }
    tempfile::TempPath::try_from_path(video)?
        .persist_noclobber(&clip.out)
        .map_err(|e| {
            WorldError::External(format!(
                "Could not save {}: {}",
                clip.out.display(),
                e.error
            ))
        })?;
    Ok(clip.out)
}
