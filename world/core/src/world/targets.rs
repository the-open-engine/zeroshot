//! Load configured Git repositories and provider-agnostic `factory-feed-v1` feeds in parallel.
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

use super::entries::{self, rows};
use super::schema::{self, Factory};
use super::snapshot::profile;
use crate::{
    error::WorldError,
    feeds::{self, FactoryBinding, FactoryFeedEntry, FactoryFeedPayload, FactoryFeedSet},
    host, repo,
};

fn factory_report(binding: &FactoryBinding, entry: &FactoryFeedEntry) -> (Value, Option<String>) {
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
    let alias = entry
        .web_url
        .as_deref()
        .and_then(repo::git_tools::remote_id);
    let mut record = Factory {
        factory: entry.name.clone(),
        kind: Some("factory".into()),
        repo_root: root.clone(),
        repo_id: entry.repo_id.clone().or_else(|| {
            root.as_deref()
                .and_then(repo::git_tools::repository_id)
                .or_else(|| alias.clone())
        }),
        base_branch: Some(binding.base_branch.clone()),
        web_url: entry.web_url.clone(),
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
    (schema::value(record), alias)
}

fn complete_factory(
    report: &mut Value,
    binding: &FactoryBinding,
    feed: Option<&dyn feeds::RunFeed>,
    supplied_runs: &BTreeSet<String>,
) {
    let names = entries::folder_names(report);
    let members = rows(&report["roster"]).to_vec();
    report["lanes"] = rows(&report["lanes"])
        .iter()
        .filter(|lane| lane.is_object())
        .cloned()
        .map(|lane| {
            let feed = feed.filter(|_| {
                !lane["run"]
                    .as_str()
                    .is_some_and(|id| supplied_runs.contains(id))
            });
            entries::hydrate_lane_with_feed((binding, feed), &members, lane, &names)
        })
        .collect();
}

pub(super) struct Targets {
    repositories: std::sync::Arc<dyn super::RepositoryReader>,
    pub(super) run_feeds: feeds::RunFeedSet,
    pub(super) entries: Vec<Value>,
    pub(super) configs: Vec<FactoryBinding>,
    factory_indices: Vec<usize>,
    factory_aliases: BTreeMap<usize, String>,
    pub(super) feed_runs: Vec<feeds::RunContribution>,
    supplied_runs: BTreeSet<String>,
    pub(super) workspaces: Vec<schema::WorkspaceState>,
}

impl Default for Targets {
    fn default() -> Self {
        Self {
            repositories: std::sync::Arc::new(super::GitRepositories),
            run_feeds: feeds::RunFeedSet::default(),
            entries: vec![],
            configs: vec![],
            factory_indices: vec![],
            factory_aliases: BTreeMap::new(),
            feed_runs: vec![],
            supplied_runs: BTreeSet::new(),
            workspaces: vec![],
        }
    }
}

impl Targets {
    #[cfg(test)]
    pub(super) fn load(paths: &[String], feeds: &FactoryFeedSet) -> Self {
        Self::load_with(
            paths,
            feeds,
            std::sync::Arc::new(super::GitRepositories),
            feeds::RunFeedSet::default(),
            |_| {},
        )
    }

    pub(super) fn load_with(
        paths: &[String],
        feeds: &FactoryFeedSet,
        repositories: std::sync::Arc<dyn super::RepositoryReader>,
        run_feeds: feeds::RunFeedSet,
        before_feeds: impl FnOnce(&mut Self),
    ) -> Self {
        let mut targets = Self {
            repositories: repositories.clone(),
            run_feeds,
            ..Self::default()
        };
        let (feed_results, heads) = std::thread::scope(|s| {
            let feed_handle = s.spawn(|| {
                feeds
                    .feeds()
                    .iter()
                    .map(|feed| {
                        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            profile("factory_feed_snapshot", || feed.snapshot())
                        }))
                        .unwrap_or_else(|_| {
                            Err(WorldError::External(
                                "factory feed snapshot panicked".into(),
                            ))
                        });
                        ((format!("factory:{}", feed.cache_key()), feed.label()), out)
                    })
                    .collect::<Vec<_>>()
            });
            let heads = profile("repo_heads", || repo_heads(s, paths, repositories.as_ref()));
            targets.add_repos(paths, &heads);
            before_feeds(&mut targets);
            targets.entries.clear();
            let feed_results = feed_handle.join().unwrap_or_else(|_| {
                vec![(
                    ("factory-feed".into(), "factory-feed".into()),
                    Err(WorldError::External(
                        "factory feed snapshot panicked".into(),
                    )),
                )]
            });
            (feed_results, heads)
        });
        for (source, result) in feed_results {
            targets.ingest_feed(source, result);
        }
        targets.add_repos(paths, &heads);
        targets
    }

    fn add_repos(
        &mut self,
        paths: &[String],
        heads: &BTreeMap<String, Result<entries::RepoHead, String>>,
    ) {
        let mut selected = BTreeSet::new();
        for path in paths {
            let head = heads.get(path).and_then(|r| r.as_ref().ok());
            if let Some(head) = head
                && !selected.insert(head.root())
            {
                continue;
            }
            // A remote alias cannot select between two independent local clones.
            let unambiguous = head.is_some_and(|head| {
                heads
                    .values()
                    .filter_map(|r| r.as_ref().ok())
                    .all(|other| other.id() != head.id() || other.root() == head.root())
            });
            if let Some(Err(error)) = heads.get(path) {
                self.entries.push(entries::error_entry(path, error));
            } else {
                self.add_repo(path, head, unambiguous);
            }
        }
    }

    fn ingest_feed(
        &mut self,
        (source, label): (String, String),
        result: crate::error::Result<FactoryFeedPayload>,
    ) {
        match result {
            Ok(payload) => {
                if let Some(views) = payload.workspaces {
                    super::identity::merge_views(&mut self.workspaces, views);
                    return;
                }
                let public_ids =
                    self.run_feeds
                        .supplied_public_ids(&source, &payload.runs, &payload.factories);
                self.supplied_runs
                    .extend(public_ids.iter().flat_map(|ids| ids.values().cloned()));
                if !payload.runs.is_empty() {
                    self.feed_runs
                        .extend(
                            payload
                                .runs
                                .into_iter()
                                .map(|record| feeds::RunContribution {
                                    source: source.clone(),
                                    id: record["runId"].as_str().unwrap_or_default().into(),
                                    record,
                                }),
                        );
                }
                for (mut entry, public_ids) in payload.factories.into_iter().zip(public_ids) {
                    for run in feeds::factory_references(&entry)
                        .filter(|run| public_ids.contains_key(&run.id))
                    {
                        let mut record = schema::value(run);
                        if let Some(record) = record.as_object_mut() {
                            record.remove("id");
                        }
                        record["runId"] = serde_json::json!(run.id);
                        if record["attachedTo"].is_null() {
                            record["attachedTo"] = serde_json::json!(entry.name);
                        }
                        self.feed_runs.push(feeds::RunContribution {
                            source: source.clone(),
                            id: run.id.clone(),
                            record,
                        });
                    }
                    scope_run_references(&mut entry, &public_ids);
                    if let Some(error) = entry.error.as_deref() {
                        let name = if entry.name.is_empty() {
                            label.as_str()
                        } else {
                            entry.name.as_str()
                        };
                        self.entries.push(entries::error_entry(name, error));
                        continue;
                    }
                    let mut binding = entry.binding();
                    let (report, alias) = factory_report(&binding, &entry);
                    binding.repo_id = report["repoId"].as_str().map(str::to_owned);
                    if let Some(alias) = alias {
                        self.factory_aliases.insert(self.entries.len(), alias);
                    }
                    self.factory_indices.push(self.entries.len());
                    self.entries.push(report);
                    self.configs.push(binding);
                }
            }
            Err(err) => {
                self.entries
                    .push(entries::error_entry(&label, err.to_string()));
            }
        }
    }

    fn add_repo(&mut self, path: &str, head: Option<&entries::RepoHead>, unambiguous: bool) {
        let Some(head) = head else {
            self.entries.push(entries::error_entry(
                path,
                format!("not a git repository: {path}"),
            ));
            return;
        };
        let local = entries::head_report(head, &self.entries, false);
        // Preserve explicit bindings when several factories or checkouts could
        // own an alias. In particular, two native IDs at one URL must not choose
        // a checkout by iteration order.
        let rooted = self.entries.iter().position(|e| {
            e["repoRoot"]
                .as_str()
                .is_some_and(|root| repo::checkouts::canonical_root(root) == head.root())
        });
        let matching: Vec<_> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(index, e)| {
                e["error"].is_null()
                    && local["repoId"].as_str().is_some_and(|id| {
                        !id.starts_with("local:")
                            && (e["repoId"] == id
                                || self.factory_aliases.get(index).map(String::as_str) == Some(id))
                    })
            })
            .map(|(i, _)| i)
            .collect();
        let selected = rooted.or_else(|| match matching.as_slice() {
            [index] if unambiguous && self.entries[*index]["repoRoot"].is_null() => Some(*index),
            _ => None,
        });
        if let Some(index) = selected {
            let entry = &mut self.entries[index];
            // The first explicit checkout wins, including a linked worktree.
            // Hosted execution revisions and factory/run metadata stay intact.
            for key in ["repoRoot", "checkoutRoot", "branch", "worktree"] {
                entry[key] = local[key].clone();
            }
        } else {
            self.entries.push(local);
        }
    }

    pub(super) fn local(&mut self) {
        let repositories = self.repositories.as_ref();
        std::thread::scope(|s| {
            for entry in &mut self.entries {
                s.spawn(move || repositories.local(entry));
            }
        });
    }

    pub(super) fn complete(&mut self, start: usize, publish: &mut dyn FnMut(&[Value])) {
        if start == self.entries.len() {
            return;
        }
        let repositories = self.repositories.as_ref();
        let feed = self.run_feeds.local();
        let supplied_runs = &self.supplied_runs;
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
                    repositories.complete(&mut entry, &mut |entry| {
                        let _ = send.send((idx, entry.clone()));
                    });
                    if let Some(cfg) = binding {
                        complete_factory(&mut entry, cfg, feed, supplied_runs);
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

fn scope_run_references(entry: &mut FactoryFeedEntry, public_ids: &BTreeMap<String, String>) {
    let rename = |id: &mut String| {
        if let Some(public) = public_ids.get(id) {
            *id = public.clone();
        }
    };
    for run in &mut entry.run_timeline {
        rename(&mut run.id);
    }
    for lane in &mut entry.lanes {
        if let Some(Some(id)) = &mut lane.run {
            rename(id);
        }
    }
    if let Some(operations) = &mut entry.operations {
        for workflow in &mut operations.workflows {
            for job in &mut workflow.jobs {
                for run in job.runs.iter_mut().flatten() {
                    rename(&mut run.id);
                }
            }
        }
    }
}

/// Resolve every repo target's root and branches in parallel, keyed by its configured path.
fn repo_heads<'scope, 'env>(
    s: &'scope std::thread::Scope<'scope, 'env>,
    paths: &'env [String],
    repositories: &'env dyn super::RepositoryReader,
) -> BTreeMap<String, Result<entries::RepoHead, String>> {
    let handles: Vec<_> = paths
        .iter()
        .map(|p| {
            let head = s.spawn(move || repositories.head(p).map_err(|e| e.to_string()));
            (p.clone(), head)
        })
        .collect();
    handles
        .into_iter()
        .map(|(p, head)| {
            (
                p,
                head.join()
                    .unwrap_or_else(|_| Err("repository read panicked".into())),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests;
