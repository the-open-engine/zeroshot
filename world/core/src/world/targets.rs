//! Load configured targets: one dark-factory batch for factories, git lookups for plain repos.
use serde_json::{Value, json};
use std::collections::BTreeMap;
use time::{OffsetDateTime, PrimitiveDateTime, format_description::well_known::Iso8601};

use super::entries::{self, rows, text};
use super::snapshot::profile;
use crate::{
    error::WorldError,
    feeds::{self, FactorySpec},
    host, repo, traces,
};

fn changes(applied: &Value) -> Vec<Value> {
    let mut changes: Vec<_> = applied
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, item)| {
            let at = item["at"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or(item["appliedAt"].as_str());
            json!({"proposal": name, "status": item["status"], "reason": item["reason"], "at": at})
        })
        .collect();
    changes.sort_by_cached_key(|c| {
        let at = text(c, "at");
        let stamp = OffsetDateTime::parse(at, &Iso8601::DEFAULT).or_else(|_| {
            PrimitiveDateTime::parse(at, &Iso8601::DEFAULT).map(PrimitiveDateTime::assume_utc)
        });
        std::cmp::Reverse(stamp.ok())
    });
    changes.truncate(8);
    changes
}

fn ledger(report: &mut Value, config: &FactorySpec) {
    let mut history = Vec::new();
    let mut delivered_total = 0;
    let mut totals = BTreeMap::<String, (usize, usize, usize)>::new();
    for row in feeds::read_jsonl(&config.ledger) {
        let value = Value::Object(row);
        if !traces::is_valid_ledger_row(config, &value) {
            continue;
        }
        let status = text(&value, "status");
        let delivered = usize::from(config.delivered.contains(status));
        delivered_total += delivered;
        let category = value
            .as_object()
            .and_then(|row| feeds::category(row, Some(config)));
        if let Some(category) = category {
            let counts = totals.entry(category).or_default();
            counts.0 += 1;
            counts.1 += delivered;
            counts.2 += usize::from(config.bad.contains(status));
        }
        history.push(value);
    }
    let mut categories: Vec<_> = totals.into_iter().collect();
    categories.sort_by_key(|(_, counts)| std::cmp::Reverse(counts.0));
    report["categories"] = categories.into_iter().map(|(name, (total, delivered, bad))| {
        json!({"name": name, "total": total, "delivered": delivered, "bad": bad})
    }).collect();
    report["historyTotal"] = json!(history.len());
    report["deliveredTotal"] = json!(delivered_total);
    report["history"] = history
        .iter()
        .rev()
        .take(24)
        .map(|row| traces::format_ledger_row(config, row, 600))
        .collect();
}

fn factory_report(config: &FactorySpec, raw: &Value) -> Value {
    let root = config
        .lanes
        .first()
        .filter(|_| config.lanes.iter().any(|l| !l.workspace))
        .and_then(|lane| repo::repo_root(&lane.checkout));
    let mut report = raw["status"].clone();
    let fields = json!({
        "kind": "factory", "roster": rows(&raw["roster"]), "changes": changes(&raw["applied"]),
        "repoRoot": root, "repoId": root.as_deref().and_then(repo::git_tools::repository_id), "folders": [], "graph": raw["graph"],
        "settlement": null, "keptChanges": raw["keptChanges"].as_i64().unwrap_or(0),
        "lastRunFailed": raw["lastRunFailed"].as_bool().unwrap_or(false), "workSource": config.work_source,
        "targets": config.target_names(), "baseBranch": config.base_branch, "stallConfig": {"hours": config.stall_hours, "minJobs": config.stall_min_jobs},
        "waiting": null, "epics": [], "ownerAlerts": [], "history": [], "historyTotal": 0, "deliveredTotal": 0, "categories": [],
        "ledgerTimeline": [], "changeTimeline": [], "queueTimeline": [], "epicTimeline": [], "alertTimeline": [], "runTimeline": []
    });
    for (key, value) in fields.as_object().into_iter().flatten() {
        report[key] = value.clone();
    }
    if !raw["operations"].is_null() {
        report["operations"] = raw["operations"].clone();
    }
    report
}

fn complete_factory(report: &mut Value, config: &FactorySpec, raw: &Value) {
    let names = entries::folder_names(report);
    let members = rows(&raw["roster"]);
    report["lanes"] = rows(&report["lanes"])
        .iter()
        .filter(|lane| lane.is_object())
        .cloned()
        .map(|lane| entries::enrich_lane(config, members, lane, &names))
        .collect();
    ledger(report, config);
    let root = report["repoRoot"].as_str();
    report["ledgerTimeline"] = json!(traces::ledger_timeline(config, root, &names));
    report["changeTimeline"] = json!(traces::change_timeline(config));
}

#[derive(Default)]
pub(super) struct Targets {
    pub(super) entries: Vec<Value>,
    pub(super) configs: Vec<FactorySpec>,
    factory_inputs: Vec<(usize, Value)>,
    pub(super) daemon_runs: Option<Vec<Value>>,
}

impl Targets {
    pub(super) fn load(paths: &[String]) -> Self {
        let factories: Vec<_> = paths
            .iter()
            .filter(|p| !entries::is_repo_path(p))
            .cloned()
            .collect();
        // The dark-factory snapshot and each repo's branch lookups are separate subprocesses: run them together.
        let (batch, heads) = std::thread::scope(|s| {
            let batch = s.spawn(|| {
                if factories.is_empty() {
                    Ok(Value::Null)
                } else {
                    profile("dark_factory_snapshot", || {
                        feeds::snapshot_factories(&factories, host::default_host(), None)
                    })
                }
            });
            let heads = profile("repo_heads", || repo_heads(s, paths));
            (
                batch.join().unwrap_or_else(|_| {
                    Err(WorldError::External(
                        "dark factory snapshot panicked".into(),
                    ))
                }),
                heads,
            )
        });
        let mut targets = Self::default();
        let by_path = targets.take_factory_batch(&factories, batch);
        for path in paths {
            if let Some(raw) = by_path.get(path) {
                targets.add_factory(path, Some(raw));
            } else if entries::is_repo_path(path) {
                targets.add_repo(path, heads.get(path).and_then(Option::as_ref));
            } else {
                targets.add_factory(path, None);
            }
        }
        targets
    }

    fn take_factory_batch(
        &mut self,
        factories: &[String],
        batch: Result<Value, WorldError>,
    ) -> BTreeMap<String, Value> {
        let mut by_path = BTreeMap::new();
        match batch {
            Ok(mut payload) => {
                self.daemon_runs = payload
                    .get_mut("runs")
                    .and_then(Value::as_array_mut)
                    .map(std::mem::take);
                by_path.extend(
                    factories
                        .iter()
                        .cloned()
                        .zip(rows(&payload["factories"]).iter().cloned()),
                );
            }
            Err(err) => by_path.extend(
                factories
                    .iter()
                    .map(|path| (path.clone(), json!({"error": err.to_string()}))),
            ),
        }
        by_path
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

    fn add_factory(&mut self, path: &str, raw: Option<&Value>) {
        let Some(raw) = raw else {
            self.entries.push(entries::error_entry(
                path,
                "missing from dark factory snapshot",
            ));
            return;
        };
        if let Some(error) = raw["error"].as_str() {
            let mut entry = entries::error_entry(path, error);
            if raw["factory"].is_string() {
                entry["factory"] = raw["factory"].clone();
            }
            self.entries.push(entry);
            return;
        }
        if !raw["status"].is_object() {
            self.entries
                .push(entries::error_entry(path, "missing factory status"));
            return;
        }
        match feeds::spec_from_json(&raw["config"]) {
            Ok(config) => {
                self.factory_inputs.push((self.entries.len(), raw.clone()));
                self.entries.push(factory_report(&config, raw));
                self.configs.push(config);
            }
            Err(err) => self.entries.push(entries::error_entry(path, err)),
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
        let factory_map: BTreeMap<usize, (&Value, &FactorySpec)> = self
            .factory_inputs
            .iter()
            .zip(&self.configs)
            .map(|((idx, raw), cfg)| (*idx, (raw, cfg)))
            .collect();
        std::thread::scope(|s| {
            // Bound queued snapshots if the UI consumer is slower than hydration.
            let (send, recv) = std::sync::mpsc::sync_channel(1);
            for (idx, original) in self.entries.iter().enumerate().skip(start) {
                let mut entry = original.clone();
                let send = send.clone();
                let factory = factory_map.get(&idx).copied();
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
                    if let Some((raw, cfg)) = factory {
                        complete_factory(&mut entry, cfg, raw);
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
        .filter(|p| entries::is_repo_path(p))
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
    fn parallel_lookups_keep_configured_order_and_branches() {
        let dir = tempfile::tempdir().unwrap();
        let repo = git_repo(dir.path());
        let factory = dir.path().join("missing").join("factory.toml");
        let paths = [factory.to_string_lossy().into_owned(), repo.clone()];
        let targets = Targets::load(&paths);
        assert_eq!(targets.entries.len(), 2);
        assert_eq!(targets.entries[0]["factory"], "missing");
        assert!(targets.entries[0]["error"].is_string());
        let canonical = std::fs::canonicalize(&repo).unwrap();
        assert_eq!(targets.entries[1]["repoRoot"], json!(canonical));
        assert_eq!(targets.entries[1]["branch"], "main");
    }
}
