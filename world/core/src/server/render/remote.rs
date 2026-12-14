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
    if let Some((base, rest)) = url.split_once("/tree/") {
        let branch = rest.trim_matches('/');
        if !branch.is_empty() {
            return (base.to_owned(), Some(branch.to_owned()));
        }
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

/// Parse a GitHub organization or user target (`@org`, `github.com/org`, `https://github.com/org`).
pub fn parse_org_spec(raw: &str, cwd: &Path) -> Option<String> {
    let s = raw.trim().trim_end_matches('/');
    if s.is_empty() || cwd.join(s).exists() {
        return None;
    }
    if let Some(name) = s.strip_prefix('@') {
        return is_valid_slug(name).then(|| name.to_owned());
    }
    let rest = s
        .strip_prefix("https://github.com/")
        .or_else(|| s.strip_prefix("http://github.com/"))
        .or_else(|| s.strip_prefix("github.com/"))?;
    (!rest.contains('/') && is_valid_slug(rest)).then(|| rest.to_owned())
}

fn fetch_github_json(url: &str) -> Option<serde_json::Value> {
    let cmd = host::run_strings(&[
        "curl",
        "-fsSL",
        "-H",
        "Accept: application/vnd.github+json",
        "-H",
        "User-Agent: zeroshot-world",
        url,
    ]);
    let res = host::default_host().run(&cmd, None, 20, None);
    (res.code == 0)
        .then(|| serde_json::from_str(&res.out).ok())
        .flatten()
}

/// The `limit` most-starred public non-fork, non-archived repositories, skipping `.github` unless
/// nothing else exists. Accepts a repository list or a search response (`items`).
pub(crate) fn extract_org_repos(payload: &serde_json::Value, limit: usize) -> Vec<RemoteSpec> {
    let listed = payload.get("items").unwrap_or(payload);
    let mut eligible: Vec<&serde_json::Value> = listed
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| {
            r["fork"].as_bool() != Some(true)
                && r["archived"].as_bool() != Some(true)
                && r["clone_url"].as_str().is_some()
        })
        .collect();
    // Stable: equal star counts keep the API's order.
    eligible.sort_by_key(|r| std::cmp::Reverse(r["stargazers_count"].as_u64().unwrap_or(0)));
    let non_meta: Vec<&serde_json::Value> = eligible
        .iter()
        .copied()
        .filter(|r| r["name"].as_str() != Some(".github"))
        .collect();
    let chosen = if non_meta.is_empty() {
        eligible
    } else {
        non_meta
    };
    chosen
        .into_iter()
        .take(limit)
        .filter_map(|r| {
            let url = r["clone_url"].as_str()?.to_owned();
            let repo_name = r["name"]
                .as_str()
                .map(sanitize_repo_name)
                .unwrap_or_else(|| sanitize_repo_name(&url));
            Some(RemoteSpec {
                url,
                repo_name,
                branch: None,
            })
        })
        .collect()
}

/// Fetch the most-starred public non-fork repositories of a GitHub organization or user.
///
/// Repository search ranks the whole account by stars; the account listing (100 most recently
/// pushed, ranked by stars here) is the fallback when search is unavailable or rate limited.
pub fn fetch_org_repos(org: &str, max_repos: usize) -> Result<Vec<RemoteSpec>> {
    let limit = if max_repos == 0 {
        8
    } else {
        max_repos.clamp(1, 24)
    };
    let search_url = format!(
        "https://api.github.com/search/repositories?q=user:{org}+fork:false+archived:false&sort=stars&order=desc&per_page={}",
        limit + 1
    );
    let org_url =
        format!("https://api.github.com/orgs/{org}/repos?type=public&sort=pushed&per_page=100");
    let user_url =
        format!("https://api.github.com/users/{org}/repos?type=public&sort=pushed&per_page=100");
    let searched = fetch_github_json(&search_url)
        .map(|payload| extract_org_repos(&payload, limit))
        .filter(|repos| !repos.is_empty());
    if let Some(repos) = searched {
        return Ok(repos);
    }
    let payload = fetch_github_json(&org_url)
        .or_else(|| fetch_github_json(&user_url))
        .ok_or_else(|| {
            WorldError::External(format!(
                "Could not list public GitHub repositories for '{org}'."
            ))
        })?;
    let repos = extract_org_repos(&payload, limit);
    if repos.is_empty() {
        return Err(WorldError::NotFound(format!(
            "No public non-fork repositories found for '{org}'."
        )));
    }
    Ok(repos)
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

/// Resolve local paths, online Git repo URLs/shorthands, and `@org` targets with status reporting.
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
            on_status(&format!("fetching repos for @{org}..."));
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

/// Resolve a mix of local paths, online Git repo URLs/shorthands, and `@org` targets into directories.
pub fn prepare_render_paths(raw_paths: &[String], opts: &CloneOptions) -> Result<PreparedPaths> {
    prepare_render_paths_with_status(raw_paths, opts, &|_| {})
}
