//! Replay the same directory inventory as the live scanner. Raw status dates
//! empty and non-code files too, where a numstat delta alone cannot show a move.
use super::history::Event;
use crate::repo::loc::{Scan, SubDir, SubInventory, file_stack};
use serde_json::{Value, json};

fn apply(inventory: &mut SubInventory, events: &[Event]) {
    for change in events.iter().flat_map(|e| &e.changes) {
        let stack = (change.lines != 0)
            .then(|| file_stack(&change.path))
            .flatten();
        inventory.record_sub(
            &change.path,
            Some("code"),
            stack,
            change.lines,
            change.files,
        );
    }
}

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

/// Key changes by the existing sample's commit count so equal timestamps,
/// releases and reverse scrubbing use exactly the parent folder's clock.
pub(super) fn attach(data: &mut Value, events: &[Event], baseline: Option<&Scan>, end: &Scan) {
    let Some(frames) = data["timeline"].as_array() else {
        return;
    };
    let Some(folders) = data["folders"].as_array() else {
        return;
    };
    let mut tracks: Vec<_> = folders.iter().map(|_| Track::default()).collect();
    let mut inventory = baseline.map(|s| s.children.clone()).unwrap_or_default();
    let mut previous = 0;
    for frame in frames {
        let total = frame["total"].as_u64().unwrap_or(0) as usize;
        apply(&mut inventory, &events[previous..total]);
        for (folder, track) in folders.iter().zip(&mut tracks) {
            let name = folder["name"].as_str().unwrap_or_default();
            let children = if total == events.len() {
                end.sub_dirs.get(name).cloned().unwrap_or_default()
            } else {
                inventory.visible(name, end.include_docs)
            };
            track.push(total, children);
        }
        previous = total;
    }
    for (i, track) in tracks.into_iter().enumerate() {
        if !track.0.is_empty() {
            data["folders"][i]["childHistory"] = Value::Array(track.samples());
        }
    }
}
