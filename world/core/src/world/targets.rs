//! Load configured Git repositories and provider-agnostic `factory-feed-v1` feeds in parallel.
use serde_json::Value;
use std::collections::BTreeMap;

use super::entries::{self, rows};
use super::schema::{self, Factory};
use super::snapshot::profile;
use crate::{
    error::WorldError,
    feeds::{self, FactoryBinding, FactoryFeedEntry, FactoryFeedPayload, FactoryFeedSource},
    host, repo,
};

fn factory_report(binding: &FactoryBinding, entry: &FactoryFeedEntry) -> Value {
    let root = binding
        .lanes
        .first()
        .filter(|_| binding.lanes.iter().any(|l| !l.workspace))
        .and_then(|lane| repo::repo_root(&lane.checkout))
        .or_else(|| {
            entry
                .repo_root
                .as_deref()
                .map(host::expand_tilde)
                .and_then(|path| repo::repo_root(&path))
        });
    let mut record = Factory {
        factory: entry.name.clone(),
        kind: Some("factory".into()),
        repo_root: root.clone(),
        repo_id: root.as_deref().and_then(repo::git_tools::repository_id),
        base_branch: Some(binding.base_branch.clone()),
        github_url: entry.github_url.clone(),
        targets: Some(entry.targets.clone()),
        folders: Some(Vec::new()),
        roster: Some(entry.roster.clone()),
        lanes: Some(entry.lanes.clone()),
        graph: entry.graph.clone(),
        graph_profiles: (!entry.graph_profiles.is_empty()).then(|| entry.graph_profiles.clone()),
        work_source: entry.work_source.clone(),
        run_timeline: Some(entry.run_timeline.clone()),
        ledger_timeline: Some(entry.ledger_timeline.clone()),
        change_timeline: Some(entry.change_timeline.clone()),
        queue_timeline: Some(entry.queue_timeline.clone()),
        epic_timeline: Some(entry.epic_timeline.clone()),
        alert_timeline: Some(entry.alert_timeline.clone()),
        changes: Some(entry.changes.clone()),
        history: Some(entry.history.clone()),
        categories: Some(entry.categories.clone()),
        history_total: Some(entry.history_total.unwrap_or(entry.history.len() as i64)),
        delivered_total: Some(entry.delivered_total.unwrap_or(0)),
        kept_changes: Some(entry.kept_changes.unwrap_or(0)),
        stall_config: entry.stall_config.clone(),
        paused: entry.paused,
        last_run_failed: Some(entry.last_run_failed.unwrap_or(false)),
        epics: Some(entry.epics.clone()),
        owner_alerts: Some(entry.owner_alerts.clone()),
        triggers: entry.triggers.clone(),
        operations: entry.operations.clone().map(Some),
        stalled: entry.stalled.clone().map(Some),
        waiting: Some(entry.waiting.clone()),
        extra: entry.extra.clone(),
        ..Default::default()
    };
    if let Some(error) = &entry.error {
        record.error = Some(error.clone());
    }
    schema::value(record)
}

fn complete_factory(report: &mut Value, binding: &FactoryBinding) {
    let names = entries::folder_names(report);
    let members = rows(&report["roster"]).to_vec();
    report["lanes"] = rows(&report["lanes"])
        .iter()
        .filter(|lane| lane.is_object())
        .cloned()
        .map(|lane| entries::enrich_lane(binding, &members, lane, &names))
        .collect();
}

#[derive(Default)]
pub(super) struct Targets {
    pub(super) entries: Vec<Value>,
    pub(super) configs: Vec<FactoryBinding>,
    factory_indices: Vec<usize>,
    pub(super) feed_runs: Option<Vec<Value>>,
}

impl Targets {
    pub(super) fn load(paths: &[String], explicit_feeds: &[FactoryFeedSource]) -> Self {
        let resolved_feeds = feeds::resolve_feeds(explicit_feeds);
        let (feed_results, heads) = std::thread::scope(|s| {
            let feed_handle = s.spawn(|| match &resolved_feeds {
                Ok(sources) => sources
                    .iter()
                    .map(|source| {
                        let out = profile("factory_feed_snapshot", || {
                            source.snapshot_with(host::default_host())
                        });
                        (source.label(), out)
                    })
                    .collect::<Vec<_>>(),
                Err(err) => vec![(
                    "factory-feed".into(),
                    Err(WorldError::External(err.to_string())),
                )],
            });
            let heads = profile("repo_heads", || repo_heads(s, paths));
            let feed_results = feed_handle.join().unwrap_or_else(|_| {
                vec![(
                    "factory-feed".into(),
                    Err(WorldError::External(
                        "factory feed snapshot panicked".into(),
                    )),
                )]
            });
            (feed_results, heads)
        });
        let mut targets = Self::default();
        for (label, result) in feed_results {
            targets.ingest_feed(&label, result);
        }
        for path in paths {
            targets.add_repo(path, heads.get(path).and_then(Option::as_ref));
        }
        targets
    }

    fn ingest_feed(&mut self, label: &str, result: crate::error::Result<FactoryFeedPayload>) {
        match result {
            Ok(payload) => {
                if !payload.runs.is_empty() {
                    self.feed_runs
                        .get_or_insert_with(Vec::new)
                        .extend(payload.runs);
                }
                for entry in payload.factories {
                    if let Some(error) = entry.error.as_deref() {
                        let name = if entry.name.is_empty() {
                            label
                        } else {
                            entry.name.as_str()
                        };
                        self.entries.push(entries::error_entry(name, error));
                        continue;
                    }
                    let binding = entry.binding();
                    self.factory_indices.push(self.entries.len());
                    self.entries.push(factory_report(&binding, &entry));
                    self.configs.push(binding);
                }
            }
            Err(err) => {
                self.entries
                    .push(entries::error_entry(label, err.to_string()));
            }
        }
    }

    fn add_repo(&mut self, path: &str, head: Option<&entries::RepoHead>) {
        let Some(head) = head else {
            self.entries.push(entries::error_entry(
                path,
                format!("not a git repository: {path}"),
            ));
            return;
        };
        if !self.entries.iter().any(|e| e["repoRoot"] == head.root()) {
            self.entries
                .push(entries::head_report(head, &self.entries, false));
        }
    }

    pub(super) fn local(&mut self) {
        std::thread::scope(|s| {
            for entry in &mut self.entries {
                s.spawn(move || entries::load_local_settlement(entry));
            }
        });
    }

    pub(super) fn complete(&mut self, start: usize, publish: &mut dyn FnMut(&[Value])) {
        if start == self.entries.len() {
            return;
        }
        let factory_map: BTreeMap<usize, &FactoryBinding> = self
            .factory_indices
            .iter()
            .copied()
            .zip(&self.configs)
            .collect();
        std::thread::scope(|s| {
            // Bound queued snapshots if the UI consumer is slower than hydration.
            let (send, recv) = std::sync::mpsc::sync_channel(1);
            for (idx, original) in self.entries.iter().enumerate().skip(start) {
                let mut entry = original.clone();
                let send = send.clone();
                let binding = factory_map.get(&idx).copied();
                s.spawn(move || {
                    feeds::run_details::profiles::discover(&mut entry);
                    if let Some(root) = entries::history_root(&entry).map(str::to_owned) {
                        let state =
                            repo::settlement::repo_settlement_progressive(&root, &mut |state| {
                                entries::apply_settlement(&mut entry, &state);
                                let _ = send.send((idx, entry.clone()));
                            });
                        if let Some(state) = state {
                            entries::apply_settlement(&mut entry, &state);
                        }
                    }
                    if let Some(cfg) = binding {
                        complete_factory(&mut entry, cfg);
                    }
                    let _ = send.send((idx, entry));
                });
            }
            drop(send);
            for (idx, entry) in recv {
                self.entries[idx] = entry;
                publish(&self.entries);
            }
        });
    }
}

/// Resolve every repo target's root and branches in parallel, keyed by its configured path.
fn repo_heads<'scope, 'env>(
    s: &'scope std::thread::Scope<'scope, 'env>,
    paths: &'env [String],
) -> BTreeMap<String, Option<entries::RepoHead>> {
    let handles: Vec<_> = paths
        .iter()
        .map(|p| {
            let head =
                s.spawn(move || repo::repo_root(&host::expand_tilde(p)).map(entries::repo_head));
            (p.clone(), head)
        })
        .collect();
    handles
        .into_iter()
        .map(|(p, head)| (p, head.join().ok().flatten()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{Host, default_host, run_strings};
    use serde_json::json;

    fn git_repo(dir: &std::path::Path) -> String {
        let run = |args: &[&str]| {
            assert!(
                default_host()
                    .run(&run_strings(args), Some(dir), 10, None)
                    .ok()
            )
        };
        run(&["git", "init", "-q", "-b", "main"]);
        run(&[
            "git",
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ]);
        dir.to_string_lossy().into_owned()
    }

    #[test]
    fn parallel_lookups_keep_configured_order_and_isolate_missing_repos() {
        let dir = tempfile::tempdir().unwrap();
        let repo_dir = dir.path().join("present");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let repo = git_repo(&repo_dir);
        let missing = dir.path().join("missing-repo");
        let paths = [missing.to_string_lossy().into_owned(), repo.clone()];
        let targets = Targets::load(&paths, &[]);
        assert_eq!(targets.entries.len(), 2);
        assert_eq!(targets.entries[0]["factory"], "missing-repo");
        assert!(targets.entries[0]["error"].is_string());
        let canonical = std::fs::canonicalize(&repo).unwrap();
        assert_eq!(targets.entries[1]["repoRoot"], json!(canonical));
        assert_eq!(targets.entries[1]["branch"], "main");
    }

    #[test]
    fn explicit_json_factory_feed_loads_hosted_factories_alongside_repos() {
        let dir = tempfile::tempdir().unwrap();
        let repo_dir = dir.path().join("local-repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let repo = git_repo(&repo_dir);
        let feed_path = dir.path().join("platform.json");
        std::fs::write(
            &feed_path,
            json!({
                "version": 1,
                "runs": [],
                "factories": [{
                    "name": "platform-payments",
                    "workSource": "schedule",
                    "githubUrl": "https://github.com/acme/payments",
                    "graphProfiles": [{
                        "name": "PR Review",
                        "graphId": "g-1",
                        "factoryId": "fac-1",
                        "nodes": [
                            {"name": "worker", "kind": "agent", "stage": 0},
                            {"name": "review", "kind": "agent", "stage": 1}
                        ],
                        "edges": [
                            {"from": "worker", "to": "review"}
                        ]
                    }]
                }]
            })
            .to_string(),
        )
        .unwrap();
        let feed = FactoryFeedSource::File(feed_path);
        let targets = Targets::load(&[repo], &[feed]);
        assert_eq!(targets.entries.len(), 2);
        assert_eq!(targets.entries[0]["factory"], "platform-payments");
        assert_eq!(targets.entries[0]["kind"], "factory");
        assert_eq!(
            targets.entries[0]["githubUrl"],
            "https://github.com/acme/payments"
        );
        assert_eq!(targets.entries[0]["graphProfiles"][0]["factoryId"], "fac-1");
        assert_eq!(targets.entries[1]["kind"], "repo");
    }
}
