//! Resolution within an explicitly authorized view. Labels never participate.
use super::schema::*;
use serde::Serialize;
use std::collections::BTreeSet;

fn same(a: &EntityId, b: &EntityId) -> bool {
    a.source == b.source && a.id == b.id
}

fn ordered<T: Serialize>(items: &mut Vec<T>) {
    items.sort_by_cached_key(|item| serde_json::to_string(item).unwrap_or_default());
    items.dedup_by(|a, b| serde_json::to_value(a).ok() == serde_json::to_value(b).ok());
}

/// A drawable relationship whose endpoints both resolve in this view.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedLink {
    pub kind: &'static str,
    pub from_kind: EntityKind,
    pub from: EntityId,
    pub to_kind: EntityKind,
    pub to: EntityId,
}

impl WorkspaceState {
    fn ids(&self, kind: &EntityKind) -> Vec<&EntityId> {
        macro_rules! ids {
            ($field:ident) => {
                self.$field.iter().map(|r| &r.id).collect()
            };
        }
        match kind {
            EntityKind::Repository => ids!(repositories),
            EntityKind::Factory => ids!(factories),
            EntityKind::Graph => ids!(graphs),
            EntityKind::Run => ids!(runs),
            EntityKind::Execution => ids!(executions),
            EntityKind::Session => ids!(sessions),
            EntityKind::Artifact => ids!(artifacts),
            EntityKind::Work => ids!(work),
        }
    }

    /// Authorized identity claims, including endpoints with missing or conflicting records.
    /// Check these before availability so an unresolved scope cannot make another unique.
    pub(crate) fn identity_claims(&self, kind: EntityKind) -> Vec<EntityId> {
        let authorized = |id: &EntityId| {
            !self.scope.id.is_empty()
                && !id.source.is_empty()
                && !id.id.is_empty()
                && self.scope.sources.contains(&id.source)
        };
        let mut ids: Vec<_> = self.ids(&kind).into_iter().cloned().collect();
        for alias in self
            .aliases
            .iter()
            .filter(|a| a.kind == kind && authorized(&a.alias))
        {
            ids.extend([alias.alias.clone(), alias.canonical.clone()]);
        }
        for claim in self
            .relationship_claims()
            .into_iter()
            .filter(|c| authorized(&c.from))
        {
            if claim.from_kind == kind {
                ids.push(claim.from);
            }
            if claim.to_kind == kind {
                ids.push(claim.to);
            }
        }
        ids.extend(
            ids.iter()
                .filter_map(|id| self.canonical(&kind, id).cloned())
                .collect::<Vec<_>>(),
        );
        ids.retain(authorized);
        ids.sort_by(|a, b| (&a.source, &a.id).cmp(&(&b.source, &b.id)));
        ids.dedup_by(|a, b| same(a, b));
        ids
    }

    /// Follow only verified aliases in the authorized scope. A missing record
    /// still has a key: its explicit relationship claims must not disappear.
    fn canonical<'a>(&'a self, kind: &EntityKind, id: &'a EntityId) -> Option<&'a EntityId> {
        let mut key = id;
        let mut visited = BTreeSet::new();
        loop {
            if self.scope.id.is_empty()
                || key.source.is_empty()
                || key.id.is_empty()
                || !self.scope.sources.contains(&key.source)
                || !visited.insert((&key.source, &key.id))
            {
                return None;
            }
            let targets: Vec<_> = self
                .aliases
                .iter()
                .filter(|a| &a.kind == kind && same(&a.alias, key))
                .map(|a| &a.canonical)
                .collect();
            if let Some(target) = targets.first() {
                if targets.iter().any(|other| !same(target, other)) {
                    return None;
                }
                // A same-key claim records a previously canonical identity.
                if same(target, key) {
                    return Some(key);
                }
                key = target;
            } else {
                return Some(key);
            }
        }
    }

    /// Resolve an unambiguous, available entity after alias normalization.
    pub fn resolve(&self, kind: EntityKind, id: &EntityId) -> Option<&EntityId> {
        let key = self.canonical(&kind, id)?;
        let mut matching = self
            .ids(&kind)
            .into_iter()
            .filter(|candidate| same(candidate, key));
        let found = matching.next()?;
        matching.next().is_none().then_some(found)
    }

    pub fn same_scope(&self, other: &Self) -> bool {
        self.scope.id == other.scope.id
            && self.scope.sources.iter().collect::<BTreeSet<_>>()
                == other.scope.sources.iter().collect::<BTreeSet<_>>()
    }

    /// Union overlapping sources without selecting a winner by arrival order.
    /// Different records claiming one native ID stay present but cannot receive links.
    pub fn merge(&mut self, other: &Self) -> bool {
        if !self.same_scope(other) {
            return false;
        }
        self.merge_extensions(other);
        macro_rules! merge { ($($field:ident),*) => { $(
            self.$field.extend(other.$field.iter().cloned());
            ordered(&mut self.$field);
        )* }; }
        merge!(
            repositories,
            factories,
            eligibility,
            graphs,
            runs,
            executions,
            sessions,
            artifacts,
            work,
            repository_relations,
            aliases
        );
        self.scope.sources.sort();
        self.scope.sources.dedup();
        true
    }
}

pub(crate) fn merge_views(views: &mut Vec<WorkspaceState>, incoming: Vec<WorkspaceState>) {
    for mut view in incoming {
        // Normalize even a single input, including repeated observations.
        view.merge(&view.clone());
        if !views.iter_mut().any(|existing| existing.merge(&view)) {
            views.push(view);
        }
    }
    ordered(views);
}

pub(crate) fn read_views(value: &serde_json::Value) -> Vec<WorkspaceState> {
    let incoming = serde_json::from_value(value["workspaces"].clone()).unwrap_or_default();
    let mut views = Vec::new();
    merge_views(&mut views, incoming);
    views
}

#[cfg(test)]
mod conflicts_tests;
#[cfg(test)]
mod tests;

mod extensions;
mod history;
mod links;
