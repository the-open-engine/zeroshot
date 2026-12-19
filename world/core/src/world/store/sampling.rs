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
        // Error snapshots and absent views are presentation state, not a reset
        // of admission history. Keep the last published state of each scope.
        let mut admitted_workspaces = crate::world::identity::read_views(&self.cache.read().data);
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
                factory_feeds: self.factory_feeds.clone(),
                agent_feeds: self.agent_feeds.clone(),
                repositories: self.repositories.clone(),
                run_feeds: self.run_feeds.clone(),
                previous_workspaces: admitted_workspaces.clone(),
            };
            let local = |data, _: &crate::world::metadata::SnapshotMetadata| self.replace(data);
            let (data, _) = snapshot::assemble(&paths, options, first.then_some(&local));
            self.publish_history(data);
            let published = Arc::clone(&self.cache.read().data);
            for view in crate::world::identity::read_views(&published) {
                if let Some(previous) = admitted_workspaces
                    .iter_mut()
                    .find(|old| old.same_scope(&view))
                {
                    *previous = view;
                } else {
                    admitted_workspaces.push(view);
                }
            }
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

    pub(super) fn publish_history(&self, data: Value) {
        let _revision = self.publication.lock();
        self.markers.lock().sample(
            &self.config_dir.join("markers"),
            entries::rows(&data["factories"]),
        );
        self.publish(data);
    }
}
