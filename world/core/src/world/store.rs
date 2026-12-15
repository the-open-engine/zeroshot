//! Publish replay history on startup and on explicit refresh.
use axum::body::Bytes;
use parking_lot::{Condvar, Mutex, RwLock};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::Arc,
    thread::{self, JoinHandle},
    time::Duration,
};

use super::{entries, last_map::LastMap, snapshot, sources::markers::Markers};
use crate::repo;
use village_target::VillageTarget;

struct Cached {
    data: Arc<Value>,
    body: Bytes,
}

impl Cached {
    /// Collector state stays unchanged for overlay equality and history retention; only the
    /// response bytes cross the contract, so a non-conforming snapshot yields no cache at all.
    fn new(data: Value) -> serde_json::Result<Self> {
        let (_, bytes) = super::WorldSnapshot::publish(data.clone())?;
        Ok(Self {
            data: Arc::new(data),
            body: Bytes::from(bytes),
        })
    }
}

#[derive(Default)]
pub(super) struct StoreSignal {
    pub(super) stopping: bool,
    pub(super) generation: u64,
}

pub struct WorldStore {
    paths: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
    unlisted: bool,
    include_agents: bool,
    focus: Option<usize>,
    config_dir: PathBuf,
    factory_feeds: Vec<crate::feeds::FactoryFeedSource>,
    cache: RwLock<Cached>,
    /// The last contract error logged, so a broken record is reported once, not every refresh.
    rejected: Mutex<String>,
    publication: Mutex<()>,
    markers: Mutex<Markers>,
    updates: tokio::sync::watch::Sender<Bytes>,
    signal: Mutex<StoreSignal>,
    wake: Condvar,
    workers: Mutex<Vec<JoinHandle<()>>>,
    last_map: LastMap,
}

impl WorldStore {
    pub fn new(
        paths: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
        unlisted: bool,
        focus: Option<usize>,
    ) -> Arc<Self> {
        Self::with_config_dir(
            paths,
            unlisted,
            focus,
            crate::target_store::default_config_dir(),
        )
    }

    pub fn with_config_dir(
        paths: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
        unlisted: bool,
        focus: Option<usize>,
        config_dir: PathBuf,
    ) -> Arc<Self> {
        Self::build(paths, unlisted, focus, config_dir, true, Vec::new())
    }

    pub fn with_factory_feeds(
        paths: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
        unlisted: bool,
        focus: Option<usize>,
        factory_feeds: Vec<crate::feeds::FactoryFeedSource>,
    ) -> Arc<Self> {
        Self::build(
            paths,
            unlisted,
            focus,
            crate::target_store::default_config_dir(),
            true,
            factory_feeds,
        )
    }

    /// Browser replay can read Git and zeroshot runs without scanning external agent sessions.
    pub fn replay(
        paths: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
        all: bool,
        include_agents: bool,
    ) -> Arc<Self> {
        Self::replay_with_feeds(paths, all, include_agents, Vec::new())
    }

    /// Browser replay with provider-agnostic `factory-feed-v1` sources.
    pub fn replay_with_feeds(
        paths: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
        all: bool,
        include_agents: bool,
        factory_feeds: Vec<crate::feeds::FactoryFeedSource>,
    ) -> Arc<Self> {
        let factory_feeds = crate::feeds::resolve_feeds(&factory_feeds).unwrap_or(factory_feeds);
        let has_feeds = !factory_feeds.is_empty();
        Self::build(
            paths,
            all,
            (!all && !has_feeds).then_some(0),
            crate::target_store::default_config_dir(),
            include_agents,
            factory_feeds,
        )
    }

    fn build(
        paths: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
        unlisted: bool,
        focus: Option<usize>,
        config_dir: PathBuf,
        include_agents: bool,
        factory_feeds: Vec<crate::feeds::FactoryFeedSource>,
    ) -> Arc<Self> {
        let factory_feeds = crate::feeds::resolve_feeds(&factory_feeds).unwrap_or(factory_feeds);
        let mut initial = snapshot::empty_snapshot(focus);
        initial["loading"] = json!(true);
        Arc::new(Self {
            paths,
            unlisted,
            include_agents,
            focus,
            config_dir,
            factory_feeds,
            cache: RwLock::new(Cached::new(initial.clone()).unwrap_or_else(|_| Cached {
                data: Arc::new(initial.clone()),
                body: Bytes::from_static(br#"{"loading": true}"#),
            })),
            rejected: Mutex::default(),
            publication: Mutex::new(()),
            markers: Mutex::default(),
            updates: tokio::sync::watch::channel(Bytes::from(initial.to_string())).0,
            signal: Mutex::new(StoreSignal::default()),
            wake: Condvar::new(),
            workers: Mutex::new(Vec::new()),
            last_map: LastMap::default(),
        })
    }

    /// The last complete map from an earlier launch with the same targets, for a page opened while live
    /// data is still loading. Once live data is complete, the page reads it like any other update.
    pub fn startup_preview(&self) -> Option<String> {
        if super::last_map::is_complete(&self.cache.read().data) {
            return None;
        }
        self.last_map.load()
    }

    /// One saved map per selection of targets, so launchers never open on each other's maps.
    fn map_key(&self, paths: &[String]) -> String {
        // When several checkouts share an identity the first one selects the replay HEAD.
        let feeds: Vec<_> = self
            .factory_feeds
            .iter()
            .map(crate::feeds::FactoryFeedSource::cache_key)
            .collect();
        format!(
            "checkout:{paths:?}|{}|{:?}|agents={}|feeds={feeds:?}",
            self.unlisted, self.focus, self.include_agents
        )
    }

    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<Bytes> {
        self.updates.subscribe()
    }

    pub fn get(&self) -> Bytes {
        self.cache.read().body.clone()
    }

    /// The checkout of a repository the current snapshot shows, so endpoints never scan other paths.
    pub(crate) fn repo_root(&self, id: Option<&str>, name: Option<&str>) -> Option<String> {
        let cached = self.cache.read();
        let factories = cached.data["factories"].as_array()?;
        let target = VillageTarget::resolve(factories, id, name)?;
        repo::checkouts::working_root(target.entry).map(String::from)
    }

    /// Canonical root and immutable head already sampled by settlement discovery.
    pub(crate) fn import_source(&self, id: &str) -> Option<(String, Option<String>)> {
        let cached = self.cache.read();
        let factories = cached.data["factories"].as_array()?;
        let mut matching = factories.iter().filter(|entry| entry["repoId"] == id);
        let entry = matching.next()?;
        // Several factory targets may share one canonical repository. Only distinct roots
        // or disagreeing revisions are ambiguous for a repository-wide graph.
        if matching.any(|other| {
            other["repoRoot"] != entry["repoRoot"]
                || other["settlement"]["head"] != entry["settlement"]["head"]
        }) {
            return None;
        }
        Some((
            entry["repoRoot"].as_str()?.into(),
            entry["settlement"]["head"].as_str().map(String::from),
        ))
    }

    pub(crate) fn village_source(
        &self,
        id: Option<&str>,
        name: Option<&str>,
    ) -> Option<village_target::VillageSource> {
        village_target::source_in(&self.cache.read().data, id, name)
    }

    /// Share the completed map without cloning its histories or serving a partial total.
    pub fn complete_snapshot(&self) -> Option<Arc<Value>> {
        let cache = self.cache.read();
        super::last_map::is_complete(&cache.data).then(|| Arc::clone(&cache.data))
    }

    pub fn snapshot_data(&self) -> Value {
        let value = self.cache.read().data.clone();
        (*value).clone()
    }

    pub fn start(self: &Arc<Self>) {
        let mut workers = self.workers.lock();
        if !workers.is_empty() || self.signal.lock().stopping {
            return;
        }
        let store = self.clone();
        workers.push(thread::spawn(move || {
            crate::host::lower_thread_priority();
            store.refresh_loop();
        }));
    }

    pub fn stop(&self) {
        let mut workers = self.workers.lock();
        let mut signal = self.signal.lock();
        if signal.stopping {
            return;
        }
        signal.stopping = true;
        self.wake.notify_all();
        drop(signal);
        let deadline = std::time::Instant::now() + Duration::from_millis(250);
        for worker in workers.drain(..) {
            while !worker.is_finished() && std::time::Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            if worker.is_finished() && worker.join().is_err() {
                eprintln!("zeroshot-world: background worker panicked");
            }
        }
    }

    fn replace(&self, data: Value) {
        let _guard = self.publication.lock();
        self.publish(data);
    }

    fn publish(&self, mut data: Value) {
        self.stamp_hidden(&mut data);
        self.markers.lock().apply(&mut data);
        // Like LastMap, a snapshot that breaks the contract is never published: keep the last map.
        let cached = match Cached::new(data) {
            Ok(cached) => cached,
            Err(err) => return self.reject(err.to_string()),
        };
        let body = cached.body.clone();
        *self.cache.write() = cached;
        self.updates.send_replace(body);
    }

    fn reject(&self, err: String) {
        let mut last = self.rejected.lock();
        if *last != err {
            eprintln!("world snapshot breaks the wire contract; keeping the previous map: {err}");
            *last = err;
        }
    }
}

mod targets;
mod village_target;
pub(crate) use village_target::{VillageSource, source_in as village_source_in};
mod sampling;

#[cfg(test)]
mod marker_tests;
#[cfg(test)]
mod publish_tests;

#[cfg(test)]
#[cfg(unix)]
mod import_tests;
