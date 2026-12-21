//! Source-line and stack classification over the checkout or an immutable Git tree.
mod classify;
mod files;
mod samples;
mod subdirs;
pub use classify::{count_bytes, count_lines, file_stack, path_kind};
pub(crate) use classify::{generated_header, top_dir, village_path};
pub(crate) use files::selected_attributes;
pub use files::{Attributes, gitattributes_rules};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use subdirs::SubInventory;
pub(super) use samples::SampleTrees;
use subdirs::{Counts, add};
pub use subdirs::{SubDir, dominant_stack};

pub fn major_stacks(counts: &Counts) -> Vec<String> {
    let total: i64 = counts.values().sum();
    let mut major: Vec<_> = counts
        .iter()
        .filter(|(_, n)| total > 0 && **n * 100 >= total * 18)
        .collect();
    major.sort_by_key(|(name, n)| (-**n, *name));
    major.into_iter().map(|(name, _)| name.clone()).collect()
}

#[derive(Default, Debug)]
pub struct Scan {
    pub total_loc: i64,
    pub files_by_dir: Counts,
    pub loc_by_dir: Counts,
    pub include_docs: bool,
    pub stack: Option<String>,
    pub stacks: Vec<String>,
    pub dir_stacks: BTreeMap<String, String>,
    pub sub_dirs: BTreeMap<String, Vec<SubDir>>,
    pub attributes: Attributes,
}

fn effective(rel: &str, rules: &Attributes) -> Option<&'static str> {
    if rules.excluded.contains(rel) {
        return None;
    }
    let kind = path_kind(rel)?;
    Some(if rules.docs.contains(rel) {
        "doc"
    } else {
        kind
    })
}

pub fn counts_for_history(rel: &str, scan: &Scan) -> bool {
    match effective(rel, &scan.attributes) {
        Some("code") => true,
        Some("doc") => scan.include_docs,
        _ => false,
    }
}

#[derive(Default)]
struct Tally {
    lines: i64,
    files: i64,
    dirs: Counts,
    stacks: Counts,
}

fn docs_primary(code: &Tally, docs: &Tally) -> bool {
    let total = docs.lines + code.lines;
    docs.lines > code.lines
        || docs.files > code.files && docs.lines * 3 >= total
        || docs.lines > *code.stacks.values().max().unwrap_or(&0) && docs.lines * 5 >= 2 * total
}

#[derive(Default)]
struct Inventory {
    code: Tally,
    docs: Tally,
    files: Counts,
    stacks: BTreeMap<String, Counts>,
    children: SubInventory,
}

impl Inventory {
    fn record_stack(&mut self, top: Option<&str>, stack: &str, n: i64) {
        if let Some(top) = top {
            add(self.stacks.entry(top.to_owned()).or_default(), stack, n);
        }
    }

    fn record_data_fallback(
        &mut self,
        rel: &str,
        top: Option<&str>,
        lines: impl FnOnce() -> Option<i64>,
    ) {
        if file_stack(rel) != Some("data") || top.is_none() {
            return;
        }
        if let Some(n) = lines() {
            add(&mut self.docs.stacks, "data", n);
            self.record_stack(top, "data", n);
            self.children.record_sub(rel, None, Some("data"), n, 0);
        }
    }

    fn record(&mut self, rel: &str, rules: &mut Attributes, lines: impl FnOnce() -> Option<i64>) {
        let top = top_dir(rel);
        if let Some(top) = top {
            add(&mut self.files, top, 1);
            self.children.record_sub(rel, None, None, 0, 1);
        }
        let Some(kind) = effective(rel, rules) else {
            self.record_data_fallback(rel, top, lines);
            return;
        };
        let Some(n) = lines() else {
            rules.excluded.insert(rel.to_owned());
            return;
        };
        let (tally, stack) = if kind == "doc" {
            (&mut self.docs, Some("docs"))
        } else {
            (&mut self.code, file_stack(rel))
        };
        tally.files += 1;
        tally.lines += n;
        if let Some(top) = top {
            add(&mut tally.dirs, top, n);
        }
        if let Some(stack) = stack {
            add(&mut tally.stacks, stack, n);
            self.record_stack(top, stack, n);
        }
        if top.is_some() {
            self.children.record_sub(rel, Some(kind), stack, n, 0);
        }
    }

    fn finish(mut self, attributes: Attributes) -> Scan {
        let include_docs = docs_primary(&self.code, &self.docs);
        let sub_dirs = self.children.build_sub_dirs(include_docs);
        if include_docs {
            self.code.lines += self.docs.lines;
            for (dir, n) in self.docs.dirs {
                add(&mut self.code.dirs, &dir, n);
            }
            for (name, n) in self.docs.stacks {
                add(&mut self.code.stacks, &name, n);
            }
        }
        let dir_stacks = self
            .stacks
            .into_iter()
            .filter_map(|(dir, counts)| Some((dir, dominant_stack(&counts)?)))
            .collect();
        Scan {
            total_loc: self.code.lines,
            files_by_dir: self.files,
            loc_by_dir: self.code.dirs,
            stack: dominant_stack(&self.code.stacks),
            stacks: major_stacks(&self.code.stacks),
            include_docs,
            dir_stacks,
            sub_dirs,
            attributes,
        }
    }
}

pub fn scan_tree_paths(paths: &[String]) -> Scan {
    let mut rules = Attributes::default();
    let mut inventory = Inventory::default();
    for rel in paths {
        inventory.record(rel, &mut rules, || Some(1));
    }
    let mut scan = inventory.finish(rules);
    scan.total_loc = 0;
    scan.loc_by_dir.clear();
    for subs in scan.sub_dirs.values_mut() {
        for sub in subs {
            sub.loc = 0;
        }
    }
    scan
}

pub fn scan_repo(root: &Path, tracked: &[String]) -> Scan {
    let mut rules = gitattributes_rules(&root.to_string_lossy(), tracked, None);
    let mut inventory = Inventory::default();
    for rel in tracked {
        inventory.record(rel, &mut rules, || count_lines(&root.join(rel)));
    }
    inventory.finish(rules)
}

pub fn scan_ref(root: &str, reference: &str) -> Scan {
    let blobs = files::tree(root, reference).unwrap_or_default();
    let paths = blobs.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>();
    let mut rules = gitattributes_rules(root, &paths, Some(reference));
    let active: BTreeSet<_> = blobs
        .iter()
        .filter(|(p, _)| {
            effective(p, &rules).is_some() || top_dir(p).is_some() && file_stack(p) == Some("data")
        })
        .map(|(_, oid)| oid.as_str())
        .collect();
    let lines = files::blob_lines(root, active).unwrap_or_default();
    let mut inventory = Inventory::default();
    for (rel, oid) in blobs {
        inventory.record(&rel, &mut rules, || lines.get(&oid).copied());
    }
    inventory.finish(rules)
}
