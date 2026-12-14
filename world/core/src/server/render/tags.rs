//! Automatic Git tag milestone extraction and custom marker file merging for timeline replays.
use super::config::read_text_or_stdin;
use crate::{
    error::{Result, WorldError},
    host::{self, Host},
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

const MAX_TAGS_PER_REPO: usize = 40;

fn downsample_tags(tags: Vec<(String, String)>, cap: usize) -> Vec<(String, String)> {
    if tags.len() <= cap {
        return tags;
    }
    let stride = (tags.len() - 1) as f64 / (cap - 1) as f64;
    (0..cap)
        .map(|i| tags[((i as f64) * stride).round_ties_even() as usize].clone())
        .collect()
}

fn read_repo_tags(root: &str) -> Vec<(String, String)> {
    if !Path::new(root).is_dir() {
        return Vec::new();
    }
    let cmd = host::run_strings(&[
        "git",
        "-C",
        root,
        "for-each-ref",
        "--sort=creatordate",
        "--format=%(refname:short)%09%(creatordate:iso-strict)",
        "refs/tags",
    ]);
    let res = host::default_host().run(&cmd, None, 15, None);
    if res.code != 0 {
        return Vec::new();
    }
    let parsed: Vec<(String, String)> = res
        .out
        .lines()
        .filter_map(|line| {
            let (tag, at) = line.split_once('\t')?;
            let tag = tag.trim();
            let at = at.trim();
            (!tag.is_empty() && !at.is_empty()).then(|| (tag.to_owned(), at.to_owned()))
        })
        .collect();
    downsample_tags(parsed, MAX_TAGS_PER_REPO)
}

/// Extract Git tags from every repository checkout in `snapshot` and append them as `release` markers.
pub fn collect_git_tag_markers(snapshot: &mut Value) -> usize {
    let factories: Vec<(String, String)> = snapshot["factories"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let root = f["repoRoot"].as_str()?.to_owned();
            let repo_id = f["repoId"].as_str().unwrap_or(&root).to_owned();
            Some((root, repo_id))
        })
        .collect();
    if factories.is_empty() {
        return 0;
    }
    let Some(obj) = snapshot.as_object_mut() else {
        return 0;
    };
    let arr = obj
        .entry("markers")
        .or_insert_with(|| Value::Array(Vec::new()));
    let Some(markers) = arr.as_array_mut() else {
        return 0;
    };
    let mut existing: BTreeSet<String> = markers
        .iter()
        .filter_map(|m| m["id"].as_str().map(str::to_owned))
        .collect();
    let mut added = 0usize;
    for (root, repo_id) in factories {
        for (tag, at) in read_repo_tags(&root) {
            let id = format!("git-tag:{repo_id}:{tag}");
            if !existing.insert(id.clone()) {
                continue;
            }
            markers.push(json!({
                "id": id,
                "kind": "release",
                "repo": root,
                "repoId": repo_id,
                "at": at,
                "label": tag,
                "severity": "ok",
                "source": "git-tags",
            }));
            added += 1;
        }
    }
    added
}

fn resolve_marker_repo(marker: &mut Value, factories: &[Value]) {
    let Some(repo) = marker.get("repo").and_then(Value::as_str) else {
        return;
    };
    let found = factories.iter().find(|f| {
        ["factory", "repoId", "repoRoot", "checkoutRoot"]
            .iter()
            .any(|key| f[*key].as_str() == Some(repo))
    });
    if let Some(fac) = found {
        if let Some(repo_id) = fac["repoId"].as_str() {
            marker["repoId"] = json!(repo_id);
        }
        if let Some(root) = fac["repoRoot"].as_str() {
            marker["repo"] = json!(root);
        }
    }
}

/// Load a JSON array or JSONL file of markers and merge them into `snapshot["markers"]`.
pub fn merge_markers_file(path: &Path, snapshot: &mut Value) -> Result<usize> {
    let raw = read_text_or_stdin(path)?;
    let trimmed = raw.trim();
    let incoming: Vec<Value> = if trimmed.starts_with('[') {
        serde_json::from_str(trimmed).map_err(|err| {
            WorldError::InvalidInput(format!("Invalid markers JSON in {}: {err}", path.display()))
        })?
    } else {
        trimmed
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                serde_json::from_str(line).map_err(|err| {
                    WorldError::InvalidInput(format!(
                        "Invalid marker JSONL line in {}: {err}",
                        path.display()
                    ))
                })
            })
            .collect::<Result<Vec<_>>>()?
    };
    let factories = snapshot["factories"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let target = snapshot
        .as_object_mut()
        .ok_or_else(|| WorldError::InvalidInput("Snapshot root must be a JSON object".into()))?
        .entry("markers")
        .or_insert_with(|| Value::Array(Vec::new()));
    let arr = target.as_array_mut().ok_or_else(|| {
        WorldError::InvalidInput("Snapshot markers field must be an array".into())
    })?;
    let count = incoming.len();
    for mut item in incoming {
        resolve_marker_repo(&mut item, &factories);
        arr.push(item);
    }
    Ok(count)
}
