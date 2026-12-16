use super::{
    cache::directory as cache_dir,
    records::{first, string},
};
use super::{
    factory, operations,
    run_traces::{Retention, trace_with_feed},
};
use crate::world::schema::{self, Expedition, Factory, Run};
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
    entries: &'a [Factory],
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
                        .find(|e| {
                            e.repo_root
                                .as_deref()
                                .is_some_and(|v| v == r || v == canonical)
                        })?
                        .factory
                        .as_str()
                        .into()
                })
            })
    }
    fn source_root(&self, run: &Value) -> Option<String> {
        crate::repo::checkouts::source_root_typed(run, self.entries)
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
    fn item(&self, run: &Value, tr: &Value) -> Option<Expedition> {
        let cwd = first(&[&run["workspace"]["localDirectory"], &run["cwd"]]);
        let safe_cwd = cwd
            .as_str()
            .filter(|p| !crate::host::is_protected_user_path(&crate::host::expand_tilde(p)));
        let root = safe_cwd
            .and_then(|p| (self.ctx.repo_root)(Path::new(p)))
            .or_else(|| self.source_root(run));
        let target = self.target(string(&run["title"]), string(cwd), root.as_deref());
        if !tr["ended"].is_null()
            && target.is_none()
            && !root.as_ref().is_some_and(|r| Path::new(r).exists())
        {
            return None;
        }
        Some(crate::repo::checkouts::expedition_identity(
            Expedition {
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
                    .and_then(crate::repo::git_tools::repository_id),
                repo_name: root
                    .as_deref()
                    .and_then(|p| Path::new(p).file_name()?.to_str())
                    .map(str::to_owned),
                attached_to: target.map(str::to_owned),
                steps: schema::field(&tr["steps"]),
                ..Default::default()
            },
            safe_cwd,
        ))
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
fn workflow_names(entries: &[Factory]) -> Vec<String> {
    let mut names: Vec<String> = entries
        .iter()
        .flat_map(|e| e.operations.iter().flatten())
        .flat_map(|o| &o.workflows)
        .map(|w| w.name.clone())
        .filter(|s| !s.is_empty())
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
    entries: &[Factory],
    configs: &[FactoryBinding],
    runs: &[Value],
    ctx: &RunContext<'_>,
    include_unlisted: bool,
    feed: &dyn crate::feeds::RunFeed,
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
            claimed: crate::world::entries::claimed_run_ids(entries),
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
    let traces = trace_with_feed(active_runs, &keep, ctx.cache_dir, ctx.host, feed);
    RunHistory {
        runs: active_runs.to_vec(),
        traces,
        now: (ctx.host.time() * 1000.0) as i64,
    }
}

fn merge_run_timeline(mut existing: Vec<Run>, local_rows: Vec<Run>) -> Vec<Run> {
    for row in local_rows {
        let id = &row.id;
        if !id.is_empty()
            && let Some(slot) = existing.iter_mut().find(|cur| &cur.id == id)
        {
            *slot = row;
        } else {
            existing.push(row);
        }
    }
    existing
}

fn attach_factory_timelines(
    entries: &mut [Factory],
    configs: &[FactoryBinding],
    active_runs: &[Value],
    traces: &serde_json::Map<String, Value>,
    now: i64,
    claimed: &mut BTreeSet<String>,
) {
    for entry in entries {
        let Some(cfg) = configs.iter().find(|c| entry.factory == c.name) else {
            continue;
        };
        let existing = entry.run_timeline.clone().unwrap_or_default();
        let merged = if cfg.title_prefix.is_empty() {
            existing
        } else {
            let local_rows = factory::runs(entry, cfg, active_runs, traces, now);
            merge_run_timeline(existing, local_rows)
        };
        claimed.extend(
            merged
                .iter()
                .map(|r| r.id.as_str())
                .filter(|id| !id.is_empty())
                .map(str::to_owned),
        );
        entry.run_timeline = Some(merged);
    }
}

impl RunHistory {
    pub(crate) fn load(
        entries: &[Factory],
        configs: &[FactoryBinding],
        runs: &[Value],
        unlisted: bool,
        feed: &dyn crate::feeds::RunFeed,
    ) -> Self {
        prepare(
            entries,
            configs,
            runs,
            &RunContext {
                host: default_host(),
                cache_dir: &feed.cache_dir(cache_dir()),
                repo_root: &repo_root,
            },
            unlisted,
            feed,
        )
    }

    pub(crate) fn apply(
        &self,
        entries: &mut [Factory],
        configs: &[FactoryBinding],
    ) -> Vec<Expedition> {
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
        entries: &mut [Factory],
        configs: &[FactoryBinding],
        ctx: &RunContext<'_>,
    ) -> Vec<Expedition> {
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
        out.sort_by_cached_key(|r| {
            r.started
                .as_ref()
                .and_then(|s| parse_ms(&Value::String(s.clone())))
                .unwrap_or_default()
        });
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
    let mut typed: Vec<Factory> = entries.iter().filter_map(schema::field).collect();
    let out = prepare(
        &typed,
        configs,
        runs,
        &ctx,
        include_unlisted,
        &crate::feeds::HostRunFeed(ctx.host),
    )
    .attach(&mut typed, configs, &ctx);
    for (slot, row) in entries.iter_mut().zip(typed) {
        *slot = schema::value(row);
    }
    out.into_iter().map(schema::value).collect()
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
    fn records(rows: Vec<Value>) -> Vec<Factory> {
        rows.into_iter()
            .map(|r| serde_json::from_value(r).unwrap())
            .collect()
    }
    fn merge_run_timeline(existing: Vec<Value>, local_rows: Vec<Value>) -> Vec<Value> {
        super::merge_run_timeline(
            existing
                .into_iter()
                .map(|r| serde_json::from_value(r).unwrap())
                .collect(),
            local_rows
                .into_iter()
                .map(|r| serde_json::from_value(r).unwrap())
                .collect(),
        )
        .into_iter()
        .map(schema::value)
        .collect()
    }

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
        let mut entries = records(vec![
            json!({"factory":"demo","lanes":[],"ledgerTimeline":[],"folders":[]}),
        ]);
        history.apply(&mut entries, std::slice::from_ref(&cfg));
        assert_eq!(
            schema::value(&entries[0])["runTimeline"][0]["category"],
            Value::Null
        );
        entries[0].ledger_timeline = schema::field(
            &json!([{"runId":"one","title":"Delivered task", "category":"repair", "folders":["z_active"]}]),
        );
        history.apply(&mut entries, &[cfg]);
        let value = schema::value(&entries[0]);
        let run = &value["runTimeline"][0];
        assert_eq!(run["jobTitle"], "Delivered task");
        assert_eq!(run["category"], "repair");
        assert_eq!(run["folders"], json!(["z_active"]));
        assert_eq!(run["outcome"], "succeeded");
    }

    #[test]
    fn merge_run_timeline_preserves_hosted_runs_and_updates_matching_local_ids() {
        let existing = vec![
            json!({"id": "hosted-1", "title": "Platform nightly", "state": "running"}),
            json!({"id": "local-1", "title": "Stale local", "state": "running"}),
        ];
        let local_rows = vec![
            json!({"id": "local-1", "title": "Traced local", "state": "succeeded"}),
            json!({"id": "local-2", "title": "Second local", "state": "succeeded"}),
        ];
        let merged = merge_run_timeline(existing, local_rows);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0]["id"], "hosted-1");
        assert_eq!(merged[1]["title"], "Traced local");
        assert_eq!(merged[2]["id"], "local-2");
    }

    #[test]
    fn a_run_started_from_a_repository_lands_on_that_repositorys_checkout() {
        let entries = records(vec![
            json!({"factory":"other","repoRoot":"/repos/other","repoId":"github.com/acme/other-app"}),
            json!({"factory":"app","repoRoot":"/repos/app","repoId":"github.com/Acme/App"}),
        ]);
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
        assert_eq!(schema::value(&item)["attachedTo"], "app");
        assert_eq!(schema::value(&item)["repoRoot"], "/repos/app");
    }
}
