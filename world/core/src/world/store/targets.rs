//! Target configuration, visibility syncing, and on-demand refresh helpers for `WorldStore`.
use serde_json::{Value, json};
use std::path::Path;

use crate::error::Result;
use crate::target_store::{self, RepoSuggestion, ValidatedTarget};

use super::WorldStore;

impl WorldStore {
    pub fn editable_targets(&self) -> bool {
        self.unlisted
    }

    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    pub fn request_refresh(&self) {
        let mut signal = self.signal.lock();
        signal.generation = signal.generation.wrapping_add(1);
        self.wake.notify_all();
    }

    pub fn configured_targets(&self) -> Vec<String> {
        if !self.unlisted {
            return Vec::new();
        }
        target_store::read_targets_in(&self.config_dir)
    }

    pub fn hidden_targets(&self) -> Vec<String> {
        if !self.unlisted {
            return Vec::new();
        }
        target_store::read_hidden_in(&self.config_dir)
    }

    pub fn sync_hidden(&self) {
        if !self.unlisted {
            return;
        }
        let _guard = self.publication.lock();
        self.publish(self.snapshot_data());
    }

    pub(super) fn stamp_hidden(&self, data: &mut Value) {
        if !self.unlisted {
            return;
        }
        let hidden = target_store::read_hidden_in(&self.config_dir);
        if hidden.is_empty() {
            if let Some(obj) = data.as_object_mut() {
                obj.remove("hiddenTargets");
            }
        } else {
            data["hiddenTargets"] = json!(hidden);
        }
    }

    pub fn add_target(&self, raw: &str) -> Result<(ValidatedTarget, Vec<String>)> {
        let result = target_store::add_target_in(&self.config_dir, raw)?;
        self.sync_hidden();
        self.request_refresh();
        Ok(result)
    }

    pub fn remove_target(&self, raw: &str, also_hide: bool) -> Result<(bool, Vec<String>)> {
        let result = target_store::remove_target_in(&self.config_dir, raw, also_hide)?;
        self.sync_hidden();
        if result.0 {
            self.request_refresh();
        }
        Ok(result)
    }

    pub fn set_target_visibility(
        &self,
        target: &str,
        visible: bool,
        promote: bool,
    ) -> Result<(Vec<String>, bool)> {
        let result = target_store::set_visibility_in(&self.config_dir, target, visible, promote)?;
        self.sync_hidden();
        if result.1 {
            self.request_refresh();
        }
        Ok(result)
    }

    pub fn clear_hidden_targets(&self) -> Result<Vec<String>> {
        let hidden = target_store::clear_hidden_in(&self.config_dir)?;
        self.sync_hidden();
        Ok(hidden)
    }

    pub fn suggest_targets(&self, query: &str) -> Vec<RepoSuggestion> {
        let mut roots = self.configured_targets();
        let data = self.snapshot_data();
        if let Some(factories) = data["factories"].as_array() {
            for entry in factories {
                if let Some(root) = entry["repoRoot"].as_str() {
                    roots.push(root.to_owned());
                }
            }
        }
        target_store::suggest_repos(query, &roots)
    }
}
