//! Bind measured directory history to the timeline's existing commit samples.
use super::history::{Event, iso, ranked_dirs};
use super::timeline::picks;
use crate::repo::loc::SampleTrees;
use crate::repo::loc::{Scan, SubDir};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Track(Vec<(usize, Vec<SubDir>)>);

impl Track {
    fn push(&mut self, total: usize, children: Vec<SubDir>) {
        let last = self
            .0
            .last()
            .map_or(&[][..], |(_, previous)| previous.as_slice());
        if last != children {
            self.0.push((total, children));
        }
    }

    // Keep shared buildings in their slots when their relative sizes change.
    // Working back from the live scan avoids a last-frame jump into Today.
    fn samples(self) -> Vec<Value> {
        let mut next: Vec<SubDir> = Vec::new();
        let mut samples = Vec::with_capacity(self.0.len());
        for (total, mut children) in self.0.into_iter().rev() {
            for (slot, later) in next.iter().take(children.len()).enumerate() {
                if let Some(index) = children.iter().position(|c| c.path == later.path) {
                    children.swap(slot, index);
                }
            }
            samples.push(json!({"total": total, "children": children}));
            next = children;
        }
        samples.reverse();
        samples
    }
}

#[derive(Default)]
struct Plots {
    tracks: BTreeMap<String, Track>,
    historical: BTreeMap<String, Value>,
    live: BTreeSet<String>,
}

impl Plots {
    fn record(&mut self, frame: &mut Value, commits: &BTreeMap<&str, usize>, state: &Scan) {
        let total = frame["total"].as_u64().unwrap_or_default() as usize;
        let lines = |name: &String| state.loc_by_dir.get(name).copied().unwrap_or(0);
        let names = ranked_dirs(state, |dir| commits.get(dir).copied().unwrap_or(0));
        let mut files = BTreeMap::new();
        let mut loc = BTreeMap::new();
        for name in names {
            files.insert(name, state.files_by_dir[name]);
            if lines(name) > 0 {
                loc.insert(name, lines(name));
            }
            let children = state.sub_dirs.get(name).cloned().unwrap_or_default();
            if !self.live.contains(name) {
                self.historical.entry(name.clone()).or_insert_with(|| json!({
                    "name": name, "loc": lines(name), "files": state.files_by_dir[name], "children": children,
                }));
            }
            self.tracks
                .entry(name.clone())
                .or_default()
                .push(total, children);
        }
        frame["totalLoc"] = json!(state.total_loc);
        frame["folderFiles"] = json!(files);
        frame["folderLoc"] = json!(loc);
        // Activity stays cumulative through deletion and recreation. Only
        // folderFiles determines presence at this sample.
        let activity: BTreeMap<_, _> = commits
            .iter()
            .filter(|(name, _)| self.tracks.contains_key(**name))
            .collect();
        frame["folders"] = json!(activity);
    }

    fn finish(mut self, data: &mut Value) {
        let mut historical: Vec<_> = self.historical.into_values().collect();
        for folder in data["folders"]
            .as_array_mut()
            .into_iter()
            .flatten()
            .chain(&mut historical)
        {
            let name = folder["name"].as_str().unwrap_or_default();
            if let Some(track) = self.tracks.remove(name)
                && !track.0.is_empty()
            {
                folder["childHistory"] = Value::Array(track.samples());
            }
        }
        if !historical.is_empty() {
            data["historicalFolders"] = Value::Array(historical);
        }
    }
}

/// Read each sampled tree once, including the previous tag at commit count zero
/// for a release. Reuse the measured end scan so the last frame matches Live.
pub(super) fn attach(
    root: &str,
    data: &mut Value,
    events: &[Event],
    scan: &Scan,
    baseline: Option<&str>,
) -> Option<()> {
    let mut plots = Plots::default();
    for folder in data["folders"].as_array()? {
        plots.live.insert(folder["name"].as_str()?.to_owned());
    }
    let mut samples = Vec::new();
    if let Some(sha) = baseline {
        samples.push((0, events.first()?.epoch - 60, sha));
    }
    for i in picks(events, events.last()?.epoch) {
        samples.push((i + 1, events[i].epoch, &events[i].sha));
    }
    let refs: Vec<_> = samples
        .iter()
        .filter(|(n, _, _)| *n < events.len())
        .map(|(_, _, sha)| *sha)
        .collect();
    let mut trees = if refs.is_empty() {
        None
    } else {
        Some(SampleTrees::read(root, &refs)?)
    };
    let mut previous = 0;
    let mut commits = BTreeMap::new();
    let mut frames = Vec::new();
    for (total, epoch, sha) in samples {
        for dir in events[previous..total].iter().flat_map(|e| &e.dirs) {
            *commits.entry(dir.as_str()).or_default() += 1;
        }
        let mut frame = json!({"at": iso(epoch), "total": total});
        if total == events.len() {
            plots.record(&mut frame, &commits, scan);
        } else {
            let past = trees.as_mut()?.scan(root, sha);
            plots.record(&mut frame, &commits, &past);
        }
        frames.push(frame);
        previous = total;
    }
    plots.finish(data);
    data["timeline"] = Value::Array(frames);
    Some(())
}
