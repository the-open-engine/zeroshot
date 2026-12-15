//! Adapter bridging a configured hosted Zeroshot target into World's provider-agnostic
//! `FactoryFeed` interface.

use std::collections::BTreeMap;

use openengine_cluster_protocol::{RunProfile, RunProfileScope};
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};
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
    profile: Option<&RunProfile>,
) -> Option<schema::GraphProfile> {
    let profile = profile?;
    let graph = serde_json::to_value(&profile.graph).ok()?;
    let runtime = serde_json::to_value(&profile.runtime).ok();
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

fn execution_title(
    factory: &HostedFactoryRecord,
    exec: &HostedFactoryExecution,
    listed_title: Option<&str>,
) -> String {
    if let Some(title) = listed_title.filter(|s| !s.trim().is_empty()) {
        return title.to_owned();
    }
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
    town_name: &str,
    factory: &HostedFactoryRecord,
    profile: Option<&schema::GraphProfile>,
    exec: &HostedFactoryExecution,
    listed_title: Option<&str>,
) -> (schema::Run, Value) {
    let phase = execution_phase(&exec.status);
    let (terminal_status, terminal_reason) = execution_terminal(&exec.status);
    let active = execution_active_items(&exec.status);
    let state = execution_state(phase, terminal_status);
    let title = execution_title(factory, exec, listed_title);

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
        nodes: profile.map(|p| p.nodes.clone()).unwrap_or_default(),
        executions: Vec::new(),
        complete: is_finished,
        graph_id: profile.map(|p| p.graph_id.clone()),
        topology_id: profile.and_then(|p| p.topology_id.clone()),
        factory_id: Some(factory.id.clone()),
        source: Some(schema::RunSource::Hosted),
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
        "attachedTo": town_name,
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

        let profile_key = (
            scope_key(factory.configuration.profile.scope).to_owned(),
            factory.configuration.profile.name.clone(),
        );
        let projected_profile = build_graph_profile(factory, snapshot.profiles.get(&profile_key));
        if let Some(ref profile) = projected_profile {
            entry.graph_profiles.push(profile.clone());
        }

        if let Some(execs) = snapshot.executions.get(&factory.id) {
            for exec in execs {
                let listed_title = snapshot
                    .runs
                    .get(&exec.run_id)
                    .map(|run| run.title.as_str());
                let (run_row, feed_run) = project_execution(
                    &town.name,
                    factory,
                    projected_profile.as_ref(),
                    exec,
                    listed_title,
                );
                entry.run_timeline.push(run_row);
                runs.push(feed_run);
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
mod tests {
    use super::*;
    use crate::native_v2_target::{
        HostedFactoryConfiguration, HostedFactoryProfileRef, HostedRepositoryRef,
        HostedRepositorySelection,
    };

    fn sample_profile() -> RunProfile {
        serde_json::from_value(json!({
            "id": "prof-1",
            "name": "demo-fix",
            "scope": "org",
            "graph": {
                "profile": "openengine.graph.full/v1",
                "initialInput": {
                    "kind": "record",
                    "fields": {
                        "task": { "type": { "kind": "string" }, "required": true }
                    }
                },
                "policy": { "policy": "policy.native-v2@1", "default": "deny" },
                "root": {
                    "kind": "seq",
                    "name": "run",
                    "state": { "kind": "record", "fields": {} },
                    "promotedStatePaths": [],
                    "children": [
                        {
                            "kind": "step",
                            "name": "worker",
                            "worker": "builtin.agent.software-worker@1",
                            "instructions": "Work",
                            "input": { "kind": "record", "fields": {} },
                            "output": { "kind": "record", "fields": {} },
                            "inputBindings": [],
                            "writeBindings": [],
                            "attempts": 1
                        },
                        {
                            "kind": "verifier",
                            "name": "review",
                            "worker": "builtin.agent.code-verifier@1",
                            "instructions": "Review",
                            "input": { "kind": "record", "fields": {} },
                            "output": { "kind": "record", "fields": {} },
                            "inputBindings": [],
                            "writeBindings": [],
                            "attempts": 1,
                            "signals": { "verdict": ["accepted", "rejected"] },
                            "diagnostic": {
                                "kind": "record",
                                "fields": {
                                    "message": { "type": { "kind": "string" }, "required": true }
                                }
                            }
                        }
                    ]
                }
            },
            "runtime": {
                "harness": "codex",
                "provider": "openai",
                "nodes": {
                    "worker": { "kind": "agent", "model": "gpt-5.4" },
                    "review": { "kind": "agent", "model": "claude-opus-4-6" }
                }
            },
            "isDefault": false
        }))
        .unwrap()
    }

    #[test]
    fn groups_hosted_factories_by_repo_and_projects_foundries_and_executions() {
        let mut profiles = BTreeMap::new();
        profiles.insert(("org".into(), "demo-fix".into()), sample_profile());

        let mut executions = BTreeMap::new();
        executions.insert(
            "fac-1".into(),
            vec![
                HostedFactoryExecution {
                    run_id: "run-active".into(),
                    start_kind: Some("schedule".into()),
                    trigger_name: Some("Hourly sweep".into()),
                    resource_url: None,
                    submitted_at: "2026-12-15T18:00:00Z".into(),
                    duration_ms: None,
                    status: json!({
                        "phase": "running",
                        "activeExecutions": [{
                            "node": "worker",
                            "execution": { "id": "exec-1" }
                        }]
                    }),
                },
                HostedFactoryExecution {
                    run_id: "run-done".into(),
                    start_kind: Some("manual".into()),
                    trigger_name: None,
                    resource_url: Some("https://github.com/acme/demo/pull/42".into()),
                    submitted_at: "2026-12-15T17:00:00Z".into(),
                    duration_ms: Some(90_000),
                    status: json!({
                        "phase": "finished",
                        "terminalResult": { "status": "succeeded", "reason": "done" }
                    }),
                },
            ],
        );

        let snapshot = HostedFactoriesSnapshot {
            factories: vec![
                HostedFactoryRecord {
                    id: "fac-1".into(),
                    scope: "org".into(),
                    name: "Auto Fix Factory".into(),
                    configuration: HostedFactoryConfiguration {
                        profile: HostedFactoryProfileRef {
                            scope: RunProfileScope::Org,
                            name: "demo-fix".into(),
                        },
                        workspace: HostedFactoryWorkspace::Repository(
                            HostedRepositoryWorkspace::Scoped {
                                selection: HostedRepositorySelection {
                                    repository: HostedRepositoryRef {
                                        provider: "source.github".into(),
                                        base_url: "https://github.com".into(),
                                        name: "acme/demo".into(),
                                    },
                                },
                                branch: "main".into(),
                            },
                        ),
                    },
                },
                HostedFactoryRecord {
                    id: "fac-2".into(),
                    scope: "user".into(),
                    name: "Scratch Loop".into(),
                    configuration: HostedFactoryConfiguration {
                        profile: HostedFactoryProfileRef {
                            scope: RunProfileScope::Org,
                            name: "demo-fix".into(),
                        },
                        workspace: HostedFactoryWorkspace::Managed,
                    },
                },
            ],
            profiles,
            executions,
            runs: BTreeMap::new(),
        };

        let payload = project_hosted_factories(&snapshot);
        assert_eq!(payload.version, FACTORY_FEED_VERSION);
        assert_eq!(payload.factories.len(), 2);

        let managed = payload
            .factories
            .iter()
            .find(|f| f.name == MANAGED_TOWN_NAME)
            .unwrap();
        assert_eq!(managed.graph_profiles.len(), 1);
        assert_eq!(managed.graph_profiles[0].name, "Scratch Loop");
        assert_eq!(
            managed.graph_profiles[0].factory_id.as_deref(),
            Some("fac-2")
        );

        let repo = payload
            .factories
            .iter()
            .find(|f| f.name == "acme/demo")
            .unwrap();
        assert_eq!(
            repo.github_url.as_deref(),
            Some("https://github.com/acme/demo")
        );
        assert_eq!(repo.base_branch.as_deref(), Some("main"));
        assert_eq!(repo.graph_profiles.len(), 1);
        assert_eq!(repo.graph_profiles[0].name, "Auto Fix Factory");
        assert!(repo.graph_profiles[0].nodes.len() >= 2);
        let worker_node = repo.graph_profiles[0]
            .nodes
            .iter()
            .find(|n| n.name == "worker")
            .unwrap();
        assert_eq!(worker_node.model.as_deref(), Some("gpt-5.4"));
        assert_eq!(repo.run_timeline.len(), 2);

        assert_eq!(payload.runs.len(), 2);
        assert_eq!(payload.runs[0]["runId"], "run-active");
        assert_eq!(payload.runs[0]["attachedTo"], "acme/demo");
        assert_eq!(payload.runs[0]["runDetails"]["factoryId"], "fac-1");
        assert_eq!(payload.runs[0]["runDetails"]["active"][0]["node"], "worker");
        assert_eq!(payload.runs[1]["runId"], "run-done");
        assert_eq!(payload.runs[1]["ended"], "2026-12-15T17:01:30Z");
        assert_eq!(
            payload.runs[1]["runDetails"]["delivery"]["url"],
            "https://github.com/acme/demo/pull/42"
        );
    }
}
