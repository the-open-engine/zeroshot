//! Cheap founding sites and bounded recent-first history hydration.
use super::{canonical_ref, history, timeline};
use crate::repo::{git_tools::git_text, loc};
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn local_scan(root: &str, head: Option<&str>) -> loc::Scan {
    if let Some(head) = head
        && let Some(raw) = git_text(root, &["ls-tree", "-r", "-z", "--name-only", head], 5)
    {
        let paths: Vec<String> = raw
            .split('\0')
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .collect();
        return loc::scan_tree_paths(&paths);
    }
    let names: BTreeSet<String> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let mut scan = loc::Scan::default();
    for name in names {
        if loc::path_kind(&format!("{name}/source.rs")).is_some() {
            scan.files_by_dir.insert(name, 0);
        }
    }
    scan
}

pub(super) fn state(
    reference: &str,
    head: Option<&str>,
    scan: &loc::Scan,
    events: &[history::Event],
) -> Value {
    let folders = history::folders(events, scan);
    json!({
        "head": head, "ref": reference, "totalCommits": events.len(),
        "totalLoc": scan.total_loc, "stack": scan.stack, "stacks": scan.stacks,
        "firstAt": events.first().and_then(|e| history::iso(e.epoch)),
        "lastAt": events.last().and_then(|e| history::iso(e.epoch)),
        "folders": folders, "timeline": [],
        "commitDays": timeline::commit_days(events.iter().map(|e| e.epoch)),
    })
}

fn preview_frames(data: &mut Value, events: &[history::Event], scan: &loc::Scan) {
    let names = data["folders"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["name"].as_str())
        .collect();
    data["timeline"] = Value::Array(timeline::preview(events, &names, scan));
}

/// No recursive walk, blob reads, history traversal or network requests.
pub fn local_settlement(root: &str) -> Value {
    let canonical = canonical_ref(root);
    let (reference, head) = canonical
        .as_ref()
        .map(|(r, h)| (r.as_str(), Some(h.as_str())))
        .unwrap_or(("HEAD", None));
    let mut data = state(reference, head, &local_scan(root, head), &[]);
    data["historyComplete"] = json!(head.is_none());
    data["locComplete"] = json!(head.is_none());
    data
}

pub(super) fn hydrate(
    root: &str,
    reference: &str,
    head: &str,
    publish: &mut dyn FnMut(Value),
) -> Option<Value> {
    // Recent activity is useful even before reading every blob for LOC maturity.
    let mut scan = local_scan(root, Some(head));
    let mut recent = history::page(root, head, &scan, 0, 256)?;
    history::replay_clock(&mut recent);
    let mut preview = state(reference, Some(head), &scan, &recent);
    preview_frames(&mut preview, &recent, &scan);
    preview["historyComplete"] = json!(false);
    preview["locComplete"] = json!(false);
    publish(preview);
    scan = loc::scan_ref(root, head);
    let mut events = Vec::new();
    let mut count = 2048;
    loop {
        let page = history::page(root, head, &scan, events.len(), count)?;
        let complete = page.len() < count;
        // Git returns each page newest first. The parser reverses that page.
        events.splice(0..0, page);
        history::replay_clock(&mut events);
        let mut data = state(reference, Some(head), &scan, &events);
        if complete {
            super::children::attach(root, &mut data, &events, &scan, None)?;
        } else {
            preview_frames(&mut data, &events, &scan);
        }
        data["historyComplete"] = json!(complete);
        data["locComplete"] = json!(true);
        publish(data.clone());
        if complete {
            return Some(data);
        }
        // Amortize repeated traversal and aggregation without unbounded log output.
        count = (count * 2).min(8192);
    }
}
