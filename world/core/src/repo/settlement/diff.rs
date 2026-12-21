use super::current_branch;
use crate::{
    host::expand_tilde,
    repo::{git_tools::git_text, loc::top_dir},
};
use serde_json::{Value, json};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

fn merge_base(root: &str, branch: &str) -> String {
    let origin = format!("origin/{branch}");
    [origin.as_str(), branch]
        .into_iter()
        .find_map(|reference| {
            git_text(root, &["merge-base", reference, "HEAD"], 5)
                .map(|out| out.trim().to_owned())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "HEAD".into())
}

struct Entry {
    path: String,
    added: i64,
    deleted: i64,
}

fn entry(line: &str) -> Option<Entry> {
    let mut fields = line.splitn(3, '\t');
    Some(Entry {
        added: fields.next()?.parse().unwrap_or(0),
        deleted: fields.next()?.parse().unwrap_or(0),
        path: fields.next()?.to_owned(),
    })
}

fn entries(root: &str, base: &str) -> Vec<Entry> {
    let mut rows: Vec<_> = git_text(root, &["diff", "--numstat", base], 10)
        .unwrap_or_default()
        .lines()
        .filter_map(entry)
        .collect();
    let seen: BTreeSet<_> = rows.iter().map(|r| r.path.clone()).collect();
    let untracked =
        git_text(root, &["ls-files", "--others", "--exclude-standard"], 5).unwrap_or_default();
    for path in untracked.lines().take(80).map(str::trim) {
        if !path.is_empty()
            && !path.starts_with('.')
            && !seen.contains(path)
            && !Path::new(root).join(path).is_symlink()
        {
            rows.push(Entry {
                path: path.to_owned(),
                added: 0,
                deleted: 0,
            });
        }
    }
    rows
}

#[derive(Default)]
struct Stats {
    files: usize,
    added: i64,
    deleted: i64,
}

fn folder_stats(rows: &[Entry], names: &[String]) -> Vec<Value> {
    let mut buckets = BTreeMap::new();
    for row in rows {
        let Some(name) = top_dir(&row.path) else {
            continue;
        };
        if !names.is_empty() && !names.iter().any(|n| n == name) {
            continue;
        }
        let bucket: &mut Stats = buckets.entry(name).or_default();
        bucket.files += 1;
        bucket.added += row.added;
        bucket.deleted += row.deleted;
    }
    let mut ranked: Vec<_> = buckets.into_iter().collect();
    ranked.sort_by_key(|(name, s)| (Reverse(s.files as i64 + s.added + s.deleted), *name));
    ranked
        .into_iter()
        .map(|(name, s)| json!({"name": name, "files": s.files, "added": s.added, "deleted": s.deleted}))
        .collect()
}

pub fn lane_diff(checkout: &str, base_branch: &str, folder_names: &[String]) -> Option<Value> {
    if checkout.is_empty() {
        return None;
    }
    let path = expand_tilde(checkout);
    if !path.exists() {
        return None;
    }
    let root = path.to_str()?;
    let branch = current_branch(root)?;
    let base = merge_base(
        root,
        if base_branch.is_empty() {
            "main"
        } else {
            base_branch
        },
    );
    let mut rows = entries(root, &base);
    if rows.is_empty() {
        return None;
    }
    let stats = folder_stats(&rows, folder_names);
    let folders: Vec<_> = stats.iter().map(|s| &s["name"]).collect();
    rows.sort_by(|a, b| {
        (Reverse(a.added + a.deleted), &a.path).cmp(&(Reverse(b.added + b.deleted), &b.path))
    });
    let top: Vec<_> = rows
        .iter()
        .take(5)
        .map(|r| json!({"path": r.path, "added": r.added, "deleted": r.deleted}))
        .collect();
    Some(json!({
        "branch": branch,
        "files": rows.len(),
        "added": rows.iter().map(|r| r.added).sum::<i64>(),
        "deleted": rows.iter().map(|r| r.deleted).sum::<i64>(),
        "folders": folders,
        "folderStats": stats,
        "topFiles": top,
    }))
}
