use super::{ordered, WorkspaceExtensions, WorkspaceState};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

fn agreed<'a>(maps: impl Iterator<Item = &'a Map<String, Value>>) -> Map<String, Value> {
    let mut values: BTreeMap<&String, Vec<&Value>> = BTreeMap::new();
    for map in maps {
        for (key, value) in map {
            let observed = values.entry(key).or_default();
            if !observed.contains(&value) {
                observed.push(value);
            }
        }
    }
    values
        .into_iter()
        .filter_map(|(key, values)| (values.len() == 1).then(|| (key.clone(), values[0].clone())))
        .collect()
}

impl WorkspaceState {
    fn extensions(&self) -> Vec<WorkspaceExtensions> {
        let current = WorkspaceExtensions {
            workspace: self.extra.clone(),
            scope: self.scope.extra.clone(),
            ..Default::default()
        };
        let mut observed = self.extension_observations.clone().unwrap_or_default();
        if observed.is_empty()
            || agreed(observed.iter().map(|e| &e.workspace)) != current.workspace
            || agreed(observed.iter().map(|e| &e.scope)) != current.scope
        {
            observed.push(current);
        }
        observed
    }

    pub(super) fn merge_extensions(&mut self, other: &Self) {
        let mut observed = self.extensions();
        observed.extend(other.extensions());
        ordered(&mut observed);
        self.extra = agreed(observed.iter().map(|e| &e.workspace));
        self.scope.extra = agreed(observed.iter().map(|e| &e.scope));
        self.extension_observations = (observed.len() > 1).then_some(observed);
    }
}
