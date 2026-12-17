use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use regex::Regex;

mod identity;
pub use identity::remote_id;

use super::cache::Cache;
use crate::host::{Host, default_host, expand_tilde, run_strings};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitInfo {
    pub checkout_root: String,
    pub canonical_root: String,
    pub common_dir: PathBuf,
    pub git_dir: PathBuf,
    pub has_checkout: bool,
    pub branch: Option<String>,
    pub slug: Option<String>,
    pub repo_id: String,
}

impl GitInfo {
    pub fn is_worktree(&self) -> bool {
        self.git_dir != self.common_dir
    }
}

type ProbeCache<T> = LazyLock<Cache<String, (Instant, Option<T>)>>;

/// `git_info` reads files in the checkout. An `open` there can wait indefinitely: macOS holds a
/// background process's read of a guarded folder for the user's answer, and a hung mount never
/// answers. Reads that take longer than this are given up on so one checkout cannot stall a pass.
const INFO_DEADLINE: Duration = Duration::from_secs(3);
/// Checkouts whose read is still blocked. They are skipped until that read returns.
static BLOCKED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);
static ROOTS: ProbeCache<String> = LazyLock::new(Cache::new);
static INFOS: ProbeCache<GitInfo> = LazyLock::new(Cache::new);

pub fn clear_caches() {
    ROOTS.clear();
    INFOS.clear();
}

fn probe<T: Clone>(
    cache: &ProbeCache<T>,
    key: String,
    ttl: u64,
    fetch: impl FnOnce(&str) -> Option<T>,
) -> Option<T> {
    if let Some((at, value)) = cache.get(&key)
        && at.elapsed().as_secs() < ttl
    {
        return value;
    }
    let now = Instant::now();
    let value = fetch(&key);
    cache.put(key, (now, value.clone()));
    value
}

fn command(root: &str, args: &[&str]) -> Vec<String> {
    let mut cmd = run_strings(&["git", "-C", root]);
    cmd.extend(args.iter().map(|s| (*s).to_owned()));
    cmd
}

pub(super) fn git_text(root: &str, args: &[&str], timeout: u64) -> Option<String> {
    let result = default_host().run(&command(root, args), None, timeout, None);
    result.ok().then_some(result.out)
}

/// Count distinct authors of the displayed revision without exposing identities.
pub fn contributor_count(root: &str, head: &str) -> Option<usize> {
    if !matches!(head.len(), 40 | 64) || !head.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let authors = git_text(root, &["shortlog", "-sn", head, "--"], 3)?;
    Some(authors.lines().count())
}

fn trimmed(root: &str, args: &[&str]) -> Option<String> {
    let out = git_text(root, args, 5)?;
    let value = out.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn canonical_or_owned(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

fn find_checkout_dir(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let start = dir.canonicalize().ok()?;
    if !start.is_dir() {
        return None;
    }
    for anc in start.ancestors() {
        if is_common_dir(anc) && (!anc.ends_with(".git") || is_bare_dir(anc)) {
            return Some((anc.to_owned(), anc.to_owned()));
        }
        if anc.file_name().and_then(|n| n.to_str()) == Some(".git") {
            return None;
        }
        let dot_git = anc.join(".git");
        if dot_git.exists() {
            return Some((anc.to_path_buf(), dot_git));
        }
    }
    None
}

fn is_common_dir(dir: &Path) -> bool {
    dir.join("HEAD").is_file() && dir.join("objects").is_dir() && dir.join("config").is_file()
}

fn is_bare_dir(dir: &Path) -> bool {
    if !is_common_dir(dir) {
        return false;
    }
    let mut core = false;
    for line in fs::read_to_string(dir.join("config"))
        .unwrap_or_default()
        .lines()
    {
        let line = line.trim();
        if line.starts_with('[') {
            core = line.eq_ignore_ascii_case("[core]");
        } else if core
            && let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("bare")
        {
            return matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "true" | "yes" | "on" | "1"
            );
        }
    }
    false
}

fn resolve_git_dirs(dir: &Path, dot_git: &Path) -> Option<(PathBuf, PathBuf)> {
    let meta = fs::metadata(dot_git).ok()?;
    if meta.is_dir() {
        let git_dir = canonical_or_owned(dot_git);
        return Some((git_dir.clone(), git_dir));
    }
    let content = fs::read_to_string(dot_git).ok()?;
    let target = content.trim().strip_prefix("gitdir:")?.trim();
    let git_dir = canonical_or_owned(&dir.join(target));
    let common = fs::read_to_string(git_dir.join("commondir"))
        .ok()
        .map(|s| canonical_or_owned(&git_dir.join(s.trim())))
        .unwrap_or_else(|| git_dir.clone());
    Some((git_dir, common))
}

fn read_branch(git_dir: &Path) -> Option<String> {
    let raw = fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = raw.trim();
    if let Some(branch) = head.strip_prefix("ref: refs/heads/") {
        return Some(branch.to_owned());
    }
    (!head.is_empty()).then(|| "HEAD".to_owned())
}

fn parse_origin_url(raw: &str) -> Option<String> {
    let mut in_origin = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(['#', ';']) {
            continue;
        }
        if trimmed.starts_with('[') {
            in_origin = trimmed.eq_ignore_ascii_case(r#"[remote "origin"]"#);
            continue;
        }
        if in_origin
            && let Some((key, val)) = trimmed.split_once('=')
            && key.trim().eq_ignore_ascii_case("url")
        {
            return Some(val.trim().trim_matches('"').to_owned());
        }
    }
    None
}

fn config_origin_url(common: &Path, root: &str) -> Option<Option<String>> {
    let raw = fs::read_to_string(common.join("config")).ok()?;
    if let Some(url) = parse_origin_url(&raw) {
        return Some(Some(url));
    }
    if raw.contains("[include") {
        return Some(trimmed(root, &["remote", "get-url", "origin"]));
    }
    Some(None)
}

pub fn repo_root(path: &Path) -> Option<String> {
    if path.as_os_str().is_empty() {
        return None;
    }
    let path = expand_tilde(path.to_str()?);
    probe(&ROOTS, path.to_str()?.to_owned(), 300, |key| {
        find_checkout_dir(Path::new(key)).map(|(dir, _)| dir.to_string_lossy().into_owned())
    })
}

#[allow(clippy::expect_used)] // Literal pattern: compiling it cannot fail at runtime.
static REMOTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:(?:https?|ssh|git)://[^/\s]+/|[^/\s@:]+@[^/\s:]+:)(.+)$").expect("valid")
});

fn relative_slug(base: &str, remote: &str) -> String {
    let mut parts = Vec::new();
    for part in base.split('/').chain(remote.split('/')) {
        match part {
            "" | "." => (),
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts.join("/")
}

pub fn normalize_slug(url: &str, base_slug: Option<&str>) -> Option<String> {
    let raw = url.trim();
    if raw.chars().any(char::is_whitespace) {
        return None;
    }
    let path = if raw.starts_with("./") || raw.starts_with("../") {
        relative_slug(base_slug?, raw)
    } else {
        REMOTE.captures(raw)?.get(1)?.as_str().to_owned()
    };
    let clean = path
        .split(['?', '#'])
        .next()?
        .trim_matches('/')
        .to_ascii_lowercase();
    let parts: Vec<_> = clean
        .strip_suffix(".git")
        .unwrap_or(&clean)
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let valid = |p: &&str| {
        !matches!(*p, "." | "..")
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    (parts.len() >= 2 && parts.iter().all(valid)).then(|| parts.join("/"))
}

pub fn origin_slug(root: &str) -> Option<String> {
    let url = match find_checkout_dir(Path::new(root))
        .and_then(|(dir, dot_git)| resolve_git_dirs(&dir, &dot_git))
        .and_then(|(_, common)| config_origin_url(&common, root))
    {
        Some(url) => url?,
        None => trimmed(root, &["remote", "get-url", "origin"])?,
    };
    normalize_slug(&url, None)
}

/// Repository browser link from origin, resolved during background discovery only.
pub fn web_url(root: &str) -> Option<String> {
    let (_, common) = find_checkout_dir(Path::new(root))
        .and_then(|(dir, dot_git)| resolve_git_dirs(&dir, &dot_git))?;
    let raw = config_origin_url(&common, root)??;
    let mut url = identity::parse_remote(raw.trim())?;
    if !matches!(url.scheme(), "http" | "https" | "ssh" | "git") || url.host_str().is_none() {
        return None;
    }
    let path = url.path().trim_matches('/');
    let mut path = path.strip_suffix(".git").unwrap_or(path).to_owned();
    if path.is_empty() {
        return None;
    }
    if url.scheme() == "ssh"
        && url.host_str().is_some_and(|host| {
            host.eq_ignore_ascii_case("ssh.dev.azure.com")
                || host.eq_ignore_ascii_case("vs-ssh.visualstudio.com")
        })
    {
        // Azure's SSH host and v3 path differ from its repository browser URL.
        let parts: Vec<_> = path.split('/').collect();
        path = match parts.as_slice() {
            ["v3", org, project, repo] if !parts.contains(&"") => {
                format!("{org}/{project}/_git/{repo}")
            }
            _ => return None,
        };
        url = url::Url::parse("https://dev.azure.com/").ok()?;
    } else if matches!(url.scheme(), "ssh" | "git") {
        url = url::Url::parse(&format!("https://{}/", url.host()?)).ok()?;
    }
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    url.set_query(None);
    url.set_fragment(None);
    url.set_path(&path);
    Some(url.into())
}

fn probe_info(root: &str) -> Option<GitInfo> {
    let (checkout, dot_git) = find_checkout_dir(Path::new(root))?;
    let (git_dir, common) = resolve_git_dirs(&checkout, &dot_git)?;
    let canonical = common
        .parent()
        .filter(|_| common.ends_with(".git") && !is_bare_dir(&common))
        .unwrap_or(&common);
    let canonical_root = canonical.to_string_lossy().into_owned();
    let origin = config_origin_url(&common, &canonical_root).flatten();
    let slug = origin.as_deref().and_then(|u| normalize_slug(u, None));
    let repo_id = identity::repository_id(origin.as_deref(), &canonical_root);
    Some(GitInfo {
        checkout_root: checkout.to_string_lossy().into_owned(),
        branch: read_branch(&git_dir),
        slug,
        repo_id,
        canonical_root,
        has_checkout: checkout != git_dir,
        git_dir,
        common_dir: common,
    })
}

pub fn repository_id(root: &str) -> Option<String> {
    git_info(Path::new(root)).map(|info| info.repo_id)
}

pub fn git_info(path: &Path) -> Option<GitInfo> {
    if path.as_os_str().is_empty() {
        return None;
    }
    let target = expand_tilde(path.to_str()?);
    let dir = if target.is_file() {
        target.parent()?
    } else {
        &target
    };
    let key = dir.to_str()?.to_owned();
    if let Some((at, info)) = INFOS.get(&key)
        && at.elapsed().as_secs() < 60
    {
        return info;
    }
    let started = Instant::now();
    // A read past the deadline is not cached: its own thread caches the answer when it comes.
    let info = bounded_info(key.clone(), INFO_DEADLINE)?;
    INFOS.put(key, (started, info.clone()));
    info
}

/// `probe_info` on a helper thread, or `None` when it is still reading after `deadline`. A late
/// result is cached, and the checkout is read again only once the blocked read has returned.
fn bounded_info(dir: String, deadline: Duration) -> Option<Option<GitInfo>> {
    if BLOCKED.lock().contains(&dir) {
        return None;
    }
    let (tx, rx) = mpsc::channel();
    let key = dir.clone();
    thread::spawn(move || {
        let info = probe_info(&key);
        let mut blocked = BLOCKED.lock();
        if blocked.remove(&key) {
            INFOS.put(key, (Instant::now(), info.clone()));
        }
        let _ = tx.send(info);
    });
    if let Ok(info) = rx.recv_timeout(deadline) {
        return Some(info);
    }
    let mut blocked = BLOCKED.lock();
    // The thread sends while holding the lock, so a result is either here now or comes later.
    rx.try_recv().ok().or_else(|| {
        blocked.insert(dir);
        None
    })
}

pub fn commit_top_dirs(root: &str, sha: &str) -> Vec<String> {
    git_text(
        root,
        &["diff-tree", "--no-commit-id", "--name-only", "-r", sha],
        5,
    )
    .unwrap_or_default()
    .lines()
    .filter_map(|p| p.split_once('/').map(|(name, _)| name.to_owned()))
    .collect::<BTreeSet<_>>()
    .into_iter()
    .collect()
}

mod folders;
pub use folders::match_folder;
pub(crate) use folders::{is_ignored_work_path, is_relative_boundary, match_folder_under_root};

#[cfg(test)]
mod tests;
