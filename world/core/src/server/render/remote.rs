//! Remote Git repository URL parsing and temporary cloning for headless rendering.
use crate::{
    error::{Result, WorldError},
    host::{self, Host},
};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

mod forge;
pub use forge::{OrgSpec, fetch_org_repos, parse_org_spec};

const CLONE_TIMEOUT_SECS: u64 = 300;
const KNOWN_HOSTS: &[&str] = &[
    "github.com/",
    "gitlab.com/",
    "bitbucket.org/",
    "codeberg.org/",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteSpec {
    pub url: String,
    pub repo_name: String,
    pub branch: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct CloneOptions {
    pub branch: Option<String>,
    pub depth: Option<u32>,
    pub max_repos: usize,
}

/// Holds temporary clones alive while the snapshot scanner reads them, then deletes them on drop.
pub struct PreparedPaths {
    pub paths: Vec<String>,
    _temp_dirs: Vec<TempDir>,
}

fn is_valid_slug(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn sanitize_repo_name(raw: &str) -> String {
    let trimmed = raw.trim_end_matches('/').trim_end_matches(".git");
    let leaf = trimmed
        .rsplit(['/', ':'])
        .next()
        .unwrap_or("repo")
        .trim_end_matches(".git");
    let clean: String = leaf
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    if clean.is_empty() || clean == "." || clean == ".." {
        "repo".into()
    } else {
        clean
    }
}

fn strip_github_tree_branch(url: &str) -> (String, Option<String>) {
    let Some(mut parsed) = url::Url::parse(url)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str() == Some("github.com"))
    else {
        return (url.to_owned(), None);
    };
    // Only GitHub's browser route marks a branch. Other remotes can contain
    // literal `tree` namespaces, and GitHub owners and repositories can too.
    let parts: Vec<_> = parsed.path().splitn(5, '/').collect();
    if let ["", owner, repo, "tree", branch] = parts.as_slice()
        && is_valid_slug(owner)
        && is_valid_slug(repo)
        && !branch.trim_matches('/').is_empty()
    {
        let branch = branch.trim_matches('/').to_owned();
        let path = format!("/{owner}/{repo}");
        parsed.set_path(&path);
        parsed.set_query(None);
        parsed.set_fragment(None);
        return (parsed.into(), Some(branch));
    }
    (url.to_owned(), None)
}

fn is_explicit_url(s: &str) -> bool {
    const SCHEMES: &[&str] = &["https://", "http://", "ssh://", "git://"];
    SCHEMES.iter().any(|p| s.starts_with(p))
        || (s.contains('@') && s.contains(':') && !s.starts_with('/'))
}

fn spec_from_url(raw: &str) -> RemoteSpec {
    let (url, branch) = strip_github_tree_branch(raw);
    let repo_name = sanitize_repo_name(&url);
    RemoteSpec {
        url,
        repo_name,
        branch,
    }
}

fn parse_github_shorthand(s: &str, cwd: &Path) -> Option<RemoteSpec> {
    if s.starts_with(['.', '/', '~']) || cwd.join(s).exists() {
        return None;
    }
    let (owner, repo) = s.split_once('/')?;
    if repo.contains('/') || !is_valid_slug(owner) || !is_valid_slug(repo) {
        return None;
    }
    let repo_clean = repo.trim_end_matches(".git");
    Some(RemoteSpec {
        url: format!("https://github.com/{owner}/{repo_clean}.git"),
        repo_name: sanitize_repo_name(repo_clean),
        branch: None,
    })
}

/// Parse an online Git repository target (full URL, host/owner/repo, or GitHub owner/repo shorthand).
/// Returns `None` if `raw` should be treated as a local path.
pub fn parse_remote_spec(raw: &str, cwd: &Path) -> Option<RemoteSpec> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if is_explicit_url(s) {
        return Some(spec_from_url(s));
    }
    if KNOWN_HOSTS.iter().any(|prefix| s.starts_with(prefix)) {
        return Some(spec_from_url(&format!("https://{s}")));
    }
    parse_github_shorthand(s, cwd)
}

fn clean_clone_error(url: &str, code: i32, stderr: &str) -> WorldError {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("Cloning into "))
        .collect();
    let detail = if lines.is_empty() {
        format!("exit code {code}")
    } else {
        lines.join(" | ")
    };
    let lower = detail.to_ascii_lowercase();
    let hint = if lower.contains("not found") || lower.contains("authentication") {
        "\nHint: for a private repository, pass an SSH URL (git@github.com:owner/repo.git) or clone it locally first."
    } else {
        ""
    };
    WorldError::External(format!("Could not clone {url}: {detail}{hint}"))
}

fn clone_remote(spec: &RemoteSpec, opts: &CloneOptions) -> Result<(PathBuf, TempDir)> {
    let temp = tempfile::Builder::new().prefix("zsw-remote-").tempdir()?;
    let dest = temp.path().join(&spec.repo_name);
    let mut cmd = vec![
        "git".into(),
        "-c".into(),
        "core.hooksPath=/dev/null".into(),
        "clone".into(),
        "--single-branch".into(),
    ];
    if let Some(branch) = opts.branch.as_deref().or(spec.branch.as_deref()) {
        cmd.push("--branch".into());
        cmd.push(branch.into());
    }
    if let Some(depth) = opts.depth.filter(|d| *d > 0) {
        cmd.push("--depth".into());
        cmd.push(depth.to_string());
    }
    cmd.push(spec.url.clone());
    cmd.push(dest.to_string_lossy().into_owned());
    let mut env = BTreeMap::new();
    env.insert("GIT_TERMINAL_PROMPT".into(), "0".into());
    env.insert("GIT_LFS_SKIP_SMUDGE".into(), "1".into());
    let res = host::default_host().run_env(&cmd, &env, CLONE_TIMEOUT_SECS);
    if res.code != 0 {
        return Err(clean_clone_error(&spec.url, res.code, &res.err));
    }
    Ok((dest, temp))
}

/// Discover all Git repositories inside a directory (the directory itself or immediate children).
pub fn discover_repos_in_dir(dir: &Path) -> Result<Vec<String>> {
    if !dir.is_dir() {
        return Err(WorldError::InvalidInput(format!(
            "--dir path is not a directory: {}",
            dir.display()
        )));
    }
    let canon = |p: &Path| {
        p.canonicalize()
            .unwrap_or_else(|_| p.to_path_buf())
            .to_string_lossy()
            .into_owned()
    };
    if dir.join(".git").exists() {
        return Ok(vec![canon(dir)]);
    }
    let mut found: Vec<String> = std::fs::read_dir(dir)?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            if name.to_string_lossy().starts_with('.') {
                return None;
            }
            let p = entry.path();
            (p.is_dir() && p.join(".git").exists()).then(|| canon(&p))
        })
        .collect();
    found.sort();
    if found.is_empty() {
        return Err(WorldError::NotFound(format!(
            "No Git repositories found inside {}",
            dir.display()
        )));
    }
    Ok(found)
}

fn clone_batch(
    specs: &[RemoteSpec],
    opts: &CloneOptions,
    on_status: &(dyn Fn(&str) + Sync),
) -> Result<Vec<(PathBuf, TempDir)>> {
    let mut results = Vec::with_capacity(specs.len());
    for chunk in specs.chunks(4) {
        let batch: Vec<Result<(PathBuf, TempDir)>> = std::thread::scope(|s| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|spec| {
                    on_status(&format!("cloning {}...", spec.repo_name));
                    s.spawn(move || clone_remote(spec, opts))
                })
                .collect();
            handles
                .into_iter()
                .map(|h| {
                    h.join().unwrap_or_else(|_| {
                        Err(WorldError::External("clone thread panicked".into()))
                    })
                })
                .collect()
        });
        for item in batch {
            results.push(item?);
        }
    }
    Ok(results)
}

/// Resolve local paths, Git URLs/shorthands, and forge accounts with status reporting.
pub fn prepare_render_paths_with_status(
    raw_paths: &[String],
    opts: &CloneOptions,
    on_status: &(dyn Fn(&str) + Sync),
) -> Result<PreparedPaths> {
    let cwd = std::env::current_dir()?;
    let mut paths = Vec::with_capacity(raw_paths.len());
    let mut temp_dirs = Vec::new();
    let mut pending_remotes = Vec::new();
    for raw in raw_paths {
        if let Some(org) = parse_org_spec(raw, &cwd) {
            on_status(&format!("fetching repos for {org}..."));
            pending_remotes.extend(fetch_org_repos(&org, opts.max_repos)?);
        } else if let Some(spec) = parse_remote_spec(raw, &cwd) {
            pending_remotes.push(spec);
        } else {
            let abs = cwd.join(host::expand_tilde(raw));
            let resolved = abs
                .canonicalize()
                .unwrap_or(abs)
                .to_string_lossy()
                .into_owned();
            paths.push(resolved);
        }
    }
    for (dest, dir) in clone_batch(&pending_remotes, opts, on_status)? {
        paths.push(dest.to_string_lossy().into_owned());
        temp_dirs.push(dir);
    }
    Ok(PreparedPaths {
        paths,
        _temp_dirs: temp_dirs,
    })
}

/// Resolve local paths, Git URLs/shorthands, and forge accounts into directories.
pub fn prepare_render_paths(raw_paths: &[String], opts: &CloneOptions) -> Result<PreparedPaths> {
    prepare_render_paths_with_status(raw_paths, opts, &|_| {})
}
