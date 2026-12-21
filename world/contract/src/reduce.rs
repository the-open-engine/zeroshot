use crate::*;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum ReadError {
    #[error("a fresh authorized checkpoint is required")]
    CheckpointRequired,
    #[error("invalid World read")]
    Invalid,
}

/// A cache belongs to an authenticated view. Changing views drops all retained data immediately.
#[derive(Debug)]
pub struct ViewCache {
    view: ViewIdentity,
    checkpoint: Option<Checkpoint>,
}

fn key(id: &EntityId) -> (&str, &str) {
    (&id.source, &id.id)
}
fn valid_id(id: &EntityId, scope: &WorkspaceScope) -> bool {
    !id.source.is_empty() && !id.id.is_empty() && scope.sources.contains(&id.source)
}
fn valid_position(position: &ViewPosition) -> bool {
    !position.view.id.is_empty()
        && !position.view.scope.id.is_empty()
        && position.revision <= 9_007_199_254_740_991
}

fn edit<T: Clone>(
    rows: &mut Vec<T>,
    edits: &Edits<T>,
    id: impl Fn(&T) -> &EntityId,
) -> Result<(), ReadError> {
    let mut changed = BTreeSet::new();
    for removed in &edits.remove {
        if !changed.insert(key(removed)) {
            return Err(ReadError::Invalid);
        }
    }
    for row in &edits.upsert {
        if !changed.insert(key(id(row))) {
            return Err(ReadError::Invalid);
        }
    }
    rows.retain(|row| {
        !edits
            .remove
            .iter()
            .any(|removed| key(removed) == key(id(row)))
    });
    for row in &edits.upsert {
        if let Some(previous) = rows
            .iter_mut()
            .find(|previous| key(id(previous)) == key(id(row)))
        {
            *previous = row.clone();
        } else {
            rows.push(row.clone());
        }
    }
    Ok(())
}

fn validate(state: &WorkspaceState) -> Result<(), ReadError> {
    macro_rules! rows {
        ($($field:ident),*) => {$(
            let mut seen = BTreeSet::new();
            for row in &state.$field {
                if !valid_id(&row.id, &state.scope) || !seen.insert(key(&row.id)) { return Err(ReadError::Invalid); }
            }
        )*};
    }
    rows!(
        repositories,
        factories,
        graphs,
        runs,
        executions,
        sessions,
        artifacts,
        work
    );
    const RESERVED: &[&str] = &[
        "scope",
        "repositories",
        "factories",
        "graphs",
        "runs",
        "executions",
        "sessions",
        "artifacts",
        "work",
        "eligibility",
        "repositoryRelations",
        "aliases",
        "extensionObservations",
    ];
    if state
        .extra
        .keys()
        .any(|key| RESERVED.contains(&key.as_str()))
    {
        return Err(ReadError::Invalid);
    }
    Ok(())
}

impl ViewCache {
    pub fn new(view: ViewIdentity) -> Self {
        Self {
            view,
            checkpoint: None,
        }
    }
    pub fn change_view(&mut self, view: ViewIdentity) {
        if self.view != view {
            self.checkpoint = None;
            self.view = view;
        }
    }
    pub fn get(&self) -> Option<&Checkpoint> {
        self.checkpoint.as_ref()
    }
    pub fn checkpoint(&mut self, checkpoint: Checkpoint) -> Result<(), ReadError> {
        // An invalid replacement must not leave a previous principal's data visible.
        self.checkpoint = None;
        if checkpoint.position.view != self.view
            || (ViewIdentity {
                id: self.view.id.clone(),
                scope: checkpoint.state.scope.clone(),
            }) != self.view
        {
            return Err(ReadError::CheckpointRequired);
        }
        if !valid_position(&checkpoint.position) {
            return Err(ReadError::Invalid);
        }
        validate(&checkpoint.state)?;
        self.checkpoint = Some(checkpoint);
        Ok(())
    }
    pub fn apply(&mut self, delta: Changes) -> Result<(), ReadError> {
        let result = self.apply_checked(delta);
        if result.is_err() {
            self.checkpoint = None;
        }
        result
    }
    fn apply_checked(&mut self, delta: Changes) -> Result<(), ReadError> {
        let base = self
            .checkpoint
            .as_ref()
            .ok_or(ReadError::CheckpointRequired)?;
        if delta.position.view != self.view
            || delta.base_revision != base.position.revision
            || delta.position.revision <= delta.base_revision
        {
            return Err(ReadError::CheckpointRequired);
        }
        if !valid_position(&delta.position) {
            return Err(ReadError::Invalid);
        }
        let mut next = base.clone();
        let state = &mut next.state;
        let changes = delta.changes;
        // An admitted graph version never changes in place, including its additive metadata.
        for graph in &changes.graphs.upsert {
            if state
                .graphs
                .iter()
                .any(|old| key(&old.id) == key(&graph.id) && old != graph)
            {
                return Err(ReadError::Invalid);
            }
        }
        macro_rules! rows { ($($field:ident),*) => {$(edit(&mut state.$field, &changes.$field, |row| &row.id)?;)*}; }
        rows!(
            repositories,
            factories,
            graphs,
            runs,
            executions,
            sessions,
            artifacts,
            work
        );
        if let Some(rows) = changes.eligibility {
            state.eligibility = rows;
        }
        if let Some(rows) = changes.repository_relations {
            state.repository_relations = rows;
        }
        if let Some(rows) = changes.aliases {
            state.aliases = rows;
        }
        if let Some(rows) = changes.extension_observations {
            state.extension_observations = rows;
        }
        if let Some(extra) = changes.extensions {
            state.extra = extra;
        }
        validate(state)?;
        next.position = delta.position;
        next.coverage = delta.coverage;
        next.capabilities = delta.capabilities;
        self.checkpoint = Some(next);
        Ok(())
    }
}
