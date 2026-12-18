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

fn complete_factory(report: &mut Value, binding: &FactoryBinding) {
    let names = entries::folder_names(report);
    let members = rows(&report["roster"]).to_vec();
    report["lanes"] = rows(&report["lanes"])
        .iter()
        .filter(|lane| lane.is_object())
        .cloned()
        .map(|lane| entries::hydrate_lane(binding, &members, lane, &names))
        .collect();
}

#[derive(Default)]
pub(super) struct Targets {
    pub(super) entries: Vec<Value>,
    pub(super) configs: Vec<FactoryBinding>,
    factory_indices: Vec<usize>,
    factory_aliases: BTreeMap<usize, String>,
    pub(super) feed_runs: Option<Vec<Value>>,
    pub(super) workspaces: Vec<schema::WorkspaceState>,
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
        let mut selected = BTreeSet::new();
        for path in paths {
            let head = heads.get(path).and_then(Option::as_ref);
            if let Some(head) = head
                && !selected.insert(head.root())
            {
                continue;
            }
            // A remote alias cannot select between two independent local clones.
            let unambiguous = head.is_some_and(|head| {
                heads
                    .values()
                    .flatten()
                    .all(|other| other.id() != head.id() || other.root() == head.root())
            });
            targets.add_repo(path, head, unambiguous);
        }
        targets
    }

    fn ingest_feed(&mut self, label: &str, result: crate::error::Result<FactoryFeedPayload>) {
        match result {
            Ok(payload) => {
                if let Some(views) = payload.workspaces {
                    super::identity::merge_views(&mut self.workspaces, views);
                    return;
                }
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
                    let (report, alias) = factory_report(&binding, &entry);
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
                    .push(entries::error_entry(label, err.to_string()));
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
mod tests;
