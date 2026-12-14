//! Deterministic Leiden community detection (Traag, Waltman and van Eck, 2019)
//! maximizing modularity with a resolution on a weighted undirected graph. It
//! has no randomness: nodes are visited by index and ties keep the current
//! community or take the lowest index, so equal graphs give equal partitions.
//! Every returned community is connected in its induced subgraph.
use super::graph::{Graph, Tally};
use std::collections::VecDeque;

// Gains below this are rounding noise; requiring more guarantees termination.
const EPSILON: f64 = 1e-12;
// Leiden normally converges within a handful of aggregation levels.
const LEVELS: usize = 64;

/// Communities as ascending node lists, ordered by their first node.
pub(super) fn communities(graph: &Graph, resolution: f64) -> Vec<Vec<usize>> {
    let membership = leiden(graph, resolution);
    groups(&membership, membership.iter().max().map_or(0, |&c| c + 1))
}

fn groups(membership: &[usize], count: usize) -> Vec<Vec<usize>> {
    let mut groups = vec![Vec::new(); count];
    for (node, &community) in membership.iter().enumerate() {
        groups[community].push(node);
    }
    groups
}

fn leiden(graph: &Graph, resolution: f64) -> Vec<usize> {
    // Each original node's aggregate node at the current level.
    let mut assignment: Vec<usize> = (0..graph.len()).collect();
    let mut level: Option<Graph> = None;
    let mut membership = assignment.clone();
    for _ in 0..LEVELS {
        let current = level.as_ref().unwrap_or(graph);
        Moves::new(current, &membership, resolution).run(&mut membership);
        let count = renumber(&mut membership);
        if count == current.len() {
            break;
        }
        let mut refined = refine(current, &membership, resolution);
        let mut parts = renumber(&mut refined);
        if parts == current.len() {
            // Refinement found nothing to merge. Aggregate the moved partition
            // instead; the final connectivity pass still splits a cut community.
            refined.clone_from(&membership);
            parts = count;
        }
        let mut next = vec![0; parts];
        for (node, &part) in refined.iter().enumerate() {
            next[part] = membership[node];
        }
        for slot in &mut assignment {
            *slot = refined[*slot];
        }
        level = Some(current.quotient(&groups(&refined, parts)));
        membership = next;
    }
    let mut result: Vec<usize> = assignment.iter().map(|&a| membership[a]).collect();
    split_disconnected(graph, &mut result);
    result
}

/// Leiden's fast local moving: a queue revisits only neighbors of moved nodes.
struct Moves<'a> {
    graph: &'a Graph,
    resolution: f64,
    volume: f64,
    degree: Vec<f64>,
    total: Vec<f64>,
    size: Vec<usize>,
    empty: Vec<usize>,
}

impl<'a> Moves<'a> {
    fn new(graph: &'a Graph, membership: &[usize], resolution: f64) -> Self {
        let n = graph.len();
        let degree = graph.degrees();
        let mut total = vec![0.0; n];
        let mut size = vec![0usize; n];
        for node in 0..n {
            total[membership[node]] += degree[node];
            size[membership[node]] += 1;
        }
        let empty = (0..n).filter(|&c| size[c] == 0).rev().collect();
        Self {
            graph,
            resolution,
            volume: degree.iter().sum(),
            degree,
            total,
            size,
            empty,
        }
    }

    fn gain(&self, node: usize, community: usize, weight: f64) -> f64 {
        weight - self.resolution * self.degree[node] * self.total[community] / self.volume
    }

    fn run(mut self, membership: &mut [usize]) {
        if self.volume == 0.0 {
            return;
        }
        let n = self.graph.len();
        let mut queue: VecDeque<usize> = (0..n).collect();
        let mut queued = vec![true; n];
        let mut tally = Tally::new(n);
        while let Some(node) = queue.pop_front() {
            queued[node] = false;
            let own = membership[node];
            self.total[own] -= self.degree[node];
            self.size[own] -= 1;
            for &(j, w) in &self.graph.edges[node] {
                tally.add(membership[j], w);
            }
            let own_weight = tally.get(own);
            let best = self.best(node, own, own_weight, &tally.drain());
            self.total[best] += self.degree[node];
            self.size[best] += 1;
            membership[node] = best;
            if best == own {
                continue;
            }
            for &(j, _) in &self.graph.edges[node] {
                if !queued[j] && membership[j] != best {
                    queued[j] = true;
                    queue.push_back(j);
                }
            }
        }
    }

    /// The community `node` gains most by joining, keeping `own` on a tie.
    fn best(
        &mut self,
        node: usize,
        own: usize,
        own_weight: f64,
        weights: &[(usize, f64)],
    ) -> usize {
        let mut best = own;
        let mut best_gain = self.gain(node, own, own_weight);
        for &(c, w) in weights {
            let g = self.gain(node, c, w);
            if g > best_gain + EPSILON {
                best = c;
                best_gain = g;
            }
        }
        // Alone, a node contributes nothing, which beats a negative gain.
        if best_gain < -EPSILON && self.size[own] > 0 {
            best = self.empty.pop().unwrap_or(own);
        }
        if self.size[own] == 0 && best != own {
            self.empty.push(own);
        }
        best
    }
}

/// Split each community into well-connected subcommunities. A node joins only an
/// adjacent subcommunity, so every refined community is connected.
fn refine(graph: &Graph, membership: &[usize], resolution: f64) -> Vec<usize> {
    let n = graph.len();
    let degree = graph.degrees();
    let mut refinement = Refinement {
        graph,
        membership,
        resolution,
        volume: degree.iter().sum(),
        refined: (0..n).collect(),
        total: degree.clone(),
        size: vec![1; n],
        // Weight from each refined community to the rest of its community.
        outside: (0..n)
            .map(|node| {
                let same = |&&(j, _): &&(usize, f64)| membership[j] == membership[node];
                graph.edges[node].iter().filter(same).map(|&(_, w)| w).sum()
            })
            .collect(),
        degree,
        tally: Tally::new(n),
    };
    for group in groups(membership, n).iter().filter(|g| g.len() > 1) {
        let whole: f64 = group.iter().map(|&i| refinement.degree[i]).sum();
        for &node in group {
            refinement.visit(node, whole);
        }
    }
    refinement.refined
}

struct Refinement<'a> {
    graph: &'a Graph,
    membership: &'a [usize],
    resolution: f64,
    volume: f64,
    degree: Vec<f64>,
    refined: Vec<usize>,
    total: Vec<f64>,
    size: Vec<usize>,
    outside: Vec<f64>,
    tally: Tally,
}

impl Refinement<'_> {
    /// Leiden's well-connectedness for a set of degree `inside` within a
    /// community of degree `whole`, given its weight to the rest of it.
    fn connected(&self, inside: f64, outside: f64, whole: f64) -> bool {
        outside >= self.resolution * inside * (whole - inside) / self.volume
    }

    /// Merge a still-singleton, well-connected `node` into the adjacent
    /// well-connected subcommunity of its community that gains most.
    fn visit(&mut self, node: usize, whole: f64) {
        let own = self.refined[node];
        if self.size[own] > 1 || !self.connected(self.degree[node], self.outside[own], whole) {
            return;
        }
        for &(j, w) in &self.graph.edges[node] {
            if self.membership[j] == self.membership[node] {
                self.tally.add(self.refined[j], w);
            }
        }
        let mut best = None;
        let mut best_gain = 0.0;
        for (c, w) in self.tally.drain() {
            if c == own || !self.connected(self.total[c], self.outside[c], whole) {
                continue;
            }
            let g = w - self.resolution * self.degree[node] * self.total[c] / self.volume;
            if g > best_gain + EPSILON {
                best = Some((c, w));
                best_gain = g;
            }
        }
        if let Some((c, w)) = best {
            self.outside[c] += self.outside[own] - 2.0 * w;
            self.total[c] += self.degree[node];
            self.size[c] += 1;
            self.size[own] = 0;
            self.refined[node] = c;
        }
    }
}

/// Relabel communities 0.. in order of their first node, returning the count.
fn renumber(membership: &mut [usize]) -> usize {
    let mut label = vec![usize::MAX; membership.len()];
    let mut count = 0;
    for community in membership.iter_mut() {
        if label[*community] == usize::MAX {
            label[*community] = count;
            count += 1;
        }
        *community = label[*community];
    }
    count
}

/// Guarantee connectivity outright: a community split by local moving becomes
/// one community per connected piece.
fn split_disconnected(graph: &Graph, membership: &mut [usize]) {
    let n = graph.len();
    let mut piece = vec![usize::MAX; n];
    let mut count = 0;
    for start in 0..n {
        if piece[start] != usize::MAX {
            continue;
        }
        piece[start] = count;
        let mut stack = vec![start];
        while let Some(node) = stack.pop() {
            for j in graph.neighbors(node) {
                if piece[j] == usize::MAX && membership[j] == membership[start] {
                    piece[j] = count;
                    stack.push(j);
                }
            }
        }
        count += 1;
    }
    membership.copy_from_slice(&piece);
}
