//! The single projection from native state to the renderer's snapshot-v1 rows.
//! Factory names in v1 are routing keys; native display labels are never keys.
use super::{entries, identity::ResolvedLink, schema::*};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub(crate) fn token(view: &WorkspaceState, kind: &str, id: &EntityId) -> String {
    let mut sources = view.scope.sources.clone();
    sources.sort();
    sources.dedup();
    let key = json!([view.scope.id, sources, kind, id.source, id.id]);
    format!("world:{kind}:{:x}", Sha256::digest(key.to_string()))
}

fn target<'a>(links: &'a [ResolvedLink], kind: &str, id: &EntityId) -> Option<&'a EntityId> {
    links
        .iter()
        .find(|l| l.kind == kind && l.from == *id)
        .map(|l| &l.to)
}

fn row_key(
    view: &WorkspaceState,
    kind: EntityKind,
    name: &str,
    id: &EntityId,
    row: &impl serde::Serialize,
) -> Option<String> {
    let resolved = view.resolve(kind, id);
    if resolved.is_some_and(|r| r.source != id.source || r.id != id.id) {
        return None; // A verified alias is represented by its canonical record.
    }
    if !view.scope.sources.contains(&id.source) {
        return None;
    }
    let key = token(view, name, id);
    Some(if resolved.is_some() {
        key
    } else {
        // Conflicting records remain visible, but no resolved edge can target them.
        format!(
            "{key}:unresolved:{:x}",
            Sha256::digest(json!(row).to_string())
        )
    })
}

fn push(data: &mut Value, field: &str, item: impl serde::Serialize) {
    if !data[field].is_array() {
        data[field] = json!([]);
    }
    if let Some(rows) = data[field].as_array_mut() {
        rows.push(super::schema::value(item));
    }
}

fn profiles(
    view: &WorkspaceState,
    links: &[ResolvedLink],
    factory: &EntityId,
) -> Vec<GraphProfile> {
    view.graphs
        .iter()
        .filter(|g| target(links, "graphFactory", &g.id) == Some(factory))
        .map(|g| GraphProfile {
            name: g.version.clone(),
            graph_id: token(view, "graph", &g.id),
            factory_id: Some(token(view, "factory", factory)),
            nodes: g.nodes.clone(),
            edges: g.edges.clone(),
            ..Default::default()
        })
        .collect()
}

pub(crate) fn append(data: &mut Value, views: &[WorkspaceState]) {
    use EntityKind as K;
    let mut normalized = Vec::new();
    super::identity::merge_views(&mut normalized, views.to_vec());
    for view in &normalized {
        let links = view.links();
        for repo in &view.repositories {
            let Some(key) = row_key(view, K::Repository, "repository", &repo.id, repo) else {
                continue;
            };
            let mut row = super::schema::value(Factory {
                factory: key.clone(),
                display_name: Some(repo.label.clone()),
                kind: Some("repo".into()),
                repo_id: Some(key),
                repo_root: repo.repo_root.clone(),
                checkout_root: repo.checkout_root.clone(),
                web_url: repo.web_url.clone(),
                folders: Some(vec![]),
                // Eligibility exposes available graphs, never a run's ownership.
                // The renderer builds profile floors in repository towns.
                graph_profiles: Some(
                    links
                        .iter()
                        .filter(|l| l.kind == "eligible" && l.to == repo.id)
                        .flat_map(|l| profiles(view, &links, &l.from))
                        .collect(),
                ),
                ..Default::default()
            });
            // Replay uses the explicitly selected checkout, including the bare fallback.
            if let Some(root) = entries::history_root(&row).map(str::to_owned)
                && let Some(state) = crate::repo::repo_settlement(&root)
            {
                entries::apply_settlement(&mut row, &state);
            }
            push(data, "factories", row);
        }
        for factory in &view.factories {
            let Some(key) = row_key(view, K::Factory, "factory", &factory.id, factory) else {
                continue;
            };
            let targets = links
                .iter()
                .filter(|l| l.kind == "eligible" && l.from == factory.id)
                .map(|l| token(view, "repository", &l.to))
                .collect();
            let runs = view
                .runs
                .iter()
                .filter(|r| target(&links, "runFactory", &r.id) == Some(&factory.id))
                .map(|r| Run {
                    id: token(view, "run", &r.id),
                    title: r.title.clone(),
                    state: r.state.clone(),
                    outcome: r.outcome.clone(),
                    started: r.started.clone().map(Some),
                    ended: r.ended.clone().map(Some),
                    ..Default::default()
                })
                .collect();
            let work = view
                .work
                .iter()
                .filter(|w| target(&links, "workFactory", &w.id) == Some(&factory.id))
                .map(|w| WorkItem {
                    id: Some(token(view, "work", &w.id)),
                    title: Some(w.title.clone()),
                    status: w.status.clone(),
                    ..Default::default()
                })
                .collect();
            push(
                data,
                "factories",
                super::schema::Factory {
                    factory: key,
                    display_name: Some(factory.label.clone()),
                    kind: Some("factory".into()),
                    targets: Some(targets),
                    graph_profiles: Some(profiles(view, &links, &factory.id)),
                    run_timeline: Some(runs),
                    history: Some(work),
                    ..Default::default()
                },
            );
        }
        for run in &view.runs {
            let Some(key) = row_key(view, K::Run, "run", &run.id, run) else {
                continue;
            };
            let repository = target(&links, "runRepository", &run.id);
            let attached = repository.map(|id| token(view, "repository", id));
            let graph = target(&links, "runGraph", &run.id)
                .and_then(|id| view.graphs.iter().find(|g| g.id == *id));
            let mut row = super::schema::value(Expedition {
                run: key,
                title: run.title.clone().unwrap_or_else(|| run.id.id.clone()),
                attached_to: attached.clone(),
                repo_id: attached,
                checkout_root: run.checkout_root.clone(),
                state: run.state.clone(),
                outcome: run.outcome.clone(),
                started: run.started.clone(),
                ended: run.ended.clone(),
                run_details: graph.map(|g| {
                    Some(RunDetails {
                        graph_id: Some(token(view, "graph", &g.id)),
                        nodes: g.nodes.clone(),
                        phase: run.state.clone(),
                        active: Some(
                            view.executions
                                .iter()
                                .filter(|e| {
                                    e.state.as_deref() == Some("running")
                                        && target(&links, "executionRun", &e.id) == Some(&run.id)
                                })
                                .map(|e| RunDetailsActiveItem {
                                    node: e.node.clone(),
                                    execution_id: Some(token(view, "execution", &e.id)),
                                    ..Default::default()
                                })
                                .collect(),
                        ),
                        factory_id: target(&links, "runFactory", &run.id)
                            .map(|id| token(view, "factory", id)),
                        ..Default::default()
                    })
                }),
                ..Default::default()
            });
            if let Some(revision) = &run.revision {
                row["revision"] = json!(revision);
            }
            push(data, "expeditionTimeline", row.clone());
            if run.state.as_deref() == Some("running") {
                push(data, "expeditions", row);
            }
        }
        for session in &view.sessions {
            let Some(key) = row_key(view, K::Session, "session", &session.id, session) else {
                continue;
            };
            let repository = target(&links, "sessionRepository", &session.id);
            let attached = repository.map(|id| token(view, "repository", id));
            let ended_ms = crate::traces::timestamps::parse_time(session.ended.as_deref())
                .map(|t| (t.unix_timestamp_nanos() / 1_000_000) as i64);
            let observations = (session.observations.is_some() || ended_ms.is_some()).then(|| {
                let mut rows: Vec<_> = session
                    .observations
                    .iter()
                    .flatten()
                    .filter(|o| ended_ms.is_none_or(|end| o.at_ms < end))
                    .map(|o| ExternalAgentObservationsItem {
                        at_ms: o.at_ms,
                        state: o.state.clone(),
                        file: o.file.clone(),
                        action: o.action.clone(),
                        ..Default::default()
                    })
                    .collect();
                // An explicit end bounds replay even without a final activity sample.
                if let Some(at_ms) = ended_ms {
                    rows.push(ExternalAgentObservationsItem {
                        at_ms,
                        state: Some("stopped".into()),
                        ..Default::default()
                    });
                }
                rows.sort_by_key(|o| o.at_ms);
                rows
            });
            let row = ExternalAgent {
                id: key,
                session_id: Some(session.id.id.clone()),
                title: session
                    .title
                    .clone()
                    .unwrap_or_else(|| session.id.id.clone()),
                attached_to: attached.clone(),
                repo_id: attached,
                managed: session.managed,
                parent_id: target(&links, "sessionParent", &session.id)
                    .map(|id| token(view, "session", id)),
                started: session.started.clone(),
                ended: session.ended.clone(),
                started_ms: crate::traces::timestamps::parse_time(session.started.as_deref())
                    .map(|t| Some((t.unix_timestamp_nanos() / 1_000_000) as i64)),
                ended_ms: ended_ms.map(Some),
                state: session.state.clone(),
                live: session.live,
                file: session.file.clone(),
                action: session.action.clone(),
                last_active: session.last_active.clone(),
                spans: session
                    .spans
                    .as_ref()
                    .map(|spans| spans.iter().map(|&(s, e)| vec![s, e]).collect()),
                observations,
                ..Default::default()
            };
            push(data, "externalAgentTimeline", &row);
            if session.live == Some(true)
                && session.ended.is_none()
                && session.state.as_deref() != Some("stopped")
            {
                push(data, "externalAgents", row);
            }
        }
        for relation in &view.repository_relations {
            if let Some(from) = view.resolve(K::Repository, &relation.from)
                && let Some(to) = view.resolve(K::Repository, &relation.to)
            {
                push(
                    data,
                    "relations",
                    Relation {
                        from: token(view, "repository", from),
                        to: token(view, "repository", to),
                        from_repo_id: Some(token(view, "repository", from)),
                        to_repo_id: Some(token(view, "repository", to)),
                        kind: Some(relation.kind.clone()),
                        ..Default::default()
                    },
                );
            }
        }
    }
    if !views.is_empty() {
        data["workspaces"] = json!(normalized);
    }
}
