use super::{Index, Route, basename, is_internal_data_path};
use crate::{
    agents::values::array,
    host,
    repo::git_tools::{GitInfo as Info, git_info, is_ignored_work_path},
};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

struct PathHit {
    real_count: usize,
    count: usize,
    rank: usize,
    info: Info,
    info_tier: u8,
    roots: Vec<String>,
}

#[derive(Default)]
pub(super) struct PathScan {
    targets: HashMap<String, PathHit>,
    unlisted: HashMap<String, PathHit>,
}

pub(super) fn clean_path(raw: &str) -> String {
    let slash = raw.replace('\\', "/");
    let stripped = if let Some(unc) = slash.strip_prefix("//?/UNC/") {
        format!("//{unc}")
    } else if let Some(local) = slash.strip_prefix("//?/") {
        local.to_owned()
    } else {
        slash
    };
    let bytes = stripped.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_lowercase() && bytes[1] == b':' {
        let mut out = String::with_capacity(stripped.len());
        out.push((bytes[0] as char).to_ascii_uppercase());
        out.push_str(&stripped[1..]);
        return out;
    }
    stripped
}

fn strip_root_alias<'a>(path: &'a Path, root: &str) -> Option<&'a Path> {
    if let Ok(rel) = path.strip_prefix(root) {
        return Some(rel);
    }
    if let Some(stripped) = root.strip_prefix("/private")
        && let Ok(rel) = path.strip_prefix(stripped)
    {
        return Some(rel);
    }
    if let Ok(unpriv) = path.strip_prefix("/private")
        && let Ok(rel) = unpriv.strip_prefix(root.trim_start_matches('/'))
    {
        return Some(rel);
    }
    None
}

fn normalize_rel_components(rel: &Path) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for c in rel.components() {
        match c {
            std::path::Component::Normal(s) => parts.push(s.to_str()?),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                parts.pop()?;
            }
            _ => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

pub(super) fn rel_path_under(raw: &str, roots: &[String]) -> Option<String> {
    let clean = clean_path(raw);
    let path = Path::new(&clean);
    roots
        .iter()
        .filter(|r| !r.is_empty())
        .filter_map(|r| {
            let root = clean_path(r);
            normalize_rel_components(strip_root_alias(path, &root)?)
        })
        .min_by_key(String::len)
}

pub(super) fn top_folder(rel: &str, folder_names: &[String]) -> Option<String> {
    let top = rel.split('/').next()?;
    folder_names.iter().find(|n| n.as_str() == top).cloned()
}

pub(super) fn is_bare_folder(rel: &str, folder_names: &[String]) -> bool {
    !rel.contains('/') && top_folder(rel, folder_names).is_some()
}

pub(super) fn pick_work_file(
    paths: &[Value],
    roots: &[String],
    folder_names: &[String],
) -> Option<String> {
    // A file counts only when it is there (a search pattern is not work); a folder counts only as the top folder a
    // command ran in, such as `cd web`, which places the agent without naming its file.
    let rels: Vec<String> = paths
        .iter()
        .rev()
        .filter_map(Value::as_str)
        .filter_map(|p| match super::trail::real_file(p, None) {
            Some(real) => rel_path_under(&real, roots).or_else(|| rel_path_under(p, roots)),
            None => rel_path_under(p, roots)
                .filter(|rel| is_bare_folder(rel, folder_names) && Path::new(p).is_dir()),
        })
        .filter(|rel| !is_ignored_work_path(rel))
        .collect();
    rels.iter()
        .find(|rel| !is_bare_folder(rel, folder_names))
        .or_else(|| rels.first())
        .cloned()
}

pub(super) fn pick_edit_file(
    edits: &[Value],
    roots: &[String],
    folder_names: &[String],
) -> Option<String> {
    for raw in edits.iter().rev().filter_map(Value::as_str) {
        let trimmed = clean_path(raw.trim().trim_matches(['"', '\'']));
        if trimmed.is_empty() {
            continue;
        }
        let rel = if trimmed.starts_with('/') || Path::new(&trimmed).is_absolute() {
            rel_path_under(&trimmed, roots)
        } else {
            normalize_rel_components(Path::new(&trimmed))
        };
        if let Some(rel) = rel
            && !is_ignored_work_path(&rel)
            && !is_bare_folder(&rel, folder_names)
        {
            return Some(rel);
        }
    }
    None
}

fn path_info_tier(raw: &str, info: &Info) -> u8 {
    let clean = clean_path(raw);
    let root = clean_path(&info.checkout_root);
    let Some(stripped) = strip_root_alias(Path::new(&clean), &root) else {
        return 1;
    };
    match normalize_rel_components(stripped) {
        Some(rel) if is_ignored_work_path(&rel) => 0,
        None => 1,
        Some(_) => 2,
    }
}

struct PathSample {
    rank: usize,
    info: Info,
    tier: u8,
    vote: bool,
}

impl PathScan {
    fn should_upgrade_info(hit: &PathHit, sample: &PathSample) -> bool {
        sample.tier > hit.info_tier
            && (hit.info_tier == 0
                || !hit.info.is_worktree()
                || hit.info.checkout_root == sample.info.checkout_root)
    }

    fn record(map: &mut HashMap<String, PathHit>, key: String, sample: PathSample) {
        let root = sample.info.checkout_root.clone();
        let is_real = sample.tier > 0;
        if let Some(hit) = map.get_mut(&key) {
            if sample.vote {
                hit.count += 1;
                if is_real {
                    hit.real_count += 1;
                }
            }
            if !hit.roots.contains(&root) {
                hit.roots.push(root);
            }
            if Self::should_upgrade_info(hit, &sample) {
                hit.info = sample.info;
                hit.info_tier = sample.tier;
            }
            return;
        }
        if !sample.vote {
            return;
        }
        map.insert(
            key,
            PathHit {
                real_count: usize::from(is_real),
                count: 1,
                rank: sample.rank,
                info: sample.info,
                info_tier: sample.tier,
                roots: vec![root],
            },
        );
    }

    fn best<'a>(
        map: &'a HashMap<String, PathHit>,
        skip: Option<&str>,
    ) -> Option<(&'a str, &'a PathHit)> {
        map.iter()
            .filter(|(k, _)| skip != Some(k.as_str()))
            .max_by_key(|(_, hit)| {
                (
                    hit.real_count > 0,
                    hit.real_count,
                    hit.count,
                    std::cmp::Reverse(hit.rank),
                )
            })
            .map(|(k, hit)| (k.as_str(), hit))
    }

    fn record_vote(
        map: &mut HashMap<String, PathHit>,
        votes: &mut usize,
        key: String,
        sample: (usize, Info, u8),
    ) {
        let (rank, info, tier) = sample;
        let vote = tier == 0 || *votes < 12;
        if tier > 0 {
            *votes += 1;
        }
        Self::record(
            map,
            key,
            PathSample {
                rank,
                info,
                tier,
                vote,
            },
        );
    }

    pub(super) fn scan(index: &Index, agent: &Value) -> Self {
        let mut scan = Self::default();
        let mut cache: HashMap<&Path, Option<Info>> = HashMap::new();
        let (mut target_votes, mut unlisted_votes) = (0usize, 0usize);
        for (rank, raw) in array(&agent["_paths"])
            .iter()
            .rev()
            .filter_map(Value::as_str)
            .enumerate()
        {
            let Some(parent) = existing_parent(raw) else {
                continue;
            };
            let Some(info) = cache
                .entry(parent)
                .or_insert_with(|| git_info(parent))
                .clone()
            else {
                continue;
            };
            if crate::repo::homebrew::is_installation(Path::new(&info.canonical_root)) {
                continue;
            }
            let tier = path_info_tier(raw, &info);
            if let Some(name) = index.target(&info) {
                Self::record_vote(
                    &mut scan.targets,
                    &mut target_votes,
                    name.clone(),
                    (rank, info, tier),
                );
            } else if !is_internal_data_path(&info.canonical_root) {
                let key = info.canonical_root.clone();
                Self::record_vote(
                    &mut scan.unlisted,
                    &mut unlisted_votes,
                    key,
                    (rank, info, tier),
                );
            }
        }
        scan
    }
}

fn hit_beats_cwd(hit: &PathHit, cwd_hit: Option<&PathHit>) -> bool {
    let cwd_real = cwd_hit.map_or(0, |h| h.real_count);
    let cwd_count = cwd_hit.map_or(0, |h| h.count);
    (hit.real_count, hit.count) > (cwd_real, cwd_count)
}

fn merge_cwd_roots(hit: Option<&PathHit>, cwd_info: Option<&Info>) -> Vec<String> {
    let mut roots = hit.map(|h| h.roots.clone()).unwrap_or_default();
    if let Some(ci) = cwd_info
        && !roots.contains(&ci.checkout_root)
    {
        roots.push(ci.checkout_root.clone());
    }
    roots
}

fn routed_hit(target: Option<&str>, hit: &PathHit, cwd: &str) -> Route {
    Route {
        target: target.map(str::to_owned),
        info: Some(hit.info.clone()),
        from: basename(cwd),
        checkout_roots: hit.roots.clone(),
    }
}

pub(super) fn resolve_with_cwd_target(
    name: String,
    cwd_info: Option<Info>,
    cwd: &str,
    scan: &PathScan,
) -> Route {
    let cwd_hit = scan.targets.get(&name);
    if let Some((other, hit)) = PathScan::best(&scan.targets, Some(&name))
        && hit_beats_cwd(hit, cwd_hit)
    {
        return routed_hit(Some(other), hit, cwd);
    }
    let checkout_roots = merge_cwd_roots(cwd_hit, cwd_info.as_ref());
    let info = match (cwd_hit, cwd_info) {
        (Some(h), Some(ci)) if ci.is_worktree() && h.info_tier < 2 => Some(ci),
        (Some(h), _) => Some(h.info.clone()),
        (None, ci) => ci,
    };
    Route {
        target: Some(name),
        info,
        from: None,
        checkout_roots,
    }
}

pub(super) fn resolve_without_cwd_target(
    cwd_info: Option<Info>,
    cwd: &str,
    scan: &PathScan,
) -> Route {
    if let Some((target, hit)) = PathScan::best(&scan.targets, None) {
        return routed_hit(Some(target), hit, cwd);
    }
    let cwd_key = cwd_info.as_ref().map(|i| i.canonical_root.as_str());
    let cwd_hit = cwd_key.and_then(|k| scan.unlisted.get(k));
    if let Some((_, hit)) = PathScan::best(&scan.unlisted, cwd_key)
        && hit_beats_cwd(hit, cwd_hit)
    {
        return routed_hit(None, hit, cwd);
    }
    let checkout_roots = merge_cwd_roots(cwd_hit, cwd_info.as_ref());
    Route {
        target: None,
        info: cwd_info,
        from: None,
        checkout_roots,
    }
}

fn existing_parent(raw: &str) -> Option<&Path> {
    let path = Path::new(raw);
    if host::is_protected_user_path(path) {
        return None;
    }
    let probe = if path.is_dir() { path } else { path.parent()? };
    probe
        .ancestors()
        .take(5)
        .find(|p| !host::is_protected_user_path(p) && p.exists())
}
