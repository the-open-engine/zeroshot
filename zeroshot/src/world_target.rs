//! Adapter bridging a configured hosted Zeroshot target into World's provider-agnostic
//! `FactoryFeed` interface.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use openengine_cluster_protocol::{RunProfile, RunProfileScope};
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};
use zeroshot_engine::native_v2_admission::profile_expansion::expand_profile_imports;
use zeroshot_engine::source_code_provider::adapters::core::AZURE_DEVOPS_PROVIDER_ID;
use zeroshot_world_cli::zeroshot_world_core::{
    error::{Result as WorldResult, WorldError},
    feeds::{
        FACTORY_FEED_VERSION, FactoryFeed, FactoryFeedEntry, FactoryFeedPayload,
        project_graph_profile,
    },
    repo::git_tools::remote_id,
    world::schema,
};

use crate::native_v2_target::{
    HostedFactoriesSnapshot, HostedFactoryExecution, HostedFactoryRecord, HostedFactoryWorkspace,
    HostedRepositoryWorkspace, TargetHttpControlAuthority, TargetRecord,
};

const MANAGED_TOWN_NAME: &str = "Managed workspaces";
const MAX_OBSERVATIONS_PER_RUN: usize = 256;
const MAX_ABSENT_FACTORY_POLLS: u64 = 8;
const MAX_TRACKED_FACTORIES: usize = 256;

#[derive(Default)]
struct FactoryObservationBucket {
    scope: String,
    last_seen_poll: u64,
    runs: BTreeMap<String, Vec<schema::RunObservation>>,
}

/// Retains timestamped hosted-run observations across poll ticks so replay never rewrites
/// earlier active steps when a run advances to a later node.
#[derive(Default)]
pub(crate) struct ObservationLog {
    poll: u64,
    by_factory: BTreeMap<String, FactoryObservationBucket>,
}

struct ObservationSample<'a> {
    phase: &'a str,
    started_ms: Option<i64>,
    ended_ms: Option<i64>,
    observed_at_ms: i64,
    active: &'a [schema::RunDetailsActiveItem],
    suspension_reason: Option<&'a str>,
}

impl ObservationLog {
    fn begin_poll(&mut self) {
        self.poll = self.poll.saturating_add(1);
    }

    fn touch_factory(&mut self, factory_id: &str) {
        if let Some(bucket) = self.by_factory.get_mut(factory_id) {
            bucket.last_seen_poll = self.poll;
        }
    }

    fn record(
        &mut self,
        factory: &HostedFactoryRecord,
        run_id: &str,
        sample: &ObservationSample<'_>,
    ) -> Vec<schema::RunObservation> {
        let bucket = self
            .by_factory
            .entry(factory.id.clone())
            .or_insert_with(|| FactoryObservationBucket {
                scope: factory.scope.clone(),
                ..Default::default()
            });
        bucket.last_seen_poll = self.poll;
        let entry = bucket.runs.entry(run_id.to_owned()).or_default();
        if sample.phase == "finished" {
            let end_at = sample.ended_ms.unwrap_or(sample.observed_at_ms);
            if entry.is_empty()
                && let Some(start) = sample.started_ms
                && start < end_at
            {
                append_observation(
                    entry,
                    schema::RunObservation {
                        at: start,
                        phase: "running".into(),
                        ..Default::default()
                    },
                );
            }
            append_observation(
                entry,
                schema::RunObservation {
                    at: end_at,
                    phase: "finished".into(),
                    active: Some(Vec::new()),
                    ..Default::default()
                },
            );
        } else {
            let at = sample.started_ms.map_or(sample.observed_at_ms, |start| {
                sample.observed_at_ms.max(start)
            });
            append_observation(
                entry,
                schema::RunObservation {
                    at,
                    phase: sample.phase.to_owned(),
                    active: Some(sample.active.to_vec()),
                    suspension_reason: sample.suspension_reason.map(str::to_owned),
                    ..Default::default()
                },
            );
        }
        entry.clone()
    }

    /// Prune runs only for a factory whose execution read succeeded and confirmed they are gone.
    fn retain_factory_runs(&mut self, factory_id: &str, seen_runs: &BTreeSet<String>) {
        if let Some(bucket) = self.by_factory.get_mut(factory_id) {
            bucket.runs.retain(|run_id, _| seen_runs.contains(run_id));
            if bucket.runs.is_empty() {
                self.by_factory.remove(factory_id);
            }
        }
    }

    /// Evict confirmed absences across consecutive successful scope listings. The tracking
    /// limit is soft: current factories and scopes that failed to list keep their history.
    fn prune_stale_factories(&mut self, succeeded_scopes: &BTreeSet<String>) {
        let poll = self.poll;
        self.by_factory.retain(|_, bucket| {
            if !succeeded_scopes.contains(&bucket.scope) {
                bucket.last_seen_poll = poll;
            }
            poll.saturating_sub(bucket.last_seen_poll) < MAX_ABSENT_FACTORY_POLLS
        });
        while self.by_factory.len() > MAX_TRACKED_FACTORIES {
            let Some(oldest) = self
                .by_factory
                .iter()
                .filter(|(_, bucket)| bucket.last_seen_poll < poll)
                .min_by_key(|(_, bucket)| bucket.last_seen_poll)
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            self.by_factory.remove(&oldest);
        }
    }
}

fn same_active_items(
    a: Option<&[schema::RunDetailsActiveItem]>,
    b: Option<&[schema::RunDetailsActiveItem]>,
) -> bool {
    let a = a.unwrap_or(&[]);
    let b = b.unwrap_or(&[]);
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(left, right)| {
            left.node == right.node
                && left.model == right.model
                && left.execution_id == right.execution_id
                && left.worker_id == right.worker_id
        })
}

fn same_observation_state(a: &schema::RunObservation, b: &schema::RunObservation) -> bool {
    a.phase == b.phase
        && a.has_request == b.has_request
        && a.waiting_reason == b.waiting_reason
        && a.suspension_reason == b.suspension_reason
        && same_active_items(a.active.as_deref(), b.active.as_deref())
}

fn append_observation(
    history: &mut Vec<schema::RunObservation>,
    mut current: schema::RunObservation,
) {
    if let Some(prev) = history.last() {
        if same_observation_state(prev, &current) {
            return;
        }
        if prev.at == current.at {
            history.pop();
        } else if prev.at > current.at {
            current.at = prev.at.saturating_add(1);
        }
    }
    history.push(current);
    if history.len() > MAX_OBSERVATIONS_PER_RUN {
        let drop_count = history.len() - MAX_OBSERVATIONS_PER_RUN;
        history.drain(..drop_count);
    }
}

/// Live `FactoryFeed` backed by an authenticated hosted Zeroshot target (e.g. `platform`).
pub struct HostedTargetFactoryFeed {
    target_name: String,
    target: TargetRecord,
    authority: TargetHttpControlAuthority,
    runtime: tokio::runtime::Handle,
    observations: Mutex<ObservationLog>,
}

impl HostedTargetFactoryFeed {
    pub fn new(
        target_name: String,
        target: TargetRecord,
        authority: TargetHttpControlAuthority,
        runtime: tokio::runtime::Handle,
    ) -> Self {
        Self {
            target_name,
            target,
            authority,
            runtime,
            observations: Mutex::new(ObservationLog::default()),
        }
    }
}

impl FactoryFeed for HostedTargetFactoryFeed {
    fn snapshot(&self) -> WorldResult<FactoryFeedPayload> {
        let fetched = self
            .runtime
            .block_on(self.authority.hosted_factories_snapshot(&self.target))
            .map_err(|error| {
                WorldError::External(format!(
                    "could not load hosted factories from target '{}': {error}",
                    self.target_name
                ))
            })?;
        let now = OffsetDateTime::now_utc();
        let mut log = self
            .observations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(project_hosted_factories_at(&fetched, now, &mut log))
    }

    fn label(&self) -> String {
        format!("target:{}", self.target_name)
    }

    fn cache_key(&self) -> String {
        format!("target:{}:{}", self.target_name, self.target.origin)
    }
}

struct TownSpec {
    name: String,
    web_url: Option<String>,
    base_branch: Option<String>,
}

struct ExecutionContext<'a> {
    town_name: &'a str,
    repo_id: Option<&'a str>,
    factory: &'a HostedFactoryRecord,
    profile: Option<&'a schema::GraphProfile>,
    observed_at_ms: i64,
}

fn repository_web_url(provider: &str, base_url: &str, name: &str) -> Option<String> {
    let base = base_url.trim_end_matches('/');
    if provider != AZURE_DEVOPS_PROVIDER_ID {
        return Some(format!("{base}/{name}"));
    }
    let (project, repository) = name.split_once('/')?;
    let mut url = url::Url::parse(base).ok()?;
    url.path_segments_mut()
        .ok()?
        .extend([project, "_git", repository]);
    Some(url.into())
}

fn town_for_workspace(workspace: &HostedFactoryWorkspace) -> TownSpec {
    match workspace {
        HostedFactoryWorkspace::Managed => TownSpec {
            name: MANAGED_TOWN_NAME.into(),
            web_url: None,
            base_branch: None,
        },
        HostedFactoryWorkspace::Repository(HostedRepositoryWorkspace::Scoped {
            selection,
            branch,
        }) => {
            let repo = &selection.repository;
            TownSpec {
                name: repo.name.clone(),
                web_url: repository_web_url(&repo.provider, &repo.base_url, &repo.name),
                base_branch: Some(branch.clone()),
            }
        }
        HostedFactoryWorkspace::Repository(HostedRepositoryWorkspace::Legacy { name, branch }) => {
            TownSpec {
                name: name.clone(),
                web_url: Some(format!("https://github.com/{name}")),
                base_branch: Some(branch.clone()),
            }
        }
    }
}

fn scope_key(scope: RunProfileScope) -> &'static str {
    match scope {
        RunProfileScope::Org => "org",
        RunProfileScope::User => "user",
    }
}

fn build_graph_profile(
    factory: &HostedFactoryRecord,
    profiles: &BTreeMap<(String, String), RunProfile>,
) -> Option<schema::GraphProfile> {
    let scope = factory.configuration.profile.scope;
    let key = (
        scope_key(scope).to_owned(),
        factory.configuration.profile.name.clone(),
    );
    let profile = profiles.get(&key)?;
    let (expanded_graph, expanded_runtime) = expand_profile_imports(
        profile.graph.clone(),
        profile.runtime.clone(),
        Some(&profile.name),
        |imported| {
            let lookup_key = (scope_key(scope).to_owned(), imported.as_str().to_owned());
            Ok(profiles
                .get(&lookup_key)
                .map(|found| (found.graph.clone(), found.runtime.clone())))
        },
    )
    .ok()?;
    let graph = serde_json::to_value(&expanded_graph).ok()?;
    let runtime = serde_json::to_value(&expanded_runtime).ok();
    let runtime_nodes = runtime.as_ref().and_then(|v| v.get("nodes"));
    let mut projected = project_graph_profile(&factory.name, &graph, runtime_nodes)?;
    projected.factory_id = Some(factory.id.clone());
    projected.can_start = Some(false);
    Some(projected)
}

fn parse_rfc3339(raw: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(raw, &Rfc3339).ok()
}

fn timestamp_ms(dt: OffsetDateTime) -> i64 {
    (dt.unix_timestamp_nanos() / 1_000_000) as i64
}

fn execution_phase(status: &Value) -> &str {
    status
        .get("phase")
        .and_then(Value::as_str)
        .unwrap_or("finished")
}

fn execution_terminal(status: &Value) -> (Option<&str>, Option<&str>) {
    let terminal = status.get("terminalResult");
    (
        terminal
            .and_then(|t| t.get("status"))
            .and_then(Value::as_str),
        terminal
            .and_then(|t| t.get("reason"))
            .and_then(Value::as_str),
    )
}

fn execution_active_items(status: &Value) -> Vec<schema::RunDetailsActiveItem> {
    status
        .get("activeExecutions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let node = item.get("node").and_then(Value::as_str)?.to_owned();
            let execution_id = item
                .pointer("/execution/id")
                .or_else(|| item.get("execution"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            Some(schema::RunDetailsActiveItem {
                node,
                execution_id,
                ..Default::default()
            })
        })
        .collect()
}

fn execution_state(phase: &str, terminal_status: Option<&str>) -> String {
    match phase {
        "queued" | "admitted" | "running" | "stopping" => "running".into(),
        "suspended" => "suspended".into(),
        _ => terminal_status.unwrap_or("finished").to_owned(),
    }
}

fn execution_title(factory: &HostedFactoryRecord, exec: &HostedFactoryExecution) -> String {
    if let Some(trigger) = exec
        .trigger_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        return format!("{}: {trigger}", factory.name);
    }
    if let Some(kind) = exec.start_kind.as_deref().filter(|s| !s.trim().is_empty()) {
        return format!("{} ({kind})", factory.name);
    }
    factory.name.clone()
}

fn project_execution(
    ctx: &ExecutionContext<'_>,
    exec: &HostedFactoryExecution,
    history: &mut ObservationLog,
) -> (schema::Run, Value) {
    let phase = execution_phase(&exec.status);
    let (terminal_status, terminal_reason) = execution_terminal(&exec.status);
    let active = execution_active_items(&exec.status);
    let state = execution_state(phase, terminal_status);
    let title = execution_title(ctx.factory, exec);

    let started_dt = parse_rfc3339(&exec.submitted_at);
    let started_ms = started_dt.map(timestamp_ms);
    let is_finished = phase == "finished";
    let ended_dt = match (started_dt, exec.duration_ms, is_finished) {
        (Some(start), Some(ms), true) => Some(start + Duration::milliseconds(ms.max(0))),
        (Some(start), None, true) => Some(start),
        _ => None,
    };
    let ended_str = ended_dt.and_then(|dt| dt.format(&Rfc3339).ok());
    let ended_ms = ended_dt.map(timestamp_ms);
    let suspension_reason = (phase == "suspended")
        .then(|| exec.status.get("reason").and_then(Value::as_str))
        .flatten();
    let sample = ObservationSample {
        phase,
        started_ms,
        ended_ms,
        observed_at_ms: ctx.observed_at_ms,
        active: &active,
        suspension_reason,
    };
    let observations = history.record(ctx.factory, &exec.run_id, &sample);

    let run_row = schema::Run {
        id: exec.run_id.clone(),
        title: Some(title.clone()),
        job_title: Some(title.clone()),
        started: Some(Some(exec.submitted_at.clone())),
        ended: Some(ended_str.clone()),
        state: Some(state.clone()),
        outcome: terminal_status.map(str::to_owned),
        ..Default::default()
    };

    let details = schema::RunDetails {
        nodes: ctx.profile.map(|p| p.nodes.clone()).unwrap_or_default(),
        executions: Vec::new(),
        complete: is_finished,
        graph_id: ctx.profile.map(|p| p.graph_id.clone()),
        topology_id: ctx.profile.and_then(|p| p.topology_id.clone()),
        factory_id: Some(ctx.factory.id.clone()),
        source: Some(schema::RunSource::Hosted),
        observations: (!observations.is_empty()).then_some(observations),
        phase: Some(phase.to_owned()),
        active: (!active.is_empty()).then_some(active),
        ended_at: ended_ms,
        suspension_reason: suspension_reason.map(str::to_owned),
        result: terminal_status.map(|status| schema::RunDetailsResult {
            status: Some(status.to_owned()),
            reason: terminal_reason.map(str::to_owned),
            ..Default::default()
        }),
        delivery: exec
            .resource_url
            .as_ref()
            .map(|url| schema::RunDetailsDelivery {
                url: Some(url.clone()),
                ..Default::default()
            }),
        ..Default::default()
    };

    let feed_run = json!({
        "runId": exec.run_id,
        "title": title,
        "attachedTo": ctx.town_name,
        "repoId": ctx.repo_id,
        "started": exec.submitted_at,
        "startedMs": started_ms,
        "ended": ended_str,
        "endedAt": ended_str,
        "endedMs": ended_ms,
        "state": state,
        "outcome": terminal_status,
        "status": exec.status,
        "runDetails": serde_json::to_value(details).unwrap_or(Value::Null),
    });

    (run_row, feed_run)
}

/// Pure projection from fetched hosted Platform factories into a `factory-feed-v1` payload.
#[cfg_attr(not(test), allow(dead_code))]
pub fn project_hosted_factories(snapshot: &HostedFactoriesSnapshot) -> FactoryFeedPayload {
    let mut history = ObservationLog::default();
    project_hosted_factories_at(snapshot, OffsetDateTime::now_utc(), &mut history)
}

pub(crate) fn project_hosted_factories_at(
    snapshot: &HostedFactoriesSnapshot,
    observed_at: OffsetDateTime,
    history: &mut ObservationLog,
) -> FactoryFeedPayload {
    history.begin_poll();
    let observed_at_ms = timestamp_ms(observed_at);
    let mut towns: BTreeMap<String, FactoryFeedEntry> = BTreeMap::new();
    let mut town_warnings: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut runs = Vec::new();

    let resolved: Vec<_> = snapshot
        .factories
        .iter()
        .map(|factory| {
            let town = town_for_workspace(&factory.configuration.workspace);
            let id = town.web_url.as_deref().and_then(remote_id);
            (town, id)
        })
        .collect();
    let mut named_repositories: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (town, id) in &resolved {
        named_repositories
            .entry(town.name.clone())
            .or_default()
            .insert(id.clone().unwrap_or_else(|| town.name.clone()));
    }

    for (factory, (mut town, repo_id)) in snapshot.factories.iter().zip(resolved) {
        history.touch_factory(&factory.id);
        let key = repo_id.clone().unwrap_or_else(|| town.name.clone());
        // Names are also bindings for configs and activity. Qualify collisions so
        // same-name repositories on different servers cannot shadow each other.
        if named_repositories[&town.name].len() > 1 {
            town.name = key.clone();
        }
        let entry = towns
            .entry(key.clone())
            .or_insert_with(|| FactoryFeedEntry {
                name: town.name.clone(),
                repo_id: repo_id.clone(),
                web_url: town.web_url.clone(),
                base_branch: town.base_branch.clone(),
                work_source: Some("platform".into()),
                ..Default::default()
            });
        if entry.web_url.is_none() {
            entry.web_url = town.web_url;
        }
        if entry.base_branch.is_none() {
            entry.base_branch = town.base_branch;
        }

        if let Some(messages) = snapshot.errors.get(&factory.id) {
            let bucket = town_warnings.entry(key).or_default();
            for message in messages {
                bucket.push(format!("{}: {message}", factory.name));
            }
        }

        let projected_profile = build_graph_profile(factory, &snapshot.profiles);
        if let Some(ref profile) = projected_profile {
            entry.graph_profiles.push(profile.clone());
        }

        if let Some(execs) = snapshot.executions.get(&factory.id) {
            let ctx = ExecutionContext {
                town_name: &entry.name,
                repo_id: repo_id.as_deref(),
                factory,
                profile: projected_profile.as_ref(),
                observed_at_ms,
            };
            let mut seen_in_factory = BTreeSet::new();
            for exec in execs {
                seen_in_factory.insert(exec.run_id.clone());
                let (run_row, feed_run) = project_execution(&ctx, exec, history);
                entry.run_timeline.push(run_row);
                runs.push(feed_run);
            }
            history.retain_factory_runs(&factory.id, &seen_in_factory);
        }
    }

    history.prune_stale_factories(&snapshot.succeeded_scopes);

    for (town_name, warnings) in town_warnings {
        if let Some(entry) = towns.get_mut(&town_name) {
            if entry.graph_profiles.is_empty() && entry.run_timeline.is_empty() {
                entry.error = Some(warnings.join("; "));
            } else {
                entry.extra.insert("warnings".into(), json!(warnings));
            }
        }
    }

    FactoryFeedPayload {
        version: FACTORY_FEED_VERSION,
        at: observed_at.format(&Rfc3339).ok(),
        runs,
        factories: towns.into_values().collect(),
        ..Default::default()
    }
}

#[cfg(test)]
#[path = "world_target/tests.rs"]
mod tests;
