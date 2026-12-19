use serde_json::{Value, json};
use zeroshot_world_core::{
    feeds::{FactoryFeedSet, FactoryFeedSource},
    world::{WorldConfig, WorldSnapshot, schema::*, snapshot_once},
};

#[path = "workspace_alias_history_tests.rs"]
mod alias_history;

#[path = "workspace_delivery_tests.rs"]
mod delivery;

#[path = "workspace_activity_tests.rs"]
mod activity;

fn fixture() -> WorkspaceState {
    serde_json::from_str(include_str!("../fixtures/workspace-state.json")).unwrap()
}

fn id(source: &str, id: &str) -> EntityId {
    EntityId {
        source: source.into(),
        id: id.into(),
        ..Default::default()
    }
}

fn snapshot(views: &[WorkspaceState]) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("feed.json");
    std::fs::write(&path, json!({"version":1,"workspaces":views}).to_string()).unwrap();
    let config = WorldConfig::new(dir.path()).factory_feeds(FactoryFeedSet::from_sources(vec![
        FactoryFeedSource::File(path),
    ]));
    snapshot_once(&config, Some(vec![]))
}

#[test]
fn history_retains_conflicting_run_observations_in_every_order() {
    let mut previous = fixture();
    let mut conflict = previous.runs[0].clone();
    conflict.repository = Some(id("native", "repo-1"));
    previous.runs.push(conflict);
    for reverse in [false, true] {
        let mut previous = previous.clone();
        if reverse {
            previous.runs.reverse();
        }
        for unchanged in [false, true] {
            let mut current = previous.clone();
            if !unchanged {
                current.runs.clear();
            }
            current.retain_history(&previous);
            assert!(
                current
                    .resolve(EntityKind::Run, &id("native", "same-run"))
                    .is_none()
            );
            assert_eq!(
                current
                    .runs
                    .iter()
                    .filter(|r| r.id == id("native", "same-run"))
                    .count(),
                2
            );
            assert!(
                !current
                    .links()
                    .iter()
                    .any(|l| l.kind == "runRepository" && l.from.id == "same-run")
            );
            assert!(
                current
                    .links()
                    .iter()
                    .any(|l| l.kind == "runRepository" && l.from.id == "adhoc")
            );
        }
    }
}

#[test]
fn history_retains_conflicting_graph_and_execution_observations() {
    let mut previous = fixture();
    let mut graph = previous.graphs[0].clone();
    graph.nodes[0].name = "conflicting-definition".into();
    previous.graphs.push(graph);
    let mut execution = previous.executions[0].clone();
    execution.run = id("native", "adhoc");
    previous.executions.push(execution);
    for reverse in [false, true] {
        let mut previous = previous.clone();
        if reverse {
            previous.graphs.reverse();
            previous.executions.reverse();
        }
        for unchanged in [false, true] {
            let mut current = previous.clone();
            if !unchanged {
                current.graphs.clear();
                current.executions.clear();
            }
            current.retain_history(&previous);
            assert!(
                current
                    .resolve(EntityKind::Graph, &id("native", "graph-v1"))
                    .is_none()
            );
            assert!(
                current
                    .resolve(EntityKind::Execution, &id("native", "parent"))
                    .is_none()
            );
            assert_eq!(current.graphs.len(), 2);
            assert_eq!(current.executions.len(), 4);
        }
    }
}

#[test]
fn session_rename_updates_metadata_without_changing_admitted_links() {
    let previous = fixture();
    let mut current = previous.clone();
    current.sessions[0].title = Some("Renamed session".into());
    current.sessions[0].managed = Some(true);
    current.sessions[0]
        .extra
        .insert("futureSession".into(), json!({"kept":true}));
    current.retain_history(&previous);
    assert_eq!(current.sessions.len(), previous.sessions.len());
    assert!(
        current
            .resolve(EntityKind::Session, &id("native", "standalone"))
            .is_some()
    );
    let renamed = current
        .sessions
        .iter()
        .find(|s| s.id.id == "standalone")
        .unwrap();
    assert_eq!(renamed.title.as_deref(), Some("Renamed session"));
    assert_eq!(renamed.extra["futureSession"], json!({"kept":true}));
    assert!(current.links().iter().any(|l| l.kind == "sessionRepository"
        && l.from.id == "standalone"
        && l.to.id == "repo-1"));
    assert!(
        !current
            .links()
            .iter()
            .any(|l| l.kind == "sessionRun" && l.from.id == "standalone")
    );
}

#[test]
fn session_refresh_preserves_conflicting_admission_observations() {
    let mut previous = fixture();
    let mut conflict = previous.sessions[0].clone();
    conflict.repository = Some(id("native", "repo-2"));
    previous.sessions.push(conflict);
    let mut current = fixture();
    current.sessions[0].title = Some("Renamed".into());
    current.retain_history(&previous);
    assert!(
        current
            .resolve(EntityKind::Session, &id("native", "standalone"))
            .is_none()
    );
    assert!(
        !current
            .links()
            .iter()
            .any(|l| l.kind == "sessionRepository" && l.from.id == "standalone")
    );
}

#[test]
fn differing_extensions_merge_same_scope_claims_without_duplicate_routing_keys() {
    let mut first = fixture();
    first
        .extra
        .insert("extension".into(), json!({"side":"left"}));
    first
        .scope
        .extra
        .insert("scopeExtension".into(), json!([1]));
    let mut second = fixture();
    second
        .extra
        .insert("extension".into(), json!({"side":"right"}));
    second.extra.insert("secondOnly".into(), json!(true));
    second
        .scope
        .extra
        .insert("scopeExtension".into(), json!([2]));
    second.runs[0].repository = Some(id("native", "repo-1"));
    let forward = snapshot(&[first.clone(), second.clone()]);
    let backward = snapshot(&[second, first]);
    let mut normalized = backward;
    normalized["at"] = forward["at"].clone();
    assert_eq!(forward, normalized);
    let views = forward["workspaces"].as_array().unwrap();
    assert_eq!(views.len(), 1);
    let view = &views[0];
    assert_eq!(view["secondOnly"], true);
    let extensions = view["extensionObservations"].as_array().unwrap();
    assert_eq!(extensions.len(), 2);
    for (side, scope) in [("left", 1), ("right", 2)] {
        assert!(
            extensions
                .iter()
                .any(|e| e["workspace"]["extension"]["side"] == side
                    && e["scope"]["scopeExtension"] == json!([scope]))
        );
    }
    for (field, key) in [("factories", "factory"), ("expeditionTimeline", "run")] {
        let rows = forward[field].as_array().unwrap();
        let keys: std::collections::BTreeSet<_> =
            rows.iter().map(|r| r[key].as_str().unwrap()).collect();
        assert_eq!(keys.len(), rows.len());
    }
    assert_eq!(forward["factories"].as_array().unwrap().len(), 5);
    assert!(
        forward["expeditionTimeline"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["title"] == "Managed")
            .all(|r| r.get("attachedTo").is_none())
    );
    assert_eq!(
        WorldSnapshot::from_value(forward.clone())
            .unwrap()
            .to_value(),
        forward
    );
}

#[test]
fn extension_reconciliation_is_lossless_across_repeated_merges_and_refreshes() {
    let mut first = fixture();
    first.extra.insert("extension".into(), json!(null));
    first.extra.insert("firstOnly".into(), json!([1, 2]));
    let mut second = fixture();
    second.extra.insert("extension".into(), json!({"nested":3}));
    second.scope.extra.insert("scopeOnly".into(), json!(true));
    let mut merged = first.clone();
    assert!(merged.merge(&second));
    assert_eq!(merged.extra["firstOnly"], json!([1, 2]));
    assert_eq!(merged.scope.extra["scopeOnly"], true);
    assert!(!merged.extra.contains_key("extension"));
    let serialized = serde_json::to_value(&merged).unwrap();
    let mut roundtrip: WorkspaceState = serde_json::from_value(serialized.clone()).unwrap();
    for view in [&first, &second, &merged] {
        assert!(roundtrip.merge(view));
        assert_eq!(serde_json::to_value(&roundtrip).unwrap(), serialized);
    }
    let mut refreshed = roundtrip.clone();
    refreshed
        .extra
        .insert("addedLater".into(), json!({"kept":true}));
    refreshed.retain_history(&roundtrip);
    assert_eq!(refreshed.extra["addedLater"], json!({"kept":true}));
    let observations = refreshed.extension_observations.as_ref().unwrap();
    assert!(
        observations
            .iter()
            .any(|e| e.workspace.get("extension") == Some(&json!(null)))
    );
    assert!(
        observations
            .iter()
            .any(|e| e.workspace.get("extension") == Some(&json!({"nested":3})))
    );
    let serialized = serde_json::to_value(&refreshed).unwrap();
    refreshed.merge(&refreshed.clone());
    assert_eq!(serde_json::to_value(refreshed).unwrap(), serialized);
}

#[test]
fn missing_alias_endpoint_still_conflicts_with_an_existing_relationship_claim() {
    let mut view = fixture();
    let mut observation = view.runs[0].clone();
    observation.id = id("other", "alias-run");
    observation.repository = Some(id("native", "missing"));
    view.runs.push(observation);
    view.aliases.push(VerifiedAlias {
        kind: EntityKind::Run,
        alias: id("other", "alias-run"),
        canonical: id("native", "same-run"),
        ..Default::default()
    });
    for reverse in [false, true] {
        let mut view = view.clone();
        if reverse {
            view.runs.reverse();
        }
        assert!(
            !view
                .links()
                .iter()
                .any(|l| l.kind == "runRepository" && l.from.id == "same-run")
        );
        assert!(
            view.links()
                .iter()
                .any(|l| l.kind == "runRepository" && l.from.id == "adhoc")
        );
    }
}

#[test]
fn artifact_ancestry_conflicts_without_an_explicit_run() {
    let mut view = fixture();
    view.artifacts[0].run = None;
    view.sessions[1].run = Some(id("native", "adhoc"));
    view.sessions[1].execution = None;
    let links = view.links();
    assert!(
        !links
            .iter()
            .any(|l| matches!(l.kind, "artifactExecution" | "artifactSession"))
    );
    assert!(links.iter().any(|l| l.kind == "artifactRepository"));
}

#[test]
fn artifact_compares_the_sessions_execution_ancestry_when_session_run_is_absent() {
    let mut view = fixture();
    view.artifacts[0].run = None;
    view.sessions[1].run = None;
    let mut elsewhere = view.executions[1].clone();
    elsewhere.id = id("native", "elsewhere");
    elsewhere.run = id("native", "adhoc");
    elsewhere.parent = None;
    view.sessions[1].execution = Some(elsewhere.id.clone());
    view.executions.push(elsewhere);
    assert!(
        !view
            .links()
            .iter()
            .any(|l| matches!(l.kind, "artifactExecution" | "artifactSession"))
    );
}

#[test]
fn versioned_reads_project_through_fresh_factory_feed_and_snapshot_readers() {
    use zeroshot_world_core::read::{ViewCache, example};
    let (before, deltas, fresh) = example::sequence();
    let mut cache = ViewCache::new(before.position.view.clone());
    cache.checkpoint(before).unwrap();
    for delta in deltas {
        cache.apply(delta).unwrap();
    }
    // Each snapshot() constructs a fresh config and calls snapshot_once. This verifies the
    // one-shot compatibility projection, not live WorldStore refresh/history retention.
    let from_changes = snapshot(&[cache.get().unwrap().state.clone()]);
    let from_full = snapshot(std::slice::from_ref(&fresh.state));
    // Sampling time is transport metadata, not state. Native records and their compatibility
    // projection must both agree through the existing real feed reader.
    for field in [
        "workspaces",
        "factories",
        "expeditions",
        "expeditionTimeline",
        "externalAgents",
        "relations",
    ] {
        assert_eq!(from_changes[field], from_full[field], "{field}");
    }
    let typed = WorldSnapshot::from_value(from_changes.clone()).unwrap();
    assert_eq!(WorldSnapshot::from_value(typed.to_value()).unwrap(), typed);
    let public = typed.into_public().to_value();
    assert!(public.get("workspaces").is_none());
    assert_eq!(public["expeditionTimeline"], json!([]));
    assert_eq!(public["externalAgents"], json!([]));

    // Even a same-scope viewer change needs a fresh downstream projection, with no old store.
    let mut next_view = fresh;
    next_view.position.view.id = "viewer-b".into();
    next_view.position.revision = 0;
    next_view.state = WorkspaceState {
        scope: next_view.state.scope,
        runs: vec![RunRecord {
            id: id("demo", "viewer-b-run"),
            title: Some("Viewer B only".into()),
            ..Default::default()
        }],
        ..Default::default()
    };
    cache.change_view(next_view.position.view.clone());
    assert!(cache.get().is_none());
    cache.checkpoint(next_view.clone()).unwrap();
    let new_projection = snapshot(&[cache.get().unwrap().state.clone()]);
    assert_eq!(
        new_projection["workspaces"][0]["scope"],
        from_full["workspaces"][0]["scope"]
    );
    assert_eq!(
        new_projection["workspaces"][0]["runs"],
        json!(next_view.state.runs)
    );
    for field in ["executions", "sessions", "artifacts", "work"] {
        assert_eq!(new_projection["workspaces"][0][field], json!([]), "{field}");
    }
}
