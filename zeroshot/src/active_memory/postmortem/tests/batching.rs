use super::*;
use serde_json::json;

#[test]
fn related_groups_fit_without_splitting_and_ties_are_stable() {
    let groups = [20, 20, 3, 2]
        .into_iter()
        .enumerate()
        .map(|(group, count)| {
            (
                format!("group-{group}"),
                (0..count)
                    .map(|index| (format!("{group}-{index:02}"), json!(null)))
                    .collect(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let batches = balance(&groups, 2);
    assert_eq!(batches.iter().map(Vec::len).collect::<Vec<_>>(), [23, 22]);
    for entries in groups.values() {
        assert!(
            batches
                .iter()
                .any(|batch| entries.iter().all(|entry| batch.contains(entry)))
        );
    }
    assert_eq!(batches, balance(&groups, 2));
}
