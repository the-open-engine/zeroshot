//! Batch factory discovery, isolate errors per target, and join local activity and history.
use serde_json::Value;
use super::schema::{self, Factory, Expedition, SnapshotData};
use std::sync::Arc;
use std::path::{Path, PathBuf};
use time::OffsetDateTime;

use super::entries;
use super::metadata::SnapshotMetadata;
use super::targets::Targets;
use crate::{agents, feeds, host, repo, traces};

pub(super) fn empty_snapshot(focus: Option<usize>, config_dir: &Path) -> SnapshotData {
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
}

pub(super) struct SnapshotOptions {
    pub config_dir: PathBuf,
    pub unlisted: bool,
    pub include_agents: bool,
    pub focus: Option<usize>,
    pub runs: Option<Vec<Value>>,
    pub run_feed: Arc<dyn feeds::RunFeed>,
    pub agent_feeds: agents::AgentFeedSet,
    pub factory_feeds: feeds::FactoryFeedSet,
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

fn enrich(
    targets: &mut Targets,
    runs: &traces::RunHistory,
) -> (Vec<Expedition>, Vec<schema::Relation>) {
    let entries = &mut targets.entries;
    let relations = repo::relations::discover_typed(entries, repo::relations::RELATION_DETECTORS)
        .iter()
        .filter_map(schema::field)
        .collect();
    (runs.apply(entries, &targets.configs), relations)
}

type LocalReady<'a> = dyn Fn(SnapshotData, &SnapshotMetadata) + 'a;

fn publish_progress(
    data: &mut SnapshotData,
    entries: &[Factory],
    metadata: &SnapshotMetadata,
    publish: Option<&LocalReady<'_>>,
) {
    entries::retag_expeditions(&mut data.expeditions, metadata);
    data.factories = entries.to_vec();
    if let Some(publish) = publish {
        data.hydrating = Some(true);
        publish(data.clone(), metadata);
    }
}

fn discover_history(
    targets: &mut Targets,
    runs: &[Value],
    options: &SnapshotOptions,
) -> (traces::RunHistory, Vec<Expedition>) {
    let run_history = profile("read_run_timelines", || {
        traces::RunHistory::load(
            &targets.entries,
            &targets.configs,
            runs,
            options.unlisted,
            options.run_feed.as_ref(),
        )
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
    traceable: Vec<Value>,
    traceable_ids: std::collections::BTreeSet<String>,
    discovery: Option<schema::RunDiscovery>,
}

fn run_ids(runs: &[Value]) -> std::collections::BTreeSet<String> {
    runs.iter()
        .filter_map(|r| r["runId"].as_str())
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Runs for a complete snapshot, and run discovery health when this read listed them itself.
///
/// Feed-only runs stay in `all` (for live expedition and lane display) while `traceable`
/// holds only locally discovered runs so feed-only runs never spawn local `zeroshot watch`
/// or overwrite feed-supplied `runTimeline` records.
fn read_runs(options: &mut SnapshotOptions, targets: &mut Targets) -> LoadedRuns {
    profile("list_runs", || {
        let (local, discovery) = if let Some(runs) = options.runs.take() {
            (runs, None)
        } else {
            let listing = options.run_feed.list();
            let health = feeds::run_discovery::health(listing.outcome, OffsetDateTime::now_utc());
            (listing.runs.unwrap_or_default(), Some(health))
        };
        let traceable_ids = run_ids(&local);
        let all = match targets.feed_runs.take() {
            Some(feed_runs) => merge_runs(local.clone(), feed_runs),
            None => local.clone(),
        };
        LoadedRuns {
            all,
            traceable: local,
            traceable_ids,
            discovery,
        }
    })
}

fn merge_expedition_timeline(mut local: Vec<Expedition>, feed: Vec<Expedition>) -> Vec<Expedition> {
    let mut seen: std::collections::BTreeSet<_> = local.iter().map(|r| r.run.clone()).collect();
    local.extend(
        feed.into_iter()
            .filter(|r| r.run.is_empty() || seen.insert(r.run.clone())),
    );
    local.sort_by_cached_key(|r| {
        r.started_ms
            .flatten()
            .or_else(|| {
                r.started
                    .as_ref()
                    .and_then(|s| crate::traces::timestamps::parse_ms(&Value::String(s.clone())))
            })
            .unwrap_or_default()
    });
    local
}

pub(super) fn assemble(
    paths: &[String],
    mut options: SnapshotOptions,
    local_ready: Option<&LocalReady<'_>>,
) -> (SnapshotData, SnapshotMetadata) {
    let mut targets = profile("targets.load", || {
        Targets::load(paths, &options.factory_feeds)
    });
    let mut data = empty_snapshot(options.focus, &options.config_dir);
    targets.local();
    let mut metadata = SnapshotMetadata::from_entries(&targets.configs, &targets.entries);
    publish_progress(&mut data, &targets.entries, &metadata, local_ready);
    let runs = read_runs(&mut options, &mut targets);
    if let Some(discovery) = runs.discovery {
        data.run_discovery = Some(discovery);
    }
    profile("expedition_metadata", || {
        metadata.discover(&targets.entries, &runs.all, options.unlisted)
    });
    let configured = targets.entries.len();
    data.expeditions = profile("expeditions", || {
        entries::expeditions(
            &runs.all,
            &runs.traceable_ids,
            &metadata,
            &mut targets.entries,
            options.unlisted,
            options.run_feed.as_ref(),
        )
    });
    targets.register_towns(configured);
    metadata.update_entries(&targets.entries);
    let feed_timeline = entries::feed_expedition_timeline(
        &runs.all,
        &runs.traceable_ids,
        &metadata,
        &targets.entries,
    );
    publish_progress(&mut data, &targets.entries, &metadata, local_ready);
    let mut publish = |entries: &[Factory], data: &mut SnapshotData| {
        metadata.update_entries(entries);
        publish_progress(data, entries, &metadata, local_ready);
    };
    let completed = targets.entries.len();
    let local_agents = super::agent_feeds::local(&mut targets, &options, &mut |entries| {
        if local_ready.is_some() {
            publish(entries, &mut data);
        }
    });
    targets.register_towns(completed);
    let (run_history, timeline) = discover_history(&mut targets, &runs.traceable, &options);
    data.expedition_timeline = merge_expedition_timeline(timeline, feed_timeline.clone());
    publish(&targets.entries, &mut data);
    targets.register_towns(completed);
    targets.complete(
        completed,
        &mut |entries| publish(entries, &mut data),
        options.run_feed.as_ref(),
    );
    let (exp_tl, relations) = enrich(&mut targets, &run_history);
    data.expedition_timeline = merge_expedition_timeline(exp_tl, feed_timeline);
    data.relations = relations;
    entries::apply_lane_states(&mut targets.entries, &runs.all);
    metadata.update_entries(&targets.entries);
    let local_agents = super::agent_feeds::finish_local(local_agents, &mut targets.entries);
    data.factories = targets.entries;
    super::agent_feeds::merge(&mut data, local_agents);
    for feed in options.agent_feeds.feeds() {
        match feed.snapshot().and_then(|payload| {
            agents::validate_feed(&payload)?;
            Ok(payload)
        }) {
            Ok(payload) => super::agent_feeds::merge(&mut data, payload),
            Err(e) => eprintln!("agent feed {}: {e}", feed.label()),
        }
    }
    data.hydrating = None;
    (data, metadata)
}

pub(super) fn collect_once(
    config: &super::WorldConfig,
    all_runs: Option<Vec<Value>>,
) -> SnapshotData {
    let mut data = assemble(
        &(config.paths)(),
        SnapshotOptions {
            config_dir: config.config_dir.clone(),
            unlisted: config.unlisted,
            include_agents: config.include_agents,
            focus: config.focus,
            runs: all_runs,
            run_feed: config.run_feed.clone(),
            agent_feeds: config.agent_feeds.clone(),
            factory_feeds: config.factory_feeds.clone(),
        },
        None,
    )
    .0;
    // Connection readers return JSON; import their records once before publication.
    for entry in &mut data.factories {
        if let Some(root) = &entry.repo_root {
            entry.connections =
                schema::field(&serde_json::json!(repo::connections::snapshot(root)));
        }
    }
    let mut markers = super::sources::markers::Markers::default();
    markers.sample_typed(&config.config_dir.join("markers"), &data.factories);
    markers.apply_typed(&mut data);
    data
}

pub fn snapshot_once(config: &super::WorldConfig, all_runs: Option<Vec<Value>>) -> Value {
    collect_once(config, all_runs).to_value()
}

/// Assemble a repository-only snapshot without local agent scans, run discovery,
/// heavy connection graphs, or local markers. Callers publish via `publish_public`.
pub(super) fn collect_public(config: &super::WorldConfig) -> SnapshotData {
    assemble(
        &(config.paths)(),
        SnapshotOptions {
            config_dir: config.config_dir.clone(),
            unlisted: config.unlisted,
            include_agents: false,
            focus: config.focus,
            runs: Some(Vec::new()),
            run_feed: config.run_feed.clone(),
            agent_feeds: agents::AgentFeedSet::none(),
            factory_feeds: feeds::FactoryFeedSet::none(),
        },
        None,
    )
    .0
}

pub fn snapshot_public_once(config: &super::WorldConfig) -> Value {
    collect_public(config).to_value()
}

#[cfg(test)]
#[path = "progressive_tests.rs"]
mod tests;
