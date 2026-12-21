//! Headless Chrome/Chromium discovery and session-isolated spawning.
use std::{
    path::{Path, PathBuf},
    process::{Child, Stdio},
};

use super::{process::configure_new_session, spawn, subprocess::build_command};
use crate::error::{Result, WorldError};

const MACOS_CHROME: &[&str] = &[
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
];

const LINUX_CHROME: &[&str] = &[
    "/usr/bin/google-chrome",
    "/usr/bin/google-chrome-stable",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
    "/snap/bin/chromium",
];

const PATH_NAMES: &[&str] = &[
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
];

fn search_path(names: &[&str]) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Locate a usable Chrome or Chromium binary from explicit flag, `CHROME_BIN`, or OS defaults.
pub fn find_chrome(explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        if path.is_file() {
            return Ok(path.to_path_buf());
        }
        return Err(WorldError::InvalidInput(format!(
            "Chrome binary not found at {}",
            path.display()
        )));
    }
    if let Some(raw) = std::env::var_os("CHROME_BIN").filter(|v| !v.is_empty()) {
        let path = PathBuf::from(raw);
        if path.is_file() {
            return Ok(path);
        }
        return Err(WorldError::InvalidInput(format!(
            "CHROME_BIN points to a missing binary: {}",
            path.display()
        )));
    }
    let candidates = if cfg!(target_os = "macos") {
        MACOS_CHROME
    } else {
        LINUX_CHROME
    };
    if let Some(found) = candidates.iter().map(PathBuf::from).find(|p| p.is_file()) {
        return Ok(found);
    }
    search_path(PATH_NAMES).ok_or_else(|| {
        WorldError::NotFound(format!(
            "No Chrome or Chromium binary found. {} Or pass --chrome <path> / set CHROME_BIN.",
            install_hint()
        ))
    })
}

/// Spawn a headless browser in its own process group so cleanup kills every helper process.
pub fn spawn_headless_browser(command: &[String]) -> std::io::Result<Child> {
    let mut cmd = build_command(command, None)?;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    configure_new_session(&mut cmd, true);
    spawn::spawn_child(&mut cmd)
}

/// How to install a headless-capable Chrome on this machine.
fn install_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "Install Google Chrome (`brew install --cask google-chrome`)."
    } else if cfg!(target_os = "windows") {
        "Install Google Chrome from https://www.google.com/chrome/."
    } else {
        "Install Google Chrome or Chromium from your package manager. On a server without one, \
         `npx @puppeteer/browsers install chrome-headless-shell@stable` downloads a headless Chrome; \
         it also needs Chrome's shared libraries, fontconfig and one system font."
    }
}
