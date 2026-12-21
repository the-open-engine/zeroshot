use super::{ordered, same, EntityId, EntityKind, VerifiedAlias, WorkspaceState};
use serde::Serialize;
use std::collections::BTreeMap;

fn retain<T: Clone + Serialize>(
    current: &mut Vec<T>,
    previous: &[T],
    id: impl Fn(&T) -> &EntityId,
    id_mut: impl Fn(&mut T) -> &mut EntityId,
    update: impl Fn(&T, &T) -> T,
) {
    let mut old = previous.to_vec();
    ordered(&mut old);
    ordered(current);
    let mut groups: BTreeMap<_, (Vec<T>, Vec<T>)> = BTreeMap::new();
    for record in old {
        let key = id(&record);
        groups
            .entry((key.source.clone(), key.id.clone()))
            .or_default()
            .0
            .push(record);
    }
    for record in current.drain(..) {
        let key = id(&record);
        groups
            .entry((key.source.clone(), key.id.clone()))
            .or_default()
            .1
            .push(record);
    }
    for (_, (old, new)) in groups {
        if let ([old], [new]) = (old.as_slice(), new.as_slice()) {
            let mut admitted = update(old, new);
            identity(id_mut(&mut admitted), id(new));
            current.push(admitted);
        } else {
            // Never overwrite one of several observations with the same ID.
            current.extend(old);
            current.extend(new);
        }
    }
    ordered(current);
}

fn identity(admitted: &mut EntityId, current: &EntityId) {
    if same(admitted, current) {
        admitted.extra.extend(current.extra.clone());
    }
}

fn reference(admitted: &mut Option<EntityId>, current: &Option<EntityId>) {
    if let (Some(admitted), Some(current)) = (admitted, current) {
        identity(admitted, current);
    }
}

impl WorkspaceState {
    /// Update metadata only for unambiguous identities. Admitted relationships,
    /// checkouts, revisions and graph versions survive refresh unchanged.
    pub fn retain_history(&mut self, previous: &Self) {
        if !self.same_scope(previous) {
            return;
        }
        self.merge_extensions(previous);
        // Historical references depend on the verified aliases admitted with
        // them. Keep competing mappings so the resolver cannot pick a new winner.
        self.aliases.extend(previous.aliases.iter().cloned());
        // An ID that was already canonical is also an admitted identity claim,
        // even if no alias was needed then. Later aliases must not redirect it.
        for kind in [
            EntityKind::Repository,
            EntityKind::Factory,
            EntityKind::Graph,
            EntityKind::Run,
            EntityKind::Execution,
            EntityKind::Session,
            EntityKind::Artifact,
            EntityKind::Work,
        ] {
            for native in previous.ids(&kind) {
                if previous
                    .canonical(&kind, native)
                    .is_some_and(|key| same(key, native))
                {
                    self.aliases.push(VerifiedAlias {
                        kind: kind.clone(),
                        alias: native.clone(),
                        canonical: native.clone(),
                        ..Default::default()
                    });
                }
            }
        }
        ordered(&mut self.aliases);
        retain(
            &mut self.runs,
            &previous.runs,
            |r| &r.id,
            |r| &mut r.id,
            |old, new| {
                let mut admitted = old.clone();
                admitted.title = new.title.clone().or(admitted.title);
                admitted.state = new.state.clone().or(admitted.state);
                admitted.outcome = new.outcome.clone().or(admitted.outcome);
                admitted.ended = new.ended.clone().or(admitted.ended);
                admitted.extra.extend(new.extra.clone());
                reference(&mut admitted.factory, &new.factory);
                reference(&mut admitted.repository, &new.repository);
                reference(&mut admitted.graph, &new.graph);
                reference(&mut admitted.parent, &new.parent);
                admitted
            },
        );
        retain(
            &mut self.graphs,
            &previous.graphs,
            |g| &g.id,
            |g| &mut g.id,
            |old, new| {
                let mut admitted = old.clone();
                reference(&mut admitted.factory, &new.factory);
                admitted
            },
        );
        retain(
            &mut self.executions,
            &previous.executions,
            |e| &e.id,
            |e| &mut e.id,
            |old, new| {
                let mut admitted = old.clone();
                admitted.state = new.state.clone().or(admitted.state);
                admitted.extra.extend(new.extra.clone());
                identity(&mut admitted.run, &new.run);
                reference(&mut admitted.parent, &new.parent);
                admitted
            },
        );
        retain(
            &mut self.sessions,
            &previous.sessions,
            |s| &s.id,
            |s| &mut s.id,
            |old, new| {
                let mut admitted = old.clone();
                admitted.title = new.title.clone().or(admitted.title);
                admitted.managed = new.managed.or(admitted.managed);
                admitted.extra.extend(new.extra.clone());
                reference(&mut admitted.run, &new.run);
                reference(&mut admitted.execution, &new.execution);
                reference(&mut admitted.parent, &new.parent);
                reference(&mut admitted.repository, &new.repository);
                admitted.started = admitted.started.or(new.started.clone());
                admitted.ended = new.ended.clone().or(admitted.ended);
                admitted.state = new.state.clone().or(admitted.state);
                admitted.live = new.live.or(admitted.live);
                admitted.file = new.file.clone().or(admitted.file);
                admitted.action = new.action.clone().or(admitted.action);
                admitted.last_active = new.last_active.clone().or(admitted.last_active);
                if let Some(spans) = &new.spans {
                    admitted.spans.get_or_insert_default().extend(spans);
                }
                if let Some(spans) = &mut admitted.spans {
                    spans.sort_unstable();
                    spans.dedup_by(|later, earlier| {
                        if later.0 > earlier.1 {
                            return false;
                        }
                        earlier.1 = earlier.1.max(later.1);
                        true
                    });
                }
                if let Some(observations) = &new.observations {
                    let all = admitted.observations.get_or_insert_default();
                    all.extend(observations.iter().cloned());
                    ordered(all);
                    all.sort_by_key(|o| o.at_ms);
                }
                admitted
            },
        );
        self.artifacts.extend(previous.artifacts.iter().cloned());
        ordered(&mut self.artifacts);
    }
}
