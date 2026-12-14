//! Clap argument definitions for `zeroshot-world render`.
use clap::{Args, ValueEnum};
use std::path::PathBuf;
use zeroshot_world_core::server::render::{RenderCamera, RenderFormat, RenderPace};

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum FormatArg {
    Mp4,
    Webm,
    Gif,
    Png,
    Frames,
}

impl From<FormatArg> for RenderFormat {
    fn from(value: FormatArg) -> Self {
        match value {
            FormatArg::Mp4 => Self::Mp4,
            FormatArg::Webm => Self::Webm,
            FormatArg::Gif => Self::Gif,
            FormatArg::Png => Self::Png,
            FormatArg::Frames => Self::Frames,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum PaceArg {
    Activity,
    Linear,
}

impl From<PaceArg> for RenderPace {
    fn from(value: PaceArg) -> Self {
        match value {
            PaceArg::Activity => Self::Activity,
            PaceArg::Linear => Self::Linear,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum CameraArg {
    Auto,
    Overview,
    Static,
    Script,
}

impl From<CameraArg> for RenderCamera {
    fn from(value: CameraArg) -> Self {
        match value {
            CameraArg::Auto => Self::Auto,
            CameraArg::Overview => Self::Overview,
            CameraArg::Static => Self::Static,
            CameraArg::Script => Self::Script,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum LightingArg {
    Day,
    Dusk,
    Night,
    Auto,
}

impl LightingArg {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Dusk => "dusk",
            Self::Night => "night",
            Self::Auto => "auto",
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum LabelsArg {
    Minimal,
    All,
    Off,
}

impl LabelsArg {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::All => "all",
            Self::Off => "off",
        }
    }
}

#[derive(Args, Debug)]
pub struct RenderArgs {
    /// Render from a saved snapshot JSON instead of scanning repositories
    #[arg(
        long,
        value_name = "PATH",
        conflicts_with = "paths",
        help_heading = "Sources & Remote"
    )]
    pub snapshot: Option<PathBuf>,
    /// Declarative JSON render config file (or '-' for stdin)
    #[arg(long, value_name = "PATH", help_heading = "Sources & Remote")]
    pub config: Option<PathBuf>,
    /// Merge custom markers JSON array or JSONL into the render
    #[arg(long, value_name = "PATH", help_heading = "Sources & Remote")]
    pub markers: Option<PathBuf>,
    /// Output video file, GIF/PNG image, or frame directory (default derived from target)
    #[arg(
        short = 'o',
        long = "out",
        value_name = "PATH",
        help_heading = "Output & Format"
    )]
    pub out: Option<PathBuf>,
    /// Output format: mp4, webm, gif, png (still frame), or frames (PNG sequence)
    #[arg(long, value_enum, help_heading = "Output & Format")]
    pub format: Option<FormatArg>,
    /// Also save a single PNG hero frame to this path during video or GIF export
    #[arg(long, value_name = "PATH", help_heading = "Output & Format")]
    pub thumbnail: Option<PathBuf>,
    /// Normalized timeline position (0..1) for --format png still export (default 1.0)
    #[arg(long, help_heading = "Output & Format")]
    pub at: Option<f64>,
    /// Video size preset (720p, 1080p, 4k, square, vertical) or WxH
    #[arg(long, value_name = "PRESET|WxH", help_heading = "Output & Format")]
    pub size: Option<String>,
    /// Explicit viewport width in logical pixels (even, 2..7680)
    #[arg(long, help_heading = "Output & Format")]
    pub width: Option<u32>,
    /// Explicit viewport height in logical pixels (even, 2..7680)
    #[arg(long, help_heading = "Output & Format")]
    pub height: Option<u32>,
    /// Device pixel ratio (1..4; output pixels = width*dpr x height*dpr)
    #[arg(long, help_heading = "Output & Format")]
    pub dpr: Option<u8>,
    /// Frame rate (1..120, default 60; 15 for GIF)
    #[arg(long, help_heading = "Output & Format")]
    pub fps: Option<u32>,
    /// Clip duration in seconds (default 30)
    #[arg(long, help_heading = "Output & Format")]
    pub duration: Option<f64>,
    /// Video bitrate in bits per second
    #[arg(long, help_heading = "Output & Format")]
    pub bitrate: Option<u64>,
    /// Start timestamp (ISO 8601)
    #[arg(long, help_heading = "Time & Pacing")]
    pub from: Option<String>,
    /// End timestamp (ISO 8601)
    #[arg(long, help_heading = "Time & Pacing")]
    pub to: Option<String>,
    /// Render only the last N days of history
    #[arg(long, conflicts_with_all = ["from", "to"], help_heading = "Time & Pacing")]
    pub days: Option<f64>,
    /// Render latest release replay (optionally specify repository name)
    #[arg(long, num_args = 0..=1, default_missing_value = "", help_heading = "Time & Pacing")]
    pub release: Option<String>,
    /// Timeline pacing mode: activity or linear
    #[arg(long, value_enum, help_heading = "Time & Pacing")]
    pub pace: Option<PaceArg>,
    /// Share of clip time spent on quiet periods (0..1)
    #[arg(long, help_heading = "Time & Pacing")]
    pub quiet_share: Option<f64>,
    /// Hold duration in seconds on the final frame (default 2)
    #[arg(long, help_heading = "Time & Pacing")]
    pub end_hold: Option<f64>,
    /// Exposure window in seconds for brief agent sessions (default 0.75)
    #[arg(long, help_heading = "Time & Pacing")]
    pub exposure: Option<f64>,
    /// Camera mode: auto, overview, static, or script
    #[arg(long, value_enum, help_heading = "Camera & Shots")]
    pub camera: Option<CameraArg>,
    /// Disable automatic action-following camera
    #[arg(long, help_heading = "Camera & Shots")]
    pub no_follow_action: bool,
    /// Focus on a repository or repo/folder target
    #[arg(long, value_name = "TARGET", help_heading = "Camera & Shots")]
    pub focus: Option<String>,
    /// Static camera pose as x,y,scale (implies --camera static)
    #[arg(long, value_name = "X,Y,SCALE", help_heading = "Camera & Shots")]
    pub pose: Option<String>,
    /// Custom camera keyframes JSON file or '-' (implies --camera script)
    #[arg(long, value_name = "PATH", help_heading = "Camera & Shots")]
    pub shots: Option<PathBuf>,
    /// Visual theme id (world, blueprint, orbital, user skin) or path to custom .js skin
    #[arg(long, value_name = "ID|PATH", help_heading = "Visuals & Overlays")]
    pub skin: Option<String>,
    /// Lighting mood: day, dusk, night, or auto (24h cycle)
    #[arg(long, value_enum, help_heading = "Visuals & Overlays")]
    pub lighting: Option<LightingArg>,
    /// Map label density: minimal, all, or off
    #[arg(long, value_enum, help_heading = "Visuals & Overlays")]
    pub labels: Option<LabelsArg>,
    /// Town layout: folders, or dependencies (groups files by imports)
    #[arg(long, help_heading = "Visuals & Overlays")]
    pub village_layout: Option<String>,
    /// Disable motion transitions and animated effects
    #[arg(long, help_heading = "Visuals & Overlays")]
    pub reduced_motion: bool,
    /// Disable frame-to-frame dissolve blending
    #[arg(long, help_heading = "Visuals & Overlays")]
    pub no_dissolve: bool,
    /// Disable all HUD overlays, cards, floaters, and watermark
    #[arg(long, help_heading = "Visuals & Overlays")]
    pub no_hud: bool,
    /// Include live repo, agent, and LOC counters in the HUD pill
    #[arg(long, help_heading = "Visuals & Overlays")]
    pub counters: bool,
    /// Hide bottom-right date and progress pill
    #[arg(long, help_heading = "Visuals & Overlays")]
    pub no_date: bool,
    /// Hide '+N' commit floaters over folders
    #[arg(long, help_heading = "Visuals & Overlays")]
    pub no_floaters: bool,
    /// Hide minimap locator in close shots
    #[arg(long, help_heading = "Visuals & Overlays")]
    pub no_locator: bool,
    /// Hide top-left repository name pill in close shots
    #[arg(long, help_heading = "Visuals & Overlays")]
    pub no_place: bool,
    /// Hide opening title card
    #[arg(long, help_heading = "Visuals & Overlays")]
    pub no_opening_card: bool,
    /// Hide closing summary card
    #[arg(long, help_heading = "Visuals & Overlays")]
    pub no_closing_card: bool,
    /// Override opening card headline
    #[arg(long, help_heading = "Visuals & Overlays")]
    pub title: Option<String>,
    /// Override opening/closing subtitle
    #[arg(long, help_heading = "Visuals & Overlays")]
    pub subtitle: Option<String>,
    /// Override closing card header
    #[arg(long, help_heading = "Visuals & Overlays")]
    pub end_title: Option<String>,
    /// Closing card footer watermark text (pass "" to hide)
    #[arg(long, help_heading = "Visuals & Overlays")]
    pub watermark: Option<String>,
    /// Override HUD accent color (hex, e.g. #ff5500)
    #[arg(long, value_name = "HEX", help_heading = "Visuals & Overlays")]
    pub accent: Option<String>,
    /// Draw a project logo (PNG, SVG, JPEG, WebP) on the opening title card
    #[arg(long, value_name = "PATH", help_heading = "Visuals & Overlays")]
    pub logo: Option<PathBuf>,
    /// Disable automatic Git tag milestone markers on the timeline
    #[arg(long, help_heading = "Time & Pacing")]
    pub no_tags: bool,
    /// Discover and include all Git repositories inside a local directory (repeatable)
    #[arg(long = "dir", value_name = "PATH", help_heading = "Sources & Remote")]
    pub dirs: Vec<PathBuf>,
    /// Scope render to a single subdirectory inside a monorepo (e.g. packages/core)
    #[arg(long, value_name = "REL_PATH", help_heading = "Sources & Remote")]
    pub subdir: Option<String>,
    /// Most-starred repositories to clone for @org / github.com/<org> targets (default 8, max 24)
    #[arg(long, default_value_t = 8, help_heading = "Sources & Remote")]
    pub max_repos: usize,
    /// Dry run: print planned timeline, shots, and config as JSON to stdout and exit
    #[arg(long, help_heading = "Runtime")]
    pub plan_json: bool,
    /// Emit NDJSON progress events on stderr
    #[arg(long, help_heading = "Runtime")]
    pub progress_json: bool,
    /// Suppress progress output on stderr
    #[arg(long, short = 'q', help_heading = "Runtime")]
    pub quiet: bool,
    /// Explicit path to Chrome or Chromium binary (defaults to CHROME_BIN or system install)
    #[arg(long, value_name = "PATH", help_heading = "Runtime")]
    pub chrome: Option<PathBuf>,
    /// Maximum render duration in seconds before aborting (default 600)
    #[arg(long, default_value_t = 600, help_heading = "Runtime")]
    pub timeout: u64,
    /// Branch or tag to check out when rendering an online Git repository
    #[arg(long, value_name = "REF", help_heading = "Sources & Remote")]
    pub branch: Option<String>,
    /// Shallow clone depth for large online repositories (omit for full history)
    #[arg(long, value_name = "N", help_heading = "Sources & Remote")]
    pub clone_depth: Option<u32>,
    /// Local repos, URLs, owner/repo, or @org (default: auto-discover)
    #[arg(value_name = "TARGET")]
    pub paths: Vec<String>,
}
