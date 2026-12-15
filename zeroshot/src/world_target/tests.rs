use std::collections::BTreeMap;

use openengine_cluster_protocol::{RunProfile, RunProfileScope};
use serde_json::json;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zeroshot_world_cli::zeroshot_world_core::feeds::FACTORY_FEED_VERSION;

use super::{
    MANAGED_TOWN_NAME, ObservationLog, project_hosted_factories, project_hosted_factories_at,
    timestamp_ms,
};
use crate::native_v2_target::{
    HostedFactoriesSnapshot, HostedFactoryConfiguration, HostedFactoryExecution,
    HostedFactoryProfileRef, HostedFactoryRecord, HostedFactoryWorkspace, HostedRepositoryRef,
    HostedRepositorySelection, HostedRepositoryWorkspace,
};

fn leaf_profile(name: &str) -> RunProfile {
    serde_json::from_value(json!({
        "id": format!("prof-{name}"),
        "name": name,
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

fn wrapper_profile(name: &str, imported: &str) -> RunProfile {
    serde_json::from_value(json!({
        "id": format!("prof-{name}"),
        "name": name,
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
                "kind": "profile",
                "name": "imported_flow",
                "profile": imported
            }
        },
        "runtime": {
            "harness": "codex",
            "provider": "openai",
            "nodes": {}
        },
        "isDefault": false
    }))
    .unwrap()
}

#[test]
fn groups_hosted_factories_by_repo_and_projects_foundries_and_observations() {
    let mut profiles = BTreeMap::new();
    profiles.insert(("org".into(), "demo-fix".into()), leaf_profile("demo-fix"));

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
        errors: BTreeMap::new(),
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
    assert_eq!(
        payload.runs[0]["runDetails"]["observations"][0]["phase"],
        "running"
    );
    assert_eq!(payload.runs[1]["runId"], "run-done");
    assert_eq!(payload.runs[1]["ended"], "2026-12-15T17:01:30Z");
    assert_eq!(
        payload.runs[1]["runDetails"]["observations"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        payload.runs[1]["runDetails"]["observations"][0]["phase"],
        "running"
    );
    assert_eq!(
        payload.runs[1]["runDetails"]["observations"][1]["phase"],
        "finished"
    );
    assert_eq!(
        payload.runs[1]["runDetails"]["delivery"]["url"],
        "https://github.com/acme/demo/pull/42"
    );
}

#[test]
fn expands_reused_saved_profile_imports_and_surfaces_read_errors() {
    let mut profiles = BTreeMap::new();
    profiles.insert(("org".into(), "leaf".into()), leaf_profile("leaf"));
    profiles.insert(
        ("org".into(), "wrapper".into()),
        wrapper_profile("wrapper", "leaf"),
    );

    let mut errors = BTreeMap::new();
    errors.insert(
        "fac-broken".into(),
        vec!["executions unavailable: 503".into()],
    );

    let snapshot = HostedFactoriesSnapshot {
        factories: vec![
            HostedFactoryRecord {
                id: "fac-wrap".into(),
                scope: "org".into(),
                name: "Wrapped Factory".into(),
                configuration: HostedFactoryConfiguration {
                    profile: HostedFactoryProfileRef {
                        scope: RunProfileScope::Org,
                        name: "wrapper".into(),
                    },
                    workspace: HostedFactoryWorkspace::Managed,
                },
            },
            HostedFactoryRecord {
                id: "fac-broken".into(),
                scope: "org".into(),
                name: "Broken Factory".into(),
                configuration: HostedFactoryConfiguration {
                    profile: HostedFactoryProfileRef {
                        scope: RunProfileScope::Org,
                        name: "missing".into(),
                    },
                    workspace: HostedFactoryWorkspace::Repository(
                        HostedRepositoryWorkspace::Legacy {
                            name: "acme/broken".into(),
                            branch: "main".into(),
                        },
                    ),
                },
            },
        ],
        profiles,
        executions: BTreeMap::new(),
        errors,
    };

    let payload = project_hosted_factories(&snapshot);
    let managed = payload
        .factories
        .iter()
        .find(|f| f.name == MANAGED_TOWN_NAME)
        .unwrap();
    assert_eq!(managed.graph_profiles.len(), 1);
    assert_eq!(managed.graph_profiles[0].name, "Wrapped Factory");
    assert!(
        managed.graph_profiles[0]
            .nodes
            .iter()
            .any(|n| n.name.ends_with("worker"))
    );

    let broken = payload
        .factories
        .iter()
        .find(|f| f.name == "acme/broken")
        .unwrap();
    assert!(
        broken
            .error
            .as_deref()
            .is_some_and(|msg| msg.contains("Broken Factory") && msg.contains("503")),
        "expected read failure surfaced as error, got {:?}",
        broken.error
    );
}

#[test]
fn retains_earlier_observations_across_refreshes_at_snapshot_time() {
    let mut profiles = BTreeMap::new();
    profiles.insert(("org".into(), "demo-fix".into()), leaf_profile("demo-fix"));

    let make_snapshot = |status: serde_json::Value, duration_ms: Option<i64>| {
        let mut executions = BTreeMap::new();
        executions.insert(
            "fac-1".into(),
            vec![HostedFactoryExecution {
                run_id: "run-step".into(),
                start_kind: Some("manual".into()),
                trigger_name: None,
                resource_url: None,
                submitted_at: "2026-12-15T18:00:00Z".into(),
                duration_ms,
                status,
            }],
        );
        HostedFactoriesSnapshot {
            factories: vec![HostedFactoryRecord {
                id: "fac-1".into(),
                scope: "org".into(),
                name: "Auto Fix Factory".into(),
                configuration: HostedFactoryConfiguration {
                    profile: HostedFactoryProfileRef {
                        scope: RunProfileScope::Org,
                        name: "demo-fix".into(),
                    },
                    workspace: HostedFactoryWorkspace::Managed,
                },
            }],
            profiles: profiles.clone(),
            executions,
            errors: BTreeMap::new(),
        }
    };

    let parse = |raw: &str| OffsetDateTime::parse(raw, &Rfc3339).unwrap();
    let t_submit = timestamp_ms(parse("2026-12-15T18:00:00Z"));
    let t1 = parse("2026-12-15T18:00:30Z");
    let t2 = parse("2026-12-15T18:01:30Z");
    let t3 = parse("2026-12-15T18:02:00Z");
    let t4 = parse("2026-12-15T18:03:00Z");

    let mut history = ObservationLog::default();

    let snap1 = make_snapshot(
        json!({
            "phase": "running",
            "activeExecutions": [{ "node": "worker", "execution": { "id": "exec-1" } }]
        }),
        None,
    );
    let payload1 = project_hosted_factories_at(&snap1, t1, &mut history);
    let obs1 = payload1.runs[0]["runDetails"]["observations"]
        .as_array()
        .unwrap();
    assert_eq!(obs1.len(), 1);
    assert_eq!(obs1[0]["at"], timestamp_ms(t1));
    assert_ne!(obs1[0]["at"], t_submit);
    assert_eq!(obs1[0]["active"][0]["node"], "worker");

    // A transient execution read failure must NOT erase previously observed steps.
    let mut failed_errors = BTreeMap::new();
    failed_errors.insert("fac-1".into(), vec!["executions unavailable: 503".into()]);
    let failed_snap = HostedFactoriesSnapshot {
        factories: snap1.factories.clone(),
        profiles: profiles.clone(),
        executions: BTreeMap::new(),
        errors: failed_errors,
    };
    let _ = project_hosted_factories_at(&failed_snap, parse("2026-12-15T18:01:00Z"), &mut history);

    let snap2 = make_snapshot(
        json!({
            "phase": "running",
            "activeExecutions": [{ "node": "review", "execution": { "id": "exec-2" } }]
        }),
        None,
    );
    let payload2 = project_hosted_factories_at(&snap2, t2, &mut history);
    let obs2 = payload2.runs[0]["runDetails"]["observations"]
        .as_array()
        .unwrap();
    assert_eq!(obs2.len(), 2);
    assert_eq!(obs2[0]["at"], timestamp_ms(t1));
    assert_eq!(obs2[0]["active"][0]["node"], "worker");
    assert_eq!(obs2[1]["at"], timestamp_ms(t2));
    assert_eq!(obs2[1]["active"][0]["node"], "review");

    // Unchanged state on a later poll must not duplicate the review observation.
    let payload3 = project_hosted_factories_at(&snap2, t3, &mut history);
    let obs3 = payload3.runs[0]["runDetails"]["observations"]
        .as_array()
        .unwrap();
    assert_eq!(obs3.len(), 2);

    // Finishing retains worker + review and appends finished at ended_ms.
    let snap4 = make_snapshot(
        json!({
            "phase": "finished",
            "terminalResult": { "status": "succeeded", "reason": "done" }
        }),
        Some(150_000),
    );
    let payload4 = project_hosted_factories_at(&snap4, t4, &mut history);
    let obs4 = payload4.runs[0]["runDetails"]["observations"]
        .as_array()
        .unwrap();
    assert_eq!(obs4.len(), 3);
    assert_eq!(obs4[0]["active"][0]["node"], "worker");
    assert_eq!(obs4[1]["active"][0]["node"], "review");
    assert_eq!(obs4[2]["phase"], "finished");
    assert_eq!(obs4[2]["at"], t_submit + 150_000);
    assert!(obs4[2]["active"].as_array().unwrap().is_empty());

    // After a factory disappears for MAX_ABSENT_FACTORY_POLLS consecutive polls, its bucket is evicted.
    let empty_snap = HostedFactoriesSnapshot::default();
    for _ in 0..8 {
        let _ = project_hosted_factories_at(&empty_snap, t4, &mut history);
    }
    assert!(history.by_factory.is_empty());
}
