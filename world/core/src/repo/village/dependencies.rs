//! Canonical import communities are independent of parcel history and replay time.
mod communities;
mod graph;
#[cfg(test)]
mod hierarchy_tests;
mod leiden;
mod names;

use super::grouping::{FOLDERS, Group, Grouping, Parcel, Parcels};
use crate::repo::connections::imports::wire::{ImportGraph, ImportResponse};
use communities::Community;
use graph::Graph;
use names::Names;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

pub(crate) struct Dependencies(pub Arc<ImportResponse>);

impl Dependencies {
    fn graph(&self) -> &ImportGraph {
        let ImportResponse::Ready(graph) = self.0.as_ref() else {
            unreachable!("dependency grouping requires a ready import graph")
        };
        graph
    }
}

impl Grouping for Dependencies {
    fn name(&self) -> &'static str {
        "dependencies"
    }

    fn tree(&self, mut parcels: Parcels) -> Group {
        let graph = self.graph();
        let names: Vec<_> = graph
            .files
            .iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let (edges, importers) = adjacency(graph, &names);
        let coupling = coupling(&edges, &importers);
        let root = communities::hierarchy(&coupling);
        let mut lots: Vec<Option<Parcel>> = vec![None; names.len()];
        for &node in &root.nodes {
            lots[node] = parcels.remove(names[node].as_str()).map(|mut parcel| {
                parcel.importers = Some(importers[node]);
                parcel
            });
        }
        // Every other path, including historical and worktree-only files and
        // files without imports, keeps folder membership. Zero means no importer
        // in the canonical graph.
        let index: BTreeMap<_, _> = names
            .iter()
            .enumerate()
            .map(|(i, name)| (name.as_str(), i))
            .collect();
        for (path, parcel) in parcels.iter_mut() {
            parcel.importers = Some(index.get(path.as_str()).map_or(0, |&i| importers[i]));
        }
        let folders = FOLDERS.tree(parcels);
        let mut reserved: Vec<String> = names.iter().map(|name| (*name).clone()).collect();
        collect_keys(&folders, &mut reserved);
        let mut tree = assemble(
            &root,
            &coupling,
            &names,
            &mut lots,
            &mut Names::new(reserved),
        );
        tree.groups.extend(folders.groups);
        tree.files.extend(folders.files);
        keep(&mut tree);
        tree
    }
}

/// Undirected coupling. An import of `v` weighs `1 / log2(2 + importers(v))`,
/// so a module everything imports binds no pair of its importers strongly,
/// and mutual imports add both directions. The sum runs in index order, so the
/// weights do not depend on the input order.
fn coupling(edges: &[Vec<usize>], importers: &[usize]) -> Graph {
    let mut pairs: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    for (source, targets) in edges.iter().enumerate() {
        for &target in targets.iter().filter(|&&t| t != source) {
            let weight = 1.0 / (2.0 + importers[target] as f64).log2();
            *pairs
                .entry((source.min(target), source.max(target)))
                .or_default() += weight;
        }
    }
    let mut adjacency = vec![Vec::new(); edges.len()];
    for ((a, b), weight) in pairs {
        adjacency[a].push((b, weight));
        adjacency[b].push((a, weight));
    }
    Graph::new(adjacency)
}

/// Groups for every community, named top-down so an outer community gets the
/// plain name. Breadth-first order avoids recursion on a deep hierarchy.
fn assemble(
    root: &Community,
    coupling: &Graph,
    names: &[&String],
    lots: &mut [Option<Parcel>],
    namer: &mut Names,
) -> Group {
    let mut order: Vec<(usize, &Community)> = vec![(0, root)];
    let mut cursor = 0;
    while cursor < order.len() {
        let community = order[cursor].1;
        order.extend(community.children.iter().map(|child| (cursor, child)));
        cursor += 1;
    }
    let mut assembly = Assembly {
        coupling,
        names,
        lots,
        namer,
        mark: vec![usize::MAX; names.len()],
    };
    let groups = order
        .iter()
        .enumerate()
        .map(|(i, &(_, community))| assembly.group(i, community))
        .collect();
    attach(groups, &order)
}

struct Assembly<'a> {
    coupling: &'a Graph,
    names: &'a [&'a String],
    lots: &'a mut [Option<Parcel>],
    namer: &'a mut Names,
    /// Marks reuse each community's position, so they never need clearing.
    mark: Vec<usize>,
}

impl Assembly<'_> {
    /// The `i`th community in breadth-first order with its own files' lots.
    fn group(&mut self, i: usize, community: &Community) -> Group {
        for &node in &community.nodes {
            self.mark[node] = i;
        }
        let name = if i == 0 {
            String::new()
        } else {
            self.name(i, community)
        };
        for child in &community.children {
            for &node in &child.nodes {
                self.mark[node] = usize::MAX - 1;
            }
        }
        let files = community
            .nodes
            .iter()
            .filter(|&&node| self.mark[node] == i)
            .filter_map(|&node| Some((self.names[node].clone(), self.lots[node].take()?)))
            .collect();
        Group {
            cluster: i > 0,
            name,
            files,
            ..Group::default()
        }
    }

    /// Name from visible files. Local centers come first: the most coupling
    /// inside the community, with the same hub-normalized weights, not the most
    /// imported file overall.
    fn name(&mut self, i: usize, community: &Community) -> String {
        let mark = &self.mark;
        let inside = |node: usize| -> f64 {
            let weights = self.coupling.weights(node).iter();
            weights
                .filter(|&&(j, _)| mark[j] == i)
                .map(|&(_, w)| w)
                .sum()
        };
        let mut hubs: Vec<(f64, usize)> = community
            .nodes
            .iter()
            .filter(|&&node| self.lots[node].is_some())
            .map(|&node| (inside(node), node))
            .collect();
        if hubs.is_empty() {
            return String::new();
        }
        let files: Vec<&str> = hubs.iter().map(|&(_, n)| self.names[n].as_str()).collect();
        hubs.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let ranked: Vec<&str> = hubs.iter().map(|&(_, n)| self.names[n].as_str()).collect();
        self.namer.name(&files, &ranked)
    }
}

/// Children follow their parent, so a reverse walk completes each group before
/// attaching it. A group of one file is just that file.
fn attach(mut groups: Vec<Group>, order: &[(usize, &Community)]) -> Group {
    for i in (1..groups.len()).rev() {
        let mut group = std::mem::take(&mut groups[i]);
        let parent = &mut groups[order[i].0];
        group.groups.reverse();
        if group.groups.is_empty() && group.files.len() <= 1 {
            parent.files.extend(group.files.pop());
        } else if group.files.is_empty()
            && group.groups.len() == 1
            && let Some(mut only) = group.groups.pop()
        {
            // Members without lots can leave a wrapper around one community.
            only.name = group.name;
            parent.groups.push(only);
        } else {
            parent.groups.push(group);
        }
    }
    let mut tree = std::mem::take(&mut groups[0]);
    tree.groups.reverse();
    tree
}

/// Paths and folder names that a community name must not repeat. A folder
/// row shows only its last segment, so that segment is taken too.
fn collect_keys(folders: &Group, keys: &mut Vec<String>) {
    let mut stack = vec![folders];
    while let Some(group) = stack.pop() {
        keys.push(group.name.clone());
        if let Some((_, last)) = group.name.rsplit_once('/') {
            keys.push(last.into());
        }
        keys.extend(group.files.iter().map(|(path, _)| path.clone()));
        stack.extend(group.groups.iter());
    }
}

fn keep(root: &mut Group) {
    let mut stack = vec![root];
    while let Some(group) = stack.pop() {
        group.keep = true;
        stack.extend(group.groups.iter_mut());
    }
}

fn adjacency(graph: &ImportGraph, names: &[&String]) -> (Vec<Vec<usize>>, Vec<usize>) {
    let indices: BTreeMap<_, _> = names
        .iter()
        .enumerate()
        .map(|(i, name)| (name.as_str(), i))
        .collect();
    let mut edges = vec![BTreeSet::new(); names.len()];
    let mut counts = vec![0; names.len()];
    for edge in &graph.edges {
        if let (Some(&source), Some(&target)) = (
            indices.get(edge.source.as_str()),
            indices.get(edge.target.as_str()),
        ) && edges[source].insert(target)
        {
            counts[target] += 1;
        }
    }
    (
        edges.into_iter().map(|e| e.into_iter().collect()).collect(),
        counts,
    )
}
