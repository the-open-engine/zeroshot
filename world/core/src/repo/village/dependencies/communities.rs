//! A nested community hierarchy over the coupling graph. Leiden picks the
//! top-level districts, a community too large to read is split again at a
//! higher resolution, and a level with too many parts gains coarse groups.
use super::{graph::Graph, leiden::communities};

/// A community holding at most this many files reads as one neighborhood.
const LEAF: usize = 10;
/// Direct sub-communities shown inside a community: at least enough to read as a
/// street of houses where the graph allows, and at most a street's worth.
const FEWEST: usize = 4;
const BRANCH: usize = 8;
/// Top-level communities, leaving room for uncovered folders and root files.
const DISTRICTS: usize = 12;
/// Relative to the community's own subgraph, so 1 is already finer than the
/// whole graph's resolution. Doubling stops once the community splits into
/// `FEWEST` parts, or at the finest split an unsplittable community allows.
const FINER: [f64; 6] = [1.0, 2.0, 4.0, 8.0, 16.0, 32.0];
/// Gentle steps first, so coarsening keeps the finest grouping that fits.
const COARSER: [f64; 8] = [0.8, 0.64, 0.5, 0.4, 0.3, 0.2, 0.1, 0.05];

/// `nodes` are all members in ascending order. Members of no child are the
/// community's own files.
pub(super) struct Community {
    pub nodes: Vec<usize>,
    pub children: Vec<Community>,
}

/// The village root: top-level communities as children, largest first, and a
/// coupled file that joined no community as its own file. Nodes without any
/// coupling are not members, so a file with no imports keeps its folder.
pub(super) fn hierarchy(graph: &Graph) -> Community {
    let parts: Vec<_> = communities(graph, 1.0)
        .into_iter()
        .filter(|part| part.len() > 1 || graph.neighbors(part[0]).next().is_some())
        .collect();
    let mut nodes: Vec<usize> = parts.iter().flatten().copied().collect();
    nodes.sort_unstable();
    let children = branch(graph, &nodes, parts, DISTRICTS);
    Community { nodes, children }
}

fn nest(graph: &Graph, nodes: Vec<usize>) -> Community {
    if nodes.len() <= LEAF {
        return Community {
            nodes,
            children: Vec::new(),
        };
    }
    let sub = graph.induced(&nodes);
    let mut parts = None;
    for &resolution in &FINER {
        let split = communities(&sub, resolution);
        let enough = split.len() >= FEWEST;
        if split.len() > 1 {
            parts = Some(split);
        }
        if enough {
            break;
        }
    }
    let Some(parts) = parts else {
        // No split keeps every part connected, as in a clique.
        return Community {
            nodes,
            children: Vec::new(),
        };
    };
    let parts = parts
        .into_iter()
        .map(|part| part.into_iter().map(|i| nodes[i]).collect())
        .collect();
    let children = branch(graph, &nodes, parts, BRANCH);
    Community { nodes, children }
}

/// Children for `parts` of `scope`. A part of one node is a child of none, so
/// it stays the enclosing community's own file.
fn branch(graph: &Graph, scope: &[usize], parts: Vec<Vec<usize>>, cap: usize) -> Vec<Community> {
    let mut children = Vec::new();
    for group in coarsen(graph, scope, &parts, cap) {
        if let [part] = group.as_slice() {
            if parts[*part].len() > 1 {
                children.push(nest(graph, parts[*part].clone()));
            }
            continue;
        }
        let mut nodes: Vec<usize> = group.iter().flat_map(|&p| parts[p].clone()).collect();
        nodes.sort_unstable();
        let inner = group.iter().map(|&p| parts[p].clone()).collect();
        let inner = branch(graph, &nodes, inner, usize::MAX);
        children.push(Community {
            nodes,
            children: inner,
        });
    }
    children.sort_by(|a, b| {
        b.nodes
            .len()
            .cmp(&a.nodes.len())
            .then(a.nodes[0].cmp(&b.nodes[0]))
    });
    children
}

/// Group part indices so at most `cap` groups remain, merging strongly
/// coupled parts first. Parts with no coupling between them stay apart, so a
/// level of many disconnected parts may still exceed the cap.
fn coarsen(graph: &Graph, scope: &[usize], parts: &[Vec<usize>], cap: usize) -> Vec<Vec<usize>> {
    let alone = || (0..parts.len()).map(|p| vec![p]).collect();
    if parts.len() <= cap {
        return alone();
    }
    let sub = graph.induced(scope);
    let mut position = vec![usize::MAX; graph.len()];
    for (i, &node) in scope.iter().enumerate() {
        position[node] = i;
    }
    let local: Vec<Vec<usize>> = parts
        .iter()
        .map(|part| part.iter().map(|&node| position[node]).collect())
        .collect();
    let quotient = sub.quotient(&local);
    let mut best = None;
    for &resolution in &COARSER {
        let groups = communities(&quotient, resolution);
        // One group for everything adds a level that says nothing.
        if groups.len() < 2 {
            break;
        }
        let done = groups.len() <= cap;
        if groups.len() < parts.len() {
            best = Some(groups);
        }
        if done {
            break;
        }
    }
    best.unwrap_or_else(alone)
}
