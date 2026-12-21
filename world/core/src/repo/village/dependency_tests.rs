use super::{
    dependencies::Dependencies,
    grouping::{Group, Grouping, Parcel, Parcels},
    layout,
};
use crate::repo::connections::imports::wire::{ImportEdge, ImportGraph, ImportKind, ImportResponse};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

fn graph(files: &[&str], edges: &[(&str, &str)]) -> ImportGraph {
    ImportGraph {
        commit: "canonical".into(),
        files: files.iter().map(|s| (*s).into()).collect(),
        edges: edges
            .iter()
            .enumerate()
            .map(|(i, &(source, target))| ImportEdge {
                source: source.into(),
                target: target.into(),
                kind: match i % 3 {
                    0 => ImportKind::Runtime,
                    1 => ImportKind::TypeOnly,
                    _ => ImportKind::Structural,
                },
            })
            .collect(),
        coverage: Default::default(),
    }
}
fn grouping(graph: ImportGraph) -> Dependencies {
    Dependencies(Arc::new(ImportResponse::Ready(graph)))
}
fn parcels(files: impl IntoIterator<Item = String>) -> Parcels {
    files
        .into_iter()
        .map(|file| {
            (
                file,
                Parcel {
                    states: vec![(1, 0)],
                    loc: 7,
                    importers: None,
                },
            )
        })
        .collect()
}
/// Each file's group name and the path from the root to it.
fn groups_of(tree: &Group) -> BTreeMap<String, Vec<String>> {
    let mut result = BTreeMap::new();
    let mut stack = vec![(tree, Vec::new())];
    while let Some((group, path)) = stack.pop() {
        for (file, _) in &group.files {
            assert!(result.insert(file.clone(), path.clone()).is_none());
        }
        for child in &group.groups {
            let mut inner = path.clone();
            inner.push(child.name.clone());
            stack.push((child, inner));
        }
    }
    result
}

// Without hub normalization the module every file imports binds both subsystems
// into one district.
#[test]
fn shared_hub_keeps_subsystems_apart_and_names_follow_the_majority_folder() {
    let billing = ["invoice", "ledger", "tax", "refund", "dunning", "plan"]
        .map(|f| format!("src/billing/{f}.ts"));
    let chat = [
        "thread", "message", "composer", "presence", "typing", "emoji",
    ]
    .map(|f| format!("src/chat/{f}.ts"));
    let mut files: Vec<String> = billing.iter().chain(&chat).cloned().collect();
    // One outlier imported only from billing must not hide the billing folder.
    files.extend(["src/money/format.ts", "src/util/log.ts", "src/app.ts"].map(String::from));
    let mut edges: Vec<(String, String)> = Vec::new();
    for group in [&billing, &chat] {
        for (i, source) in group.iter().enumerate() {
            edges.push((source.clone(), group[(i + 1) % group.len()].clone()));
        }
    }
    edges.push((billing[0].clone(), "src/money/format.ts".into()));
    for source in files.iter().filter(|f| !f.ends_with("log.ts")) {
        edges.push((source.clone(), "src/util/log.ts".into()));
    }
    edges.push(("src/app.ts".into(), billing[0].clone()));
    edges.push(("src/app.ts".into(), chat[0].clone()));
    let refs: Vec<_> = edges
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let names: Vec<_> = files.iter().map(String::as_str).collect();
    let graph = graph(&names, &refs);
    // An uncovered file keeps a folder row whose label is also `chat`.
    let mut all = graph.files.clone();
    all.push("docs/chat/guide.md".into());
    let tree = grouping(graph.clone()).tree(parcels(all));
    let groups = groups_of(&tree);
    let top = |file: &str| groups[file].first().cloned().unwrap_or_default();
    for file in &billing {
        assert_eq!(top(file), "billing");
    }
    assert_eq!(top("src/money/format.ts"), "billing");
    let chat_name = top(&chat[0]);
    for file in &chat {
        assert_eq!(top(file), chat_name);
    }
    // Inspector rows show a group's last segment; two `chat` rows look alike.
    let mut labels = BTreeSet::new();
    let mut stack: Vec<&Group> = tree.groups.iter().collect();
    while let Some(group) = stack.pop() {
        let label = group.name.rsplit('/').next().unwrap_or_default();
        assert!(labels.insert(label.to_owned()), "{label} shown twice");
        stack.extend(&group.groups);
    }
}

// The old lead was the most imported file, which named a cross-layer feature
// after a shared leaf rather than the module that ties it together.
#[test]
fn cross_layer_community_takes_its_local_center_and_isolated_files_keep_folders() {
    let graph = graph(
        &[
            "api/checkout.ts",
            "db/cart.ts",
            "ui/cart_view.ts",
            "pay/stripe.ts",
            "mail/receipt.ts",
            "tools/alone.ts",
            "tools/also_alone.ts",
        ],
        &[
            ("api/checkout.ts", "db/cart.ts"),
            ("api/checkout.ts", "ui/cart_view.ts"),
            ("api/checkout.ts", "pay/stripe.ts"),
            ("api/checkout.ts", "mail/receipt.ts"),
            ("ui/cart_view.ts", "db/cart.ts"),
            ("pay/stripe.ts", "db/cart.ts"),
            ("mail/receipt.ts", "pay/stripe.ts"),
        ],
    );
    // In a repository-sized graph a small feature is not worth splitting.
    let mut graph = graph;
    let ring: Vec<String> = (0..16).map(|i| format!("lib/ring/{i}.ts")).collect();
    for (i, file) in ring.iter().enumerate() {
        graph.files.push(file.clone());
        graph.edges.push(ImportEdge {
            source: file.clone(),
            target: ring[(i + 1) % ring.len()].clone(),
            kind: ImportKind::Runtime,
        });
    }
    let tree = grouping(graph.clone()).tree(parcels(graph.files.clone()));
    let groups = groups_of(&tree);
    for file in &graph.files[..5] {
        assert_eq!(groups[file], ["checkout"], "{file}");
    }
    assert_eq!(groups["tools/alone.ts"], ["tools"]);
}

#[test]
fn dependency_lots_count_distinct_direct_importers_across_all_edge_kinds() {
    let graph = graph(
        &["a", "b", "c", "shared", "alone"],
        &[
            ("a", "shared"),
            ("b", "shared"),
            ("c", "shared"),
            ("a", "shared"),
        ],
    );
    let mut parcels = parcels(graph.files.clone());
    parcels.insert(
        "docs/guide.md".into(),
        Parcel {
            states: vec![(1, 0)],
            ..Default::default()
        },
    );
    let atlas = layout::build(grouping(graph).tree(parcels));
    let tiles = serde_json::to_value(&atlas.tiles).unwrap();
    for lot in tiles
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|tile| tile["lots"].as_array().unwrap())
    {
        assert_eq!(
            lot["importers"],
            if lot["path"] == "shared" { 3 } else { 0 }
        );
    }
}

#[test]
fn dependency_parcel_partition_and_serialized_tiles_are_order_independent() {
    // Property probe over a fixed offline fixture, varying graph edges, covered
    // nodes and excluded parcels. Historical and live-only paths remain present once.
    let paths: Vec<_> = (0..12)
        .map(|i| format!("src/{i}.ts"))
        .chain([
            "docs/nested/guide.md".into(),
            "config/tool.json".into(),
            "README.md".into(),
            "retired/old.ts".into(),
        ])
        .collect();
    for seed in 0..48_u64 {
        let mut graph = varied_graph(seed, &paths);
        // Include a graph node without a parcel, which still couples its neighbors.
        let parcels = parcels(paths.iter().filter(|p| p.as_str() != "src/3.ts").cloned());
        let grouping = grouping(graph.clone());
        let tree = grouping.tree(parcels.clone());
        let docs = tree
            .groups
            .iter()
            .find(|group| group.name == "docs")
            .unwrap();
        assert_eq!(docs.groups[0].name, "docs/nested");
        let atlas = layout::build(tree);
        let leaves: Vec<_> = atlas
            .tiles
            .iter()
            .flat_map(|tile| tile.lots.iter().map(|lot| lot.path.clone()))
            .collect();
        assert_eq!(leaves.len(), parcels.len());
        assert_eq!(
            leaves.into_iter().collect::<BTreeSet<_>>(),
            parcels.keys().cloned().collect()
        );
        for path in parcels.keys() {
            let route = atlas.locate(path, &grouping);
            assert!(
                atlas.tiles[route[0]]
                    .lots
                    .iter()
                    .any(|lot| &lot.path == path)
            );
        }
        graph.files.reverse();
        graph.edges.reverse();
        let shuffled = layout::build(
            super::dependencies::Dependencies(Arc::new(ImportResponse::Ready(graph))).tree(parcels),
        );
        assert_eq!(
            serde_json::to_vec(&atlas.root).unwrap(),
            serde_json::to_vec(&shuffled.root).unwrap()
        );
        assert_eq!(
            serde_json::to_vec(&atlas.tiles).unwrap(),
            serde_json::to_vec(&shuffled.tiles).unwrap()
        );
    }
}

fn varied_graph(seed: u64, paths: &[String]) -> ImportGraph {
    let mut state = seed + 1;
    let mut next = || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        state >> 32
    };
    let files: Vec<_> = paths[..12]
        .iter()
        .filter(|_| next() % 4 != 0)
        .cloned()
        .collect();
    let mut graph = graph(&files.iter().map(String::as_str).collect::<Vec<_>>(), &[]);
    for source in &files {
        for target in &files {
            if next() % 7 == 0 {
                graph.edges.push(ImportEdge {
                    source: source.clone(),
                    target: target.clone(),
                    kind: ImportKind::Runtime,
                });
            }
        }
    }
    graph
}
