//! The same six visible subfolders for a checkout and for a replay sample.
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
    fn to_sub_dir(&self, name: &str, path: String, include_docs: bool) -> SubDir {
        SubDir {
            name: name.to_owned(),
            path,
            loc: (self.code_loc + if include_docs { self.docs_loc } else { 0 }).max(0),
            files: self.files,
            stack: dominant_stack(&self.stacks),
        }
    }
}

fn is_wrapper_dir(name: &str) -> bool {
    matches!(name, "src" | "lib" | "pkg" | "app" | "internal")
}

#[derive(Clone, Debug, Default)]
pub(in crate::repo) struct SubInventory {
    lvl2: BTreeMap<String, BTreeMap<String, SubAccum>>,
    lvl3: BTreeMap<(String, String), BTreeMap<String, SubAccum>>,
    wrapper_loose: BTreeMap<(String, String), SubAccum>,
}

impl SubInventory {
    fn bump_sub(acc: &mut SubAccum, kind: Option<&str>, stack: Option<&str>, n: i64, files: i64) {
        acc.files += files;
        if kind == Some("doc") {
            acc.docs_loc += n;
        } else if kind == Some("code") {
            acc.code_loc += n;
        }
        if let Some(st) = stack {
            add(&mut acc.stacks, st, n);
        }
    }

    pub(in crate::repo) fn record_sub(
        &mut self,
        rel: &str,
        kind: Option<&str>,
        stack: Option<&str>,
        n: i64,
        files: i64,
    ) {
        let mut parts = rel.split('/');
        let (Some(top), Some(second), Some(third)) = (parts.next(), parts.next(), parts.next())
        else {
            return;
        };
        let acc = self
            .lvl2
            .entry(top.to_owned())
            .or_default()
            .entry(second.to_owned())
            .or_default();
        Self::bump_sub(acc, kind, stack, n, files);
        if is_wrapper_dir(second) {
            let key = (top.to_owned(), second.to_owned());
            if parts.next().is_some() {
                let inner = self
                    .lvl3
                    .entry(key)
                    .or_default()
                    .entry(third.to_owned())
                    .or_default();
                Self::bump_sub(inner, kind, stack, n, files);
            } else {
                let loose = self.wrapper_loose.entry(key).or_default();
                Self::bump_sub(loose, kind, stack, n, files);
            }
        }
    }

    fn expand_top_children(
        &self,
        top: &str,
        children: &BTreeMap<String, SubAccum>,
        include_docs: bool,
    ) -> Vec<SubDir> {
        let total_files: i64 = children.values().map(|c| c.files.max(0)).sum();
        let unwrap = (children.values().filter(|a| a.files > 0).count() <= 3)
            .then(|| {
                children.iter().find(|(name, acc)| {
                    is_wrapper_dir(name)
                        && acc.files * 10 >= total_files * 7
                        && self
                            .lvl3
                            .get(&(top.to_owned(), (*name).clone()))
                            .is_some_and(|inner| {
                                inner.values().filter(|a| a.files > 0).count() >= 2
                            })
                })
            })
            .flatten()
            .map(|(name, _)| name.as_str());
        let mut list = Vec::new();
        for (name, acc) in children {
            if unwrap == Some(name.as_str()) {
                self.push_unwrapped_children(top, name, include_docs, &mut list);
            } else {
                list.push(acc.to_sub_dir(name, format!("{top}/{name}"), include_docs));
            }
        }
        list.retain(|d| d.files > 0);
        list.sort_by(|a, b| (b.loc, b.files, &a.name).cmp(&(a.loc, a.files, &b.name)));
        list.truncate(6);
        list
    }

    fn push_unwrapped_children(
        &self,
        top: &str,
        wrapper: &str,
        include_docs: bool,
        out: &mut Vec<SubDir>,
    ) {
        let key = (top.to_owned(), wrapper.to_owned());
        if let Some(inner) = self.lvl3.get(&key) {
            for (sub_name, sub_acc) in inner {
                out.push(sub_acc.to_sub_dir(
                    sub_name,
                    format!("{top}/{wrapper}/{sub_name}"),
                    include_docs,
                ));
            }
        }
        if let Some(loose) = self.wrapper_loose.get(&key)
            && loose.files >= 2
        {
            out.push(loose.to_sub_dir(wrapper, format!("{top}/{wrapper}"), include_docs));
        }
    }

    pub(in crate::repo) fn visible(&self, top: &str, include_docs: bool) -> Vec<SubDir> {
        self.lvl2.get(top).map_or_else(Vec::new, |entries| {
            self.expand_top_children(top, entries, include_docs)
        })
    }

    pub(super) fn build_sub_dirs(&self, include_docs: bool) -> BTreeMap<String, Vec<SubDir>> {
        let mut out = BTreeMap::new();
        for (top, children) in &self.lvl2 {
            let list = self.expand_top_children(top, children, include_docs);
            if !list.is_empty() {
                out.insert(top.clone(), list);
            }
        }
        out
    }
}
