use super::{Connections, ReferenceIndex, changes, coupling, rollup};
use crate::repo::{loc, settlement::git_head};
use parking_lot::Mutex;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::Path,
    sync::LazyLock,
    time::SystemTime,
};

#[derive(Default)]
struct Cached {
    checkout_head: String,
    dirty: BTreeSet<String>,
    at: i64,
    commits: Vec<super::Commit>,
    index: ReferenceIndex,
    stamps: BTreeMap<String, (SystemTime, u64)>,
}
static CACHE: LazyLock<Mutex<BTreeMap<String, Cached>>> = LazyLock::new(Mutex::default);

fn stamp(root: &Path, path: &str) -> Option<(SystemTime, u64)> {
    let path = root.join(path);
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || !path.canonicalize().ok()?.starts_with(root) {
        return None;
    }
    Some((meta.modified().ok()?, meta.len()))
}
fn read(root: &Path, path: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(root.join(path))
        .ok()?
        .take(512 * 1024 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}
impl Cached {
    fn history(&mut self, root: &str, head: &str) {
        if self.checkout_head != head {
            self.commits = coupling::read(root, head);
            let names = self
                .commits
                .iter()
                .flat_map(|c| c.files.clone())
                .collect::<Vec<_>>();
            let rules = loc::selected_attributes(root, &names, Some(head));
            for commit in &mut self.commits {
                commit.files.retain(|p| !rules.excluded.contains(p));
            }
        }
    }
    fn inventory(
        &mut self,
        root: &str,
        head: &str,
        base: &Path,
    ) -> BTreeMap<String, (SystemTime, u64)> {
        let dirty = changes::dirty(root);
        let pending = dirty.union(&self.dirty).cloned().collect();
        let names = changes::candidates(root, &self.checkout_head, head, &pending);
        let full = self.stamps.is_empty()
            || names
                .as_ref()
                .is_none_or(|paths| changes::rules_changed(paths));
        let paths = if full {
            changes::inventory(root)
        } else {
            names.unwrap_or_default()
        };
        let eligible = changes::eligible(root, &paths);
        let mut stamps = if full {
            BTreeMap::new()
        } else {
            self.stamps.clone()
        };
        for path in paths {
            stamps.remove(&path);
            if eligible.contains(&path)
                && let Some(value) = stamp(base, &path)
            {
                stamps.insert(path, value);
            }
        }
        self.dirty = dirty;
        self.checkout_head = head.into();
        stamps
    }
    fn refresh(&mut self, root: &str, head: &str) {
        let now = (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64;
        if self.checkout_head != head || self.at / 86_400_000 != now / 86_400_000 {
            self.at = now;
        }
        self.history(root, head);
        let Ok(base) = Path::new(root).canonicalize() else {
            return;
        };
        let stamps = self.inventory(root, head, &base);
        let mut changes: Vec<_> = self
            .stamps
            .keys()
            .filter(|p| !stamps.contains_key(*p))
            .map(|p| (p.clone(), None))
            .collect();
        changes.extend(
            stamps
                .iter()
                .filter(|(p, s)| self.stamps.get(*p) != Some(s))
                .map(|(p, _)| (p.clone(), read(&base, p))),
        );
        if !changes.is_empty() {
            self.at = now;
        }
        self.index.update(changes);
        self.stamps = stamps;
    }
}
/// Called by the connections endpoint for the repository the map focuses, and by complete one-shot snapshots.
pub fn snapshot(root: &str) -> Connections {
    // Settlement geometry follows origin's default branch. Working-tree evidence
    // follows this checkout instead, even when origin has not advanced.
    let head = git_head(root, "HEAD").unwrap_or_default();
    let mut cache = CACHE.lock();
    if !cache.contains_key(root) && cache.len() >= 6 {
        cache.pop_first();
    }
    let repo = cache.entry(root.into()).or_default();
    repo.refresh(root, &head);
    let at = repo.at;
    let mut edges = repo.index.edges();
    let commits = repo.commits.clone();
    edges.extend(
        coupling::scores(&commits, at)
            .into_iter()
            .filter(|e| repo.stamps.contains_key(&e.source) && repo.stamps.contains_key(&e.target)),
    );
    Connections {
        at,
        rollups: rollup::rollup(&edges, 6),
        edges,
        commits,
    }
}
