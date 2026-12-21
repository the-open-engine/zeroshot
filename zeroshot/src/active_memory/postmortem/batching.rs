//! Deterministic count-balanced packing, retaining whole related groups whenever they fit.
use std::collections::BTreeMap;
use serde_json::Value;

pub(super) fn balance(
    groups: &BTreeMap<String, Vec<(String, Value)>>,
    count: usize,
) -> Vec<Vec<(String, Value)>> {
    let total: usize = groups.values().map(Vec::len).sum();
    let mut batches = vec![Vec::new(); count];
    let mut remaining = (0..count)
        .map(|index| total / count + usize::from(index < total % count))
        .collect::<Vec<_>>();
    let mut ordered = groups.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|(key, entries)| (std::cmp::Reverse(entries.len()), *key));
    for (_, entries) in ordered {
        // Best fit preserves groups; ties favor the earlier batch. Oversized groups split only
        // after no batch can hold them whole, always filling the largest remaining capacity.
        let whole = remaining
            .iter()
            .enumerate()
            .filter(|(_, size)| **size >= entries.len())
            .min_by_key(|(index, size)| (**size, *index))
            .map(|(index, _)| index);
        let mut selected = whole;
        for entry in entries {
            let index = selected
                .filter(|index| remaining[*index] > 0)
                .unwrap_or_else(|| {
                    remaining
                        .iter()
                        .enumerate()
                        .max_by_key(|(index, size)| (**size, std::cmp::Reverse(*index)))
                        .map(|(index, _)| index)
                        .unwrap_or(0)
                });
            batches[index].push(entry.clone());
            remaining[index] -= 1;
            selected = Some(index);
        }
    }
    for batch in &mut batches {
        batch.sort_by(|left, right| left.0.cmp(&right.0));
    }
    batches
}

#[cfg(test)]
#[path = "tests/batching.rs"]
mod tests;
