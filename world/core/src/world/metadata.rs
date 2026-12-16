//! Slow-path metadata retained for lightweight, repository-specific live projection.
use super::{
    entries,
    expedition_route::{ExpeditionRoute, eligible_expedition},
};
use crate::{feeds::FactoryBinding, repo};
use serde_json::Value;
use super::schema::{self, Factory, Expedition};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Default)]
pub(super) struct SnapshotMetadata {
    pub configs: Vec<FactoryBinding>,
    pub folders: BTreeMap<String, Vec<String>>,
}

impl SnapshotMetadata {
    /// Reuse already loaded settlement catalogs without doing any I/O.
    pub fn from_entries(configs: &[FactoryBinding], entries: &[Factory]) -> Self {
        let mut metadata = Self {
            configs: configs.to_vec(),
            ..Self::default()
        };
        metadata.update_entries(entries);
        metadata
    }

    pub fn update_entries(&mut self, entries: &[Factory]) {
        self.folders.extend(
            entries
                .iter()
                .filter_map(|entry| Some((entry.repo_root.clone()?, entries::folder_names(entry)))),
        );
    }

    /// Called only during background/one-shot assembly, including lanes without active runs.
    pub fn discover(&mut self, entries: &[Factory], runs: &[Value], unlisted: bool) {
        let claimed = entries::claimed_run_ids(entries);
        let mut roots: BTreeSet<_> = self
            .configs
            .iter()
            .flat_map(|cfg| &cfg.lanes)
            .filter_map(|lane| repo::repo_root(&lane.checkout))
            .collect();
        roots.extend(
            runs.iter()
                .filter(|run| eligible_expedition(run, &self.configs, &claimed))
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
                        (
                            root,
                            schema::field::<Vec<schema::Folder>>(&state["folders"])
                                .unwrap_or_default()
                                .into_iter()
                                .map(|f| f.name)
                                .collect(),
                        )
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
    pub fn project_expedition(&self, expedition: &mut Expedition, activity: &Value) {
        let root = expedition.repo_root.as_deref();
        let names = root
            .and_then(|r| self.folders.get(r))
            .or_else(|| {
                expedition
                    .canonical_repo_root
                    .as_ref()
                    .and_then(|r| self.folders.get(r))
            })
            .map(Vec::as_slice)
            .unwrap_or_default();
        let recent = entries::rows(&activity["recent"]);
        let (recent, folder) = entries::tag_actions(
            recent[recent.len().saturating_sub(6)..]
                .iter()
                .filter_map(schema::field)
                .collect(),
            root,
            names,
        );
        expedition.recent = Some(recent);
        expedition.folder = folder;
        expedition.executions = Some(schema::field(&activity["executions"]));
        expedition.step = schema::field(&activity["step"]);
        expedition.step_started = schema::field(&activity["stepStarted"]);
        expedition.run_details = Some(schema::field(&activity["runDetails"]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
                json!({"at":format!("2026-12-16T00:00:0{i}Z"), "kind":"Edit",
            "text":format!("/secondary/backend/file{i}")})
            })
            .collect();
        let activity = json!({"step":"review", "stepStarted":"start", "recent":actions});
        let mut expedition: Expedition = serde_json::from_value(
            json!({"attachedTo":"primary-factory", "repoRoot":"/secondary"}),
        )
        .unwrap();
        metadata.project_expedition(&mut expedition, &activity);
        assert_eq!(schema::value(&expedition)["folder"], "backend");
        assert_eq!(
            schema::value(&expedition)["recent"]
                .as_array()
                .unwrap()
                .len(),
            6
        );
        assert_eq!(
            schema::value(&expedition)["recent"][0]["at"],
            "2026-12-16T00:00:02Z"
        );
        assert_eq!(schema::value(&expedition)["recent"][5]["folder"], "backend");
        assert_eq!(schema::value(&expedition)["step"], "review");
        assert_eq!(schema::value(&expedition)["stepStarted"], "start");
        expedition.repo_root = Some("/unknown".into());
        metadata.project_expedition(&mut expedition, &activity);
        assert!(
            expedition.folder.is_none(),
            "never substitute the attachment's catalog"
        );
    }
}
