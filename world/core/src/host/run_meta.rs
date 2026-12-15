//! Zeroshot run metadata parsers and native binary resolution (no subprocess calls).
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::FormatItem;
use time::macros::format_description;

pub const ACTIVE_PHASES: &[&str] = &["running", "starting", "finalizing", "queued", "pending"];

static ZEROSHOT_BIN: OnceLock<String> = OnceLock::new();

/// Use the same native CLI for history reads, even when it is outside PATH.
pub fn use_current_executable() -> std::io::Result<()> {
    let executable = std::env::current_exe()?;
    let name = executable.into_os_string().into_string().map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Non-UTF-8 executable path",
        )
    })?;
    ZEROSHOT_BIN
        .set(name)
        .map_err(|_| std::io::Error::other("History reader already configured"))
}

pub(super) fn zeroshot_bin() -> &'static str {
    ZEROSHOT_BIN.get_or_init(resolve_zeroshot_bin).as_str()
}

fn resolve_zeroshot_bin() -> String {
    if let Some(raw) = std::env::var_os("ZEROSHOT_BIN").filter(|v| !v.is_empty()) {
        return PathBuf::from(raw).to_string_lossy().into_owned();
    }
    let name = if cfg!(windows) {
        "zeroshot.exe"
    } else {
        "zeroshot"
    };
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path_var) {
        let Ok(real) = dir.join("zeroshot").canonicalize() else {
            continue;
        };
        if real.extension().and_then(|e| e.to_str()) == Some("js")
            && let Some(native) = real.parent().map(|p| p.join("native").join(name))
            && native.is_file()
        {
            return native.to_string_lossy().into_owned();
        }
        return real.to_string_lossy().into_owned();
    }
    "zeroshot".to_owned()
}

pub fn phase(run: &Value) -> Option<&str> {
    run.get("status")
        .and_then(|s| s.get("phase"))
        .and_then(Value::as_str)
}

pub fn is_active(run: &Value) -> bool {
    phase(run).is_some_and(|p| ACTIVE_PHASES.contains(&p))
}

pub fn terminal(run: &Value) -> (Option<&str>, &str) {
    let res = run
        .get("status")
        .and_then(|s| s.get("terminalResult"))
        .and_then(Value::as_object);
    let status = res.and_then(|r| r.get("status")).and_then(Value::as_str);
    let reason = res
        .and_then(|r| r.get("reason"))
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    (status, reason)
}

pub fn run_start(run_id: &str) -> OffsetDateTime {
    let clean: String = run_id.chars().filter(|c| *c != '-').take(12).collect();
    let millis = u64::from_str_radix(&clean, 16).unwrap_or(0);
    let nanos = (millis as i128) * 1_000_000;
    OffsetDateTime::from_unix_timestamp_nanos(nanos).unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

const ISO_SECS: &[FormatItem<'static>] =
    format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]Z");

pub fn fmt_iso_secs(dt: OffsetDateTime) -> String {
    dt.to_offset(time::UtcOffset::UTC)
        .format(ISO_SECS)
        .unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CmdResult {
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl CmdResult {
    pub fn ok(&self) -> bool {
        self.code == 0
    }

    pub fn text(&self) -> String {
        format!("{}{}", self.out, self.err).trim().to_owned()
    }

    /// The command never started, for example because the binary is not on `PATH`.
    pub fn spawn_failed(&self) -> bool {
        self.code == 127 && self.out.is_empty() && self.err.starts_with("OSError:")
    }

    pub fn timed_out(&self) -> bool {
        self.code == 127 && self.out.is_empty() && self.err.starts_with("TimeoutExpired:")
    }

    pub(super) fn fail(err: impl Into<String>) -> Self {
        Self {
            code: 127,
            out: String::new(),
            err: err.into(),
        }
    }
}

pub fn home_dir() -> PathBuf {
    // Windows terminals commonly set USERPROFILE without setting HOME. Keep the
    // World caches and saved selections out of the checkout in that case.
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .or_else(std::env::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    if raw == "~" {
        return home_dir();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return home_dir().join(rest);
    }
    PathBuf::from(raw)
}

pub fn run_strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| (*s).to_owned()).collect()
}

const PROTECTED_USER_DIRS: &[&str] = &[
    "Desktop",
    "Documents",
    "Downloads",
    "Pictures",
    "Movies",
    "Music",
    "Public",
    "Library",
    ".Trash",
];

fn strip_private_alias(comps: &mut Vec<Component<'_>>) {
    if let [
        Component::RootDir,
        Component::Normal(first),
        Component::Normal(second),
        ..,
    ] = comps.as_slice()
        && first
            .to_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("private"))
        && second
            .to_str()
            .is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "var" | "tmp" | "etc"))
    {
        comps.remove(1);
    }
}

fn lexical_components(path: &Path) -> Vec<Component<'_>> {
    let mut out = Vec::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.last(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !matches!(out.last(), Some(Component::RootDir | Component::Prefix(_))) {
                    out.push(comp);
                }
            }
            Component::RootDir => {
                if !matches!(out.last(), Some(Component::Prefix(_))) {
                    out.clear();
                }
                out.push(comp);
            }
            other => out.push(other),
        }
    }
    strip_private_alias(&mut out);
    out
}

fn component_eq(a: &Component<'_>, b: &Component<'_>) -> bool {
    #[cfg(target_os = "macos")]
    if let (Component::Normal(lhs), Component::Normal(rhs)) = (a, b)
        && let (Some(lhs), Some(rhs)) = (lhs.to_str(), rhs.to_str())
    {
        return lhs.eq_ignore_ascii_case(rhs);
    }
    a == b
}

fn expand_tilde_with(path: &Path, home: &Path) -> PathBuf {
    if !home.is_absolute() {
        return path.to_path_buf();
    }
    if path == Path::new("~") {
        return home.to_path_buf();
    }
    if let Ok(rest) = path.strip_prefix("~") {
        return home.join(rest);
    }
    path.to_path_buf()
}

fn is_volumes_path(comps: &[Component<'_>]) -> bool {
    matches!(
        comps,
        [Component::RootDir, Component::Normal(first), ..]
            if first.to_str().is_some_and(|s| s.eq_ignore_ascii_case("volumes"))
    )
}

fn protected_home_subdir(comps: &[Component<'_>], home: &Path, start: usize) -> Option<PathBuf> {
    let Component::Normal(first) = comps.get(start)? else {
        return None;
    };
    let name = first.to_str()?;
    let canonical = PROTECTED_USER_DIRS
        .iter()
        .find(|p| name.eq_ignore_ascii_case(p))?;
    if *canonical == "Library"
        && let Some(Component::Normal(second)) = comps.get(start + 1)
        && let Some(sub) = second.to_str()
        && let Some(folder) = ["Mobile Documents", "CloudStorage"]
            .iter()
            .find(|f| sub.eq_ignore_ascii_case(f))
    {
        return Some(home.join("Library").join(folder));
    }
    Some(home.join(canonical))
}

/// Compare two paths lexically (resolving `.` and `..`) without touching the filesystem.
pub fn same_lexical_path(a: &Path, b: &Path) -> bool {
    let lhs = lexical_components(a);
    let rhs = lexical_components(b);
    !lhs.is_empty()
        && lhs.len() == rhs.len()
        && lhs.iter().zip(&rhs).all(|(x, y)| component_eq(x, y))
}

/// Pure lexical lookup for the OS-protected user folder holding `path` (Desktop, Documents,
/// Downloads, Library, Pictures, Movies, Music, Public, .Trash, or /Volumes). Never touches disk.
pub fn protected_user_folder(path: &Path, home: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() {
        return None;
    }
    let expanded = expand_tilde_with(path, home);
    let comps = lexical_components(&expanded);
    if is_volumes_path(&comps) {
        return Some(PathBuf::from("/Volumes"));
    }
    if !home.is_absolute() {
        return match comps.as_slice() {
            [Component::Normal(tilde), ..] if *tilde == "~" => {
                protected_home_subdir(&comps, Path::new("~"), 1)
            }
            _ => None,
        };
    }
    let home_comps = lexical_components(home);
    if !home_comps.is_empty()
        && comps.len() > home_comps.len()
        && comps
            .iter()
            .zip(&home_comps)
            .all(|(a, b)| component_eq(a, b))
    {
        return protected_home_subdir(&comps, home, home_comps.len());
    }
    None
}

/// Pure lexical check for OS-protected user directories (Desktop, Documents, Downloads,
/// Library, Pictures, Movies, Music, Public, .Trash, and /Volumes). Never touches disk so
/// background scans never trigger macOS TCC file-access prompts.
pub fn is_protected_under_home(path: &Path, home: &Path) -> bool {
    protected_user_folder(path, home).is_some()
}

pub fn is_protected_user_path(path: &Path) -> bool {
    is_protected_under_home(path, &home_dir())
}

#[cfg(test)]
mod tests {
    use super::{is_protected_under_home, protected_user_folder, same_lexical_path};
    use std::path::{Path, PathBuf};

    #[test]
    fn protected_user_paths_match_os_guarded_folders_lexically() {
        let home = Path::new("/Users/alice");
        for protected in [
            "/Users/alice/Desktop",
            "/Users/alice/Desktop/Offer.pdf",
            "/Users/alice/Documents",
            "/Users/alice/Documents/Codex/2026-11-11/work/repo",
            "/Users/alice/documents/lowercase",
            "/Users/alice/Downloads/Fieldwork-demo/",
            "/Users/alice/Pictures/photo.png",
            "/Users/alice/Movies/clip.mp4",
            "/Users/alice/Music/track.mp3",
            "/Users/alice/Public/share",
            "/Users/alice/Library/Application Support/The Open Engine/acme-app",
            "/Users/alice/.Trash/old",
            "/Users/alice/repos/../Documents/escape",
            "~/Desktop/notes.md",
            "~/Documents/nested",
            "/Volumes/External/repo",
            "/volumes/Share",
        ] {
            assert!(
                is_protected_under_home(Path::new(protected), home),
                "expected protected: {protected}"
            );
        }
        assert!(is_protected_under_home(
            Path::new("/private/var/folders/ab/T/home/Documents/x"),
            Path::new("/var/folders/ab/T/home"),
        ));
        assert!(is_protected_under_home(
            Path::new("~/Documents/file"),
            Path::new("."),
        ));
        for allowed in [
            "",
            "/Users/alice",
            "/Users/alice/repos/zeroshot-world",
            "/Users/alice/repos/Documents/app",
            "/Users/alice/.config/zeroshot-world/targets",
            "/Users/alice/.claude/projects/demo",
            "/Users/alice/.codex/sessions/2026",
            "/tmp/repo",
            "Documents/relative",
        ] {
            assert!(
                !is_protected_under_home(Path::new(allowed), home),
                "expected allowed: {allowed}"
            );
        }
        // Linked checkouts compare the guarded folder itself, not just whether one exists.
        let folder = |p: &str| protected_user_folder(Path::new(p), home);
        assert_eq!(
            folder("/Users/alice/Documents/Codex/work/zeroshot"),
            Some(home.join("Documents"))
        );
        assert_eq!(
            folder("/Users/alice/Library/Mobile Documents/com~apple~CloudDocs/repo"),
            Some(home.join("Library/Mobile Documents"))
        );
        assert_eq!(folder("/Volumes/usb/repo"), Some(PathBuf::from("/Volumes")));
        assert_eq!(folder("/Users/alice/DocumentsArchive/repo"), None);
    }

    #[test]
    fn same_lexical_path_normalizes_dot_segments_and_private_alias() {
        assert!(same_lexical_path(
            Path::new("/Users/alice/./repos/.."),
            Path::new("/Users/alice"),
        ));
        assert!(same_lexical_path(
            Path::new("/private/var/folders/ab/T/home"),
            Path::new("/var/folders/ab/T/home"),
        ));
        assert!(!same_lexical_path(
            Path::new("/Users/alice/repos"),
            Path::new("/Users/alice"),
        ));
    }
}
