//! Declarative render configuration, presets, validation, and marker merging.
use crate::error::{Result, WorldError};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RenderFormat {
    #[default]
    Mp4,
    Webm,
    Gif,
    Png,
    Frames,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RenderPace {
    #[default]
    Activity,
    Linear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RenderCamera {
    #[default]
    Auto,
    Overview,
    Reveal,
    Static,
    Script,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShotEase {
    #[default]
    Smooth,
    Linear,
    Cut,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraPose {
    pub x: f64,
    pub y: f64,
    pub scale: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShotKeyframe {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pose: Option<CameraPose>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ease: Option<ShotEase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderHudConfig {
    /// Local clip metadata only. Never accept raw tag data from a render config.
    #[serde(skip_deserializing, skip_serializing_if = "Vec::is_empty")]
    pub versions: Vec<crate::repo::settlement::ReplayVersion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counters: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floaters: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locator: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opening_card: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closing_card: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watermark: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo_url: Option<String>,
}

impl RenderHudConfig {
    pub fn disable_all(&mut self) {
        self.summary = Some(false);
        self.date = Some(false);
        self.counters = Some(false);
        self.floaters = Some(false);
        self.locator = Some(false);
        self.place = Some(false);
        self.opening_card = Some(false);
        self.closing_card = Some(false);
        self.watermark = Some(String::new());
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ReleaseTarget {
    Enabled(bool),
    Repo(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderConfig {
    #[serde(default = "default_width")]
    pub width: u32,
    #[serde(default = "default_height")]
    pub height: u32,
    #[serde(default = "default_dpr")]
    pub dpr: u8,
    #[serde(default = "default_fps")]
    pub fps: u32,
    #[serde(default = "default_duration")]
    pub duration_s: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate: Option<u64>,
    #[serde(default)]
    pub format: RenderFormat,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<ReleaseTarget>,
    #[serde(default)]
    pub pace: RenderPace,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet_share: Option<f64>,
    #[serde(default = "default_end_hold")]
    pub end_hold_s: f64,
    #[serde(default = "default_exposure")]
    pub exposure_s: f64,
    #[serde(default)]
    pub camera: RenderCamera,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_action: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pose: Option<CameraPose>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shots: Option<Vec<ShotKeyframe>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lighting: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub village_layout: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reduced_motion: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dissolve: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<f64>,
    #[serde(default)]
    pub capture_thumbnail: bool,
    #[serde(default)]
    pub hud: RenderHudConfig,
    #[serde(default)]
    pub plan_only: bool,
}

fn default_width() -> u32 {
    1920
}
fn default_height() -> u32 {
    1080
}
fn default_dpr() -> u8 {
    1
}
fn default_fps() -> u32 {
    60
}
fn default_duration() -> f64 {
    30.0
}
fn default_end_hold() -> f64 {
    2.0
}
fn default_exposure() -> f64 {
    0.75
}

impl Default for RenderConfig {
    fn default() -> Self {
        Self {
            width: default_width(),
            height: default_height(),
            dpr: default_dpr(),
            fps: default_fps(),
            duration_s: default_duration(),
            bitrate: None,
            format: RenderFormat::Mp4,
            from: None,
            to: None,
            days: None,
            release: None,
            pace: RenderPace::Activity,
            quiet_share: None,
            end_hold_s: default_end_hold(),
            exposure_s: default_exposure(),
            camera: RenderCamera::Auto,
            follow_action: None,
            focus: None,
            pose: None,
            shots: None,
            skin: None,
            skin_url: None,
            lighting: None,
            labels: None,
            village_layout: None,
            reduced_motion: None,
            dissolve: None,
            at: None,
            capture_thumbnail: false,
            hud: RenderHudConfig::default(),
            plan_only: false,
        }
    }
}

/// Validate a CSS hex color (`#rgb` or `#rrggbb`) for `--accent`.
pub fn validate_hex_color(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if matches!(hex.len(), 3 | 6) && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(format!("#{hex}"));
    }
    Err(WorldError::InvalidInput(format!(
        "Invalid --accent color '{raw}'. Expected hex color like #ff5500 or #f50."
    )))
}

/// Parse named video size presets or `WxH` dimensions (returns width, height, dpr).
pub fn parse_size_preset(raw: &str) -> Result<(u32, u32, u8)> {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "720p" => Ok((1280, 720, 1)),
        "1080p" | "hd" | "16:9" => Ok((1920, 1080, 1)),
        "4k" | "2160p" => Ok((1920, 1080, 2)),
        "square" | "1:1" => Ok((1080, 1080, 1)),
        "vertical" | "reels" | "shorts" | "9:16" => Ok((1080, 1920, 1)),
        _ => parse_dimensions(&lower),
    }
}

fn parse_dimensions(raw: &str) -> Result<(u32, u32, u8)> {
    let Some((w, h)) = raw.split_once('x') else {
        return Err(WorldError::InvalidInput(format!(
            "Invalid size '{raw}'. Use 720p, 1080p, 4k, square, vertical, or WxH (e.g. 1600x900)."
        )));
    };
    let width: u32 = w
        .parse()
        .map_err(|_| WorldError::InvalidInput(format!("Invalid width in size '{raw}'")))?;
    let height: u32 = h
        .parse()
        .map_err(|_| WorldError::InvalidInput(format!("Invalid height in size '{raw}'")))?;
    validate_dimensions(width, height)?;
    Ok((width, height, 1))
}

fn validate_dimensions(width: u32, height: u32) -> Result<()> {
    if !(2..=7680).contains(&width) || !(2..=7680).contains(&height) {
        return Err(WorldError::InvalidInput(
            "Video width and height must be between 2 and 7680 pixels.".into(),
        ));
    }
    if !width.is_multiple_of(2) || !height.is_multiple_of(2) {
        return Err(WorldError::InvalidInput(
            "Video width and height must be even numbers.".into(),
        ));
    }
    Ok(())
}

/// Parse an explicit camera pose formatted as `x,y,scale`.
pub fn parse_pose(raw: &str) -> Result<CameraPose> {
    let parts: Vec<&str> = raw.split(',').map(str::trim).collect();
    if parts.len() != 3 {
        return Err(WorldError::InvalidInput(
            "Camera --pose must be formatted as x,y,scale (e.g. 400,250,1.2).".into(),
        ));
    }
    let parse_f64 = |s: &str, name: &str| {
        s.parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .ok_or_else(|| WorldError::InvalidInput(format!("Invalid {name} in --pose: '{s}'")))
    };
    let x = parse_f64(parts[0], "x")?;
    let y = parse_f64(parts[1], "y")?;
    let scale = parse_f64(parts[2], "scale")?;
    if scale <= 0.0 {
        return Err(WorldError::InvalidInput(
            "Camera --pose scale must be positive.".into(),
        ));
    }
    Ok(CameraPose { x, y, scale })
}

impl RenderConfig {
    /// Towns laid out by their dependency graph, which the render page loads from `/api/village`.
    pub fn uses_dependency_layout(&self) -> bool {
        self.village_layout.as_deref() == Some("dependencies")
    }
}

fn validate_village_layout(layout: Option<&str>) -> Result<()> {
    match layout {
        None | Some("folders" | "dependencies") => Ok(()),
        Some(other) => Err(WorldError::InvalidInput(format!(
            "Unknown village layout '{other}'. Use folders or dependencies."
        ))),
    }
}

pub fn validate_config(cfg: &RenderConfig) -> Result<()> {
    validate_village_layout(cfg.village_layout.as_deref())?;
    validate_dimensions(cfg.width, cfg.height)?;
    if !(1..=4).contains(&cfg.dpr) {
        return Err(WorldError::InvalidInput(
            "Render dpr must be between 1 and 4.".into(),
        ));
    }
    if !(1..=120).contains(&cfg.fps) {
        return Err(WorldError::InvalidInput(
            "Render fps must be between 1 and 120.".into(),
        ));
    }
    if !cfg.duration_s.is_finite() || cfg.duration_s < 0.25 || cfg.duration_s > 600.0 {
        return Err(WorldError::InvalidInput(
            "Render duration must be between 0.25 and 600 seconds.".into(),
        ));
    }
    if cfg.camera == RenderCamera::Script && cfg.shots.as_ref().is_none_or(Vec::is_empty) {
        return Err(WorldError::InvalidInput(
            "Camera mode 'script' requires at least one keyframe in --shots or config.shots."
                .into(),
        ));
    }
    Ok(())
}

pub fn read_text_or_stdin(path: &Path) -> Result<String> {
    if path == Path::new("-") {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf)?;
        return Ok(buf);
    }
    Ok(std::fs::read_to_string(path)?)
}

pub fn load_config_file(path: &Path) -> Result<RenderConfig> {
    let raw = read_text_or_stdin(path)?;
    serde_json::from_str(&raw).map_err(|err| {
        WorldError::InvalidInput(format!(
            "Invalid render config in {}: {err}",
            path.display()
        ))
    })
}

pub fn load_shots_file(path: &Path) -> Result<Vec<ShotKeyframe>> {
    let raw = read_text_or_stdin(path)?;
    let shots: Vec<ShotKeyframe> = serde_json::from_str(&raw).map_err(|err| {
        WorldError::InvalidInput(format!("Invalid shots JSON in {}: {err}", path.display()))
    })?;
    if shots.is_empty() {
        return Err(WorldError::InvalidInput(
            "Shots file must contain at least one keyframe.".into(),
        ));
    }
    Ok(shots)
}

/// Detect whether `--skin` points to a local `.js` skin file rather than a built-in/user skin id.
pub fn resolve_custom_skin_path(skin: &str) -> Option<PathBuf> {
    // A checkout can contain a file named after a built-in theme. Never run it as JavaScript.
    if matches!(skin, "world" | "blueprint" | "orbital") {
        return None;
    }
    let p = Path::new(skin);
    if p.is_file() || skin.ends_with(".js") || skin.contains(std::path::MAIN_SEPARATOR) {
        Some(p.to_path_buf())
    } else {
        None
    }
}
