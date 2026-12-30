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
        succeeded_scopes: ["org".into(), "user".into()].into(),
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
        repo.web_url.as_deref(),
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
        1
    );
    assert_eq!(
        payload.runs[1]["runDetails"]["observations"][0]["phase"],
        "finished"
    );
    assert_eq!(payload.runs[1]["runDetails"]["complete"], false);
    assert!(payload.runs[1]["runDetails"]["graphId"].is_null());
    assert_eq!(
        payload.runs[1]["runDetails"]["delivery"]["url"],
        "https://github.com/acme/demo/pull/42"
    );
    let mut unknown_end = snapshot;
    for executions in unknown_end.executions.values_mut() {
        for execution in executions {
            execution.duration_ms = None;
        }
    }
    let payload = project_hosted_factories(&unknown_end);
    let run = payload
        .runs
        .iter()
        .find(|run| run["runId"] == "run-done")
        .unwrap();
    assert!(run["endedMs"].is_null());
    assert!(run["ended"].is_null());
    assert!(run["runDetails"]["endedAt"].is_null());
    assert_eq!(run["runDetails"]["complete"], false);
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
        succeeded_scopes: ["org".into(), "user".into()].into(),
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
            succeeded_scopes: ["org".into(), "user".into()].into(),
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
        succeeded_scopes: ["org".into(), "user".into()].into(),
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
    let empty_snap = HostedFactoriesSnapshot {
        succeeded_scopes: ["org".into(), "user".into()].into(),
        ..Default::default()
    };
    for _ in 0..8 {
        let _ = project_hosted_factories_at(&empty_snap, t4, &mut history);
    }
    assert!(history.by_factory.is_empty());
}

fn observation_snapshot(scope: &str, count: usize) -> HostedFactoriesSnapshot {
    let factories: Vec<_> = (0..count)
        .map(|index| HostedFactoryRecord {
            id: format!("{scope}-{index:03}"),
            scope: scope.into(),
            name: format!("Factory {index}"),
            configuration: HostedFactoryConfiguration {
                profile: HostedFactoryProfileRef {
                    scope: RunProfileScope::Org,
                    name: "demo-fix".into(),
                },
                workspace: HostedFactoryWorkspace::Managed,
            },
        })
        .collect();
    let executions = factories
        .iter()
        .map(|factory| {
            (
                factory.id.clone(),
                vec![HostedFactoryExecution {
                    run_id: format!("run-{}", factory.id),
                    start_kind: None,
                    trigger_name: None,
                    resource_url: None,
                    submitted_at: "2026-12-15T18:00:00Z".into(),
                    duration_ms: None,
                    status: json!({
                        "phase": "running",
                        "activeExecutions": [{ "node": "worker" }]
                    }),
                }],
            )
        })
        .collect();
    HostedFactoriesSnapshot {
        factories,
        executions,
        succeeded_scopes: [scope.into()].into(),
        ..Default::default()
    }
}

#[test]
fn world_present_factories_above_tracking_limit_retain_observations() {
    let count = super::MAX_TRACKED_FACTORIES + 1;
    let mut snapshot = observation_snapshot("org", count);
    let mut history = ObservationLog::default();
    let first_at = OffsetDateTime::parse("2026-12-15T18:00:30Z", &Rfc3339).unwrap();
    project_hosted_factories_at(&snapshot, first_at, &mut history);
    assert_eq!(history.by_factory.len(), count);

    // A listed factory is protected even when its execution read fails.
    snapshot.executions.remove("org-000");
    for executions in snapshot.executions.values_mut() {
        executions[0].status["activeExecutions"][0]["node"] = json!("review");
    }
    let payload = project_hosted_factories_at(
        &snapshot,
        first_at + time::Duration::seconds(30),
        &mut history,
    );
    assert_eq!(history.by_factory.len(), count);
    assert_eq!(history.by_factory["org-000"].runs["run-org-000"].len(), 1);
    for run in &payload.runs {
        let observations = run["runDetails"]["observations"].as_array().unwrap();
        assert_eq!(observations.len(), 2);
        assert_eq!(observations[0]["at"], timestamp_ms(first_at));
        assert_eq!(observations[0]["active"][0]["node"], "worker");
        assert_eq!(observations[1]["active"][0]["node"], "review");
    }
}

#[test]
fn world_failed_scope_listings_preserve_history_until_confirmed_absent() {
    for (failed_scope, succeeded_scope) in [("org", "user"), ("user", "org")] {
        let mut snapshot = observation_snapshot(failed_scope, 1);
        let healthy = observation_snapshot(succeeded_scope, 1);
        snapshot.factories.extend(healthy.factories);
        snapshot.executions.extend(healthy.executions);
        snapshot.succeeded_scopes.extend(healthy.succeeded_scopes);
        let mut history = ObservationLog::default();
        let first_at = OffsetDateTime::parse("2026-12-15T18:00:30Z", &Rfc3339).unwrap();
        project_hosted_factories_at(&snapshot, first_at, &mut history);

        let partial = HostedFactoriesSnapshot {
            succeeded_scopes: [succeeded_scope.into()].into(),
            ..Default::default()
        };
        let failed_id = format!("{failed_scope}-000");
        let deleted_id = format!("{succeeded_scope}-000");
        for poll in 1..=super::MAX_ABSENT_FACTORY_POLLS + 4 {
            project_hosted_factories_at(&partial, first_at, &mut history);
            assert!(history.by_factory.contains_key(&failed_id));
            assert_eq!(
                history.by_factory.contains_key(&deleted_id),
                poll < super::MAX_ABSENT_FACTORY_POLLS
            );
        }

        // Failed listings must not count toward the grace period after listing recovers.
        let empty = HostedFactoriesSnapshot {
            succeeded_scopes: ["org".into(), "user".into()].into(),
            ..Default::default()
        };
        for _ in 1..super::MAX_ABSENT_FACTORY_POLLS {
            project_hosted_factories_at(&empty, first_at, &mut history);
            assert!(history.by_factory.contains_key(&failed_id));
        }

        let mut recovered = observation_snapshot(failed_scope, 1);
        for executions in recovered.executions.values_mut() {
            executions[0].status["activeExecutions"][0]["node"] = json!("review");
        }
        let payload = project_hosted_factories_at(
            &recovered,
            first_at + time::Duration::minutes(5),
            &mut history,
        );
        let observations = payload.runs[0]["runDetails"]["observations"]
            .as_array()
            .unwrap();
        assert_eq!(observations.len(), 2);
        assert_eq!(observations[0]["at"], timestamp_ms(first_at));
        assert_eq!(observations[0]["active"][0]["node"], "worker");
        assert_eq!(observations[1]["active"][0]["node"], "review");

        for _ in 0..super::MAX_ABSENT_FACTORY_POLLS {
            project_hosted_factories_at(&empty, first_at, &mut history);
        }
        assert!(history.by_factory.is_empty());
    }
}

#[test]
fn world_tracking_limit_only_evicts_confirmed_absent_factories() {
    let count = super::MAX_TRACKED_FACTORIES;
    let mut snapshot = observation_snapshot("org", count);
    let users = observation_snapshot("user", 2);
    snapshot.factories.extend(users.factories);
    snapshot.executions.extend(users.executions);
    snapshot.succeeded_scopes.extend(users.succeeded_scopes);
    let mut history = ObservationLog::default();
    let at = OffsetDateTime::parse("2026-12-15T18:00:30Z", &Rfc3339).unwrap();
    project_hosted_factories_at(&snapshot, at, &mut history);
    assert_eq!(history.by_factory.len(), count + 2);

    // Org listing failed, one user factory was deleted, and the present factory's
    // execution read failed. Only the deleted factory is eligible for size eviction.
    let mut partial = observation_snapshot("user", 1);
    partial.executions.clear();
    for _ in 0..super::MAX_ABSENT_FACTORY_POLLS + 4 {
        project_hosted_factories_at(&partial, at, &mut history);
        assert_eq!(history.by_factory.len(), count + 1);
        assert!(!history.by_factory.contains_key("user-001"));
        assert_eq!(history.by_factory["user-000"].runs["run-user-000"].len(), 1);
        for index in 0..count {
            let id = format!("org-{index:03}");
            let observations = &history.by_factory[&id].runs[&format!("run-{id}")];
            assert_eq!(observations.len(), 1);
            assert_eq!(observations[0].at, timestamp_ms(at));
        }
    }
}

#[test]
fn world_hosted_repository_links_preserve_non_github_forges() {
    for (provider, base_url, name, expected) in [
        (
            "source.gitlab",
            "https://gitlab.example/",
            "Group/Subgroup/Repo",
            "https://gitlab.example/Group/Subgroup/Repo",
        ),
        (
            "source.custom",
            "https://forge.example",
            "Group/Subgroup/Repo",
            "https://forge.example/Group/Subgroup/Repo",
        ),
        (
            "source.azure-devops",
            "https://dev.azure.com/acme",
            "Project/Repo",
            "https://dev.azure.com/acme/Project/_git/Repo",
        ),
        (
            "source.azure-devops",
            "https://dev.azure.com/acme/",
            "My Project/Repo #1",
            "https://dev.azure.com/acme/My%20Project/_git/Repo%20%231",
        ),
        (
            "source.azure-devops",
            "https://azure.example:8443/tfs/DefaultCollection/",
            "My Project/Repo",
            "https://azure.example:8443/tfs/DefaultCollection/My%20Project/_git/Repo",
        ),
        (
            "source.custom",
            "https://dev.azure.com/acme",
            "Project/Repo",
            "https://dev.azure.com/acme/Project/Repo",
        ),
    ] {
        let workspace = HostedFactoryWorkspace::Repository(HostedRepositoryWorkspace::Scoped {
            selection: HostedRepositorySelection {
                repository: HostedRepositoryRef {
                    provider: provider.into(),
                    base_url: base_url.into(),
                    name: name.into(),
                },
            },
            branch: "main".into(),
        });
        let town = super::town_for_workspace(&workspace);
        assert_eq!(
            town.web_url.as_deref(),
            Some(expected),
            "{provider} {base_url}"
        );
        assert_eq!(town.name, name);
        assert_eq!(town.base_branch.as_deref(), Some("main"));
    }
}

// The shared World replay gate runs world_ binary tests on Linux, macOS and Windows.
#[test]
fn world_hosted_repository_identity_groups_and_routes_activity() {
    use zeroshot_world_cli::zeroshot_world_core::{
        feeds::{FactoryFeedSet, FactoryFeedSource},
        world::{WorldConfig, snapshot_once},
    };
    for (left, right, separate) in [
        (
            ("https://one.example", "org/api"),
            ("https://two.example", "org/api"),
            true,
        ),
        (
            ("https://forge.example", "org/api"),
            ("https://forge.example:443", "org/api.git"),
            false,
        ),
        (
            ("https://forge.example:8443", "org/api"),
            ("https://forge.example:9443", "org/api"),
            true,
        ),
        (
            ("https://forge.example", "org/api"),
            ("https://forge.example", "fork/api"),
            true,
        ),
    ] {
        for sources in [[left, right], [right, left]] {
            let mut snapshot = HostedFactoriesSnapshot {
                factories: Vec::new(),
                profiles: BTreeMap::from([(
                    ("org".into(), "identity".into()),
                    leaf_profile("identity"),
                )]),
                executions: BTreeMap::new(),
                errors: BTreeMap::new(),
                succeeded_scopes: ["org".into()].into(),
            };
            for (n, (base, name)) in sources.into_iter().enumerate() {
                let id = format!("factory-{n}");
                snapshot.factories.push(HostedFactoryRecord {
                    id: id.clone(),
                    scope: "org".into(),
                    name: id.clone(),
                    configuration: HostedFactoryConfiguration {
                        profile: HostedFactoryProfileRef {
                            scope: RunProfileScope::Org,
                            name: "identity".into(),
                        },
                        workspace: HostedFactoryWorkspace::Repository(
                            HostedRepositoryWorkspace::Scoped {
                                selection: HostedRepositorySelection {
                                    repository: HostedRepositoryRef {
                                        provider: "source.custom".into(),
                                        base_url: base.into(),
                                        name: name.into(),
                                    },
                                },
                                branch: "main".into(),
                            },
                        ),
                    },
                });
                snapshot.executions.insert(
                    id.clone(),
                    vec![HostedFactoryExecution {
                        run_id: format!("run-{n}"),
                        start_kind: None,
                        trigger_name: None,
                        resource_url: None,
                        submitted_at: "2026-12-15T18:00:00Z".into(),
                        duration_ms: None,
                        status: json!({"phase":"running"}),
                    }],
                );
                snapshot.errors.insert(id, vec![format!("warning-{n}")]);
            }
            let payload = project_hosted_factories(&snapshot);
            assert_eq!(
                payload.factories.len(),
                if separate { 2 } else { 1 },
                "{sources:?}"
            );
            for (n, (base, name)) in sources.into_iter().enumerate() {
                let repo_id = zeroshot_world_cli::zeroshot_world_core::repo::git_tools::remote_id(
                    &format!("{base}/{name}"),
                )
                .unwrap();
                let town = payload
                    .factories
                    .iter()
                    .find(|town| town.repo_id.as_deref() == Some(&repo_id))
                    .unwrap();
                let run_id = format!("run-{n}");
                let run = payload
                    .runs
                    .iter()
                    .find(|run| run["runId"] == run_id)
                    .unwrap();
                assert_eq!(run["repoId"], repo_id);
                assert_eq!(run["attachedTo"], town.name);
                assert_eq!(town.graph_profiles.len(), if separate { 1 } else { 2 });
                assert!(
                    town.graph_profiles
                        .iter()
                        .any(|graph| graph.factory_id.as_deref() == Some(&format!("factory-{n}")))
                );
                assert!(town.run_timeline.iter().any(|run| run.id == run_id));
                let warnings = town.extra["warnings"].as_array().unwrap();
                assert_eq!(warnings.len(), if separate { 1 } else { 2 });
                assert!(
                    warnings
                        .iter()
                        .any(|warning| warning.as_str().unwrap().contains(&format!("warning-{n}")))
                );
            }
            if separate {
                assert_ne!(payload.factories[0].name, payload.factories[1].name);
            }
            let dir = tempfile::tempdir().unwrap();
            let feed = dir.path().join("hosted.json");
            std::fs::write(&feed, serde_json::to_vec(&payload).unwrap()).unwrap();
            let config =
                WorldConfig::new(dir.path()).factory_feeds(FactoryFeedSet::from_sources(vec![
                    FactoryFeedSource::File(feed),
                ]));
            let status = snapshot_once(&config, Some(vec![]));
            assert_eq!(
                status["factories"].as_array().unwrap().len(),
                payload.factories.len()
            );
            for field in ["expeditions", "expeditionTimeline"] {
                assert_eq!(status[field].as_array().unwrap().len(), 2, "{status}");
                for run in status[field].as_array().unwrap() {
                    let town = status["factories"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|town| town["repoId"] == run["repoId"])
                        .unwrap();
                    assert_eq!(run["attachedTo"], town["factory"]);
                    assert!(town["repoRoot"].is_null());
                    let factory = &run["runDetails"]["factoryId"];
                    assert!(
                        town["graphProfiles"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|graph| graph["factoryId"] == *factory)
                    );
                }
            }
        }
    }
}

#[test]
fn world_configuration_and_snapshot_versions_are_portable() {
    use zeroshot_world_cli::zeroshot_world_core::world::{
        WorldConfig, WorldSnapshot, WorldStore, snapshot_once,
    };
    let dir = tempfile::tempdir().unwrap();
    for label in ["explicit-first", "explicit-second"] {
        let config_dir = dir.path().join(label);
        std::fs::create_dir_all(config_dir.join("harnesses")).unwrap();
        std::fs::write(
            config_dir.join("harnesses/claude.toml"),
            format!("id = \"claude\"\nlabel = \"{label}\"\n"),
        )
        .unwrap();
        let config = WorldConfig::new(config_dir);
        let initial = serde_json::from_slice(&WorldStore::new(config.clone()).get()).unwrap();
        for data in [initial, snapshot_once(&config, Some(vec![]))] {
            assert!(
                data["harnesses"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|h| { h["id"] == "claude" && h["label"] == label })
            );
        }
    }
    let config = WorldConfig::new(dir.path()).focus(Some(0));
    assert!(config.factory_feeds.is_empty());
    assert!(!config.include_agents);
    let store = WorldStore::new(config);
    let mut initial: serde_json::Value = serde_json::from_slice(&store.get()).unwrap();
    assert_eq!(initial["schemaVersion"], 1);
    assert_eq!(initial["defaultFocus"], 0);
    assert!(WorldSnapshot::from_value(initial.clone()).is_ok());
    initial.as_object_mut().unwrap().remove("schemaVersion");
    assert!(WorldSnapshot::from_value(initial.clone()).is_err());
    initial["schemaVersion"] = json!(2);
    assert!(WorldSnapshot::from_value(initial).is_err());
}

#[test]
fn world_repository_web_urls_are_portable() {
    use zeroshot_world_cli::zeroshot_world_core::repo::git_tools;
    let dir = tempfile::tempdir().unwrap();
    let git = dir.path().join(".git");
    std::fs::create_dir(&git).unwrap();
    for (remote, expected) in [
        (
            "git@gitlab.com:Group/Subgroup/Repo.git",
            Some("https://gitlab.com/Group/Subgroup/Repo"),
        ),
        (
            "ssh://git@bitbucket.org/Team/Repo.git",
            Some("https://bitbucket.org/Team/Repo"),
        ),
        (
            "git@codeberg.org:Team/Repo.git",
            Some("https://codeberg.org/Team/Repo"),
        ),
        (
            "git@ssh.dev.azure.com:v3/acme/Project/Repo",
            Some("https://dev.azure.com/acme/Project/_git/Repo"),
        ),
        (
            "git@SSH.DEV.AZURE.COM:v3/acme/Project/Repo",
            Some("https://dev.azure.com/acme/Project/_git/Repo"),
        ),
        (
            "ssh://git@ssh.dev.azure.com:22/v3/acme/My%20Project/Repo%20Name.git?token=secret#fragment",
            Some("https://dev.azure.com/acme/My%20Project/_git/Repo%20Name"),
        ),
        (
            "git@vs-ssh.visualstudio.com:v3/acme/Project/Repo",
            Some("https://dev.azure.com/acme/Project/_git/Repo"),
        ),
        (
            "ssh://git@Vs-SsH.ViSuAlStUdIo.CoM/v3/acme/Project/Repo",
            Some("https://dev.azure.com/acme/Project/_git/Repo"),
        ),
        (
            "ssh://git@forge.example/v3/acme/Project/Repo",
            Some("https://forge.example/v3/acme/Project/Repo"),
        ),
        ("git@ssh.dev.azure.com:acme/Project/Repo", None),
        ("git@ssh.dev.azure.com:v3/acme/Project/Repo/extra", None),
        ("git@ssh.dev.azure.com:v3/acme//Repo", None),
        (
            "https://user:secret@forge.example/Team/Repo.git?token=secret",
            Some("https://forge.example/Team/Repo"),
        ),
    ] {
        std::fs::write(
            git.join("config"),
            format!("[remote \"origin\"]\nurl = {remote}\n"),
        )
        .unwrap();
        assert_eq!(
            git_tools::web_url(dir.path().to_str().unwrap()).as_deref(),
            expected,
            "{remote}"
        );
    }
}

#[test]
fn world_native_recorded_reads_do_not_launch_a_nested_cli() {
    use std::{path::PathBuf, sync::Arc};
    use zeroshot_engine::{
        native_v2_admission::NativeV2Admission,
        native_v2_cli::local::LocalCliBackend,
        v2_run_ledger::{CreateRun, RunEvent, RunLedger, sqlite::SqliteRunLedger},
    };
    use zeroshot_world_cli::zeroshot_world_core::{
        feeds::{RunFeed, RunFeedSet},
        world::{WorldConfig, snapshot_once},
    };
    let marker = "ZEROSHOT_WORLD_NATIVE_FIXTURE";
    if std::env::var_os(marker).is_none() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let module = module_path!().split_once("::").unwrap().1;
        let spy = root.join(if cfg!(windows) { "spy.cmd" } else { "spy" });
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("{module}::world_native_recorded_reads_do_not_launch_a_nested_cli"),
                "--nocapture",
            ])
            .env(marker, &root)
            .env("ZEROSHOT_BIN", &spy)
            .env_remove("ZEROSHOT_EXECUTION_REF")
            .env_remove("ZEROSHOT_STEERING_CAPABILITY")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(spy.is_file(), "the child test did not run");
        assert!(
            !root.join("processes").exists(),
            "integrated reads launched the process spy"
        );
        return;
    }
    let root = PathBuf::from(std::env::var_os(marker).unwrap());
    let spy = PathBuf::from(std::env::var_os("ZEROSHOT_BIN").unwrap());
    #[cfg(unix)]
    openengine_cluster_testkit::fixture::write_executable(
        &spy,
        format!(
            "#!/bin/sh\nprintf called >> '{}'\nexit 97\n",
            root.join("processes").display()
        )
        .as_bytes(),
        0o700,
    )
    .unwrap();
    #[cfg(windows)]
    std::fs::write(
        &spy,
        format!(
            "@echo off\r\necho called>>\"{}\"\r\nexit /b 97\r\n",
            root.join("processes").display()
        ),
    )
    .unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let id = openengine_cluster_protocol::RunId::new(uuid::Uuid::now_v7().to_string());
    let storage = root.join("state/runs").join(id.as_str());
    std::fs::create_dir_all(&storage).unwrap();
    let ledger_path = storage.join("runs.sqlite3");
    runtime.block_on(async {
        let profile = leaf_profile("recorded");
        let mut graph = serde_json::to_value(profile.graph).unwrap();
        graph["root"]["children"].as_array_mut().unwrap().push(json!({"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}));
        let mut runtime = serde_json::to_value(profile.runtime).unwrap();
        runtime["size"] = json!("host");
        runtime["activeMemory"] = json!({"repository":false,"graph":false});
        runtime["globalAgents"] = json!({"postmortem":{"enabled":false}});
        let submission = serde_json::from_value(json!({"title":"Recorded fixture","graph":graph,"runtime":runtime,
            "initialInput":{"task":"synthetic"},"submissionKey":"recorded-world"})).unwrap();
        let admitted = NativeV2Admission.admit(submission).await.unwrap();
        let ledger = SqliteRunLedger::open(&ledger_path).unwrap();
        ledger.create_or_get(CreateRun {run_id:id.clone(),submission_key:openengine_cluster_protocol::IdempotencyKey::new("recorded-world").unwrap(),
            submission_digest:openengine_cluster_protocol::Sha256Digest::new("a".repeat(64)).unwrap(),admitted}).await.unwrap();
        let reference = json!({"runId":id,"node":"worker","nodeInstance":1,"execution":1});
        let mut events = vec![RunEvent::RunStarted,
            serde_json::from_value(json!({"kind":"node_started","reference":reference,"occurrence":{"node":"worker","mapIndices":[]},"attempt":1,"input":{}})).unwrap()];
        events.extend((0..125).map(|i| RunEvent::SafeLog {execution:Some(zeroshot_engine::native_v2_contract::ExecutionId::new(1).unwrap()),
            timestamp:openengine_cluster_protocol::UnixTimestampMillis::MIN,stream:zeroshot_engine::v2_run_ledger::SafeLogStream::Output,
            line:zeroshot_engine::v2_run_ledger::SafeLogLine::new(format!("line {i}")).unwrap(),diagnostic:None}));
        events.push(serde_json::from_value(json!({"kind":"node_completed","completion":{"reference":reference,"outcome":{"status":"verified","output":{},"artifacts":[]}}})).unwrap());
        events.push(serde_json::from_value(json!({"kind":"terminal","result":{"status":"failed","reason":"after_delivery"}})).unwrap());
        ledger.append(&id, events).await.unwrap();
    });
    let before = std::fs::read(&ledger_path).unwrap();
    let feed = super::NativeRunFeed::new(
        LocalCliBackend::new(root.join("state"), spy, root.clone(), "git".into()),
        runtime.handle().clone(),
    );
    let listed = feed.list().runs.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["runId"], id.as_str());
    let report = feed.status(id.as_str()).unwrap();
    assert_eq!(report["status"]["terminalResult"]["status"], "failed");
    assert_eq!(feed.definition(id.as_str()).unwrap()["runId"], id.as_str());
    assert!(
        !feed.history(id.as_str(), None).unwrap()["events"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let logs = feed
        .logs(id.as_str(), report["atCursor"].as_str().unwrap())
        .unwrap();
    assert_eq!(logs.len(), 60);
    assert_eq!(logs.last().unwrap()["record"]["message"], "line 124");
    assert_eq!(
        feed.logs(id.as_str(), report["atCursor"].as_str().unwrap())
            .unwrap(),
        logs
    );
    let config = WorldConfig::new(root.join("config"))
        .run_feeds(RunFeedSet::new(vec![Arc::new(feed)]))
        .unlisted(true);
    let data = snapshot_once(&config, None);
    assert_eq!(data["expeditionTimeline"][0]["run"], id.as_str());
    assert_eq!(
        data["expeditionTimeline"][0]["runDetails"]["executions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        data["expeditionTimeline"][0]["runDetails"]["complete"],
        true
    );
    assert_eq!(
        std::fs::read(&ledger_path).unwrap(),
        before,
        "reads changed the recorded ledger"
    );
    assert!(!root.join("processes").exists());
}

#[test]
fn world_distinct_observations_keep_their_recorded_timestamps() {
    use super::{append_observation, schema::RunObservation};
    let mut observations = Vec::new();
    for (at, phase) in [(100, "running"), (100, "suspended"), (90, "finished")] {
        append_observation(
            &mut observations,
            RunObservation {
                at,
                phase: phase.into(),
                ..Default::default()
            },
        );
    }
    assert_eq!(
        observations
            .iter()
            .map(|row| (row.at, row.phase.as_str()))
            .collect::<Vec<_>>(),
        [(90, "finished"), (100, "running"), (100, "suspended")]
    );
}
