use super::*;
use crate::world::snapshot::SnapshotOptions;

impl WorldStore {
    pub fn run_discovery_code(&self) -> String {
        let cached = self.cache.read();
        let data = &cached.data;
        let health = &data["runDiscovery"];
        match health["state"].as_str() {
            Some("unavailable") => health["reason"].as_str().unwrap_or("unavailable"),
            Some(state) => state,
            None if super::super::last_map::is_complete(data) => "ready",
            None => "startup",
        }
        .to_owned()
    }

    pub(super) fn refresh_loop(&self) {
        let mut first = true;
        let mut signal = self.signal.lock();
        while !signal.stopping {
            let generation = signal.generation;
            drop(signal);
            if !first {
                // Preserve the current frame until its full replacement is ready.
                let _guard = self.publication.lock();
                let mut current = self.snapshot_data();
                current["hydrating"] = json!(true);
                self.publish(current);
            }
            let paths = (self.paths)();
            self.last_map.prime(&self.map_key(&paths));
            let options = SnapshotOptions {
                config_dir: self.config_dir.clone(),
                unlisted: self.unlisted,
                include_agents: self.include_agents,
                focus: self.focus,
                runs: None,
                run_feed: self.run_feed.clone(),
                agent_feeds: self.agent_feeds.clone(),
                factory_feeds: self.factory_feeds.clone(),
            };
            let local = |data: crate::world::schema::SnapshotData,
                         _: &crate::world::metadata::SnapshotMetadata| {
                self.replace_typed(data)
            };
            let (data, _) = snapshot::assemble(&paths, options, first.then_some(&local));
            self.publish_history(data);
            let published = Arc::clone(&self.cache.read().data);
            self.last_map.save(&published);
            first = false;
            signal = self.signal.lock();
            self.wake
                .wait_while(&mut signal, |s| !s.stopping && s.generation == generation);
        }
    }

    pub(crate) fn push_marker(&self, bytes: &[u8]) -> Result<(), &'static str> {
        let _revision = self.publication.lock();
        let mut data = self.snapshot_data();
        self.markers
            .lock()
            .push(bytes, entries::rows(&data["factories"]))?;
        data["at"] = json!(crate::host::fmt_iso_secs(time::OffsetDateTime::now_utc()));
        self.publish(data.take());
        Ok(())
    }

    pub(super) fn publish_history(&self, data: SnapshotData) {
        let _revision = self.publication.lock();
        self.markers
            .lock()
            .sample_typed(&self.config_dir.join("markers"), &data.factories);
        self.publish_typed(data);
    }
}
