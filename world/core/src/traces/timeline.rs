use super::{
    cache::directory as cache_dir,
    records::{copy_run_evidence, first, string},
};
use super::{
    factory, operations,
    run_traces::{Retention, trace_runs_shared},
};
use crate::world::schema::{self, Expedition};
use crate::{
    feeds::FactoryBinding,
    host::{Host, default_host},
    repo::repo_root,
    traces::timestamps::parse_ms,
};
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
use std::{collections::BTreeSet, path::Path};

pub struct RunContext<'a> {
    pub host: &'a dyn Host,
    pub cache_dir: &'a Path,
    pub repo_root: &'a dyn Fn(&Path) -> Option<String>,
}

fn matches_config(
    cfg: &FactoryBinding,
    title: &str,
    cwd: &str,
    root: Option<&str>,
    ctx: &RunContext<'_>,
) -> bool {
    let name = cfg.name.to_lowercase();
    if title.contains(&name) || cwd.contains(&name) {
        return true;
    }
    cfg.lanes.iter().any(|l| {
        cwd.contains(&l.checkout.to_string_lossy().to_lowercase())
            || root.is_some_and(|r| (ctx.repo_root)(&l.checkout).as_deref() == Some(r))
    })
}

struct Expeditions<'a> {
    entries: &'a [Value],
    configs: &'a [FactoryBinding],
    ctx: &'a RunContext<'a>,
}

impl Expeditions<'_> {
    fn target(&self, title: &str, cwd: &str, root: Option<&str>) -> Option<&str> {
        let title = title.to_lowercase();
        let cwd = cwd.to_lowercase();
        self.configs
            .iter()
            .find(|c| matches_config(c, &title, &cwd, root, self.ctx))
            .map(|c| c.name.as_str())
            .or_else(|| {
                root.and_then(|r| {
                    let canonical = crate::repo::checkouts::canonical_root(r);
                    self.entries
                        .iter()
                        .rev()
                        .find(|e| e["repoRoot"] == r || e["repoRoot"] == canonical)?
                        .get("factory")?
                        .as_str()
                })
            })
    }
    fn source_root(&self, run: &Value) -> Option<String> {
        crate::repo::checkouts::source_root(run, self.entries)
    }
    /// The folder a run worked in and the checkout it belongs to.
    fn location<'r>(&self, run: &'r Value) -> (&'r str, Option<String>) {
        let cwd = string(first(&[&run["workspace"]["localDirectory"], &run["cwd"]]));
        let root = (!cwd.is_empty())
            .then(|| (self.ctx.repo_root)(Path::new(cwd)))
            .flatten()
            .or_else(|| self.source_root(run));
        (cwd, root)
    }
    /// Where a run shows on the map: the recurring job it belongs to, or else its target and checkout.
    /// Runs of one job, or on one checkout, share a place in the bounded history.
    fn place(&self, run: &Value, workflows: &[String]) -> String {
        let title = string(&run["title"]);
        let low = title.to_lowercase();
        if let Some(job) = workflows
            .iter()
            .find(|w| operations::matches_workflow(&low, w))
        {
            return format!("job:{job}");
        }
        let (cwd, root) = self.location(run);
        let target = self.target(title, cwd, root.as_deref()).unwrap_or_default();
        format!("{target}:{}", root.unwrap_or_default())
    }
    fn item(&self, run: &Value, tr: &Value) -> Option<Value> {
        let cwd = first(&[&run["workspace"]["localDirectory"], &run["cwd"]]);
        let safe_cwd = cwd
            .as_str()
            .filter(|p| !crate::host::is_protected_user_path(&crate::host::expand_tilde(p)));
        let root = safe_cwd
            .and_then(|p| (self.ctx.repo_root)(Path::new(p)))
            .or_else(|| self.source_root(run));
        let target = run["attachedTo"]
            .as_str()
            .filter(|name| self.entries.iter().any(|entry| entry["factory"] == *name))
            .or_else(|| self.target(string(&run["title"]), string(cwd), root.as_deref()));
        if !tr["ended"].is_null()
            && target.is_none()
            && !root.as_ref().is_some_and(|r| Path::new(r).exists())
            && run["origin"]["source"] != "local"
        {
            return None;
        }
        let mut item = crate::repo::checkouts::with_identity(
            schema::value(Expedition {
                run: string(&run["runId"]).into(),
                title: factory::run_title(run),
                started: schema::field(&tr["started"]),
                ended: schema::field(&tr["ended"]),
                state: schema::field(&factory::state(tr)),
                outcome: schema::field(&tr["outcome"]),
                cwd: schema::field(cwd),
                repo_root: root.clone(),
                repo_id: root
                    .as_deref()
                    .and_then(|root| crate::repo::git_tools::git_info(Path::new(root)))
                    .map(|info| {
                        let entry = self
                            .entries
                            .iter()
                            .find(|e| e["factory"].as_str() == target);
                        crate::repo::checkouts::bound_repository_id(&info, entry)
                    }),
                repo_name: root
                    .as_deref()
                    .and_then(|p| Path::new(p).file_name()?.to_str())
                    .map(str::to_owned),
                attached_to: target.map(str::to_owned),
                steps: schema::field(&tr["steps"]),
                ..Default::default()
            }),
            safe_cwd,
        );
        copy_run_evidence(&mut item, run);
        Some(item)
    }
}

struct Scope<'a> {
    claimed: std::collections::BTreeSet<String>,
    prefixes: &'a [&'a str],
    workflows: &'a [String],
    exp: &'a Expeditions<'a>,
}

impl Scope<'_> {
    fn matches(&self, run: &Value) -> bool {
        let rid = string(&run["runId"]);
        if self.claimed.contains(rid) {
            return true;
        }
        let title = string(&run["title"]);
        if self.prefixes.iter().any(|p| title.starts_with(p)) {
            return true;
        }
        let low = title.to_lowercase();
        if self
            .workflows
            .iter()
            .any(|w| operations::matches_workflow(&low, w))
        {
            return true;
        }
        let (cwd, root) = self.exp.location(run);
        self.exp.target(title, cwd, root.as_deref()).is_some()
    }
}

/// Names of the recurring jobs the entries report, longest first so the most specific name wins.
fn workflow_names(entries: &[Value]) -> Vec<String> {
    let mut names: Vec<String> = entries
        .iter()
        .filter_map(|e| e.pointer("/operations/workflows")?.as_array())
        .flatten()
        .filter_map(|g| g["name"].as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    names.sort_by_key(|n| std::cmp::Reverse(n.chars().count()));
    names
}

#[derive(Default)]
pub(crate) struct RunHistory {
    runs: Vec<Value>,
    traces: serde_json::Map<String, Value>,
    now: i64,
}

fn prepare(
    entries: &[Value],
    configs: &[FactoryBinding],
    runs: &[Value],
    ctx: &RunContext<'_>,
    include_unlisted: bool,
) -> RunHistory {
    if runs.is_empty() {
        return RunHistory::default();
    }
    let prefixes: Vec<_> = configs
        .iter()
        .map(|c| c.title_prefix.as_str())
        .filter(|s| !s.is_empty())
        .collect();
    let workflows = workflow_names(entries);
    let exp = Expeditions {
        entries,
        configs,
        ctx,
    };
    let scoped: Vec<Value>;
    let active_runs: &[Value] = if include_unlisted {
        runs
    } else {
        let scope = Scope {
            claimed: crate::feeds::claimed_operation_ids(entries),
            prefixes: &prefixes,
            workflows: &workflows,
            exp: &exp,
        };
        scoped = runs.iter().filter(|r| scope.matches(r)).cloned().collect();
        if scoped.is_empty() {
            return RunHistory::default();
        }
        &scoped
    };
    let keep = Retention {
        prefixes: &prefixes,
        place: &|run| exp.place(run, &workflows),
    };
    let traces = trace_runs_shared(active_runs, &keep, ctx.cache_dir, ctx.host);
    RunHistory {
        runs: active_runs.to_vec(),
        traces,
        now: (ctx.host.time() * 1000.0) as i64,
    }
}

fn merge_run_timeline(mut existing: Vec<Value>, local_rows: Vec<Value>) -> Vec<Value> {
    for row in local_rows {
        let id = string(&row["id"]);
        if !id.is_empty()
            && let Some(slot) = existing.iter_mut().find(|cur| string(&cur["id"]) == id)
        {
            super::records::extend(slot, row);
        } else {
            existing.push(row);
        }
    }
    existing
}

fn attach_factory_timelines(
    entries: &mut [Value],
    configs: &[FactoryBinding],
    active_runs: &[Value],
    traces: &serde_json::Map<String, Value>,
    now: i64,
    claimed: &mut BTreeSet<String>,
) {
    let owners: Vec<_> = active_runs
        .iter()
        .map(|run| factory::prefix_owner(run, entries, configs))
        .collect();
    for (index, entry) in entries.iter_mut().enumerate() {
        let cfg = FactoryBinding::for_entry(configs, entry);
        if cfg.is_none() && !entry["runTimeline"].is_array() {
            continue;
        }
        let mut existing = entry["runTimeline"].as_array().cloned().unwrap_or_default();
        for row in &mut existing {
            if let Some(trace) = traces.get(string(&row["id"])) {
                for field in ["started", "ended", "outcome", "steps"] {
                    row[field] = trace[field].clone();
                }
                row["state"] = factory::state(trace);
                copy_run_evidence(row, trace);
            }
        }
        let owned: Vec<_> = active_runs
            .iter()
            .zip(&owners)
            .filter_map(|(run, owner)| (*owner == Some(index)).then_some(run))
            .collect();
        let local_rows = cfg
            .map(|cfg| factory::runs(entry, cfg, &owned, traces, now))
            .unwrap_or_default();
        let merged = merge_run_timeline(existing, local_rows);
        claimed.extend(
            merged
                .iter()
                .map(|r| string(&r["id"]))
                .filter(|id| !id.is_empty())
                .map(str::to_owned),
        );
        entry["runTimeline"] = Value::Array(merged);
    }
}

impl RunHistory {
    pub(crate) fn from_evidence(
        runs: &[Value],
        entries: &[Value],
        configs: &[FactoryBinding],
    ) -> Self {
        let traces = runs
            .iter()
            .filter_map(|run| {
                let id = run["runId"].as_str()?;
                let mut trace = run.clone();
                trace["phase"] = run["status"]["phase"].clone();
                Some((id.to_owned(), trace))
            })
            .collect();
        let ctx = RunContext {
            host: default_host(),
            cache_dir: &cache_dir(),
            repo_root: &repo_root,
        };
        let exp = Expeditions {
            entries,
            configs,
            ctx: &ctx,
        };
        let prefixes: Vec<_> = configs
            .iter()
            .map(|c| c.title_prefix.as_str())
            .filter(|p| !p.is_empty())
            .collect();
        let workflows = workflow_names(entries);
        let keep = Retention {
            prefixes: &prefixes,
            place: &|run| exp.place(run, &workflows),
        };
        let runs = super::run_traces::selected(runs, &keep, &traces, default_host().time())
            .into_iter()
            .cloned()
            .collect();
        Self {
            runs,
            traces,
            now: (default_host().time() * 1000.0) as i64,
        }
    }

    pub(crate) fn apply(&self, entries: &mut [Value], configs: &[FactoryBinding]) -> Vec<Value> {
        self.attach(
            entries,
            configs,
            &RunContext {
                host: default_host(),
                cache_dir: &cache_dir(),
                repo_root: &repo_root,
            },
        )
    }

    fn attach(
        &self,
        entries: &mut [Value],
        configs: &[FactoryBinding],
        ctx: &RunContext<'_>,
    ) -> Vec<Value> {
        let active_runs = &self.runs;
        let traces = &self.traces;
        let mut claimed = operations::backfill(entries, active_runs, traces);
        attach_factory_timelines(
            entries,
            configs,
            active_runs,
            traces,
            self.now,
            &mut claimed,
        );
        let exp = Expeditions {
            entries,
            configs,
            ctx,
        };
        let mut out: Vec<_> = active_runs
            .iter()
            .filter(|r| !claimed.contains(string(&r["runId"])))
            .filter_map(|r| exp.item(r, traces.get(string(&r["runId"]))?))
            .collect();
        out.sort_by_cached_key(|r| parse_ms(&r["started"]).unwrap_or_default());
        out
    }
}

pub fn attach_with_scope(
    entries: &mut [Value],
    configs: &[FactoryBinding],
    runs: &[Value],
    ctx: RunContext<'_>,
    include_unlisted: bool,
) -> Vec<Value> {
    prepare(entries, configs, runs, &ctx, include_unlisted).attach(entries, configs, &ctx)
}

pub fn attach_with(
    entries: &mut [Value],
    configs: &[FactoryBinding],
    runs: &[Value],
    ctx: RunContext<'_>,
) -> Vec<Value> {
    attach_with_scope(entries, configs, runs, ctx, true)
}

pub fn attach_run_timelines_scoped(
    entries: &mut [Value],
    configs: &[FactoryBinding],
    runs: &[Value],
    include_unlisted: bool,
) -> Vec<Value> {
    attach_with_scope(
        entries,
        configs,
        runs,
        RunContext {
            host: default_host(),
            cache_dir: &cache_dir(),
            repo_root: &repo_root,
        },
        include_unlisted,
    )
}

pub fn attach_run_timelines(
    entries: &mut [Value],
    configs: &[FactoryBinding],
    runs: &[Value],
) -> Vec<Value> {
    attach_run_timelines_scoped(entries, configs, runs, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_run_history_reapplies_hydrated_factory_metadata() {
        let cfg = FactoryBinding {
            name: "demo".into(),
            title_prefix: "Factory".into(),
            ..Default::default()
        };
        let history = RunHistory {
            runs: vec![json!({"runId":"one", "title":"Factory task"})],
            traces: serde_json::Map::from_iter([(
                "one".into(),
                json!({
                    "startedMs":1000,"endedMs":2000,"started":"1970-01-01T00:00:01Z", "ended":"1970-01-01T00:00:02Z", "outcome":"succeeded", "steps":[]
                }),
            )]),
            now: 3000,
        };
        let mut entries =
            vec![json!({"factory":"demo","lanes":[],"ledgerTimeline":[],"folders":[]})];
        history.apply(&mut entries, std::slice::from_ref(&cfg));
        assert_eq!(entries[0]["runTimeline"][0]["category"], Value::Null);
        entries[0]["ledgerTimeline"] = json!([{"runId":"one","title":"Delivered task", "category":"repair", "folders":["z_active"]}]);
        history.apply(&mut entries, &[cfg]);
        let run = &entries[0]["runTimeline"][0];
        assert_eq!(run["jobTitle"], "Delivered task");
        assert_eq!(run["category"], "repair");
        assert_eq!(run["folders"], json!(["z_active"]));
        assert_eq!(run["outcome"], "succeeded");
    }

    #[test]
    fn merge_run_timeline_preserves_hosted_runs_and_updates_matching_local_ids() {
        let existing = vec![
            json!({"id": "hosted-1", "title": "Platform nightly", "state": "running"}),
            json!({"id": "local-1", "title": "Stale local", "state": "running", "providerTag":"retained"}),
        ];
        let local_rows = vec![
            json!({"id": "local-1", "title": "Traced local", "state": "succeeded"}),
            json!({"id": "local-2", "title": "Second local", "state": "succeeded"}),
        ];
        let merged = merge_run_timeline(existing, local_rows);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0]["id"], "hosted-1");
        assert_eq!(merged[1]["title"], "Traced local");
        assert_eq!(merged[1]["providerTag"], "retained");
        assert_eq!(merged[2]["id"], "local-2");
    }

    #[test]
    fn a_run_started_from_a_repository_lands_on_that_repositorys_checkout() {
        let entries = vec![
            json!({"factory":"other","repoRoot":"/repos/other","repoId":"github.com/acme/other-app"}),
            json!({"factory":"app","repoRoot":"/repos/app","repoId":"github.com/Acme/App"}),
        ];
        let ctx = RunContext {
            host: default_host(),
            cache_dir: Path::new("."),
            repo_root: &|_| None,
        };
        let exp = Expeditions {
            entries: &entries,
            configs: &[],
            ctx: &ctx,
        };
        let from = |repository: &str| exp.source_root(&json!({"source":{"repository":repository}}));
        assert_eq!(from("acme/app").as_deref(), Some("/repos/app"));
        assert_eq!(
            from("app"),
            None,
            "a bare name could be anyone's repository"
        );
        assert_eq!(from("acme/missing"), None);
        assert_eq!(exp.source_root(&json!({"title":"local run"})), None);
        let item = exp
            .item(
                &json!({"runId":"r1","title":"Fix it","source":{"repository":"acme/app"}}),
                &json!({"started":"2026-01-01T00:00:00Z","ended":"2026-01-01T00:10:00Z","steps":[]}),
            )
            .unwrap();
        assert_eq!(item["attachedTo"], "app");
        assert_eq!(item["repoRoot"], "/repos/app");
    }
}
