//! Slow-path metadata retained for lightweight, repository-specific live projection.
use super::{
    entries,
    expedition_route::{ExpeditionRoute, eligible_expedition},
};
use crate::{feeds::FactoryBinding, repo};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Default)]
pub(super) struct SnapshotMetadata {
    pub configs: Vec<FactoryBinding>,
    pub folders: BTreeMap<String, Vec<String>>,
}

impl SnapshotMetadata {
    /// Reuse already loaded settlement catalogs without doing any I/O.
    pub fn from_entries(configs: &[FactoryBinding], entries: &[Value]) -> Self {
        let mut metadata = Self {
            configs: configs.to_vec(),
            ..Self::default()
        };
        metadata.update_entries(entries);
        metadata
    }

    pub fn update_entries(&mut self, entries: &[Value]) {
        self.folders.extend(entries.iter().filter_map(|entry| {
            Some((
                entry["repoRoot"].as_str()?.to_owned(),
                entries::folder_names(entry),
            ))
        }));
    }

    /// Called only during background/one-shot assembly, including lanes without active runs.
    pub fn discover(&mut self, entries: &[Value], runs: &[Value], unlisted: bool) {
        let claimed = entries::assigned_run_ids(entries);
        let mut roots: BTreeSet<_> = self
            .configs
            .iter()
            .flat_map(|cfg| &cfg.lanes)
            .filter_map(|lane| repo::repo_root(&lane.checkout))
            .collect();
        roots.extend(
            runs.iter()
                .filter(|run| eligible_expedition(run, &self.configs, &claimed, entries))
                .map(|run| ExpeditionRoute::resolve(run, &self.configs, entries))
                .filter(|route| unlisted || route.target(entries).is_some())
                .filter_map(|route| route.root),
        );
        roots.retain(|root| !self.folders.contains_key(root));
        let catalogs = std::thread::scope(|scope| {
            let tasks: Vec<_> = roots
                .into_iter()
                .map(|root| {
                    scope.spawn(move || {
                        let state = repo::repo_settlement(&root)
                            .unwrap_or_else(|| repo::settlement::local_settlement(&root));
                        (root, entries::folder_names(&state))
                    })
                })
                .collect();
            tasks
                .into_iter()
                .filter_map(|task| task.join().ok())
                .collect::<Vec<_>>()
        });
        self.folders.extend(catalogs);
    }

    /// The same action window, repository catalog and folder tagging in both snapshot modes.
    pub fn project_expedition(&self, expedition: &mut Value, activity: &Value) {
        let root = expedition["repoRoot"].as_str();
        let names = root
            .and_then(|root| self.folders.get(root))
            .or_else(|| {
                expedition["canonicalRepoRoot"]
                    .as_str()
                    .and_then(|r| self.folders.get(r))
            })
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let recent = entries::rows(&activity["recent"]);
        let (recent, folder) = entries::tag_actions(
            recent[recent.len().saturating_sub(6)..].to_vec(),
            root,
            names,
        );
        expedition["recent"] = json!(recent);
        expedition["folder"] = json!(folder);
        expedition["executions"] = activity["executions"].clone();
        expedition["step"] = activity["step"].clone();
        expedition["stepStarted"] = activity["stepStarted"].clone();
        expedition["runDetails"] = activity["runDetails"].clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expedition_projection_uses_its_repository_and_a_shared_action_window() {
        let mut metadata = SnapshotMetadata::default();
        metadata
            .folders
            .insert("/primary".into(), vec!["src".into()]);
        metadata
            .folders
            .insert("/secondary".into(), vec!["backend".into()]);
        let actions: Vec<_> = (0..8)
            .map(|i| {
                json!({"at":i, "kind":"Edit",
            "text":format!("/secondary/backend/file{i}")})
            })
            .collect();
        let activity = json!({"step":"review", "stepStarted":"start", "recent":actions});
        let mut expedition = json!({"attachedTo":"primary-factory", "repoRoot":"/secondary"});
        metadata.project_expedition(&mut expedition, &activity);
        assert_eq!(expedition["folder"], "backend");
        assert_eq!(expedition["recent"].as_array().unwrap().len(), 6);
        assert_eq!(expedition["recent"][0]["at"], 2);
        assert_eq!(expedition["recent"][5]["folder"], "backend");
        assert_eq!(expedition["step"], "review");
        assert_eq!(expedition["stepStarted"], "start");
        expedition["repoRoot"] = json!("/unknown");
        metadata.project_expedition(&mut expedition, &activity);
        assert!(
            expedition["folder"].is_null(),
            "never substitute the attachment's catalog"
        );
    }
}
