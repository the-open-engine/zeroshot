//! Sole subprocess and process-group execution boundary, clock, and zeroshot run metadata helpers.
mod browser;
mod process;
mod run_meta;
mod spawn;
#[cfg(test)]
pub(crate) mod spawn_check;
mod subprocess;

use std::{
    collections::BTreeMap,
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};

pub use browser::{find_chrome, spawn_headless_browser};
pub use process::{
    kill_process_group_hard, lower_thread_priority, terminate_process_group,
    terminate_process_groups,
};
pub use run_meta::{
    ACTIVE_PHASES, CmdResult, expand_tilde, fmt_iso_secs, home_dir, is_active,
    is_protected_under_home, is_protected_user_path, phase, protected_user_folder, run_start,
    run_strings, same_lexical_path, terminal, use_current_executable,
};
pub(crate) use subprocess::read_pipeline;
pub use subprocess::{
    run_subprocess_bytes, run_subprocess_env, spawn_detached, spawn_streaming,
    stream_subprocess_lines, stream_subprocess_tail_lines, try_stream_subprocess_tail_lines,
};
use time::OffsetDateTime;

pub trait Host: Send + Sync {
    fn now(&self) -> OffsetDateTime;

    fn time(&self) -> f64 {
        (self.now().unix_timestamp_nanos() as f64) / 1_000_000_000.0
    }

    fn run(
        &self,
        command: &[String],
        cwd: Option<&Path>,
        timeout_secs: u64,
        stdin: Option<&str>,
    ) -> CmdResult;

    fn run_env(
        &self,
        command: &[String],
        env: &BTreeMap<String, String>,
        timeout_secs: u64,
    ) -> CmdResult {
        run_subprocess_env(command, None, Some(env), timeout_secs, None)
    }

    fn run_bytes(
        &self,
        command: &[String],
        stdin: Option<&[u8]>,
        timeout_secs: u64,
    ) -> (i32, Vec<u8>) {
        run_subprocess_bytes(command, stdin, timeout_secs)
    }

    fn stream_lines(&self, command: &[String], timeout_ms: u64, kill_group: bool) -> Vec<String> {
        stream_subprocess_lines(command, Duration::from_millis(timeout_ms), kill_group)
    }

    fn stream_tail_lines(&self, command: &[String], timeout_ms: u64, limit: usize) -> Vec<String> {
        let mut lines = self.stream_lines(command, timeout_ms, true);
        lines.drain(..lines.len().saturating_sub(limit));
        lines
    }

    fn try_stream_tail_lines(
        &self,
        command: &[String],
        timeout_ms: u64,
        limit: usize,
    ) -> Option<Vec<String>> {
        Some(self.stream_tail_lines(command, timeout_ms, limit))
    }
}

#[derive(Debug, Clone)]
pub struct SystemHost {
    pub title: String,
}

impl SystemHost {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
        }
    }
}

impl Default for SystemHost {
    fn default() -> Self {
        Self::new("zeroshot-world")
    }
}

impl Host for SystemHost {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }

    fn run(
        &self,
        command: &[String],
        cwd: Option<&Path>,
        timeout_secs: u64,
        stdin: Option<&str>,
    ) -> CmdResult {
        run_subprocess_env(command, cwd, None, timeout_secs, stdin)
    }

    fn stream_tail_lines(&self, command: &[String], timeout_ms: u64, limit: usize) -> Vec<String> {
        stream_subprocess_tail_lines(command, Duration::from_millis(timeout_ms), limit)
    }

    fn try_stream_tail_lines(
        &self,
        command: &[String],
        timeout_ms: u64,
        limit: usize,
    ) -> Option<Vec<String>> {
        try_stream_subprocess_tail_lines(command, Duration::from_millis(timeout_ms), limit)
    }
}

static DEFAULT_HOST: OnceLock<SystemHost> = OnceLock::new();

pub fn default_host() -> &'static SystemHost {
    DEFAULT_HOST.get_or_init(SystemHost::default)
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    meta.is_file()
}

pub(crate) fn which(name: &str, path: &OsStr) -> Option<PathBuf> {
    env::split_paths(path)
        .map(|dir| dir.join(name))
        .find(|p| is_executable(p))
}
