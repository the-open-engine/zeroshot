//! Checkout metadata sampled by background discovery, never by status handlers.
use super::git_tools::{GitInfo, git_info, git_text};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

pub fn canonical_root(root: &str) -> String {
    git_info(Path::new(root)).map_or_else(|| root.into(), |i| i.canonical_root)
}

/// A bound checkout inherits its town's resolved identity without losing its own worktree.
/// A separate clone needs both an explicit local lane and a matching remote alias.
/// A display-name match alone cannot replace another repository's identity.
pub(crate) fn bound_repository_id(info: &GitInfo, entry: Option<&Value>) -> String {
    entry
        .filter(|entry| {
            let root = entry["repoRoot"].as_str();
            if root.is_some_and(|root| canonical_root(root) == info.canonical_root) {
                return true;
            }
            let alias = root
                .and_then(super::git_tools::repository_id)
                .filter(|id| !id.starts_with("local:"))
                .or_else(|| {
                    entry["webUrl"]
                        .as_str()
                        .and_then(super::git_tools::remote_id)
                });
            alias.as_deref() == Some(info.repo_id.as_str())
                && entry["lanes"].as_array().is_some_and(|lanes| {
                    lanes.iter().any(|lane| {
                        lane["workspace"] != true
                            && lane["checkout"]
                                .as_str()
                                .is_some_and(|path| canonical_root(path) == info.canonical_root)
                    })
                })
        })
        .and_then(|entry| entry["repoId"].as_str())
        .filter(|id| !id.is_empty())
        .unwrap_or(&info.repo_id)
        .to_owned()
}

/// A run started from a repository instead of a local folder belongs to that repository's
/// checkout on the map. The remote alias remains usable when `repoId` is opaque, but
/// must identify one town. A bare name could be anyone's repository.
pub fn source_root(run: &Value, entries: &[Value]) -> Option<String> {
    let source = run["source"]["repository"].as_str()?.to_lowercase();
    if !source.contains('/') {
        return None;
    }
    let suffix = format!("/{source}");
    let identity = run["repoId"].as_str().filter(|id| !id.is_empty());
    let mut matching = entries.iter().filter(|e| {
        if let Some(id) = identity {
            return e["repoId"] == id;
        }
        e["repoId"]
            .as_str()
            .is_some_and(|id| id.to_lowercase().ends_with(&suffix))
            || e["webUrl"]
                .as_str()
                .and_then(super::git_tools::remote_id)
                .is_some_and(|id| id.to_lowercase().ends_with(&suffix))
    });
    let entry = matching.next()?;
    if matching.next().is_some() {
        return None;
    }
    entry
        .get("repoRoot")?
        .as_str()
        .filter(|root| !root.is_empty())
        .map(str::to_owned)
}

/// Snapshot-only contract: identity may be Git storage; local actions need a checkout.
/// An explicit null checkout disables actions, while old snapshots retain their fallback.
pub fn working_root(entry: &Value) -> Option<&str> {
    entry
        .get("checkoutRoot")
        .unwrap_or(&entry["repoRoot"])
        .as_str()
        .filter(|root| !root.is_empty())
}

pub fn selected_checkout(root: &str) -> Option<String> {
    let Some(info) = git_info(Path::new(root)) else {
        return Some(root.into());
    };
    if info.has_checkout {
        Some(info.checkout_root)
    } else {
        registered(root).into_iter().next()
    }
}

pub fn identity(info: &GitInfo) -> Value {
    json!({"checkoutRoot":info.checkout_root, "canonicalRepoRoot":info.canonical_root,
        "branch":info.branch, "worktree":info.is_worktree()})
}

/// The folder macOS guards that holds `path`, if any. A background process reading inside one
/// waits for the user to answer an access prompt.
fn guarded_folder(path: &Path, home: &Path) -> Option<PathBuf> {
    crate::host::protected_user_folder(path, home)
}

/// Registered linked checkouts keep their PR visible after the worker exits. Linked checkouts
/// in a guarded user folder are left out unless the repository is in that folder too, so
/// background discovery never asks for access to Documents for a tool's scratch worktree.
pub fn registered(root: &str) -> BTreeSet<String> {
    registered_for_home(root, &crate::host::home_dir())
}

fn registered_for_home(root: &str, home: &Path) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    let Some(info) = git_info(Path::new(root)) else {
        return paths;
    };
    let own = guarded_folder(Path::new(root), home);
    if info.has_checkout {
        paths.insert(info.checkout_root);
    }
    let directory = info.common_dir.join("worktrees");
    for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
        let Ok(pointer) = fs::read_to_string(entry.path().join("gitdir")) else {
            continue;
        };
        let target = entry.path().join(pointer.trim());
        if let Some(parent) = target
            .parent()
            .filter(|p| guarded_folder(p, home).is_none_or(|folder| Some(folder) == own))
            .and_then(|p| p.canonicalize().ok())
            .filter(|p| p.is_dir())
        {
            paths.insert(parent.to_string_lossy().into_owned());
        }
    }
    paths
}

pub fn sample(root: &str) -> Option<Value> {
    let info = git_info(Path::new(root))?;
    if !info.has_checkout {
        return None;
    }
    let mut value = identity(&info);
    let status = git_text(
        &info.checkout_root,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "--untracked-files=normal",
        ],
        5,
    );
    value["dirty"] = json!(status.map(|s| !s.trim().is_empty()));
    let ahead = git_text(
        &info.checkout_root,
        &["rev-list", "--count", "@{upstream}..HEAD"],
        5,
    )
    .and_then(|s| s.trim().parse::<u64>().ok());
    value["ahead"] = json!(ahead);
    value["unpushed"] = json!(ahead.map(|n| n > 0));
    value["upstreamKnown"] = json!(ahead.is_some());
    Some(value)
}

pub fn with_identity(mut item: Value, path: Option<&str>) -> Value {
    if let Some(info) = path.and_then(|p| git_info(Path::new(p)))
        && let (Some(item), Value::Object(fields)) = (item.as_object_mut(), identity(&info))
    {
        item.extend(fields);
    }
    item
}

#[cfg(test)]
mod tests;
