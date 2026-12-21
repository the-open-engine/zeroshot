//! Synthetic completed example, also emitted by the snapshot contract generator.
use crate::*;
use std::{collections::BTreeMap, io};

fn id(name: &str) -> EntityId {
    EntityId {
        source: "demo".into(),
        id: name.into(),
        ..Default::default()
    }
}

pub fn sequence() -> (Checkpoint, Vec<Changes>, Checkpoint) {
    let scope = WorkspaceScope {
        id: "authorized".into(),
        sources: vec!["demo".into()],
        ..Default::default()
    };
    let position = ViewPosition {
        view: ViewIdentity {
            id: "opaque-view-a".into(),
            scope: scope.clone(),
        },
        revision: 10,
    };
    let coverage = ReadCoverage {
        git: Coverage::Unsupported,
        history: Coverage::Complete,
        sessions: Coverage::Redacted,
    };
    let capabilities = ReadCapabilities {
        repository_detail: false,
        execution_history: true,
        actions: false,
    };
    let state = WorkspaceState {
        scope,
        repositories: vec![RepositoryRecord {
            id: id("repo"),
            label: "Demo".into(),
            ..Default::default()
        }],
        factories: vec![FactoryRecord {
            id: id("factory"),
            label: "Build".into(),
            ..Default::default()
        }],
        graphs: vec![GraphVersion {
            id: id("graph-1"),
            version: "1".into(),
            factory: Some(id("factory")),
            nodes: vec![RunDetailsNodesItem {
                name: "build".into(),
                kind: "worker".into(),
                ..Default::default()
            }],
            ..Default::default()
        }],
        runs: vec![RunRecord {
            id: id("run-1"),
            graph: Some(id("graph-1")),
            repository: Some(id("repo")),
            state: Some("running".into()),
            ..Default::default()
        }],
        executions: vec![ExecutionRecord {
            id: id("execution-1"),
            run: id("run-1"),
            node: "build".into(),
            ..Default::default()
        }],
        sessions: vec![SessionRecord {
            id: id("session-1"),
            execution: Some(id("execution-1")),
            ..Default::default()
        }],
        artifacts: vec![ArtifactRecord {
            id: id("artifact-1"),
            run: Some(id("run-1")),
            name: Some("Report".into()),
            ..Default::default()
        }],
        work: vec![ManagedWork {
            id: id("work-1"),
            title: "Build demo".into(),
            runs: Some(vec![id("run-1")]),
            ..Default::default()
        }],
        eligibility: vec![FactoryRepositoryLink {
            factory: id("factory"),
            repository: id("repo"),
            ..Default::default()
        }],
        repository_relations: vec![RepositoryLink {
            from: id("repo"),
            to: id("repo"),
            kind: "reference".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let before = Checkpoint {
        position,
        coverage,
        capabilities,
        state,
    };
    let mut before = before;
    before.state.repositories.push(RepositoryRecord {
        id: id("retired-repo"),
        label: "Retired".into(),
        ..Default::default()
    });
    before.state.repository_relations[0].to = id("retired-repo");
    let mut after = before.clone();
    after.position.revision = 12;
    after.state.repositories[0].label = "Renamed demo".into();
    after.state.graphs.push(GraphVersion {
        id: id("graph-2"),
        version: "2".into(),
        nodes: vec![RunDetailsNodesItem {
            name: "test".into(),
            kind: "worker".into(),
            ..Default::default()
        }],
        ..Default::default()
    });
    after.state.runs[0].state = Some("completed".into());
    after.state.runs.push(RunRecord {
        id: id("run-2"),
        graph: Some(id("graph-2")),
        repository: Some(id("repo")),
        parent: Some(id("run-1")),
        ..Default::default()
    });
    after.state.executions.clear();
    after.state.sessions.clear();
    after.state.artifacts.clear();
    after.state.work.clear();
    after.state.eligibility.clear();
    after.state.repository_relations.clear();
    after
        .state
        .repositories
        .retain(|row| row.id.id != "retired-repo");
    let first = Changes {
        position: ViewPosition {
            revision: 11,
            ..before.position.clone()
        },
        base_revision: 10,
        coverage: before.coverage.clone(),
        capabilities: before.capabilities.clone(),
        changes: WorkspaceChanges {
            repositories: Edits {
                upsert: after.state.repositories.clone(),
                remove: vec![],
            },
            graphs: Edits {
                upsert: vec![after.state.graphs[1].clone()],
                remove: vec![],
            },
            runs: Edits {
                upsert: after.state.runs.clone(),
                remove: vec![],
            },
            ..Default::default()
        },
    };
    let second = Changes {
        position: after.position.clone(),
        base_revision: 11,
        coverage: after.coverage.clone(),
        capabilities: after.capabilities.clone(),
        changes: WorkspaceChanges {
            repositories: Edits {
                upsert: vec![],
                remove: vec![id("retired-repo")],
            },
            executions: Edits {
                upsert: vec![],
                remove: vec![id("execution-1")],
            },
            sessions: Edits {
                upsert: vec![],
                remove: vec![id("session-1")],
            },
            artifacts: Edits {
                upsert: vec![],
                remove: vec![id("artifact-1")],
            },
            work: Edits {
                upsert: vec![],
                remove: vec![id("work-1")],
            },
            eligibility: Some(vec![]),
            repository_relations: Some(vec![]),
            ..Default::default()
        },
    };
    (before, vec![first, second], after)
}

pub fn artifacts() -> io::Result<BTreeMap<String, String>> {
    let (before, changes, after) = sequence();
    let mut files = BTreeMap::new();
    let mut reads = vec![("checkpoint", WorldRead::Checkpoint(before))];
    reads.extend(changes.into_iter().enumerate().map(|(i, change)| {
        (
            if i == 0 { "change-1" } else { "change-2" },
            WorldRead::Changes(change),
        )
    }));
    reads.push(("fresh", WorldRead::Checkpoint(after.clone())));
    reads.push((
        "history",
        WorldRead::ExecutionHistory(ExecutionHistory {
            position: after.position.clone(),
            run: id("run-2"),
            coverage: Coverage::Complete,
            executions: vec![],
            next: None,
        }),
    ));
    reads.push((
        "repository",
        WorldRead::Repository(RepositoryDetail {
            position: after.position,
            repository: id("repo"),
            coverage: Coverage::Unsupported,
            files: vec![],
            next: None,
        }),
    ));
    for (name, read) in reads {
        files.insert(
            format!("docs/examples/world-read-v1/{name}.json"),
            format!("{}\n", serde_json::to_string_pretty(&read)?),
        );
    }
    Ok(files)
}
