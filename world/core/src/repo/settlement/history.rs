use crate::cache_io::iso_ms;
use crate::repo::{
    git_tools::git_text,
    loc::{Scan, counts_for_history, top_dir},
};
use serde_json::{Value, json};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub(super) fn iso(epoch: i64) -> Option<String> {
    iso_ms(epoch.checked_mul(1000).filter(|&ms| ms != 0))
}

pub(super) struct Event {
    pub epoch: i64,
    pub sha: String,
    subject: String,
    pub dirs: BTreeSet<String>,
    pub delta: i64,
    pub dir_deltas: BTreeMap<String, i64>,
}

pub(super) fn advance_clock(previous: i64, author: i64) -> i64 {
    author.max(previous.saturating_add(1))
}

/// Preserve Git order while making every frame reachable, even after rebases.
/// Call on the combined history, since author dates can regress across page boundaries.
pub(super) fn replay_clock(events: &mut [Event]) {
    let Some((first, rest)) = events.split_first_mut() else {
        return;
    };
    let mut clock = first.epoch;
    for event in rest {
        event.epoch = advance_clock(clock, event.epoch);
        clock = event.epoch;
    }
}

fn parse_stat(line: &str, scan: &Scan) -> Option<(String, i64)> {
    let mut parts = line.splitn(3, '\t');
    let add = parts.next()?.parse::<i64>().ok();
    let del = parts.next()?.parse::<i64>().ok();
    let rel = parts.next()?;
    let delta = add
        .zip(del)
        .filter(|_| counts_for_history(rel, scan))
        .map_or(0, |(a, d)| a - d);
    Some((rel.to_owned(), delta))
}

fn record_lines(event: &mut Event, rel: String, delta: i64) {
    event.delta += delta;
    if let Some(dir) = top_dir(&rel) {
        event.dirs.insert(dir.to_owned());
        if delta != 0 {
            *event.dir_deltas.entry(dir.to_owned()).or_default() += delta;
        }
    }
}

fn parse_event(block: &str, scan: &Scan) -> Option<Event> {
    let mut lines = block.lines();
    let mut header = lines.next()?.splitn(3, '\t');
    let mut event = Event {
        epoch: header.next()?.parse().ok()?,
        sha: header.next()?.to_owned(),
        subject: header.next()?.chars().take(120).collect(),
        dirs: BTreeSet::new(),
        delta: 0,
        dir_deltas: BTreeMap::new(),
    };
    for line in lines {
        let Some((rel, delta)) = parse_stat(line, scan) else {
            continue;
        };
        record_lines(&mut event, rel, delta);
    }
    Some(event)
}

pub(super) fn release_events(root: &str, range: &str, scan: &Scan) -> Option<Vec<Event>> {
    let raw = git_text(
        root,
        &[
            "-c",
            "core.quotePath=false",
            "log",
            "--reverse",
            "--topo-order",
            "--no-renames",
            "--format=%x00%at%x09%H%x09%s",
            "--numstat",
            range,
            "--",
        ],
        60,
    )?;
    Some(
        raw.split('\0')
            .filter_map(|b| parse_event(b, scan))
            .collect(),
    )
}

pub(super) fn page(
    root: &str,
    sha: &str,
    scan: &Scan,
    skip: usize,
    count: usize,
) -> Option<Vec<Event>> {
    let raw = git_text(
        root,
        &[
            "-c",
            "core.quotePath=false",
            "log",
            sha,
            "--topo-order",
            "--no-renames",
            "--format=%x00%at%x09%H%x09%s",
            "--numstat",
            &format!("--skip={skip}"),
            &format!("--max-count={count}"),
        ],
        60,
    )?;
    Some(
        raw.split('\0')
            .rev()
            .filter_map(|b| parse_event(b, scan))
            .collect(),
    )
}

#[derive(Default)]
struct Activity {
    commits: usize,
    last_week: usize,
    first: Option<i64>,
    recent: VecDeque<Value>,
}

fn aggregate(events: &[Event], latest: i64) -> BTreeMap<&str, Activity> {
    let mut activity = BTreeMap::new();
    for event in events {
        for dir in &event.dirs {
            let row: &mut Activity = activity.entry(dir.as_str()).or_default();
            row.commits += 1;
            row.last_week += usize::from(event.epoch >= latest - 7 * 86400);
            row.first.get_or_insert(event.epoch);
            row.recent.push_front(
                json!({"sha": event.sha, "subject": event.subject, "at": iso(event.epoch)}),
            );
            row.recent.truncate(5);
        }
    }
    activity
}

fn tier(loc: i64) -> usize {
    match loc {
        50_000.. => 3,
        5_000.. => 2,
        _ => 1,
    }
}

/// Rank today's plots and each historical sample by the same criteria.
pub(super) fn ranked_dirs(scan: &Scan, commits: impl Fn(&str) -> usize) -> Vec<&String> {
    let mut ranked: Vec<_> = scan.files_by_dir.keys().collect();
    ranked.sort_by_cached_key(|name| {
        let loc = scan.loc_by_dir.get(*name).copied().unwrap_or(0);
        (
            Reverse((loc, commits(name), scan.files_by_dir[*name])),
            format!("{name}/"),
        )
    });
    ranked.truncate(12);
    ranked
}

pub(super) fn folders(events: &[Event], scan: &Scan) -> Vec<Value> {
    let latest = events.last().map_or(0, |e| e.epoch);
    let activity = aggregate(events, latest);
    let fallback = activity.values().filter_map(|a| a.first).max().unwrap_or(0);
    let empty = Activity::default();
    let stats = |name: &str| activity.get(name).unwrap_or(&empty);
    let mut ranked = ranked_dirs(scan, |dir| stats(dir).commits);
    ranked.sort_by_key(|name| (stats(name).first.unwrap_or(fallback), *name));
    ranked
        .into_iter()
        .map(|name| {
            let files = scan.files_by_dir[name];
            let loc = scan.loc_by_dir.get(name).copied().unwrap_or(0);
            let row = stats(name);
            let children: Vec<Value> = scan
                .sub_dirs
                .get(name)
                .into_iter()
                .flatten()
                .map(|sub| {
                    json!({
                        "name": sub.name,
                        "path": sub.path,
                        "loc": sub.loc,
                        "files": sub.files,
                        "stack": sub.stack,
                    })
                })
                .collect();
            json!({
                "name": name,
                "files": files,
                "loc": loc,
                "commits": row.commits,
                "commits7d": row.last_week,
                "firstAt": iso(row.first.unwrap_or(fallback)),
                "tier": tier(loc),
                "stack": scan.dir_stacks.get(name),
                "children": children,
                "recentCommits": row.recent,
            })
        })
        .collect()
}
