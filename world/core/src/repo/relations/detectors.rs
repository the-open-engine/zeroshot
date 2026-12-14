use super::{RelationDetector, RepoDescriptor, Signals, normalize_slug};
use crate::repo::{
    cache::{Cache, DiskCache},
    git_tools::git_text,
};
use regex::Regex;
use serde_json::json;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

pub struct SubmoduleDetector;
pub struct SlugReferenceDetector;

type ModuleKey = (String, String, String);
type RefKey = (String, String, Vec<String>);
static MODULES: LazyLock<Cache<ModuleKey, Signals>> = LazyLock::new(Cache::new);
static REFERENCES: LazyLock<Cache<RefKey, Signals>> = LazyLock::new(Cache::new);
static RELATIONS_DISK: DiskCache = DiskCache::new("relations-cache.json");

fn disk_signals(key: &str) -> Option<Signals> {
    serde_json::from_value(RELATIONS_DISK.get(key)?).ok()
}

type Section = BTreeMap<String, String>;
fn sections(text: &str) -> Option<BTreeMap<String, Section>> {
    let mut sections = BTreeMap::new();
    let mut name = None;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with([';', '#']) {
            continue;
        }
        if let Some(tail) = line.strip_prefix('[') {
            let (section, _) = tail.split_once(']')?;
            name = Some(section.to_owned());
        } else {
            let (attr, val) = line.split_once(['=', ':'])?;
            let section: &mut Section = sections.entry(name.clone()?).or_default();
            section.insert(attr.trim().to_lowercase(), val.trim().to_owned());
        }
    }
    Some(sections)
}

fn modules(text: &str, base: &str) -> Signals {
    let Some(sections) = sections(text) else {
        return text
            .lines()
            .filter_map(|line| {
                let (key, val) = line.split_once('=')?;
                if !key.trim().eq_ignore_ascii_case("url") {
                    return None;
                }
                Some((normalize_slug(val, Some(base))?, Vec::new()))
            })
            .collect();
    };
    let mut found: Signals = Signals::new();
    for (_, attrs) in sections
        .iter()
        .filter(|(name, _)| name.to_ascii_lowercase().starts_with("submodule"))
    {
        let Some(slug) = attrs
            .get("url")
            .and_then(|url| normalize_slug(url, Some(base)))
        else {
            continue;
        };
        let paths = found.entry(slug).or_default();
        paths.extend(attrs.get("path").filter(|p| !p.is_empty()).cloned());
    }
    for paths in found.values_mut() {
        paths.sort();
        paths.dedup();
    }
    found
}

impl RelationDetector for SubmoduleDetector {
    fn kind(&self) -> &'static str {
        "submodule"
    }

    fn scan(&self, repo: &RepoDescriptor, _: &[String]) -> Signals {
        let key = (repo.root.clone(), repo.head.clone(), repo.slug.clone());
        if let Some(cached) = MODULES.get(&key) {
            return cached;
        }
        let disk_key = format!("mod:{}:{}:{}", repo.root, repo.head, repo.slug);
        if let Some(cached) = disk_signals(&disk_key) {
            MODULES.put(key, cached.clone());
            return cached;
        }
        let text = git_text(
            &repo.root,
            &["show", &format!("{}:.gitmodules", repo.head)],
            5,
        );
        let found = text.map(|s| modules(&s, &repo.slug)).unwrap_or_default();
        MODULES.put(key, found.clone());
        RELATIONS_DISK.put(disk_key, json!(found));
        found
    }
}

/// `None` when the alternation exceeds the regex size limit.
fn pattern(others: &[String]) -> Option<Regex> {
    let mut ordered: Vec<_> = others.iter().collect();
    ordered.sort_by_key(|name| Reverse(name.len()));
    let body = ordered
        .into_iter()
        .map(|s| regex::escape(s))
        .collect::<Vec<_>>()
        .join("|");
    Regex::new(&format!(
        r"(?i)(?:^|[^a-z0-9._-])({body})(?:$|[^a-z0-9._-])"
    ))
    .ok()
}

fn record_matches(output: &str, re: &Regex, hits: &mut BTreeMap<String, BTreeSet<String>>) {
    for line in output.lines() {
        let mut parts = line.splitn(3, ':');
        let (Some(path), Some(content)) = (parts.nth(1), parts.next()) else {
            continue;
        };
        let mut pos = 0;
        while let Some(caps) = re.captures_at(content, pos) {
            let Some(slug) = caps.get(1) else {
                break;
            };
            hits.entry(slug.as_str().to_ascii_lowercase())
                .or_default()
                .insert(path.to_owned());
            // Adjacent references can share a boundary character.
            pos = slug.end();
        }
    }
}

fn references(repo: &RepoDescriptor, others: &[String]) -> Signals {
    if others.is_empty() {
        return Signals::new();
    }
    let mut args = vec!["grep", "-I", "-i", "-F"];
    for slug in others {
        args.extend(["-e", slug]);
    }
    let mut list = args.clone();
    list.extend(["-l", &repo.head]);
    let files = git_text(&repo.root, &list, 15).unwrap_or_default();
    let paths: Vec<_> = files
        .lines()
        .filter_map(|line| line.split_once(':').map(|(_, p)| p))
        .collect();
    if paths.is_empty() {
        return Signals::new();
    }
    args.extend([&repo.head, "--"]);
    let Some(re) = pattern(others) else {
        return Signals::new();
    };
    let mut hits = BTreeMap::new();
    for chunk in paths.chunks(160) {
        let mut cmd = args.clone();
        cmd.extend_from_slice(chunk);
        if let Some(out) = git_text(&repo.root, &cmd, 15) {
            record_matches(&out, &re, &mut hits);
        }
    }
    hits.into_iter()
        .map(|(slug, files)| (slug, files.into_iter().collect()))
        .collect()
}

impl RelationDetector for SlugReferenceDetector {
    fn kind(&self) -> &'static str {
        "reference"
    }

    fn scan(&self, repo: &RepoDescriptor, others: &[String]) -> Signals {
        let key = (repo.root.clone(), repo.head.clone(), others.to_vec());
        if let Some(cached) = REFERENCES.get(&key) {
            return cached;
        }
        let disk_key = format!("ref:{}:{}:{}", repo.root, repo.head, others.join(","));
        if let Some(cached) = disk_signals(&disk_key) {
            REFERENCES.put(key, cached.clone());
            return cached;
        }
        let found = references(repo, others);
        REFERENCES.put(key, found.clone());
        RELATIONS_DISK.put(disk_key, json!(found));
        found
    }
}
