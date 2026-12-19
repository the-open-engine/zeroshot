use crate::model::*;

fn clean(id: &EntityId) -> EntityId {
    EntityId {
        source: id.source.clone(),
        id: id.id.clone(),
        ..Default::default()
    }
}

/// Allowlisted, path-free projection. The host supplies authorization for every row, including
/// explicit opt-in for sessions. Labels and state strings must already be authorized metadata;
/// this is not a secret detector for arbitrary host-authored labels. Unknown fields never cross.
pub fn project_authorized(
    input: &WorkspaceState,
    scope: WorkspaceScope,
    permitted: impl Fn(EntityKind, &EntityId) -> bool,
) -> WorkspaceState {
    let allowed = |kind, id: &EntityId| scope.sources.contains(&id.source) && permitted(kind, id);
    let reference =
        |kind, id: &Option<EntityId>| id.as_ref().filter(|id| allowed(kind, id)).map(clean);
    let mut state = WorkspaceState {
        scope: WorkspaceScope {
            id: scope.id.clone(),
            sources: scope.sources.clone(),
            ..Default::default()
        },
        ..Default::default()
    };
    for row in &input.repositories {
        if allowed(EntityKind::Repository, &row.id) {
            state.repositories.push(RepositoryRecord {
                id: clean(&row.id),
                label: row.label.clone(),
                ..Default::default()
            });
        }
    }
    for row in &input.factories {
        if allowed(EntityKind::Factory, &row.id) {
            state.factories.push(FactoryRecord {
                id: clean(&row.id),
                label: row.label.clone(),
                ..Default::default()
            });
        }
    }
    for row in &input.graphs {
        if allowed(EntityKind::Graph, &row.id) {
            state.graphs.push(GraphVersion {
                id: clean(&row.id),
                version: row.version.clone(),
                factory: reference(EntityKind::Factory, &row.factory),
                nodes: row
                    .nodes
                    .iter()
                    .map(|node| RunDetailsNodesItem {
                        name: node.name.clone(),
                        kind: node.kind.clone(),
                        stage: node.stage,
                        model: node.model.clone(),
                        ..Default::default()
                    })
                    .collect(),
                edges: row
                    .edges
                    .iter()
                    .map(|edge| GraphEdge {
                        from: edge.from.clone(),
                        to: edge.to.clone(),
                        r#loop: edge.r#loop,
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            });
        }
    }
    for row in &input.runs {
        if allowed(EntityKind::Run, &row.id) {
            state.runs.push(RunRecord {
                id: clean(&row.id),
                title: row.title.clone(),
                state: row.state.clone(),
                outcome: row.outcome.clone(),
                factory: reference(EntityKind::Factory, &row.factory),
                repository: reference(EntityKind::Repository, &row.repository),
                graph: reference(EntityKind::Graph, &row.graph),
                parent: reference(EntityKind::Run, &row.parent),
                revision: row.revision.clone(),
                started: row.started.clone(),
                ended: row.ended.clone(),
                ..Default::default()
            });
        }
    }
    for row in &input.executions {
        if allowed(EntityKind::Execution, &row.id) && allowed(EntityKind::Run, &row.run) {
            state.executions.push(ExecutionRecord {
                id: clean(&row.id),
                run: clean(&row.run),
                node: row.node.clone(),
                state: row.state.clone(),
                parent: reference(EntityKind::Execution, &row.parent),
                ..Default::default()
            });
        }
    }
    for row in &input.sessions {
        if allowed(EntityKind::Session, &row.id) {
            state.sessions.push(SessionRecord {
                id: clean(&row.id),
                run: reference(EntityKind::Run, &row.run),
                execution: reference(EntityKind::Execution, &row.execution),
                repository: reference(EntityKind::Repository, &row.repository),
                parent: reference(EntityKind::Session, &row.parent),
                managed: row.managed,
                started: row.started.clone(),
                ended: row.ended.clone(),
                last_active: row.last_active.clone(),
                state: row.state.clone(),
                live: row.live,
                spans: row.spans.clone(),
                observations: row.observations.as_ref().map(|rows| {
                    rows.iter()
                        .map(|row| SessionObservation {
                            at_ms: row.at_ms,
                            state: row.state.clone(),
                            ..Default::default()
                        })
                        .collect()
                }),
                ..Default::default()
            });
        }
    }
    for row in &input.artifacts {
        if allowed(EntityKind::Artifact, &row.id) {
            state.artifacts.push(ArtifactRecord {
                id: clean(&row.id),
                name: row.name.clone(),
                kind: row.kind.clone(),
                run: reference(EntityKind::Run, &row.run),
                execution: reference(EntityKind::Execution, &row.execution),
                session: reference(EntityKind::Session, &row.session),
                repository: reference(EntityKind::Repository, &row.repository),
                ..Default::default()
            });
        }
    }
    for row in &input.work {
        if allowed(EntityKind::Work, &row.id) {
            state.work.push(ManagedWork {
                id: clean(&row.id),
                title: row.title.clone(),
                status: row.status.clone(),
                factory: reference(EntityKind::Factory, &row.factory),
                repository: reference(EntityKind::Repository, &row.repository),
                runs: row.runs.as_ref().map(|ids| {
                    ids.iter()
                        .filter(|id| allowed(EntityKind::Run, id))
                        .map(clean)
                        .collect()
                }),
                ..Default::default()
            });
        }
    }
    state.eligibility = input
        .eligibility
        .iter()
        .filter(|row| {
            allowed(EntityKind::Factory, &row.factory)
                && allowed(EntityKind::Repository, &row.repository)
        })
        .map(|row| FactoryRepositoryLink {
            factory: clean(&row.factory),
            repository: clean(&row.repository),
            ..Default::default()
        })
        .collect();
    state.repository_relations = input
        .repository_relations
        .iter()
        .filter(|row| {
            allowed(EntityKind::Repository, &row.from) && allowed(EntityKind::Repository, &row.to)
        })
        .map(|row| RepositoryLink {
            from: clean(&row.from),
            to: clean(&row.to),
            kind: row.kind.clone(),
            ..Default::default()
        })
        .collect();
    state.aliases = input
        .aliases
        .iter()
        .filter(|row| {
            allowed(row.kind.clone(), &row.alias) && allowed(row.kind.clone(), &row.canonical)
        })
        .map(|row| VerifiedAlias {
            kind: row.kind.clone(),
            alias: clean(&row.alias),
            canonical: clean(&row.canonical),
            ..Default::default()
        })
        .collect();
    state
}
