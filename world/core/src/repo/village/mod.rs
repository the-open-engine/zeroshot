//! Immutable, versioned village tiles, built on first exploration. All tile
//! coordinates are relative to the ward gate. Street endpoints are vertices.
pub(crate) mod dependencies;
pub mod grouping;
mod history;
mod layout;
mod metrics;
pub(crate) mod wire;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::Arc,
    time::Instant,
};
use wire::VillagePage;

struct Repository {
    grouping: Arc<dyn grouping::Grouping>,
    head: String,
    full_head: String,
    desired_head: String,
    committed: Arc<history::Parcels>,
    atlas: Option<layout::Atlas>,
    version: String,
    recent_atlases: VecDeque<(String, layout::Atlas)>,
    checked: Option<Instant>,
    live_tiers: history::LiveMap,
    agents: Vec<ActiveFile>,
}

impl Default for Repository {
    fn default() -> Self {
        Self {
            grouping: Arc::new(grouping::Folders),
            head: String::new(),
            full_head: String::new(),
            desired_head: String::new(),
            committed: Arc::default(),
            atlas: None,
            version: String::new(),
            recent_atlases: VecDeque::new(),
            checked: None,
            live_tiers: BTreeMap::new(),
            agents: Vec::new(),
        }
    }
}

struct RefreshBase {
    grouping: Arc<dyn grouping::Grouping>,
    full_head: String,
    committed: Arc<history::Parcels>,
    version: String,
    live_tiers: history::LiveMap,
}

struct RefreshOutcome {
    head: String,
    committed: Arc<history::Parcels>,
    live_tiers: history::LiveMap,
    version: String,
    atlas: Option<layout::Atlas>,
    agents: Vec<ActiveFile>,
}

fn assemble_atlas(grouping: &dyn grouping::Grouping, parcels: history::Parcels) -> layout::Atlas {
    let mut atlas = layout::build(grouping.tree(parcels));
    if grouping.name() == "dependencies" {
        atlas.dependency_page = Some(wire::dependency_page(&atlas.tiles));
    }
    atlas
}

fn build_versioned_atlas(
    base: &history::Parcels,
    changes: Vec<(String, Option<metrics::Measured>)>,
    prev_live: &history::LiveMap,
    prefix: &str,
    grouping: &dyn grouping::Grouping,
) -> (history::LiveMap, String, layout::Atlas) {
    let live_tiers = history::live_tiers(base, changes, prev_live);
    let mut hash = DefaultHasher::new();
    live_tiers.hash(&mut hash);
    let version = grouping::version(grouping, format!("{prefix}-{:016x}", hash.finish()));
    let mut parcels = base.clone();
    history::overlay(&mut parcels, &live_tiers);
    (live_tiers, version, assemble_atlas(grouping, parcels))
}

impl Repository {
    fn is_fresh(&self, head: &str, agents: &[ActiveFile]) -> bool {
        self.atlas.is_some()
            && self.full_head == head
            && self.agents == agents
            && self.checked.is_some_and(|at| at.elapsed().as_secs() < 12)
    }

    fn snapshot_base(&self) -> RefreshBase {
        RefreshBase {
            grouping: self.grouping.clone(),
            full_head: self.full_head.clone(),
            committed: Arc::clone(&self.committed),
            version: self.version.clone(),
            live_tiers: self.live_tiers.clone(),
        }
    }

    fn install_atlas(&mut self, version: String, atlas: layout::Atlas) {
        if self.version == version && self.atlas.is_some() {
            return;
        }
        if let Some(old) = self.atlas.take() {
            let old_ver = std::mem::take(&mut self.version);
            self.recent_atlases.retain(|(v, _)| v != &old_ver);
            self.recent_atlases.push_front((old_ver, old));
            self.recent_atlases.truncate(3);
        }
        self.version = version;
        self.atlas = Some(atlas);
    }

    fn apply_outcome(&mut self, outcome: Option<RefreshOutcome>, honor_desired: bool) -> bool {
        let Some(next) = outcome else {
            self.checked = Some(Instant::now());
            return false;
        };
        if honor_desired && !self.desired_head.is_empty() && self.desired_head != next.head {
            return true;
        }
        self.checked = Some(Instant::now());
        self.head = next.head.clone();
        self.full_head = next.head.clone();
        self.desired_head = next.head;
        self.committed = next.committed;
        self.live_tiers = next.live_tiers;
        self.agents = next.agents;
        if let Some(atlas) = next.atlas {
            self.install_atlas(next.version, atlas);
        } else {
            self.version = next.version;
        }
        true
    }
}

struct PreparingGuard {
    preparing: Arc<Mutex<BTreeSet<CacheKey>>>,
    key: CacheKey,
}

impl Drop for PreparingGuard {
    fn drop(&mut self) {
        self.preparing.lock().remove(&self.key);
    }
}

fn publish_head_snapshot(
    handle: &Mutex<Repository>,
    root: &str,
    head: &str,
    files: &[ActiveFile],
    refresh: &RefreshBase,
) {
    let Some(base) = history::head_snapshot(root, head) else {
        return;
    };
    let mut changes = history::working(root, head).unwrap_or_default();
    history::include_worktree_files(root, files, &base, &mut changes);
    let prefix = format!("{head}-head");
    let (live, version, atlas) = build_versioned_atlas(
        &base,
        changes,
        &refresh.live_tiers,
        &prefix,
        refresh.grouping.as_ref(),
    );
    let mut repo = handle.lock();
    if repo.full_head != head && (repo.desired_head.is_empty() || repo.desired_head == head) {
        repo.head = head.into();
        repo.agents = files.to_vec();
        repo.live_tiers = live;
        repo.install_atlas(version, atlas);
    }
}

fn compute_refresh(
    base: RefreshBase,
    root: &str,
    head: &str,
    agents: &[ActiveFile],
) -> Option<RefreshOutcome> {
    let mut changes = history::working(root, head)?;
    let (committed, prev_live) = if base.full_head == head {
        (base.committed, base.live_tiers)
    } else {
        (Arc::new(history::committed(root, head)?), BTreeMap::new())
    };
    history::include_worktree_files(root, agents, &committed, &mut changes);
    let live_tiers = history::live_tiers(&committed, changes, &prev_live);
    let mut hash = DefaultHasher::new();
    live_tiers.hash(&mut hash);
    let version = grouping::version(
        base.grouping.as_ref(),
        format!("{head}-{:016x}", hash.finish()),
    );
    let atlas = if base.version != version {
        let mut parcels = (*committed).clone();
        history::overlay(&mut parcels, &live_tiers);
        Some(assemble_atlas(base.grouping.as_ref(), parcels))
    } else {
        None
    };
    Some(RefreshOutcome {
        head: head.into(),
        committed,
        live_tiers,
        version,
        atlas,
        agents: agents.to_vec(),
    })
}

/// Serialize git replays without holding the per-repo lock across builds, so
/// already-built villages keep serving cached tiles while another repo builds.
fn refresh_repository(
    handle: &Mutex<Repository>,
    root: &str,
    head: &str,
    agents: &[ActiveFile],
    preparation: (bool, RefreshBase),
) -> bool {
    let _build = BUILD.lock();
    if handle.lock().is_fresh(head, agents) {
        return true;
    }
    let (honor_desired, base) = preparation;
    let outcome = compute_refresh(base, root, head, agents);
    handle.lock().apply_outcome(outcome, honor_desired)
}

fn prepare_unlocked(
    handle: &Mutex<Repository>,
    root: &str,
    head: &str,
    files: &[ActiveFile],
    grouping: Arc<dyn grouping::Grouping>,
) {
    crate::host::lower_thread_priority();
    let (needs_fast, mut base) = {
        let repo = handle.lock();
        (
            repo.atlas.is_none() || repo.head != head,
            repo.snapshot_base(),
        )
    };
    base.grouping = grouping;
    if needs_fast {
        publish_head_snapshot(handle, root, head, files, &base);
    }
    refresh_repository(handle, root, head, files, (true, base));
}

type CacheKey = (String, String);
type Cached = (Instant, Arc<Mutex<Repository>>);
/// Keep enough repos warm across multi-repo workspaces and open tabs so status
/// refreshes do not evict and rebuild active settlements.
const KEPT: usize = 32;
/// History replays read whole repositories through git; run one at a time.
static BUILD: Mutex<()> = Mutex::new(());

#[derive(Default)]
pub struct Villages {
    cache: Mutex<BTreeMap<CacheKey, Cached>>,
    /// Keyed by repository and grouping, not by cache entry, so an evicted and recreated entry
    /// cannot start a second replay while the first is still running.
    preparing: Arc<Mutex<BTreeSet<CacheKey>>>,
}

/// Snapshot-derived paths from working agents. HTTP callers can request tile IDs
/// and lookups, but cannot supply filesystem roots or files to read.
#[derive(Clone, PartialEq, Eq, Ord, PartialOrd)]
pub struct ActiveFile {
    pub checkout: String,
    pub path: String,
}

pub struct TileQuery<'a> {
    pub grouping: Option<&'a str>,
    pub active_files: &'a [ActiveFile],
    pub version: Option<&'a str>,
    pub ids: &'a [usize],
    pub paths: &'a [String],
}
impl Villages {
    pub(crate) fn dependency_page(&self, root: &str, version: &str) -> Option<axum::body::Bytes> {
        let key = (root.to_owned(), "dependencies".to_owned());
        let handle = self.cache.lock().get(&key)?.1.clone();
        handle.lock().revision(version)?.dependency_page.clone()
    }

    fn repository(
        &self,
        root: &str,
        grouping: Arc<dyn grouping::Grouping>,
    ) -> Arc<Mutex<Repository>> {
        let key = (root.to_owned(), grouping.name().to_owned());
        let mut cache = self.cache.lock();
        if !cache.contains_key(&key) && cache.len() >= KEPT {
            let busy = self.preparing.lock();
            if let Some(key) = cache
                .iter()
                .filter(|(k, _)| !busy.contains(*k))
                .min_by_key(|(_, (at, _))| *at)
                .map(|(k, _)| k.clone())
            {
                cache.remove(&key);
            }
        }
        let entry = cache.entry(key).or_insert_with(|| {
            (
                Instant::now(),
                Arc::new(Mutex::new(Repository {
                    grouping,
                    ..Repository::default()
                })),
            )
        });
        entry.0 = Instant::now();
        entry.1.clone()
    }
    /// HTTP only schedules preparation and reads the last immutable atlas.
    pub fn cached(&self, root: &str, head: &str, query: TileQuery<'_>) -> (u16, Value) {
        let Some(grouping) = grouping::named(query.grouping) else {
            return (400, json!({"error":"Unknown village grouping"}));
        };
        self.cached_grouped(root, head, query, grouping)
    }
    pub(crate) fn cached_grouped(
        &self,
        root: &str,
        head: &str,
        query: TileQuery<'_>,
        grouping: Arc<dyn grouping::Grouping>,
    ) -> (u16, Value) {
        let handle = self.repository(root, grouping.clone());
        let mut repo = handle.lock();
        repo.desired_head = head.into();
        repo.grouping = grouping.clone();
        let due = !repo.is_fresh(head, query.active_files);
        let key = (root.to_owned(), grouping.name().to_owned());
        if due && self.preparing.lock().insert(key.clone()) {
            let handle = handle.clone();
            let preparing = self.preparing.clone();
            let root = root.to_owned();
            let head = head.to_owned();
            let files = query.active_files.to_vec();
            let grouping = grouping.clone();
            std::thread::spawn(move || {
                let _guard = PreparingGuard { preparing, key };
                prepare_unlocked(&handle, &root, &head, &files, grouping);
            });
        }
        if repo.atlas.is_none() {
            return (
                200,
                json!(VillagePage {
                    grouping: grouping.name(),
                    loading: Some(true),
                    ..VillagePage::default()
                }),
            );
        }
        repo.page(query)
    }
    pub fn get(&self, root: &str, head: &str, query: TileQuery<'_>) -> (u16, Value) {
        match grouping::named(query.grouping) {
            Some(grouping) => self.get_grouped(root, head, query, grouping),
            None => (400, json!({"error":"Unknown village grouping"})),
        }
    }
    fn get_grouped(
        &self,
        root: &str,
        head: &str,
        query: TileQuery<'_>,
        grouping: Arc<dyn grouping::Grouping>,
    ) -> (u16, Value) {
        let TileQuery {
            version,
            active_files,
            ids,
            paths,
            ..
        } = query;
        let handle = self.repository(root, grouping.clone());
        let needs_refresh = {
            let repo = handle.lock();
            version.is_none() || repo.atlas.is_none() || repo.full_head != head
        };
        let mut base = handle.lock().snapshot_base();
        base.grouping = grouping.clone();
        if needs_refresh && !refresh_repository(&handle, root, head, active_files, (false, base)) {
            return (503, json!({"error":"Could not read village history"}));
        }
        let repo = handle.lock();
        if repo.atlas.is_none() {
            return (503, json!({"error":"Could not read village history"}));
        }
        repo.page(TileQuery {
            grouping: Some(grouping.name()),
            version,
            active_files,
            ids,
            paths,
        })
    }
}

/// Build a compact, SHA-free static folder village atlas from committed Git history.
pub fn public_folder_atlas(root: &str, head: &str) -> Option<Value> {
    let parcels = history::committed(root, head)?;
    let atlas = assemble_atlas(&grouping::Folders, parcels);
    Some(wire::public_folder_page(&atlas))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod golden_tests;

#[cfg(test)]
mod grouping_tests;

#[cfg(test)]
mod dependency_tests;
