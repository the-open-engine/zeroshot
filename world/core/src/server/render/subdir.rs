//! Scopes a repository snapshot to a single monorepo subdirectory (`--subdir`).
use crate::{
    cache_io::iso_ms,
    error::{Result, WorldError},
    host::{self, Host},
    repo::loc::{count_bytes, dominant_stack, file_stack, major_stacks, path_kind},
};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

struct SubEvent {
    epoch: i64,
    dirs: BTreeSet<String>,
    delta: i64,
    dir_deltas: BTreeMap<String, i64>,
}

#[derive(Default)]
struct SubScan {
    total_loc: i64,
    files_by_dir: BTreeMap<String, i64>,
    loc_by_dir: BTreeMap<String, i64>,
    dir_stacks: BTreeMap<String, BTreeMap<String, i64>>,
    repo_stacks: BTreeMap<String, i64>,
}

pub fn normalize_subdir(raw: &str) -> Result<String> {
    let clean = raw.trim().trim_matches('/').replace('\\', "/");
    if clean.is_empty() || clean.starts_with('/') || clean.split('/').any(|p| p == ".." || p == ".")
    {
        return Err(WorldError::InvalidInput(format!(
            "Invalid --subdir path '{raw}'. Use a relative path inside the repository (e.g. packages/core)."
        )));
    }
    Ok(clean)
}

fn child_bucket(rel: &str) -> String {
    match rel.split_once('/') {
        Some((dir, _)) if !dir.is_empty() => dir.to_owned(),
        _ => "(root)".to_owned(),
    }
}

fn scan_subdir_file(base: &Path, path: &Path, scan: &mut SubScan) {
    let Ok(rel) = path.strip_prefix(base) else {
        return;
    };
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    if path_kind(&rel_str).is_none() {
        return;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return;
    };
    let Some(lines) = count_bytes(&bytes) else {
        return;
    };
    let bucket = child_bucket(&rel_str);
    scan.total_loc += lines;
    *scan.files_by_dir.entry(bucket.clone()).or_default() += 1;
    *scan.loc_by_dir.entry(bucket.clone()).or_default() += lines;
    if let Some(stack) = file_stack(&rel_str) {
        *scan.repo_stacks.entry(stack.to_owned()).or_default() += lines.max(1);
        *scan
            .dir_stacks
            .entry(bucket)
            .or_default()
            .entry(stack.to_owned())
            .or_default() += lines.max(1);
    }
}

fn walk_subdir(base: &Path, dir: &Path, scan: &mut SubScan) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.')
            || matches!(name_str.as_ref(), "node_modules" | "target" | "dist")
        {
            continue;
        }
        if path.is_dir() {
            walk_subdir(base, &path, scan);
        } else {
            scan_subdir_file(base, &path, scan);
        }
    }
}

fn parse_sub_event(block: &str, prefix: &str) -> Option<SubEvent> {
    let mut lines = block.lines();
    let header = lines.next()?;
    let epoch: i64 = header.split('\t').next()?.parse().ok()?;
    let mut ev = SubEvent {
        epoch,
        dirs: BTreeSet::new(),
        delta: 0,
        dir_deltas: BTreeMap::new(),
    };
    for line in lines {
        let mut parts = line.splitn(3, '\t');
        let add = parts.next().and_then(|v| v.parse::<i64>().ok());
        let del = parts.next().and_then(|v| v.parse::<i64>().ok());
        let Some(rel) = parts.next().and_then(|p| p.strip_prefix(prefix)) else {
            continue;
        };
        let delta = add.zip(del).map_or(0, |(a, d)| a - d);
        let bucket = child_bucket(rel);
        ev.dirs.insert(bucket.clone());
        ev.delta += delta;
        *ev.dir_deltas.entry(bucket).or_default() += delta;
    }
    Some(ev)
}

fn load_subdir_events(root: &str, subdir: &str) -> Vec<SubEvent> {
    let cmd = host::run_strings(&[
        "git",
        "-C",
        root,
        "log",
        "--reverse",
        "--topo-order",
        "--no-renames",
        "--format=%x00%at%x09%H",
        "--numstat",
        "--",
        subdir,
    ]);
    let res = host::default_host().run(&cmd, None, 60, None);
    if res.code != 0 {
        return Vec::new();
    }
    let prefix = format!("{subdir}/");
    res.out
        .split('\0')
        .filter_map(|block| parse_sub_event(block, &prefix))
        .collect()
}

fn sample_indices(len: usize, cap: usize) -> BTreeSet<usize> {
    if len <= cap {
        return (0..len).collect();
    }
    let stride = (len - 1) as f64 / (cap - 1) as f64;
    (0..cap)
        .map(|i| ((i as f64) * stride).round_ties_even() as usize)
        .collect()
}

fn build_timeline(events: &[SubEvent], scan: &SubScan) -> Vec<Value> {
    if events.is_empty() {
        return Vec::new();
    }
    let picks = sample_indices(events.len(), 72);
    let mut total_loc = 0i64;
    let mut commits: BTreeMap<String, usize> = BTreeMap::new();
    let mut loc: BTreeMap<String, i64> = BTreeMap::new();
    let mut raw_frames = Vec::new();
    for (idx, ev) in events.iter().enumerate() {
        total_loc = (total_loc + ev.delta).max(0);
        for d in &ev.dirs {
            *commits.entry(d.clone()).or_default() += 1;
        }
        for (d, delta) in &ev.dir_deltas {
            let entry = loc.entry(d.clone()).or_default();
            *entry = (*entry + *delta).max(0);
        }
        if picks.contains(&idx) {
            raw_frames.push((ev.epoch, idx + 1, total_loc, commits.clone(), loc.clone()));
        }
    }
    let logged_end = total_loc.max(1);
    raw_frames
        .into_iter()
        .map(|(epoch, total_commits, raw_loc, c_map, l_map)| {
            let scaled_total = if total_commits == events.len() {
                scan.total_loc
            } else {
                ((raw_loc as f64) * (scan.total_loc as f64 / logged_end as f64)).round() as i64
            };
            let mut folders = Map::new();
            for (name, count) in c_map {
                let target = scan.loc_by_dir.get(&name).copied().unwrap_or(0);
                let end_d = loc.get(&name).copied().unwrap_or(0).max(1);
                let cur_d = l_map.get(&name).copied().unwrap_or(0);
                let scaled = if total_commits == events.len() {
                    target
                } else {
                    ((cur_d as f64) * (target as f64 / end_d as f64)).round() as i64
                };
                folders.insert(name, json!({"commits": count, "loc": scaled.max(0)}));
            }
            json!({
                "at": iso_ms(epoch.checked_mul(1000)),
                "totalCommits": total_commits,
                "totalLoc": scaled_total.max(0),
                "folders": folders,
            })
        })
        .collect()
}

fn build_folders_json(scan: &SubScan) -> Vec<Value> {
    scan.files_by_dir
        .iter()
        .map(|(name, files)| {
            let loc = scan.loc_by_dir.get(name).copied().unwrap_or(0);
            let stack = scan.dir_stacks.get(name).and_then(dominant_stack);
            json!({
                "name": name,
                "files": files,
                "loc": loc,
                "stack": stack,
            })
        })
        .collect()
}

fn scope_one_factory(factory: &mut Value, subdir: &str) -> bool {
    let Some(root) = factory["repoRoot"].as_str().map(str::to_owned) else {
        return false;
    };
    let abs = Path::new(&root).join(subdir);
    if !abs.is_dir() {
        return false;
    }
    let mut scan = SubScan::default();
    walk_subdir(&abs, &abs, &mut scan);
    let events = load_subdir_events(&root, subdir);
    let timeline = build_timeline(&events, &scan);
    let folders = build_folders_json(&scan);
    let first_at = events
        .first()
        .and_then(|e| iso_ms(e.epoch.checked_mul(1000)));
    let last_at = events
        .last()
        .and_then(|e| iso_ms(e.epoch.checked_mul(1000)));
    let repo_name = factory["factory"].as_str().unwrap_or("repo").to_owned();
    factory["factory"] = json!(format!("{repo_name}/{subdir}"));
    factory["folders"] = json!(folders);
    factory["settlement"] = json!({
        "firstAt": first_at,
        "lastAt": last_at,
        "totalCommits": events.len(),
        "totalLoc": scan.total_loc,
        "stack": dominant_stack(&scan.repo_stacks),
        "stacks": major_stacks(&scan.repo_stacks),
        "historyComplete": true,
        "locComplete": true,
        "timeline": timeline,
        "commitDays": crate::repo::settlement::commit_days(events.iter().map(|e| e.epoch)),
    });
    true
}

/// Filter snapshot factories to the given monorepo subdirectory.
pub fn apply_subdir_scope(snapshot: &mut Value, raw_subdir: &str) -> Result<()> {
    let subdir = normalize_subdir(raw_subdir)?;
    let Some(factories) = snapshot["factories"].as_array_mut() else {
        return Err(WorldError::InvalidInput(
            "Snapshot has no factories.".into(),
        ));
    };
    let mut matched = 0usize;
    for fac in factories.iter_mut() {
        if scope_one_factory(fac, &subdir) {
            matched += 1;
        }
    }
    if matched == 0 {
        return Err(WorldError::InvalidInput(format!(
            "Subdirectory '{subdir}' was not found in any target repository."
        )));
    }
    Ok(())
}
