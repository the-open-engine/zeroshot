//! A topological Git log interleaves branches. Sum the differences between
//! successive *sampled trees*, not the commits on all paths to a merge.
use crate::host::{self, run_strings};
use super::{files, file_stack, gitattributes_rules, path_kind, top_dir, Inventory, Scan};
use std::collections::{BTreeMap, BTreeSet};
use std::io::BufRead;
use std::time::Duration;

struct Change {
    path: String,
    after: Option<String>,
}

fn changes(reader: impl BufRead) -> Option<BTreeMap<String, Vec<Change>>> {
    let mut fields = reader.split(0);
    let mut result = BTreeMap::<String, Vec<Change>>::new();
    let mut current = None;
    while let Some(field) = fields.next() {
        let bytes = field.ok()?;
        let header = std::str::from_utf8(&bytes).ok()?;
        let Some(meta) = header.strip_prefix(':') else {
            current = Some(result.entry(header.to_owned()).or_default());
            continue;
        };
        let mut parts = meta.split_ascii_whitespace();
        let new_mode = parts.nth(1)?;
        let new_oid = parts.nth(1)?;
        let path = String::from_utf8_lossy(&fields.next()?.ok()?).into_owned();
        current.as_mut()?.push(Change {
            path,
            after: new_mode.starts_with("100").then(|| new_oid.to_owned()),
        });
    }
    Some(result)
}

pub(in crate::repo) struct SampleTrees {
    tree: BTreeMap<String, String>,
    diffs: BTreeMap<String, Vec<Change>>,
    lines: BTreeMap<String, i64>,
}

impl SampleTrees {
    // One diff stream and one read per distinct source blob across the samples.
    // diff-tree takes the newer commit first and omits unchanged trees entirely.
    pub fn read(root: &str, refs: &[&str]) -> Option<Self> {
        let tree: BTreeMap<_, _> = files::tree(root, refs.first()?)?.into_iter().collect();
        let input: String = refs
            .windows(2)
            .map(|pair| format!("{} {}\n", pair[1], pair[0]))
            .collect();
        let args = run_strings(&[
            "git",
            "-C",
            root,
            "diff-tree",
            "--stdin",
            "-r",
            "--raw",
            "-z",
            "--no-renames",
            "--no-abbrev",
        ]);
        let diffs =
            host::read_pipeline(&args, input.as_bytes(), Duration::from_secs(120), changes)?;
        let changed = diffs
            .values()
            .flatten()
            .filter_map(|change| Some((&change.path, change.after.as_ref()?)));
        let active: BTreeSet<_> = tree
            .iter()
            .chain(changed)
            .filter(|(path, _)| {
                path_kind(path).is_some()
                    || top_dir(path).is_some() && file_stack(path) == Some("data")
            })
            .map(|(_, oid)| oid.as_str())
            .collect();
        let lines = files::blob_lines(root, active)?;
        Some(Self { tree, diffs, lines })
    }

    // Use the same classification, generated-file rules and docs policy as a
    // live checkout. Even a rules-only change can reclassify unchanged files.
    pub fn scan(&mut self, root: &str, sha: &str) -> Scan {
        for change in self.diffs.remove(sha).into_iter().flatten() {
            if let Some(oid) = change.after {
                self.tree.insert(change.path, oid);
            } else {
                self.tree.remove(&change.path);
            }
        }
        let paths: Vec<_> = self.tree.keys().cloned().collect();
        let mut rules = gitattributes_rules(root, &paths, Some(sha));
        let mut inventory = Inventory::default();
        for (path, oid) in &self.tree {
            inventory.record(path, &mut rules, || self.lines.get(oid).copied());
        }
        inventory.finish(rules)
    }
}
