use super::*;
use crate::world::{compatibility, schema};
use serde_json::{Value, json};

pub(super) fn fixture() -> WorkspaceState {
    serde_json::from_str(include_str!("../../../tests/fixtures/workspace-state.json")).unwrap()
}

pub(super) fn id(source: &str, id: &str) -> EntityId {
    EntityId {
        source: source.into(),
        id: id.into(),
        ..Default::default()
    }
}

pub(super) fn projection(view: &WorkspaceState) -> Value {
    let mut data = json!({"schemaVersion":1});
    compatibility::append(&mut data, std::slice::from_ref(view));
    data
}

pub(super) fn assert_visible_endpoints(view: &WorkspaceState) {
    for link in view.links() {
        assert!(
            view.resolve(link.from_kind, &link.from).is_some(),
            "{}",
            link.kind
        );
        assert!(
            view.resolve(link.to_kind, &link.to).is_some(),
            "{}",
            link.kind
        );
    }
}

#[test]
fn typed_state_roundtrips_external_ids_and_nested_extensions() {
    let mut raw: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/workspace-state.json")).unwrap();
    raw["runs"][0]["id"]["id"] = json!("opaque:/%?#雪");
    raw["runs"][0]["id"]["futureIdentity"] = json!({"value":1});
    raw["graphs"][0]["nodes"][0]["futureNode"] = json!(["preserved"]);
    raw["sessions"][0]["futureSession"] = json!({"nested":true});
    raw["artifacts"][0]["futureArtifact"] = json!("retained");
    let state: WorkspaceState = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(json!(state), raw);
    let snapshot = json!({"schemaVersion":1,"workspaces":[raw],"futureSnapshot":true});
    let snapshot = schema::SnapshotData::from_value(snapshot).unwrap();
    let (_, bytes) = schema::SnapshotData::publish(snapshot.to_value()).unwrap();
    let round = schema::SnapshotData::from_value(serde_json::from_slice(&bytes).unwrap()).unwrap();
    assert_eq!(snapshot, round);
}

#[test]
fn shared_factories_eligibility_and_causality_are_separate() {
    let view = fixture();
    let links = view.links();
    assert_eq!(links.iter().filter(|l| l.kind == "eligible").count(), 3);
    assert_eq!(links.iter().filter(|l| l.kind == "runFactory").count(), 1);
    assert_eq!(
        links.iter().filter(|l| l.kind == "runRepository").count(),
        2
    );
    assert!(
        !links
            .iter()
            .any(|l| l.kind == "runRepository" && l.to.id == "bare")
    );
    assert!(
        !links
            .iter()
            .any(|l| l.kind == "sessionRun" && l.from.id == "standalone")
    );
    assert_eq!(
        links.iter().filter(|l| l.kind == "executionParent").count(),
        2
    );
    assert!(
        links
            .iter()
            .filter(|l| l.kind == "executionParent")
            .all(|l| l.to.id == "parent")
    );
    assert_eq!(
        links.iter().filter(|l| l.kind == "artifactSession").count(),
        1
    );
    assert_eq!(links.iter().filter(|l| l.kind == "workRun").count(), 1);
    assert_eq!(
        links
            .iter()
            .filter(|l| l.kind == "repositoryReference")
            .count(),
        1
    );
    assert_visible_endpoints(&view);
}

#[test]
fn replacement_graphs_keep_admitted_versions_parents_and_deleted_factory_history() {
    let mut previous = fixture();
    previous.runs[0].parent = Some(id("native", "adhoc"));
    let mut next = previous.clone();
    let mut graph = next.graphs[0].clone();
    graph.id = id("native", "graph-v2");
    graph.version = "2".into();
    graph.nodes[0].name = "review".into();
    next.graphs = vec![graph];
    next.runs[0].graph = Some(id("native", "graph-v2"));
    next.runs[0].parent = Some(id("other", "same-run"));
    next.runs[0].repository = Some(id("native", "repo-1"));
    next.runs[0].checkout_root = Some(Some("/changed".into()));
    next.runs[0].revision = Some("changed".into());
    next.runs[0].state = Some("completed".into());
    next.executions[1].parent = Some(id("native", "right"));
    next.executions[1].state = Some("completed".into());
    next.factories.clear();
    next.retain_history(&previous);
    let run = next
        .runs
        .iter()
        .find(|r| r.id == previous.runs[0].id)
        .unwrap();
    assert_eq!(run.graph, previous.runs[0].graph);
    assert_eq!(run.parent, previous.runs[0].parent);
    assert_eq!(run.repository, previous.runs[0].repository);
    assert_eq!(run.checkout_root, previous.runs[0].checkout_root);
    assert_eq!(run.revision, previous.runs[0].revision);
    assert_eq!(next.graphs.len(), 2);
    assert!(next.graphs.contains(&previous.graphs[0]));
    assert!(next.factories.is_empty());
    let links = next.links();
    assert!(!links.iter().any(|l| l.kind == "runFactory"));
    assert!(
        links
            .iter()
            .any(|l| l.kind == "runGraph" && l.to.id == "graph-v1")
    );
    assert!(
        links
            .iter()
            .any(|l| l.kind == "runParent" && l.to.id == "adhoc")
    );
    assert!(
        links
            .iter()
            .any(|l| l.kind == "executionParent" && l.from.id == "left" && l.to.id == "parent")
    );
    assert_eq!(
        projection(&next)["expeditionTimeline"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_visible_endpoints(&next);
}

#[test]
fn overlapping_sources_merge_in_either_order_only_through_verified_aliases() {
    let first = fixture();
    let mut second = first.clone();
    second.scope.sources.reverse();
    second.repositories = vec![RepositoryRecord {
        id: id("other", "mirror"),
        label: "First".into(),
        ..Default::default()
    }];
    second.runs = vec![RunRecord {
        id: id("other", "mirror-run"),
        repository: Some(id("other", "mirror")),
        ..Default::default()
    }];
    second.aliases.push(VerifiedAlias {
        kind: EntityKind::Repository,
        alias: id("other", "mirror"),
        canonical: id("native", "repo-1"),
        ..Default::default()
    });
    let mut forward = Vec::new();
    merge_views(&mut forward, vec![first.clone(), second.clone()]);
    let mut reverse = Vec::new();
    merge_views(&mut reverse, vec![second, first]);
    assert_eq!(forward, reverse);
    assert_eq!(forward.len(), 1);
    assert_eq!(forward[0].runs.len(), 4);
    assert_eq!(
        forward[0]
            .runs
            .iter()
            .filter(|r| r.id.id == "same-run")
            .count(),
        2
    );
    assert_eq!(
        forward[0].resolve(EntityKind::Repository, &id("other", "mirror")),
        Some(&id("native", "repo-1"))
    );
    let projected = projection(&forward[0]);
    assert_eq!(
        projected["factories"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["kind"] == "repo")
            .count(),
        3
    );
    assert_visible_endpoints(&forward[0]);
}

#[test]
fn labels_renames_and_namespaces_never_determine_identity() {
    let mut view = fixture();
    let before = projection(&view);
    view.repositories[0].label = "Renamed".into();
    view.factories[0].label = "Renamed".into();
    let after = projection(&view);
    let keys = |v: &Value| {
        v["factories"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["factory"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(keys(&before), keys(&after));
    view.repositories.push(RepositoryRecord {
        id: id("other", "repo-1"),
        label: "Renamed".into(),
        ..Default::default()
    });
    assert_eq!(
        view.resolve(EntityKind::Repository, &id("other", "repo-1")),
        Some(&id("other", "repo-1"))
    );
    assert_ne!(
        view.resolve(EntityKind::Repository, &id("other", "repo-1")),
        view.resolve(EntityKind::Repository, &id("native", "repo-1"))
    );
    // The same external bytes in a different entity namespace do not join either.
    view.factories.push(FactoryRecord {
        id: id("native", "repo-1"),
        label: "Renamed".into(),
        ..Default::default()
    });
    assert!(
        !view
            .links()
            .iter()
            .any(|l| l.kind == "runFactory" && l.to.id == "repo-1")
    );
    assert_visible_endpoints(&view);
}

#[test]
fn conflicting_aliases_missing_parents_and_foreign_scopes_leave_no_visible_edge() {
    let mut view = fixture();
    for repo in ["repo-1", "repo-2"] {
        view.aliases.push(VerifiedAlias {
            kind: EntityKind::Repository,
            alias: id("other", "ambiguous"),
            canonical: id("native", repo),
            ..Default::default()
        });
    }
    view.runs[0].repository = Some(id("other", "ambiguous"));
    view.runs[0].parent = Some(id("native", "missing"));
    view.executions[1].parent = Some(id("native", "missing"));
    view.sessions[0].run = Some(id("outside", "same-run"));
    let links = view.links();
    assert!(
        view.resolve(EntityKind::Repository, &id("other", "ambiguous"))
            .is_none()
    );
    assert!(
        !links
            .iter()
            .any(|l| l.kind == "runRepository" && l.from.id == "same-run")
    );
    assert!(!links.iter().any(|l| l.kind == "runParent"));
    assert!(
        !links
            .iter()
            .any(|l| l.kind == "executionParent" && l.from.id == "left")
    );
    assert!(
        !links
            .iter()
            .any(|l| l.kind == "sessionRun" && l.from.id == "standalone")
    );
    assert!(
        links
            .iter()
            .any(|l| l.kind == "runRepository" && l.from.id == "adhoc")
    );
    assert_eq!(projection(&view)["factories"].as_array().unwrap().len(), 5);
    assert_visible_endpoints(&view);
    let mut other = fixture();
    other.scope.id = "other-authorization".into();
    let original = view.clone();
    assert!(!view.merge(&other));
    view.retain_history(&other);
    assert_eq!(view, original);
}

#[test]
fn contradictory_execution_and_graph_evidence_stays_unresolved() {
    let mut view = fixture();
    view.executions[0].run = id("native", "adhoc");
    view.sessions[1].execution = Some(id("native", "parent"));
    view.graphs[0].factory = Some(id("native", "second-factory"));
    let links = view.links();
    assert!(!links.iter().any(|l| l.kind == "runGraph"));
    assert!(!links.iter().any(|l| l.kind == "executionParent"));
    assert!(!links.iter().any(|l| l.kind == "sessionExecution"));
    assert!(links.iter().any(|l| l.kind == "runFactory"));
    assert_visible_endpoints(&view);
}

#[test]
fn duplicate_native_claims_and_alias_cycles_preserve_unrelated_records() {
    let mut view = fixture();
    let mut conflicting = view.repositories[0].clone();
    conflicting.repo_root = Some("/conflicting/evidence".into());
    view.repositories.push(conflicting);
    assert!(
        view.resolve(EntityKind::Repository, &id("native", "repo-1"))
            .is_none()
    );
    for (alias, canonical) in [("a", "b"), ("b", "a")] {
        view.aliases.push(VerifiedAlias {
            kind: EntityKind::Run,
            alias: id("other", alias),
            canonical: id("other", canonical),
            ..Default::default()
        });
    }
    assert!(view.resolve(EntityKind::Run, &id("other", "a")).is_none());
    let projected = projection(&view);
    assert_eq!(projected["factories"].as_array().unwrap().len(), 6);
    let run = projected["expeditionTimeline"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["title"] == "Ad hoc")
        .unwrap();
    assert!(run.get("attachedTo").is_none());
    assert_visible_endpoints(&view);
}

#[test]
fn public_exports_remove_native_activity_and_unknown_private_fields() {
    let raw = projection(&fixture());
    let (_, bytes) = schema::SnapshotData::publish_public(raw).unwrap();
    let public: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(public.get("workspaces").is_none());
    assert!(public["expeditionTimeline"].as_array().unwrap().is_empty());
    let text = String::from_utf8(bytes).unwrap();
    for private in [
        "/synthetic",
        "admitted-revision",
        "Managed session",
        "Managed work",
        "future",
    ] {
        assert!(!text.contains(private), "{private}");
    }
}

#[test]
fn snapshot_refresh_keeps_admission_when_the_feed_replaces_its_graph() {
    use crate::{
        feeds,
        world::snapshot::{SnapshotOptions, assemble},
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("native.json");
    let write = |view: &WorkspaceState| {
        std::fs::write(&path, json!({"version":1,"workspaces":[view]}).to_string()).unwrap()
    };
    let feed =
        feeds::FactoryFeedSet::from_sources(vec![feeds::FactoryFeedSource::File(path.clone())]);
    let sample = |previous_workspaces| {
        assemble(
            &[],
            SnapshotOptions {
                config_dir: dir.path().into(),
                unlisted: false,
                include_agents: false,
                focus: None,
                runs: Some(vec![]),
                repositories: std::sync::Arc::new(crate::world::GitRepositories),
                run_feeds: feeds::RunFeedSet::default(),
                factory_feeds: feed.clone(),
                agent_feeds: crate::agents::AgentFeedSet::none(),
                previous_workspaces,
            },
            None,
        )
        .0
    };
    let mut view = fixture();
    write(&view);
    let first = sample(vec![]);
    view.graphs[0].id = id("native", "graph-v2");
    view.graphs[0].version = "2".into();
    view.graphs[0].nodes[0].name = "replacement".into();
    view.runs[0].graph = Some(id("native", "graph-v2"));
    view.runs[0].parent = Some(id("native", "missing-parent"));
    view.factories.clear();
    write(&view);
    let second = sample(read_views(&first));
    let state = &read_views(&second)[0];
    let managed = state
        .runs
        .iter()
        .find(|r| r.title.as_deref() == Some("Managed"))
        .unwrap();
    assert_eq!(managed.graph, Some(id("native", "graph-v1")));
    assert_eq!(managed.parent, None);
    assert_eq!(state.graphs.len(), 2);
    assert!(state.factories.is_empty());
    let managed = second["expeditionTimeline"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["title"] == "Managed")
        .unwrap();
    assert_eq!(managed["runDetails"]["nodes"][0]["name"], "build");
    assert!(managed["runDetails"].get("factoryId").is_none());
    assert_visible_endpoints(state);
}
