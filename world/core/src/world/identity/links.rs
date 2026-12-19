use super::{same, EntityId, EntityKind, ResolvedLink, WorkspaceState};
use std::collections::BTreeSet;

fn targets<'a>(
    claims: &'a [ResolvedLink],
    kind: &'a str,
    id: &'a EntityId,
) -> impl Iterator<Item = &'a EntityId> {
    claims
        .iter()
        .filter(move |l| l.kind == kind && same(&l.from, id))
        .map(|l| &l.to)
}

// Ownership is used only to check supplied causality, never to invent a link.
// Keep missing and contradictory run claims until this comparison is complete.
fn owners(claims: &[ResolvedLink], kind: EntityKind, id: &EntityId) -> BTreeSet<(String, String)> {
    use EntityKind::*;
    let direct = match kind {
        Execution => "executionRun",
        Session => "sessionRun",
        _ => "artifactRun",
    };
    let mut runs: BTreeSet<_> = targets(claims, direct, id)
        .map(|r| (r.source.clone(), r.id.clone()))
        .collect();
    let parents: &[(&str, EntityKind)] = match kind {
        Session => &[("sessionExecution", Execution)],
        Artifact => &[
            ("artifactExecution", Execution),
            ("artifactSession", Session),
        ],
        _ => &[],
    };
    for (relation, parent_kind) in parents {
        for parent in targets(claims, relation, id) {
            runs.extend(owners(claims, parent_kind.clone(), parent));
        }
    }
    runs
}

impl WorkspaceState {
    pub(super) fn relationship_claims(&self) -> Vec<ResolvedLink> {
        use EntityKind::*;
        let mut claims = Vec::new();
        let mut add = |kind,
                       from_kind: EntityKind,
                       from: &EntityId,
                       to_kind: EntityKind,
                       to: Option<&EntityId>| {
            if let Some(to) = to {
                let claim = ResolvedLink {
                    kind,
                    from: self.canonical(&from_kind, from).unwrap_or(from).clone(),
                    from_kind,
                    to: self.canonical(&to_kind, to).unwrap_or(to).clone(),
                    to_kind,
                };
                if !claims.iter().any(|existing: &ResolvedLink| {
                    existing.kind == claim.kind
                        && same(&existing.from, &claim.from)
                        && same(&existing.to, &claim.to)
                }) {
                    claims.push(claim);
                }
            }
        };
        for e in &self.eligibility {
            add(
                "eligible",
                Factory,
                &e.factory,
                Repository,
                Some(&e.repository),
            );
        }
        for g in &self.graphs {
            add("graphFactory", Graph, &g.id, Factory, g.factory.as_ref());
        }
        for r in &self.runs {
            add("runFactory", Run, &r.id, Factory, r.factory.as_ref());
            add(
                "runRepository",
                Run,
                &r.id,
                Repository,
                r.repository.as_ref(),
            );
            add("runGraph", Run, &r.id, Graph, r.graph.as_ref());
            add("runParent", Run, &r.id, Run, r.parent.as_ref());
        }
        for e in &self.executions {
            add("executionRun", Execution, &e.id, Run, Some(&e.run));
            add(
                "executionParent",
                Execution,
                &e.id,
                Execution,
                e.parent.as_ref(),
            );
        }
        for s in &self.sessions {
            add("sessionRun", Session, &s.id, Run, s.run.as_ref());
            add(
                "sessionExecution",
                Session,
                &s.id,
                Execution,
                s.execution.as_ref(),
            );
            add("sessionParent", Session, &s.id, Session, s.parent.as_ref());
            add(
                "sessionRepository",
                Session,
                &s.id,
                Repository,
                s.repository.as_ref(),
            );
        }
        for a in &self.artifacts {
            add("artifactRun", Artifact, &a.id, Run, a.run.as_ref());
            add(
                "artifactExecution",
                Artifact,
                &a.id,
                Execution,
                a.execution.as_ref(),
            );
            add(
                "artifactSession",
                Artifact,
                &a.id,
                Session,
                a.session.as_ref(),
            );
            add(
                "artifactRepository",
                Artifact,
                &a.id,
                Repository,
                a.repository.as_ref(),
            );
        }
        for w in &self.work {
            add("workFactory", Work, &w.id, Factory, w.factory.as_ref());
            add(
                "workRepository",
                Work,
                &w.id,
                Repository,
                w.repository.as_ref(),
            );
            for run in w.runs.iter().flatten() {
                add("workRun", Work, &w.id, Run, Some(run));
            }
        }
        for r in &self.repository_relations {
            add(
                "repositoryReference",
                Repository,
                &r.from,
                Repository,
                Some(&r.to),
            );
        }

        claims
    }

    pub fn links(&self) -> Vec<ResolvedLink> {
        use EntityKind::*;
        let claims = self.relationship_claims();
        let mut links: Vec<_> = claims
            .iter()
            .filter(|link| {
                matches!(link.kind, "eligible" | "workRun" | "repositoryReference")
                    || targets(&claims, link.kind, &link.from).all(|other| same(other, &link.to))
            })
            .filter_map(|link| {
                // Availability is deliberately checked after all explicit claims.
                Some(ResolvedLink {
                    from: self.resolve(link.from_kind.clone(), &link.from)?.clone(),
                    to: self.resolve(link.to_kind.clone(), &link.to)?.clone(),
                    ..link.clone()
                })
            })
            .collect();
        let resolved = links.clone();
        let linked = |kind, id: &EntityId| {
            resolved
                .iter()
                .find(|l| l.kind == kind && same(&l.from, id))
                .map(|l| &l.to)
        };
        links.retain(|link| match link.kind {
            "runGraph" => {
                let factories: BTreeSet<_> = targets(&claims, "runFactory", &link.from)
                    .chain(targets(&claims, "graphFactory", &link.to))
                    .map(|f| (&f.source, &f.id))
                    .collect();
                factories.len() <= 1
            }
            "executionParent" => linked("executionRun", &link.from).is_some_and(|run| {
                linked("executionRun", &link.to).is_some_and(|parent_run| same(run, parent_run))
            }),
            "sessionExecution" => owners(&claims, Session, &link.from).len() <= 1,
            "artifactExecution" | "artifactSession" => {
                owners(&claims, Artifact, &link.from).len() <= 1
            }
            _ => true,
        });
        links
    }
}
