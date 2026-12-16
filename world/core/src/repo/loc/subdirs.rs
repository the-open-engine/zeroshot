//! Multi-level visible subfolders for a checkout and for a replay sample.
use std::collections::BTreeMap;

pub(super) type Counts = BTreeMap<String, i64>;

pub fn dominant_stack(counts: &Counts) -> Option<String> {
    counts
        .iter()
        .max_by_key(|(name, n)| (*n, *name))
        .map(|(name, _)| name.clone())
}

#[derive(Default, Debug, Clone, PartialEq, serde::Serialize)]
pub struct SubDir {
    pub name: String,
    pub path: String,
    pub loc: i64,
    pub files: i64,
    pub stack: Option<String>,
}

pub(super) fn add(counts: &mut Counts, key: &str, n: i64) {
    *counts.entry(key.to_owned()).or_default() += n;
}

#[derive(Default, Debug, Clone)]
struct SubAccum {
    code_loc: i64,
    docs_loc: i64,
    files: i64,
    stacks: Counts,
}

impl SubAccum {
    fn bump(&mut self, kind: Option<&str>, stack: Option<&str>, n: i64, files: i64) {
        self.files += files;
        if kind == Some("doc") {
            self.docs_loc += n;
        } else if kind == Some("code") {
            self.code_loc += n;
        }
        if let Some(st) = stack {
            add(&mut self.stacks, st, n);
        }
    }

    fn loc(&self, include_docs: bool) -> i64 {
        (self.code_loc + if include_docs { self.docs_loc } else { 0 }).max(0)
    }

    fn to_sub_dir(&self, name: &str, path: String, include_docs: bool) -> SubDir {
        SubDir {
            name: name.to_owned(),
            path,
            loc: self.loc(include_docs),
            files: self.files,
            stack: dominant_stack(&self.stacks),
        }
    }
}

#[derive(Default, Debug, Clone)]
struct DirNode {
    total: SubAccum,
    loose: SubAccum,
    children: BTreeMap<String, DirNode>,
}

/// Maximum directory depth recorded beneath a top-level folder (`top/a/b/c/d`).
const MAX_RECORD_DEPTH: usize = 4;
/// Maximum depth to expand a container into individual overview buildings.
const MAX_EXPAND_DEPTH: usize = 3;

fn is_wrapper_dir(name: &str) -> bool {
    matches!(
        name,
        "src" | "lib" | "pkg" | "app" | "internal" | "crates" | "packages"
    )
}

fn is_leaf_only_dir(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "test"
            | "tests"
            | "__tests__"
            | "spec"
            | "specs"
            | "fixture"
            | "fixtures"
            | "testdata"
            | "e2e"
            | "example"
            | "examples"
            | "bench"
            | "benches"
            | "benchmarks"
    )
}

fn district_budget(total_loc: i64, total_files: i64) -> usize {
    if total_loc >= 25_000 || total_files >= 120 {
        14
    } else if total_loc >= 4_000 || total_files >= 30 {
        10
    } else {
        6
    }
}

#[derive(Clone, Debug, Default)]
pub(in crate::repo) struct SubInventory {
    tops: BTreeMap<String, DirNode>,
}

struct Slot<'a> {
    name: String,
    path: String,
    depth: usize,
    node: Option<&'a DirNode>,
    sub: SubDir,
}

impl SubInventory {
    pub(in crate::repo) fn record_sub(
        &mut self,
        rel: &str,
        kind: Option<&str>,
        stack: Option<&str>,
        n: i64,
        files: i64,
    ) {
        let mut parts = rel.split('/');
        let Some(top) = parts.next() else {
            return;
        };
        let rest: Vec<&str> = parts.collect();
        // Need at least `top/second/file` to belong to a subdirectory under `top`.
        if rest.len() < 2 {
            return;
        }
        let dirs = &rest[..rest.len() - 1];
        let mut current = self.tops.entry(top.to_owned()).or_default();
        current.total.bump(kind, stack, n, files);
        for (depth, dir) in dirs.iter().take(MAX_RECORD_DEPTH).enumerate() {
            current = current.children.entry((*dir).to_owned()).or_default();
            current.total.bump(kind, stack, n, files);
            if depth + 1 == dirs.len() {
                current.loose.bump(kind, stack, n, files);
            }
        }
    }

    fn unwrap_wrapper<'a>(
        path: &str,
        node: &'a DirNode,
        depth: usize,
        include_docs: bool,
    ) -> Vec<Slot<'a>> {
        let total_files: i64 = node.children.values().map(|c| c.total.files.max(0)).sum();
        let active_count = node.children.values().filter(|c| c.total.files > 0).count();
        let unwrap = (active_count <= 3)
            .then(|| {
                node.children.iter().find(|(name, child)| {
                    is_wrapper_dir(name)
                        && child.total.files * 10 >= total_files * 7
                        && child
                            .children
                            .values()
                            .filter(|c| c.total.files > 0)
                            .count()
                            >= 2
                })
            })
            .flatten()
            .map(|(name, _)| name.as_str());

        let mut out = Vec::new();
        for (name, child) in &node.children {
            if child.total.files <= 0 {
                continue;
            }
            let child_path = format!("{path}/{name}");
            if unwrap == Some(name.as_str()) {
                for (sub_name, sub_node) in &child.children {
                    if sub_node.total.files <= 0 {
                        continue;
                    }
                    let sub_path = format!("{child_path}/{sub_name}");
                    out.push(Slot {
                        name: sub_name.clone(),
                        path: sub_path.clone(),
                        depth: depth + 1,
                        node: Some(sub_node),
                        sub: sub_node.total.to_sub_dir(sub_name, sub_path, include_docs),
                    });
                }
                if child.loose.files >= 2 {
                    out.push(Slot {
                        name: name.clone(),
                        path: child_path.clone(),
                        depth,
                        node: None,
                        sub: child.loose.to_sub_dir(name, child_path, include_docs),
                    });
                }
            } else {
                out.push(Slot {
                    name: name.clone(),
                    path: child_path.clone(),
                    depth,
                    node: Some(child),
                    sub: child.total.to_sub_dir(name, child_path, include_docs),
                });
            }
        }
        out
    }

    fn expand_slot<'a>(slot: &Slot<'a>, include_docs: bool) -> Option<Vec<Slot<'a>>> {
        let node = slot.node?;
        if slot.depth >= MAX_EXPAND_DEPTH || is_leaf_only_dir(&slot.name) {
            return None;
        }
        let mut expanded = Self::unwrap_wrapper(&slot.path, node, slot.depth + 1, include_docs);
        if expanded.len() < 2 {
            // Unwrap a single-child wrapper chain like `crate/src/{a,b,c}` even when it is
            // the lone child directory inside its parent.
            if expanded.len() == 1
                && let Some(only) = expanded.first()
                && only.node.is_some()
                && !is_leaf_only_dir(&only.name)
                && (is_wrapper_dir(&only.name)
                    || only.node.is_some_and(|n| {
                        n.children.values().filter(|c| c.total.files > 0).count() >= 2
                    }))
            {
                let deeper =
                    Self::unwrap_wrapper(&only.path, only.node?, only.depth + 1, include_docs);
                if deeper.len() >= 2 {
                    expanded = deeper;
                } else {
                    return None;
                }
            } else {
                return None;
            }
        }
        if node.loose.files >= 3 {
            expanded.push(Slot {
                name: slot.name.clone(),
                path: slot.path.clone(),
                depth: MAX_EXPAND_DEPTH,
                node: None,
                sub: node
                    .loose
                    .to_sub_dir(&slot.name, slot.path.clone(), include_docs),
            });
        }
        Some(expanded)
    }

    fn expand_top_children(top: &str, root: &DirNode, include_docs: bool) -> Vec<SubDir> {
        let total_loc = root.total.loc(include_docs);
        let budget = district_budget(total_loc, root.total.files);
        let mut slots = Self::unwrap_wrapper(top, root, 1, include_docs);

        // Iteratively split the largest multi-module containers so >100k LOC codebases
        // grow rich, multi-level neighborhoods instead of stopping one level down.
        for _ in 0..8 {
            if slots.len() >= budget {
                break;
            }
            let candidate = slots
                .iter()
                .enumerate()
                .filter(|(_, s)| {
                    s.node.is_some()
                        && s.depth < MAX_EXPAND_DEPTH
                        && !is_leaf_only_dir(&s.name)
                        && (s.sub.loc >= 2_500 || s.sub.files >= 12)
                })
                .max_by(|(_, a), (_, b)| {
                    (a.sub.loc, a.sub.files, &b.name).cmp(&(b.sub.loc, b.sub.files, &a.name))
                })
                .map(|(idx, _)| idx);
            let Some(idx) = candidate else {
                break;
            };
            let Some(replacement) = Self::expand_slot(&slots[idx], include_docs) else {
                slots[idx].node = None;
                continue;
            };
            slots.remove(idx);
            slots.extend(replacement);
        }

        let mut list: Vec<SubDir> = slots
            .into_iter()
            .map(|s| s.sub)
            .filter(|d| d.files > 0)
            .collect();
        list.sort_by(|a, b| (b.loc, b.files, &a.name).cmp(&(a.loc, a.files, &b.name)));
        list.truncate(budget);
        // Disambiguate any duplicate leaf names (e.g. multiple crates' `tests` or `src`) with
        // their nearest meaningful parent segment so overview building labels stay distinct.
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for s in &list {
            *counts.entry(s.name.clone()).or_default() += 1;
        }
        for s in &mut list {
            if counts.get(&s.name).copied().unwrap_or(0) > 1 {
                let parts: Vec<&str> = s.path.split('/').collect();
                if let Some(parent) = parts
                    .iter()
                    .rev()
                    .skip(1)
                    .find(|seg| **seg != top && !is_wrapper_dir(seg))
                {
                    s.name = format!("{parent}/{}", s.name);
                }
            }
        }
        list
    }

    pub(super) fn build_sub_dirs(&self, include_docs: bool) -> BTreeMap<String, Vec<SubDir>> {
        let mut out = BTreeMap::new();
        for (top, root) in &self.tops {
            let list = Self::expand_top_children(top, root, include_docs);
            if !list.is_empty() {
                out.insert(top.clone(), list);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_child_leaf_only_tests_dir_is_not_split_into_sub_buildings() {
        let mut inv = SubInventory::default();
        for i in 0..8 {
            inv.record_sub(
                &format!("modules/engine/tests/unit/u{i}.rs"),
                Some("code"),
                Some("systems"),
                500,
                1,
            );
            inv.record_sub(
                &format!("modules/engine/tests/integration/i{i}.rs"),
                Some("code"),
                Some("systems"),
                500,
                1,
            );
        }
        inv.record_sub("modules/core/lib.rs", Some("code"), Some("systems"), 800, 1);
        let built = inv.build_sub_dirs(true);
        let subs = built.get("modules").expect("modules subdirs");
        let names: Vec<&str> = subs.iter().map(|s| s.name.as_str()).collect();
        assert!(
            !names.contains(&"unit") && !names.contains(&"integration"),
            "leaf-only `tests` single-child container should not split into sub-buildings: {names:?}"
        );
    }
}
