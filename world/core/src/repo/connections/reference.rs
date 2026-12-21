//! Reverse candidate postings invalidate only sources affected by a path-table edit.
use super::{
    Edge,
    keys::{self, Paths},
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct ReferenceIndex {
    paths: Paths,
    tokens: BTreeMap<String, BTreeSet<String>>,
    postings: BTreeMap<String, BTreeSet<String>>,
    outgoing: BTreeMap<String, Vec<Edge>>,
    pub scanned: usize,
    pub resolved: usize,
}
impl ReferenceIndex {
    fn candidates(source: &str, tokens: &BTreeSet<String>) -> BTreeSet<String> {
        tokens
            .iter()
            .flat_map(|t| keys::lookups(source, t))
            .collect()
    }
    fn forget(&mut self, path: &str) {
        if let Some(tokens) = self.tokens.remove(path) {
            for key in Self::candidates(path, &tokens) {
                if let Some(files) = self.postings.get_mut(&key) {
                    files.remove(path);
                    if files.is_empty() {
                        self.postings.remove(&key);
                    }
                }
            }
        }
        self.outgoing.remove(path);
    }
    fn resolve(&mut self, source: &str) {
        self.resolved += 1;
        let Some(tokens) = self.tokens.get(source) else {
            return;
        };
        let destinations: BTreeSet<_> = tokens
            .iter()
            .filter_map(|t| self.paths.resolve(source, t))
            .filter(|p| p != source && !keys::hub(p))
            .collect();
        let edges = destinations
            .into_iter()
            .map(|target| Edge::reference(source, &target))
            .collect();
        self.outgoing.insert(source.into(), edges);
    }
    /// Batch additions/deletions resolve against the final table, including renames.
    pub fn update(&mut self, changes: Vec<(String, Option<Vec<u8>>)>) {
        let mut affected = BTreeSet::new();
        for (path, bytes) in changes {
            let was = self.tokens.contains_key(&path);
            self.forget(&path);
            let exists = bytes.is_some() && keys::allowed(&path) && !keys::hub(&path);
            if was != exists {
                for key in self.paths.change(&path, exists) {
                    affected.extend(self.postings.get(&key).into_iter().flatten().cloned());
                }
            }
            if exists && let Some(bytes) = bytes.as_deref() {
                self.insert(&path, bytes, &mut affected);
            }
        }
        for path in affected {
            self.resolve(&path);
        }
    }
    fn insert(&mut self, path: &str, bytes: &[u8], affected: &mut BTreeSet<String>) {
        let tokens = keys::tokens(bytes);
        self.scanned += 1;
        for key in Self::candidates(path, &tokens) {
            self.postings.entry(key).or_default().insert(path.into());
        }
        self.tokens.insert(path.into(), tokens);
        affected.insert(path.into());
    }
    pub fn edges(&self) -> Vec<Edge> {
        self.outgoing.values().flatten().cloned().collect()
    }
}
