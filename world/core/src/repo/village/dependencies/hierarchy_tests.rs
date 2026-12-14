use super::{communities::hierarchy, graph::Graph};
use std::collections::{BTreeMap, BTreeSet};

// Grouping parts the graph does not connect, such as chunking a crowded level
// or merging islands to meet a cap, shows up as a district of files that never touch.
#[test]
fn every_community_at_every_level_is_connected_and_nested_in_its_parent() {
    for seed in 0..12_u64 {
        let graph = islands(seed);
        let root = hierarchy(&graph);
        let mut stack: Vec<_> = root.children.iter().collect();
        let mut nested = false;
        while let Some(community) = stack.pop() {
            assert!(connected(&graph, &community.nodes), "seed {seed}");
            let members: BTreeSet<_> = community.nodes.iter().copied().collect();
            let mut owned = BTreeSet::new();
            for child in &community.children {
                nested |= !child.children.is_empty();
                assert!(
                    child
                        .nodes
                        .iter()
                        .all(|n| members.contains(n) && owned.insert(*n))
                );
            }
            stack.extend(community.children.iter());
        }
        assert!(nested, "seed {seed}: the large island nests communities");
    }
}

/// More islands than top-level districts, and one too large for a leaf, each a
/// random tree with a few extra local edges.
fn islands(seed: u64) -> Graph {
    let mut state = seed + 7;
    let mut next = move || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) as usize
    };
    let mut sizes: Vec<usize> = (0..16 + next() % 4).map(|_| 2 + next() % 6).collect();
    sizes.push(40);
    let mut adjacency = vec![BTreeMap::new(); sizes.iter().sum()];
    let mut start = 0;
    for size in sizes {
        for i in 1..size {
            let mut links = vec![(start + next() % i, 0.5 + (next() % 3) as f64 * 0.25)];
            if i > 2 && next() % 2 == 0 {
                links.push((start + next() % i, 0.25));
            }
            for (b, w) in links {
                *adjacency[start + i].entry(b).or_insert(0.0) += w;
                *adjacency[b].entry(start + i).or_insert(0.0) += w;
            }
        }
        start += size;
    }
    Graph::new(
        adjacency
            .into_iter()
            .map(|m| m.into_iter().collect())
            .collect(),
    )
}

fn connected(graph: &Graph, nodes: &[usize]) -> bool {
    let members: BTreeSet<_> = nodes.iter().copied().collect();
    let mut seen = BTreeSet::from([nodes[0]]);
    let mut queue = vec![nodes[0]];
    while let Some(node) = queue.pop() {
        let fresh: Vec<_> = graph
            .neighbors(node)
            .filter(|j| members.contains(j) && seen.insert(*j))
            .collect();
        queue.extend(fresh);
    }
    seen == members
}
