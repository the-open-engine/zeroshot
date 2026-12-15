//! Adapter bridging a configured hosted Zeroshot target into World's provider-agnostic
//! `FactoryFeed` interface.

use std::collections::BTreeMap;

use openengine_cluster_protocol::{RunProfile, RunProfileScope};
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};
use zeroshot_engine::native_v2_admission::profile_expansion::expand_profile_imports;
use zeroshot_world_cli::zeroshot_world_core::{
    error::{Result as WorldResult, WorldError},
    feeds::{
        FACTORY_FEED_VERSION, FactoryFeed, FactoryFeedEntry, FactoryFeedPayload,
        project_graph_profile,
    },
    world::schema,
};

use crate::native_v2_target::{
    HostedFactoriesSnapshot, HostedFactoryExecution, HostedFactoryRecord, HostedFactoryWorkspace,
    HostedRepositoryWorkspace, TargetHttpControlAuthority, TargetRecord,
};

const MANAGED_TOWN_NAME: &str = "Managed workspaces";

/// Live `FactoryFeed` backed by an authenticated hosted Zeroshot target (e.g. `platform`).
pub struct HostedTargetFactoryFeed {
    target_name: String,
    target: TargetRecord,
    authority: TargetHttpControlAuthority,
    runtime: tokio::runtime::Handle,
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
        Ok(project_hosted_factories(&fetched))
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
    github_url: Option<String>,
    base_branch: Option<String>,
}

struct ExecutionContext<'a> {
    town_name: &'a str,
    factory: &'a HostedFactoryRecord,
    profile: Option<&'a schema::GraphProfile>,
}

fn town_for_workspace(workspace: &HostedFactoryWorkspace) -> TownSpec {
    match workspace {
        HostedFactoryWorkspace::Managed => TownSpec {
            name: MANAGED_TOWN_NAME.into(),
            github_url: None,
            base_branch: None,
        },
        HostedFactoryWorkspace::Repository(HostedRepositoryWorkspace::Scoped {
            selection,
            branch,
        }) => {
            let repo = &selection.repository;
            let github_url = (repo.provider == "source.github")
                .then(|| format!("{}/{}", repo.base_url.trim_end_matches('/'), repo.name));
            TownSpec {
                name: repo.name.clone(),
                github_url,
                base_branch: Some(branch.clone()),
            }
        }
        HostedFactoryWorkspace::Repository(HostedRepositoryWorkspace::Legacy { name, branch }) => {
            TownSpec {
                name: name.clone(),
                github_url: Some(format!("https://github.com/{name}")),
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

fn build_observations(
    phase: &str,
    started_ms: Option<i64>,
    ended_ms: Option<i64>,
    active: &[schema::RunDetailsActiveItem],
) -> Vec<schema::RunObservation> {
    let mut observations = Vec::new();
    let is_finished = phase == "finished";
    if let Some(at) = started_ms {
        let initial_phase = if is_finished { "running" } else { phase };
        observations.push(schema::RunObservation {
            at,
            phase: initial_phase.to_owned(),
            active: (!active.is_empty()).then(|| active.to_vec()),
            ..Default::default()
        });
    }
    if is_finished
        && let Some(end) = ended_ms
        && observations.last().is_none_or(|prev| end > prev.at)
    {
        observations.push(schema::RunObservation {
            at: end,
            phase: "finished".into(),
            active: Some(Vec::new()),
            ..Default::default()
        });
    }
    observations
}

fn project_execution(
    ctx: &ExecutionContext<'_>,
    exec: &HostedFactoryExecution,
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
    let observations = build_observations(phase, started_ms, ended_ms, &active);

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

    let mut details = schema::RunDetails {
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
    if let Some(reason) = exec.status.get("reason").and_then(Value::as_str)
        && phase == "suspended"
    {
        details.suspension_reason = Some(reason.to_owned());
    }

    let feed_run = json!({
        "runId": exec.run_id,
        "title": title,
        "attachedTo": ctx.town_name,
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
pub fn project_hosted_factories(snapshot: &HostedFactoriesSnapshot) -> FactoryFeedPayload {
    let mut towns: BTreeMap<String, FactoryFeedEntry> = BTreeMap::new();
    let mut town_warnings: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut runs = Vec::new();

    for factory in &snapshot.factories {
        let town = town_for_workspace(&factory.configuration.workspace);
        let entry = towns
            .entry(town.name.clone())
            .or_insert_with(|| FactoryFeedEntry {
                name: town.name.clone(),
                github_url: town.github_url.clone(),
                base_branch: town.base_branch.clone(),
                work_source: Some("platform".into()),
                ..Default::default()
            });
        if entry.github_url.is_none() {
            entry.github_url = town.github_url;
        }
        if entry.base_branch.is_none() {
            entry.base_branch = town.base_branch;
        }

        if let Some(messages) = snapshot.errors.get(&factory.id) {
            let bucket = town_warnings.entry(town.name.clone()).or_default();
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
                town_name: &town.name,
                factory,
                profile: projected_profile.as_ref(),
            };
            for exec in execs {
                let (run_row, feed_run) = project_execution(&ctx, exec);
                entry.run_timeline.push(run_row);
                runs.push(feed_run);
            }
        }
    }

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
        at: OffsetDateTime::now_utc().format(&Rfc3339).ok(),
        runs,
        factories: towns.into_values().collect(),
        ..Default::default()
    }
}

#[cfg(test)]
#[path = "world_target/tests.rs"]
mod tests;
