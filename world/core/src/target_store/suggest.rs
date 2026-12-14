//! Safe local repository suggestions and native folder picking without filesystem crawling.
use serde::Serialize;
use std::{
    collections::BTreeSet,
    env,
    path::{Path, PathBuf},
};

use crate::{
    error::{Result, WorldError},
    feeds::dark_factory::which,
    host::{self, Host},
    repo::checkouts::canonical_root,
};

use super::{ValidatedTarget, validate_target};

const MAX_SUGGESTIONS: usize = 20;
const MAC_PICKER_SCRIPT: &str = r#"on run argv
if (count of argv) > 0 then
POSIX path of (choose folder with prompt "Select a Git repository" default location (POSIX file (item 1 of argv)))
else
POSIX path of (choose folder with prompt "Select a Git repository")
end if
end run"#;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoSuggestion {
    pub path: String,
    pub name: String,
    pub kind: &'static str,
    pub already_added: bool,
}

fn is_primary_repo(path: &Path) -> bool {
    path.join(".git").is_dir()
}

fn entry_kind(path: &Path) -> Option<&'static str> {
    if path.is_dir() {
        if is_primary_repo(path) {
            return Some("repo");
        }
        if path.join(".git").is_file() {
            return None;
        }
        if path.join("factory.toml").is_file() {
            return Some("factory");
        }
        return Some("dir");
    }
    (path.is_file() && path.extension().is_some_and(|e| e == "toml")).then_some("factory")
}

fn is_path_query(query: &str) -> bool {
    query.starts_with('/') || query.starts_with('~') || query.starts_with('.')
}

fn to_suggestion(
    path: &Path,
    kind: &'static str,
    known: &BTreeSet<String>,
) -> Option<RepoSuggestion> {
    let resolved = if kind == "factory" && path.is_dir() {
        path.join("factory.toml")
    } else {
        path.to_path_buf()
    };
    let canonical = canonical_root(&resolved.to_string_lossy());
    let name_source = if kind == "factory" {
        path
    } else {
        Path::new(&canonical)
    };
    let name = name_source
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&canonical)
        .to_owned();
    let already_added = known.contains(&canonical);
    Some(RepoSuggestion {
        path: canonical,
        name,
        kind,
        already_added,
    })
}

fn matches_entry_name(path: &Path, name: &str, lower_prefix: &str) -> bool {
    if !lower_prefix.is_empty() {
        return name.to_lowercase().starts_with(lower_prefix);
    }
    !name.starts_with('.') || is_primary_repo(path)
}

fn entry_suggestion(
    path: &Path,
    lower_prefix: &str,
    home: &Path,
    known: &BTreeSet<String>,
    include_plain_dirs: bool,
) -> Option<RepoSuggestion> {
    if host::is_protected_under_home(path, home) {
        return None;
    }
    let name = path.file_name().and_then(|s| s.to_str())?;
    if !matches_entry_name(path, name, lower_prefix) {
        return None;
    }
    let kind = entry_kind(path)?;
    if kind == "dir" && !include_plain_dirs {
        return None;
    }
    to_suggestion(path, kind, known)
}

fn scan_dir_entries(
    dir: &Path,
    prefix: &str,
    home: &Path,
    known: &BTreeSet<String>,
    include_plain_dirs: bool,
) -> Vec<RepoSuggestion> {
    if host::is_protected_under_home(dir, home) {
        return Vec::new();
    }
    let lower_prefix = prefix.to_lowercase();
    let Ok(entries) = dir.read_dir() else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| entry_suggestion(&e.path(), &lower_prefix, home, known, include_plain_dirs))
        .collect()
}

fn exact_dir_suggestion(expanded: &Path, known: &BTreeSet<String>) -> Option<RepoSuggestion> {
    let kind = entry_kind(expanded).filter(|k| *k != "dir")?;
    to_suggestion(expanded, kind, known)
}

fn suggest_for_path(query: &str, home: &Path, known: &BTreeSet<String>) -> Vec<RepoSuggestion> {
    let expanded = host::expand_tilde(query);
    let mut out = Vec::new();
    if expanded.is_dir() && !host::is_protected_under_home(&expanded, home) {
        out.extend(exact_dir_suggestion(&expanded, known));
        let trailing = query.ends_with('/') || query.ends_with(std::path::MAIN_SEPARATOR);
        if trailing || !expanded.join(".git").exists() {
            out.extend(scan_dir_entries(&expanded, "", home, known, true));
            return finalize(out, true);
        }
    }
    if let Some(parent) = expanded.parent().filter(|p| p.is_dir()) {
        let prefix = expanded
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        out.extend(scan_dir_entries(parent, prefix, home, known, true));
    }
    finalize(out, true)
}

fn is_browsable_parent(dir: &Path, home: &Path) -> bool {
    dir.parent().is_some()
        && !host::same_lexical_path(dir, home)
        && !host::is_protected_under_home(dir, home)
}

fn sibling_parents(known_roots: &[String], home: &Path, cwd: Option<&Path>) -> Vec<PathBuf> {
    let mut parents = BTreeSet::new();
    for root in known_roots {
        if let Some(parent) = Path::new(root).parent()
            && is_browsable_parent(parent, home)
        {
            parents.insert(parent.to_path_buf());
        }
    }
    let cwd_parent = cwd.and_then(|dir| {
        if dir.join(".git").exists() {
            dir.parent().map(Path::to_path_buf)
        } else {
            Some(dir.to_path_buf())
        }
    });
    if let Some(parent) = cwd_parent.filter(|p| is_browsable_parent(p, home)) {
        parents.insert(parent);
    }
    parents.into_iter().collect()
}

fn finalize(mut items: Vec<RepoSuggestion>, keep_added: bool) -> Vec<RepoSuggestion> {
    if !keep_added {
        items.retain(|i| !i.already_added);
    }
    items.sort_by(|a, b| {
        let rank = |k: &str| match k {
            "repo" => 0,
            "factory" => 1,
            _ => 2,
        };
        (
            a.already_added,
            rank(a.kind),
            a.name.to_lowercase(),
            &a.path,
        )
            .cmp(&(
                b.already_added,
                rank(b.kind),
                b.name.to_lowercase(),
                &b.path,
            ))
    });
    let mut seen = BTreeSet::new();
    items.retain(|item| seen.insert(item.path.clone()));
    items.truncate(MAX_SUGGESTIONS);
    items
}

pub fn suggest_repos_for_home(
    query: &str,
    known_roots: &[String],
    home: &Path,
    cwd: Option<&Path>,
) -> Vec<RepoSuggestion> {
    let known: BTreeSet<String> = known_roots.iter().map(|r| canonical_root(r)).collect();
    let trimmed = query.trim();
    if is_path_query(trimmed) {
        return suggest_for_path(trimmed, home, &known);
    }
    let needle = trimmed.to_lowercase();
    let mut items = Vec::new();
    for parent in sibling_parents(known_roots, home, cwd) {
        for item in scan_dir_entries(&parent, "", home, &known, false) {
            if needle.is_empty()
                || item.name.to_lowercase().contains(&needle)
                || item.path.to_lowercase().contains(&needle)
            {
                items.push(item);
            }
        }
    }
    finalize(items, !needle.is_empty())
}

pub fn suggest_repos(query: &str, known_roots: &[String]) -> Vec<RepoSuggestion> {
    let cwd = env::current_dir().ok();
    suggest_repos_for_home(query, known_roots, &host::home_dir(), cwd.as_deref())
}

pub fn can_browse_folder() -> bool {
    if cfg!(target_os = "macos") {
        return true;
    }
    if cfg!(target_os = "linux") {
        let path = env::var_os("PATH").unwrap_or_default();
        return which("zenity", &path).is_some() || which("kdialog", &path).is_some();
    }
    false
}

fn picker_command(initial_dir: Option<&Path>) -> Result<Vec<String>> {
    if cfg!(target_os = "macos") {
        let mut cmd = vec!["osascript".into(), "-e".into(), MAC_PICKER_SCRIPT.into()];
        if let Some(dir) = initial_dir.filter(|d| d.is_dir()) {
            cmd.push(dir.to_string_lossy().into_owned());
        }
        return Ok(cmd);
    }
    if cfg!(target_os = "linux") {
        let env_path = env::var_os("PATH").unwrap_or_default();
        if which("zenity", &env_path).is_some() {
            return Ok(vec![
                "zenity".into(),
                "--file-selection".into(),
                "--directory".into(),
                "--title=Select a Git repository".into(),
            ]);
        }
        if which("kdialog", &env_path).is_some() {
            let start = initial_dir
                .filter(|d| d.is_dir())
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_else(|| host::home_dir().to_string_lossy().into_owned());
            return Ok(vec![
                "kdialog".into(),
                "--getexistingdirectory".into(),
                start,
            ]);
        }
    }
    Err(WorldError::External(
        "Native folder picker is unavailable on this platform; enter a repository path instead."
            .into(),
    ))
}

pub fn browse_folder(
    initial_dir: Option<&str>,
    host_runner: &dyn Host,
) -> Result<Option<ValidatedTarget>> {
    let start = initial_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(host::expand_tilde)
        .filter(|p| p.is_dir());
    let cmd = picker_command(start.as_deref())?;
    let res = host_runner.run(&cmd, None, 120, None);
    if !res.ok() {
        let cancelled = res.err.contains("User canceled")
            || res.err.contains("-128")
            || (cfg!(target_os = "linux") && res.code == 1 && res.err.trim().is_empty());
        if cancelled {
            return Ok(None);
        }
        let detail = res.err.trim();
        return Err(WorldError::External(if detail.is_empty() {
            "Folder picker failed".into()
        } else {
            detail.to_owned()
        }));
    }
    let chosen = res.out.trim();
    if chosen.is_empty() {
        return Ok(None);
    }
    validate_target(chosen).map(Some)
}
