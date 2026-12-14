//! Persisted repository/factory target list and visibility preferences under `~/.config/zeroshot-world/`.
pub mod suggest;

use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use crate::{
    error::{Result, WorldError},
    host,
    repo::{self, checkouts::canonical_root},
};

pub use suggest::{RepoSuggestion, browse_folder, can_browse_folder, suggest_repos};

const TARGETS_HEADER: &str =
    "# One factory.toml or git repo directory per line; `zeroshot-world` shows them all.";
const HIDDEN_HEADER: &str =
    "# One repository path or settlement name per line hidden from the zeroshot-world map.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedTarget {
    pub path: String,
    pub name: String,
    pub kind: &'static str,
}

pub fn default_config_dir() -> PathBuf {
    host::home_dir().join(".config/zeroshot-world")
}

pub fn targets_path(dir: &Path) -> PathBuf {
    dir.join("targets")
}

pub fn hidden_path(dir: &Path) -> PathBuf {
    dir.join("hidden")
}

fn read_lines(path: &Path) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for line in fs::read_to_string(path).unwrap_or_default().lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if seen.insert(trimmed.to_owned()) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

pub fn read_targets_in(dir: &Path) -> Vec<String> {
    let path = targets_path(dir);
    // An existing, empty list means the user cleared their last saved repository.
    if matches!(path.try_exists(), Ok(false)) && dir == default_config_dir() {
        return read_lines(&host::home_dir().join(".config/zeroshot-factory/factories"));
    }
    read_lines(&path)
}

pub fn read_hidden_in(dir: &Path) -> Vec<String> {
    read_lines(&hidden_path(dir))
}

fn normalize_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.starts_with('/') || trimmed.starts_with('~') {
        let expanded = host::expand_tilde(trimmed);
        return canonical_root(&expanded.to_string_lossy());
    }
    trimmed.to_owned()
}

fn same_target(a: &str, b: &str) -> bool {
    a == b || normalize_key(a) == normalize_key(b)
}

// Keep a stable lock file separate from the two files replaced by atomic rename.
// Holding its handle serializes the whole read/modify/write, including promotion.
fn lock_config(dir: &Path) -> Result<fs::File> {
    fs::create_dir_all(dir)?;
    let file = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("targets.lock"))?;
    file.lock()?;
    Ok(file)
}

fn write_entries(path: &Path, default_header: &str, entries: &[String]) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let existing = match fs::read_to_string(path) {
        Ok(existing) => existing,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(err.into()),
    };
    let mut lines: Vec<String> = existing
        .lines()
        .take_while(|line| {
            let t = line.trim();
            t.is_empty() || t.starts_with('#')
        })
        .map(str::to_owned)
        .collect();
    if lines.is_empty() {
        lines.push(default_header.to_owned());
    }
    let mut seen = BTreeSet::new();
    for entry in entries {
        let trimmed = entry.trim();
        if !trimmed.is_empty() && seen.insert(normalize_key(trimmed)) {
            lines.push(trimmed.to_owned());
        }
    }
    let mut content = lines.join("\n");
    content.push('\n');
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(content.as_bytes())?;
    tmp.persist(path).map_err(|err| err.error)?;
    Ok(())
}

fn label_for(path: &Path, kind: &str) -> String {
    let picked = if kind == "factory" {
        path.parent().and_then(Path::file_name)
    } else {
        path.file_name()
    };
    picked
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

pub fn validate_target(raw: &str) -> Result<ValidatedTarget> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(WorldError::InvalidInput("Enter a repository path".into()));
    }
    let expanded = host::expand_tilde(trimmed);
    if !expanded.exists() {
        return Err(WorldError::NotFound(format!(
            "Path does not exist: {trimmed}"
        )));
    }
    if expanded.is_file() {
        if expanded.extension().is_some_and(|ext| ext == "toml") {
            let canon = expanded.canonicalize().unwrap_or(expanded);
            let name = label_for(&canon, "factory");
            return Ok(ValidatedTarget {
                path: canon.to_string_lossy().into_owned(),
                name,
                kind: "factory",
            });
        }
        if let Some(root) = expanded.parent().and_then(repo::repo_root) {
            let canon = canonical_root(&root);
            return Ok(ValidatedTarget {
                name: label_for(Path::new(&canon), "repo"),
                path: canon,
                kind: "repo",
            });
        }
        return Err(WorldError::InvalidInput(
            "File must be a factory.toml or inside a Git repository".into(),
        ));
    }
    if let Some(root) = repo::repo_root(&expanded) {
        let canon = canonical_root(&root);
        return Ok(ValidatedTarget {
            name: label_for(Path::new(&canon), "repo"),
            path: canon,
            kind: "repo",
        });
    }
    let factory_toml = expanded.join("factory.toml");
    if factory_toml.is_file() {
        let canon = factory_toml.canonicalize().unwrap_or(factory_toml);
        let name = label_for(&canon, "factory");
        return Ok(ValidatedTarget {
            path: canon.to_string_lossy().into_owned(),
            name,
            kind: "factory",
        });
    }
    Err(WorldError::InvalidInput(
        "Folder is not a Git repository (no .git found)".into(),
    ))
}

pub fn add_target_in(dir: &Path, raw: &str) -> Result<(ValidatedTarget, Vec<String>)> {
    let validated = validate_target(raw)?;
    let _lock = lock_config(dir)?;
    let mut targets = read_targets_in(dir);
    if !targets.iter().any(|t| same_target(t, &validated.path)) {
        targets.push(validated.path.clone());
        write_entries(&targets_path(dir), TARGETS_HEADER, &targets)?;
    }
    let mut hidden = read_hidden_in(dir);
    let before = hidden.len();
    hidden.retain(|h| !same_target(h, &validated.path) && h != &validated.name);
    if hidden.len() != before {
        write_entries(&hidden_path(dir), HIDDEN_HEADER, &hidden)?;
    }
    Ok((validated, hidden))
}

pub fn remove_target_in(dir: &Path, raw: &str, also_hide: bool) -> Result<(bool, Vec<String>)> {
    let key = normalize_key(raw);
    if key.is_empty() {
        return Err(WorldError::InvalidInput("Missing target".into()));
    }
    let _lock = lock_config(dir)?;
    let mut targets = read_targets_in(dir);
    let before = targets.len();
    targets.retain(|t| !same_target(t, &key));
    let removed = targets.len() != before;
    if removed {
        write_entries(&targets_path(dir), TARGETS_HEADER, &targets)?;
    }
    let mut hidden = read_hidden_in(dir);
    if also_hide {
        if !hidden.iter().any(|h| same_target(h, &key)) {
            hidden.push(key);
            write_entries(&hidden_path(dir), HIDDEN_HEADER, &hidden)?;
        }
    } else {
        let h_before = hidden.len();
        hidden.retain(|h| !same_target(h, &key));
        if hidden.len() != h_before {
            write_entries(&hidden_path(dir), HIDDEN_HEADER, &hidden)?;
        }
    }
    Ok((removed, hidden))
}

fn promote_target_in(dir: &Path, key: &str) -> Result<bool> {
    let Ok(valid) = validate_target(key) else {
        return Ok(false);
    };
    let mut targets = read_targets_in(dir);
    if targets.iter().any(|t| same_target(t, &valid.path)) {
        return Ok(false);
    }
    targets.push(valid.path);
    write_entries(&targets_path(dir), TARGETS_HEADER, &targets)?;
    Ok(true)
}

pub fn set_visibility_in(
    dir: &Path,
    raw_target: &str,
    visible: bool,
    promote: bool,
) -> Result<(Vec<String>, bool)> {
    let key = normalize_key(raw_target);
    if key.is_empty() {
        return Err(WorldError::InvalidInput("Missing target".into()));
    }
    let _lock = lock_config(dir)?;
    let mut hidden = read_hidden_in(dir);
    let mut targets_changed = false;
    if visible {
        let before = hidden.len();
        hidden.retain(|h| !same_target(h, &key));
        if hidden.len() != before {
            write_entries(&hidden_path(dir), HIDDEN_HEADER, &hidden)?;
        }
        if promote {
            targets_changed = promote_target_in(dir, &key)?;
        }
    } else if !hidden.iter().any(|h| same_target(h, &key)) {
        hidden.push(key);
        write_entries(&hidden_path(dir), HIDDEN_HEADER, &hidden)?;
    }
    Ok((hidden, targets_changed))
}

pub fn clear_hidden_in(dir: &Path) -> Result<Vec<String>> {
    let _lock = lock_config(dir)?;
    let hidden = Vec::new();
    if hidden_path(dir).exists() {
        write_entries(&hidden_path(dir), HIDDEN_HEADER, &hidden)?;
    }
    Ok(hidden)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{Host, default_host, run_strings};

    fn make_repo(dir: &Path) -> String {
        fs::create_dir_all(dir).unwrap();
        assert!(
            default_host()
                .run(
                    &run_strings(&["git", "init", "-q", "-b", "main"]),
                    Some(dir),
                    10,
                    None
                )
                .ok()
        );
        dir.canonicalize().unwrap().to_string_lossy().into_owned()
    }

    #[test]
    fn concurrent_visibility_updates_keep_every_choice() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = tmp.path();
        let names: Vec<_> = (0..12).map(|i| format!("repo-{i:02}")).collect();
        let start = std::sync::Barrier::new(names.len());
        std::thread::scope(|scope| {
            for name in &names {
                scope.spawn(|| {
                    start.wait();
                    set_visibility_in(cfg, name, false, false).unwrap();
                });
            }
        });
        let mut hidden = read_hidden_in(cfg);
        hidden.sort();
        assert_eq!(hidden, names);
    }

    #[test]
    fn add_hide_promote_and_remove_targets_persist_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = tmp.path().join("cfg");
        let repo_a = make_repo(&tmp.path().join("alpha"));
        let repo_b = make_repo(&tmp.path().join("beta"));

        let (added, hidden) = add_target_in(&cfg, &repo_a).unwrap();
        assert_eq!(added.path, repo_a);
        assert_eq!(added.name, "alpha");
        assert_eq!(added.kind, "repo");
        assert!(hidden.is_empty());
        assert_eq!(read_targets_in(&cfg), vec![repo_a.clone()]);

        let (hidden, changed) = set_visibility_in(&cfg, &repo_a, false, false).unwrap();
        assert!(!changed);
        assert_eq!(hidden, vec![repo_a.clone()]);

        let (hidden, changed) = set_visibility_in(&cfg, &repo_b, true, true).unwrap();
        assert!(changed);
        assert_eq!(hidden, vec![repo_a.clone()]);
        assert_eq!(read_targets_in(&cfg), vec![repo_a.clone(), repo_b.clone()]);

        let (removed, hidden) = remove_target_in(&cfg, &repo_a, false).unwrap();
        assert!(removed);
        assert!(hidden.is_empty());
        assert_eq!(read_targets_in(&cfg), vec![repo_b]);
    }

    #[test]
    fn suggest_repos_finds_siblings_and_skips_protected_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let repos = home.join("repos");
        let existing = make_repo(&repos.join("alpha"));
        let sibling = make_repo(&repos.join("beta"));
        let worktree = repos.join("beta-wt");
        fs::create_dir_all(&worktree).unwrap();
        fs::write(
            worktree.join(".git"),
            "gitdir: ../beta/.git/worktrees/beta-wt\n",
        )
        .unwrap();
        let _secret = make_repo(&home.join("Documents/secret"));

        let items =
            suggest::suggest_repos_for_home("", std::slice::from_ref(&existing), &home, None);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "beta");
        assert_eq!(items[0].path, sibling);

        let path_items = suggest::suggest_repos_for_home(
            &format!("{}/", repos.display()),
            &[existing],
            &home,
            None,
        );
        assert_eq!(path_items.len(), 2);
        assert!(
            path_items
                .iter()
                .any(|i| i.name == "beta" && !i.already_added)
        );
        assert!(
            path_items
                .iter()
                .any(|i| i.name == "alpha" && i.already_added)
        );
    }
}
