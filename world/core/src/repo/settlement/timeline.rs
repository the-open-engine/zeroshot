use super::history::{Event, iso};
use crate::repo::loc::Scan;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn sample(indices: &[usize], cap: usize) -> Vec<usize> {
    if indices.len() <= cap {
        return indices.to_vec();
    }
    let stride = (indices.len() - 1) as f64 / (cap - 1) as f64;
    (0..cap)
        .map(|i| indices[(i as f64 * stride).round_ties_even() as usize])
        .collect()
}

fn picks(events: &[Event], latest: i64) -> BTreeSet<usize> {
    let all: Vec<_> = (0..events.len()).collect();
    let mut picks: BTreeSet<_> = sample(&all, 72).into_iter().collect();
    for days in [1, 7] {
        let window: Vec<_> = all
            .iter()
            .copied()
            .filter(|&i| events[i].epoch >= latest - days * 86400)
            .collect();
        picks.extend(sample(&window, 24));
        picks.extend(window.first().and_then(|i| i.checked_sub(1)));
    }
    picks
}

#[derive(Default, Clone)]
struct Frame<'a> {
    total: i64,
    commits: BTreeMap<&'a str, usize>,
    loc: BTreeMap<&'a str, i64>,
}

impl<'a> Frame<'a> {
    fn update(&mut self, event: &'a Event, names: &BTreeSet<&str>) {
        self.total = (self.total + event.delta).max(0);
        for dir in event.dirs.iter().filter(|n| names.contains(n.as_str())) {
            *self.commits.entry(dir).or_default() += 1;
        }
        for (dir, delta) in event
            .dir_deltas
            .iter()
            .filter(|(n, _)| names.contains(n.as_str()))
        {
            let n = self.loc.entry(dir).or_default();
            *n = (*n + delta).max(0);
        }
    }

    fn anchor(&mut self, end: &Frame, scan: &Scan) {
        self.total = scale(self.total, scan.total_loc, end.total);
        for (dir, lines) in &mut self.loc {
            let target = scan.loc_by_dir.get(*dir).copied().unwrap_or(0);
            *lines = scale(*lines, target, end.loc.get(dir).copied().unwrap_or(0));
        }
    }
}

fn scale(value: i64, measured: i64, logged: i64) -> i64 {
    if logged <= 0 {
        return value;
    }
    (value as f64 * (measured as f64 / logged as f64)).round_ties_even() as i64
}

/// Every UTC day (days since the epoch, ascending) with a commit. The frames sample a long history, so these date the
/// commits between two frames, and a town stays lived in for as long as people commit to it.
pub fn commit_days(epochs: impl IntoIterator<Item = i64>) -> Vec<i64> {
    let mut days: Vec<i64> = epochs.into_iter().map(|e| e.div_euclid(86_400)).collect();
    days.sort_unstable();
    days.dedup();
    days
}

pub(super) fn build(events: &[Event], names: &BTreeSet<&str>, scan: &Scan) -> Vec<Value> {
    let Some(last) = events.last() else {
        return vec![];
    };
    let picks = picks(events, last.epoch);
    let mut frames = Vec::new();
    let mut running = Frame::default();
    for (i, event) in events.iter().enumerate() {
        running.update(event, names);
        if picks.contains(&i) {
            frames.push((event.epoch, i + 1, running.clone()));
        }
    }
    frames
        .into_iter()
        .map(|(epoch, total, mut frame)| {
            if total == events.len() {
                frame.total = scan.total_loc;
                frame.loc = scan
                    .loc_by_dir
                    .iter()
                    .filter(|(n, v)| **v > 0 && names.contains(n.as_str()))
                    .map(|(n, v)| (n.as_str(), *v))
                    .collect();
            } else {
                frame.anchor(&running, scan);
            }
            json!({
                "at": iso(epoch),
                "total": total,
                "totalLoc": frame.total,
                "folders": frame.commits,
                "folderLoc": frame.loc,
            })
        })
        .collect()
}

/// Release counters start at zero while the buildings start at the previous release's size.
pub(super) fn release(
    events: &[Event],
    names: &BTreeSet<&str>,
    baseline: &Scan,
    end: &Scan,
) -> Vec<Value> {
    let Some(first) = events.first() else {
        return vec![];
    };
    let mut running = Frame {
        total: baseline.total_loc,
        loc: baseline
            .loc_by_dir
            .iter()
            .map(|(n, v)| (n.as_str(), *v))
            .collect(),
        ..Frame::default()
    };
    let frame = |at, total, state: &Frame| {
        json!({"at": iso(at), "total": total,
        "totalLoc": state.total, "folders": state.commits, "folderLoc": state.loc})
    };
    let mut frames = vec![frame(first.epoch - 60, 0, &running)];
    let selected = picks(events, events.last().map_or(first.epoch, |e| e.epoch));
    for (i, event) in events.iter().enumerate() {
        running.update(event, names);
        if i + 1 == events.len() {
            running.total = end.total_loc;
            running.loc = end
                .loc_by_dir
                .iter()
                .map(|(n, v)| (n.as_str(), *v))
                .collect();
        }
        if selected.contains(&i) {
            frames.push(frame(event.epoch, i + 1, &running));
        }
    }
    frames
}
