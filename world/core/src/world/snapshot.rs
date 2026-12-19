//! Batch factory discovery, isolate errors per target, and join local activity and history.
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use time::OffsetDateTime;

use super::entries;
use super::metadata::SnapshotMetadata;
use super::targets::Targets;
use crate::{agents, feeds, host, repo, traces};

pub(super) fn empty_snapshot(focus: Option<usize>, config_dir: &Path) -> Value {
    super::schema::SnapshotData {
        schema_version: super::SCHEMA_VERSION,
        at: host::fmt_iso_secs(OffsetDateTime::now_utc()),
        default_focus: focus,
        harnesses: Some(
            crate::agents::harnesses::registry(config_dir)
                .public()
                .into_iter()
                .filter_map(|v| serde_json::from_value(v).ok())
                .collect(),
        ),
        ..Default::default()
    }
    .to_value()
}

pub(super) struct SnapshotOptions {
    pub config_dir: PathBuf,
    pub unlisted: bool,
    pub include_agents: bool,
    pub focus: Option<usize>,
    pub runs: Option<Vec<Value>>,
    pub repositories: std::sync::Arc<dyn super::RepositoryReader>,
    pub run_feeds: feeds::RunFeedSet,
    pub factory_feeds: feeds::FactoryFeedSet,
    pub agent_feeds: agents::AgentFeedSet,
    pub previous_workspaces: Vec<super::schema::WorkspaceState>,
}

pub(super) fn profile<T>(name: &str, f: impl FnOnce() -> T) -> T {
    let enabled = std::env::var_os("ZEROSHOT_WORLD_PROFILE").is_some();
    let t0 = enabled.then(std::time::Instant::now);
    let out = f();
    if let Some(start) = t0 {
        eprintln!(
            "zeroshot-world profile: {name} = {:.1} ms",
            start.elapsed().as_secs_f64() * 1000.0
        );
    }
    out
}

/// Publish the known repositories' Git history while the session archives
/// are being read. Later promotions only append targets, so the caller can
/// finish the new ones without scanning these checkouts a second time.
fn initial_history(
    targets: &mut Targets,
    options: &SnapshotOptions,
    publish: &mut dyn FnMut(&[Value]),
) -> agents::AgentHistory {
    if !options.include_agents {
        targets.complete(0, publish);
        return agents::AgentHistory::default();
    }
    let entries = targets.entries.clone();
    let configs = targets.configs.clone();
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            use agents::AgentFeed;
            agents::LocalAgentFeed {
                entries,
                configs,
                unlisted: options.unlisted,
                config_dir: options.config_dir.clone(),
            }
            .snapshot()
            .map(|p| agents::AgentHistory::from_raw(p.timeline))
            .unwrap_or_default()
        });
        targets.complete(0, publish);
        // A panicked scan leaves the map without agent history rather than taking the server down.
        worker.join().unwrap_or_default()
    })
}

fn enrich_parallel(
    targets: &mut Targets,
    history: agents::AgentHistory,
    runs: &traces::RunHistory,
) -> (Vec<Value>, Vec<Value>, Vec<Value>) {
    let entries_ro = targets.entries.clone();
    let configs = &targets.configs;
    std::thread::scope(|s| {
        let ext_h = s.spawn(|| {
            {
                profile("external_agent_timeline", || {
                    history.finish(&entries_ro, configs)
                })
            }
        });
        let rel_h = s.spawn(|| {
            profile("discover_relations", || {
                repo::discover_relations(&entries_ro)
            })
        });
        let timeline = runs.apply(&mut targets.entries, configs);
        (
            timeline,
            ext_h.join().unwrap_or_default(),
            rel_h.join().unwrap_or_default(),
        )
    })
}

type LocalReady<'a> = dyn Fn(Value, &SnapshotMetadata) + 'a;

fn publish_progress(
    data: &mut Value,
    entries: &[Value],
    metadata: &SnapshotMetadata,
    publish: Option<&LocalReady<'_>>,
) {
    // District rankings change during hydration. Reuse activity already read,
    // keeping both progressive and one-shot snapshots aligned with the map.
    if let Some(expeditions) = data["expeditions"].as_array_mut() {
        entries::retag_expeditions(expeditions, metadata);
    }
    data["factories"] = json!(entries);
    if let Some(publish) = publish {
        data["hydrating"] = json!(true);
        publish(data.clone(), metadata);
    }
}

fn discover_history(
    targets: &mut Targets,
    history: &agents::AgentHistory,
    runs: &[Value],
    options: &SnapshotOptions,
) -> (traces::RunHistory, Vec<Value>) {
    {
        if options.unlisted {
            history.promote(
                &mut targets.entries,
                &targets.configs,
                &mut entries::ensure_repo_entry,
            );
        }
        history.index_activity(&mut targets.entries, &targets.configs);
    }
    let claimed = entries::claimed_run_ids(&targets.entries);
    let scoped: Vec<_> = runs
        .iter()
        .filter(|run| {
            options.unlisted
                || claimed.contains(entries::text(run, "runId"))
                || traces::matches_any_workflow(entries::text(run, "title"), &targets.entries)
                || targets.configs.iter().any(|cfg| {
                    !cfg.title_prefix.is_empty()
                        && entries::text(run, "title").starts_with(&cfg.title_prefix)
                })
                || super::expedition_route::ExpeditionRoute::resolve(
                    run,
                    &targets.configs,
                    &targets.entries,
                )
                .target(&targets.entries)
                .is_some()
        })
        .cloned()
        .collect();
    let run_history = profile("read_run_timelines", || {
        traces::RunHistory::from_evidence(&scoped, &targets.entries, &targets.configs)
    });
    let mut timeline = run_history.apply(&mut targets.entries, &targets.configs);
    if options.unlisted {
        super::discovery::run_repos(&mut timeline, &mut targets.entries);
    }
    (run_history, timeline)
}

fn merge_runs(mut local: Vec<Value>, feed: Vec<Value>) -> Vec<Value> {
    let mut seen: std::collections::BTreeSet<String> = local
        .iter()
        .filter_map(|r| r["runId"].as_str())
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect();
    for run in feed {
        let id = run["runId"].as_str().unwrap_or_default();
        if id.is_empty() || seen.insert(id.to_owned()) {
            local.push(run);
        }
    }
    local
}

struct LoadedRuns {
    all: Vec<Value>,
    discovery: Option<Value>,
}

/// Resolve each contribution through its own reader. Supplied snapshots never probe local history.
fn read_runs(
    options: &mut SnapshotOptions,
    targets: &mut Targets,
    listings: feeds::RunListings,
) -> LoadedRuns {
    profile("list_runs", || {
        let supplied = std::mem::take(&mut targets.feed_runs);
        let claimed = entries::claimed_run_ids(&targets.entries);
        let include = |run: &Value| {
            options.unlisted
                || claimed.contains(entries::text(run, "runId"))
                || traces::matches_any_workflow(entries::text(run, "title"), &targets.entries)
                || targets.configs.iter().any(|cfg| {
                    !cfg.title_prefix.is_empty()
                        && entries::text(run, "title").starts_with(&cfg.title_prefix)
                })
                || super::expedition_route::ExpeditionRoute::resolve(
                    run,
                    &targets.configs,
                    &targets.entries,
                )
                .target(&targets.entries)
                .is_some()
        };
        let read = options.run_feeds.read(supplied, listings, &include);
        for (source, message) in read.diagnostics {
            targets.entries.push(entries::error_entry(&source, message));
        }
        let local = options.runs.take().unwrap_or_default();
        let all = merge_runs(
            local,
            read.contributions.into_iter().map(|r| r.record).collect(),
        );
        let discovery = read.discovery;
        LoadedRuns { all, discovery }
    })
}

// Supplied projections include their reader's repository binding and current activity.
// History contributes other runs without replacing those authoritative projections.
fn merge_expedition_timeline(mut supplied: Vec<Value>, history: Vec<Value>) -> Vec<Value> {
    let mut seen: std::collections::BTreeSet<String> = supplied
        .iter()
        .filter_map(|r| r["run"].as_str())
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect();
    for item in history {
        let id = item["run"].as_str().unwrap_or_default();
        if id.is_empty() || seen.insert(id.to_owned()) {
            supplied.push(item);
        }
    }
    supplied.sort_by_cached_key(|r| {
        r["startedMs"]
            .as_i64()
            .or_else(|| crate::traces::timestamps::parse_ms(&r["started"]))
            .unwrap_or_default()
    });
    supplied
}

pub(super) fn assemble(
    paths: &[String],
    mut options: SnapshotOptions,
    local_ready: Option<&LocalReady<'_>>,
) -> (Value, SnapshotMetadata) {
    if let Some(runs) = options.runs.as_deref() {
        options.run_feeds.remember_local(runs);
    }
    let mut data = empty_snapshot(options.focus, &options.config_dir);
    let mut listings = Vec::new();
    let mut targets = profile("targets.load", || {
        Targets::load_with(
            paths,
            &options.factory_feeds,
            options.repositories.clone(),
            options.run_feeds.clone(),
            |repositories| {
                if options.runs.is_none()
                    && !options.run_feeds.is_empty()
                    && local_ready.is_some()
                    && !repositories.entries.is_empty()
                {
                    repositories.local();
                    let metadata = SnapshotMetadata::from_entries(
                        &repositories.configs,
                        &repositories.entries,
                    );
                    publish_progress(&mut data, &repositories.entries, &metadata, local_ready);
                }
                // Listings still precede factory reference scoping, but cannot hold
                // the first repository map behind a quiet or unavailable run source.
                listings = options.run_feeds.list(options.runs.is_none());
            },
        )
    });
    let supplied_agents = agents::AgentContributions::load(&options.agent_feeds);
    for (source, message) in &supplied_agents.diagnostics {
        targets.entries.push(entries::error_entry(
            &format!("agent-feed:{source}"),
            message,
        ));
    }
    let previous = std::mem::take(&mut options.previous_workspaces);
    super::identity::merge_views(&mut options.previous_workspaces, previous);
    for view in &mut targets.workspaces {
        if let Some(previous) = options
            .previous_workspaces
            .iter()
            .find(|old| view.same_scope(old))
        {
            view.retain_history(previous);
        }
    }
    targets.local();
    let mut metadata = SnapshotMetadata::from_entries(&targets.configs, &targets.entries);
    publish_progress(&mut data, &targets.entries, &metadata, local_ready);
    let runs = read_runs(&mut options, &mut targets, listings);
    if let Some(discovery) = runs.discovery {
        data["runDiscovery"] = discovery;
    }
    profile("expedition_metadata", || {
        metadata.discover(&targets.entries, &runs.all, options.unlisted)
    });
    data["expeditions"] = json!(profile("expeditions", || entries::expeditions(
        &runs.all,
        &metadata,
        &mut targets.entries,
        options.unlisted,
    )));
    metadata.update_entries(&targets.entries);
    let feed_timeline = entries::feed_expedition_timeline(&runs.all, &metadata, &targets.entries);
    publish_progress(&mut data, &targets.entries, &metadata, local_ready);
    let mut publish = |entries: &[Value], data: &mut Value| {
        metadata.update_entries(entries);
        publish_progress(data, entries, &metadata, local_ready);
    };
    let completed = targets.entries.len();
    let history = initial_history(&mut targets, &options, &mut |entries| {
        if local_ready.is_some() {
            publish(entries, &mut data);
        }
    });
    let (run_history, timeline) = discover_history(&mut targets, &history, &runs.all, &options);
    data["expeditionTimeline"] =
        Value::Array(merge_expedition_timeline(feed_timeline.clone(), timeline));
    publish(&targets.entries, &mut data);
    targets.complete(completed, &mut |entries| publish(entries, &mut data));
    let (exp_tl, ext_tl, relations) = enrich_parallel(&mut targets, history, &run_history);
    data["expeditionTimeline"] = Value::Array(merge_expedition_timeline(feed_timeline, exp_tl));
    data["externalAgentTimeline"] = Value::Array(ext_tl);
    data["relations"] = Value::Array(relations);
    entries::apply_lane_states(&mut targets.entries, &runs.all);
    metadata.update_entries(&targets.entries);
    data["factories"] = Value::Array(targets.entries);
    super::compatibility::append(&mut data, &targets.workspaces);
    supplied_agents.append(&mut data, &targets.workspaces);
    if let Some(data) = data.as_object_mut() {
        data.remove("hydrating");
    }
    (data, metadata)
}

pub fn snapshot_once(config: &super::WorldConfig, all_runs: Option<Vec<Value>>) -> Value {
    let mut data = assemble(
        &(config.paths)(),
        SnapshotOptions {
            config_dir: config.config_dir.clone(),
            unlisted: config.unlisted,
            include_agents: config.include_agents,
            focus: config.focus,
            runs: all_runs,
            factory_feeds: config.factory_feeds.clone(),
            agent_feeds: config.agent_feeds.clone(),
            repositories: config.repositories.clone(),
            run_feeds: config.run_feeds.clone(),
            previous_workspaces: vec![],
        },
        None,
    )
    .0;
    // An exported replay can be opened without access to the original checkout.
    if let Some(entries) = data["factories"].as_array_mut() {
        for entry in entries {
            if let Some(root) = entry["repoRoot"].as_str() {
                entry["connections"] = json!(repo::connections::snapshot(root));
            }
        }
    }
    let mut markers = super::sources::markers::Markers::default();
    markers.sample(
        &config.config_dir.join("markers"),
        entries::rows(&data["factories"]),
    );
    markers.apply(&mut data);
    data
}

/// Assemble a repository-only snapshot without local agent scans, run discovery,
/// heavy connection graphs, or local markers. Callers publish via `publish_public`.
pub fn snapshot_public_once(config: &super::WorldConfig) -> Value {
    assemble(
        &(config.paths)(),
        SnapshotOptions {
            config_dir: config.config_dir.clone(),
            unlisted: config.unlisted,
            include_agents: false,
            focus: config.focus,
            runs: Some(Vec::new()),
            factory_feeds: feeds::FactoryFeedSet::none(),
            agent_feeds: agents::AgentFeedSet::none(),
            repositories: config.repositories.clone(),
            run_feeds: feeds::RunFeedSet::default(),
            previous_workspaces: vec![],
        },
        None,
    )
    .0
}

#[cfg(test)]
#[path = "progressive_tests.rs"]
mod tests;
