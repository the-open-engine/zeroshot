//! Load configured Git repositories and provider-agnostic `factory-feed-v1` feeds in parallel.
use serde_json::Value;
use std::collections::BTreeMap;

use super::entries;
use super::schema::Factory;
use super::domain::{self, Town, Target};
use super::snapshot::profile;
use crate::{
    error::WorldError,
    feeds::{self, FactoryBinding, FactoryFeedEntry, FactoryFeedPayload, FactoryFeedSet},
    host, repo,
};

fn factory_report(
    binding: &FactoryBinding,
    entry: &FactoryFeedEntry,
) -> crate::error::Result<(Factory, Option<Town>)> {
    // Factory-feed extensions can already be known snapshot fields (repoId,
    // folders, checkoutRoot, ...). Import them once at the provider boundary.
    let extensions: Factory = serde_json::from_value(Value::Object(entry.extra.clone()))?;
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
    let checkout = extensions
        .checkout_root
        .as_ref()
        .and_then(|path| path.as_deref())
        .map(host::expand_tilde)
        .and_then(|path| repo::repo_root(&path));
    let mut record = Factory {
        factory: entry.name.clone(),
        kind: extensions.kind.clone().or_else(|| Some("factory".into())),
        repo_root: root.clone().or_else(|| entry.repo_root.clone()),
        checkout_root: checkout
            .clone()
            .map(Some)
            .or_else(|| extensions.checkout_root.clone())
            .or_else(|| (root.is_none() && entry.repo_root.is_some()).then_some(None)),
        repo_id: root
            .as_deref()
            .and_then(repo::git_tools::repository_id)
            .or_else(|| extensions.repo_id.clone()),
        base_branch: Some(binding.base_branch.clone()),
        web_url: entry.web_url.clone(),
        targets: Some(entry.targets.clone()),
        folders: Some(extensions.folders.clone().unwrap_or_default()),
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
        ..extensions
    };
    if let Some(error) = &entry.error {
        record.error = Some(error.clone());
    }
    Ok((record, checkout.or(root).map(Town::at)))
}

fn complete_factory(report: &mut Factory, binding: &FactoryBinding, feed: &dyn feeds::RunFeed) {
    let names = entries::folder_names(report);
    let members = report.roster.as_deref().unwrap_or_default();
    report.lanes = report.lanes.take().map(|lanes| {
        lanes
            .into_iter()
            .map(|lane| entries::hydrate_lane(binding, members, lane, &names, feed))
            .collect()
    });
}

#[derive(Default)]
pub(super) struct Targets {
    pub(super) entries: Vec<Factory>,
    pub(super) configs: Vec<FactoryBinding>,
    domains: BTreeMap<usize, Target>,
    pub(super) feed_runs: Option<Vec<Value>>,
}

impl Targets {
    pub(super) fn load(paths: &[String], feeds: &FactoryFeedSet) -> Self {
        let (feed_results, heads) = std::thread::scope(|s| {
            let feed_handle = s.spawn(|| {
                feeds
                    .feeds()
                    .iter()
                    .map(|feed| {
                        let out = profile("factory_feed_snapshot", || feed.snapshot());
                        (feed.label(), out)
                    })
                    .collect::<Vec<_>>()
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
                    let (report, town) = match factory_report(&binding, &entry) {
                        Ok(report) => report,
                        Err(error) => {
                            self.entries.push(entries::error_entry(&entry.name, error));
                            continue;
                        }
                    };
                    self.domains.insert(
                        self.entries.len(),
                        Target::Factory(domain::Factory {
                            binding: binding.clone(),
                            town,
                        }),
                    );
                    self.entries.push(report);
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
        if !self
            .entries
            .iter()
            .any(|e| e.repo_root.as_deref() == Some(head.root()))
        {
            self.domains
                .insert(self.entries.len(), Target::Town(head.clone()));
            self.entries
                .push(entries::head_report(head, &self.entries, false));
        }
    }

    /// Explicitly register towns promoted from local transcript/run history.
    pub(super) fn register_towns(&mut self, start: usize) {
        for (idx, entry) in self.entries.iter().enumerate().skip(start) {
            if let std::collections::btree_map::Entry::Vacant(slot) = self.domains.entry(idx)
                && let Some(root) = entries::history_root(entry)
            {
                slot.insert(Target::Town(Town::at(root.to_owned())));
            }
        }
    }

    pub(super) fn local(&mut self) {
        std::thread::scope(|s| {
            for (idx, entry) in self.entries.iter_mut().enumerate() {
                if self.domains.get(&idx).and_then(Target::town).is_some() {
                    s.spawn(move || entries::load_local_settlement(entry));
                }
            }
        });
    }

    pub(super) fn complete(
        &mut self,
        start: usize,
        publish: &mut dyn FnMut(&[Factory]),
        feed: &dyn feeds::RunFeed,
    ) {
        if start == self.entries.len() {
            return;
        }
        std::thread::scope(|s| {
            // Bound queued snapshots if the UI consumer is slower than hydration.
            let (send, recv) = std::sync::mpsc::sync_channel(1);
            for (idx, original) in self.entries.iter().enumerate().skip(start) {
                let mut entry = original.clone();
                let send = send.clone();
                let binding = self
                    .domains
                    .get(&idx)
                    .and_then(Target::factory)
                    .map(|f| &f.binding);
                let town = self.domains.get(&idx).and_then(Target::town);
                s.spawn(move || {
                    if let Some(town) = town {
                        feeds::run_details::profiles::discover_typed(&mut entry);
                        let root = town.checkout.as_deref().unwrap_or(&town.root);
                        let state =
                            repo::settlement::repo_settlement_progressive(root, &mut |state| {
                                entries::apply_settlement(&mut entry, &state);
                                let _ = send.send((idx, entry.clone()));
                            });
                        if let Some(state) = state {
                            entries::apply_settlement(&mut entry, &state);
                        }
                    }
                    if let Some(cfg) = binding {
                        complete_factory(&mut entry, cfg, feed);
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
        let targets = Targets::load(&paths, &FactoryFeedSet::none());
        let entries = serde_json::to_value(&targets.entries).unwrap();
        assert_eq!(targets.entries.len(), 2);
        assert_eq!(entries[0]["factory"], "missing-repo");
        assert!(entries[0]["error"].is_string());
        let canonical = std::fs::canonicalize(&repo).unwrap();
        assert_eq!(entries[1]["repoRoot"], json!(canonical));
        assert_eq!(entries[1]["branch"], "main");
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
                    "webUrl": "https://github.com/acme/payments",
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
        let feeds =
            FactoryFeedSet::from_sources(vec![crate::feeds::FactoryFeedSource::File(feed_path)]);
        let targets = Targets::load(&[repo], &feeds);
        let entries = serde_json::to_value(&targets.entries).unwrap();
        assert_eq!(targets.entries.len(), 2);
        assert_eq!(entries[0]["factory"], "platform-payments");
        assert_eq!(entries[0]["kind"], "factory");
        assert_eq!(entries[0]["webUrl"], "https://github.com/acme/payments");
        assert_eq!(entries[0]["graphProfiles"][0]["factoryId"], "fac-1");
        assert_eq!(entries[1]["kind"], "repo");
    }

    #[test]
    fn factory_feed_with_linked_worktree_checkout_builds_town_from_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let main_dir = dir.path().join("main-repo");
        std::fs::create_dir_all(&main_dir).unwrap();
        let main_repo = git_repo(&main_dir);
        let run = |cwd: &std::path::Path, args: &[&str]| {
            assert!(
                default_host()
                    .run(&run_strings(args), Some(cwd), 10, None)
                    .ok()
            )
        };
        std::fs::create_dir_all(main_dir.join("main_only")).unwrap();
        std::fs::write(main_dir.join("main_only/lib.rs"), "pub fn main_only() {}\n").unwrap();
        run(&main_dir, &["git", "add", "."]);
        run(
            &main_dir,
            &[
                "git",
                "-c",
                "user.email=t@t",
                "-c",
                "user.name=t",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "add main folder",
            ],
        );

        let wt_dir = dir.path().join("linked-wt");
        let wt_str = wt_dir.to_string_lossy().into_owned();
        run(
            &main_dir,
            &["git", "worktree", "add", "-q", "-b", "wt-branch", &wt_str],
        );
        std::fs::create_dir_all(wt_dir.join("wt_only")).unwrap();
        std::fs::write(wt_dir.join("wt_only/lib.rs"), "pub fn wt_only() {}\n").unwrap();
        run(&wt_dir, &["git", "add", "."]);
        run(
            &wt_dir,
            &[
                "git",
                "-c",
                "user.email=t@t",
                "-c",
                "user.name=t",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "add worktree folder",
            ],
        );

        let feed_path = dir.path().join("worktree-feed.json");
        std::fs::write(
            &feed_path,
            json!({
                "version": 1,
                "runs": [],
                "factories": [{
                    "name": "wt-factory",
                    "repoRoot": main_repo,
                    "checkoutRoot": wt_str
                }]
            })
            .to_string(),
        )
        .unwrap();
        let feeds =
            FactoryFeedSet::from_sources(vec![crate::feeds::FactoryFeedSource::File(feed_path)]);
        let mut targets = Targets::load(&[], &feeds);
        let town = targets.domains.get(&0).and_then(Target::town).unwrap();
        let canonical_wt = std::fs::canonicalize(&wt_dir).unwrap();
        let canonical_wt = canonical_wt.to_string_lossy().into_owned();
        assert_eq!(town.checkout.as_deref(), Some(canonical_wt.as_str()));
        assert_eq!(town.branch.as_deref(), Some("wt-branch"));

        targets.complete(0, &mut |_| {}, &feeds::CliRunFeed::default());
        let folders: Vec<&str> = targets.entries[0]
            .folders
            .iter()
            .flatten()
            .map(|f| f.name.as_str())
            .collect();
        assert!(
            folders.contains(&"wt_only"),
            "expected linked worktree folder in {folders:?}"
        );
        assert_eq!(targets.entries[0].checkout_root, Some(Some(canonical_wt)));
    }
}
