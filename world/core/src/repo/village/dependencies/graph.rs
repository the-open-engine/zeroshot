//! The weighted undirected graph Leiden and the hierarchy work on.
/// `edges[i]` holds each neighbor `j != i` once with a positive weight, sorted by
/// `j`, and the graph is symmetric. `loops[i]` is weight inside an aggregate node.
pub(super) struct Graph {
    pub(super) edges: Vec<Vec<(usize, f64)>>,
    pub(super) loops: Vec<f64>,
}

impl Graph {
    pub(super) fn new(edges: Vec<Vec<(usize, f64)>>) -> Self {
        let loops = vec![0.0; edges.len()];
        Self { edges, loops }
    }

    pub(super) fn len(&self) -> usize {
        self.edges.len()
    }

    pub(super) fn neighbors(&self, node: usize) -> impl Iterator<Item = usize> + '_ {
        self.edges[node].iter().map(|&(j, _)| j)
    }

    pub(super) fn weights(&self, node: usize) -> &[(usize, f64)] {
        &self.edges[node]
    }

    pub(super) fn degree(&self, node: usize) -> f64 {
        2.0 * self.loops[node] + self.edges[node].iter().map(|&(_, w)| w).sum::<f64>()
    }

    pub(super) fn degrees(&self) -> Vec<f64> {
        (0..self.len()).map(|i| self.degree(i)).collect()
    }

    /// The subgraph on the ascending `nodes`, indexed by position in `nodes`.
    pub(super) fn induced(&self, nodes: &[usize]) -> Graph {
        let parts: Vec<_> = nodes.iter().map(|&node| vec![node]).collect();
        self.quotient(&parts)
    }

    /// One node per part. Edges leaving the union of `parts` are dropped, and
    /// edges inside a part become its loop weight.
    pub(super) fn quotient(&self, parts: &[Vec<usize>]) -> Graph {
        let mut owner = vec![usize::MAX; self.len()];
        for (part, nodes) in parts.iter().enumerate() {
            for &node in nodes {
                owner[node] = part;
            }
        }
        let mut tally = Tally::new(parts.len());
        let mut loops = vec![0.0; parts.len()];
        let edges = parts
            .iter()
            .enumerate()
            .map(|(part, nodes)| {
                for &node in nodes {
                    loops[part] += self.loops[node];
                    let inside = self.edges[node]
                        .iter()
                        .filter(|&&(j, _)| owner[j] != usize::MAX);
                    for &(j, w) in inside {
                        tally.add(owner[j], w);
                    }
                }
                let mut edges = tally.drain();
                // Each internal edge was counted from both of its ends.
                if let Some(at) = edges.iter().position(|&(c, _)| c == part) {
                    loops[part] += edges.remove(at).1 / 2.0;
                }
                edges
            })
            .collect();
        Graph { edges, loops }
    }
}

/// Weight from one node to each community, reset in time proportional to the
/// communities touched rather than to the graph.
pub(super) struct Tally {
    weight: Vec<f64>,
    touched: Vec<usize>,
}

impl Tally {
    pub(super) fn new(len: usize) -> Self {
        Self {
            weight: vec![0.0; len],
            touched: Vec::new(),
        }
    }

    pub(super) fn add(&mut self, community: usize, weight: f64) {
        if self.weight[community] == 0.0 {
            self.touched.push(community);
        }
        self.weight[community] += weight;
    }

    pub(super) fn get(&self, community: usize) -> f64 {
        self.weight[community]
    }

    /// Touched communities with their weights in index order, then reset.
    pub(super) fn drain(&mut self) -> Vec<(usize, f64)> {
        self.touched.sort_unstable();
        let entries = self.touched.iter().map(|&c| (c, self.weight[c])).collect();
        for c in self.touched.drain(..) {
            self.weight[c] = 0.0;
        }
        entries
    }
}
