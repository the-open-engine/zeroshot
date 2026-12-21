//! Sharing a bounded number of places between groups of very different size.
use std::collections::HashMap;
use std::hash::Hash;

/// The first `limit` items when every group takes turns: each group's first item, then each group's
/// second, and so on. Items keep their order within a turn, so a ranked list stays ranked. A group that
/// automation fills with thousands of items gets its turn like the others instead of taking every place.
pub(crate) fn in_rounds<T, K: Hash + Eq>(
    items: Vec<T>,
    group: impl Fn(&T) -> K,
    limit: usize,
) -> Vec<T> {
    let mut turns: HashMap<K, usize> = HashMap::new();
    let mut ranked: Vec<_> = items
        .into_iter()
        .map(|item| {
            let turn = turns.entry(group(&item)).or_insert(0);
            *turn += 1;
            (*turn, item)
        })
        .collect();
    // Stable: within a round the earlier item still comes first.
    ranked.sort_by_key(|(turn, _)| *turn);
    ranked.truncate(limit);
    ranked.into_iter().map(|(_, item)| item).collect()
}

#[cfg(test)]
mod tests {
    use super::in_rounds;

    #[test]
    fn a_large_group_does_not_take_every_place() {
        let items: Vec<_> = (0..50)
            .map(|n| ("busy", n))
            .chain([("quiet", 50)])
            .collect();
        let kept = in_rounds(items, |(group, _)| *group, 3);
        assert_eq!(kept, [("busy", 0), ("quiet", 50), ("busy", 1)]);
    }
}
