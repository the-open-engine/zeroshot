//! Local release discovery, called only by background settlement hydration.
use super::{default_branch, git_head, history, progressive, timeline};
use crate::repo::{git_tools::git_text, loc};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) fn tags(root: &str) -> Option<String> {
    let raw = git_text(
        root,
        &[
            "for-each-ref",
            "--format=%(refname:strip=2)%09%(objecttype)%09%(objectname)%09%(*objecttype)%09%(*objectname)",
            "refs/tags/",
        ],
        10,
    )?;
    // The default branch can move while a feature checkout's HEAD and the tags stay put.
    Some(format!(
        "{raw}\n#default\t{}",
        default_head(root).unwrap_or_default()
    ))
}

fn default_head(root: &str) -> Option<String> {
    let branch = default_branch(root);
    if branch == "HEAD" {
        return git_head(root, "HEAD");
    }
    let remote = format!("refs/remotes/origin/{branch}");
    let local = format!("refs/heads/{branch}");
    git_head(root, &remote).or_else(|| git_head(root, &local))
}

fn commit_tags(raw: &str) -> BTreeMap<&str, &str> {
    let mut tags = BTreeMap::new();
    for line in raw.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        let commit = match fields.as_slice() {
            [_, "commit", sha, ..] | [_, "tag", _, "commit", sha] => *sha,
            _ => continue,
        };
        // Multiple names at one commit describe one release boundary. Pick a stable name.
        tags.entry(commit).or_insert(fields[0]);
    }
    tags
}

fn boundaries(root: &str, raw: &str) -> Option<[(String, String); 2]> {
    let tags = commit_tags(raw);
    if tags.len() < 2 {
        return None;
    }
    let head = raw
        .lines()
        .find_map(|line| line.strip_prefix("#default\t"))?;
    if head.is_empty() {
        return None;
    }
    let chain = git_text(root, &["rev-list", "--first-parent", head, "--"], 30)?;
    let mut releases = chain
        .lines()
        .filter_map(|sha| tags.get(sha).map(|tag| ((*tag).to_owned(), sha.to_owned())));
    Some([releases.next()?, releases.next()?])
}

pub(super) fn discover(root: &str, raw: &str) -> Option<Value> {
    let [(latest_tag, latest), (previous_tag, previous)] = boundaries(root, raw)?;
    let range = format!("{previous}..{latest}");
    let scan = loc::scan_ref(root, &latest);
    let baseline = loc::scan_ref(root, &previous);
    let mut events = history::release_events(root, &range, &scan)?;
    let commits: Vec<_> = events
        .iter()
        .map(|e| json!({"sha": e.sha, "at": history::iso(e.epoch)}))
        .collect();
    // Git topology determines membership and order. Clock skew/equal dates must not hide commits.
    let mut clock = events.first()?.epoch - 1;
    for event in &mut events {
        event.epoch = event.epoch.max(clock + 1);
        clock = event.epoch;
    }
    let mut settlement = progressive::state(&range, Some(&latest), &scan, &events);
    let names = settlement["folders"]
        .as_array()?
        .iter()
        .filter_map(|f| f["name"].as_str())
        .collect();
    settlement["timeline"] = json!(timeline::release(&events, &names, &baseline, &scan));
    super::children::attach(&mut settlement, &events, Some(&baseline), &scan);
    settlement["firstAt"] = settlement["timeline"][0]["at"].clone();
    settlement["historyComplete"] = json!(true);
    settlement["locComplete"] = json!(true);
    let folders = settlement.as_object_mut()?.remove("folders")?;
    Some(json!({"previousTag": previous_tag, "latestTag": latest_tag,
        "previousCommit": previous, "latestCommit": latest,
        "commits": commits, "settlement": settlement, "folders": folders}))
}
