//! Match a checkout's declared graphs to admitted definitions, without publishing
//! their prompts, bindings, runtime configuration, or checkout-relative paths.
use super::{children, graph_nodes};
use crate::{
    world::schema::{self, GraphEdge, GraphProfile},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const FILE_LIMIT: u64 = 2 * 1024 * 1024;
const REPO_LIMIT: u64 = 8 * 1024 * 1024;
const MAX_ENTRIES: usize = 256;
const MAX_PROFILES: usize = 32;
const MAX_EDGES: usize = 512;

// Source files and the CLI serialize the same GraphSpec with different key
// order and explicit vs omitted null optionals. Preserve array order. Admission
// can bind a loop limit from the run's own input without changing the profile.
fn normalize(graph: &mut Value) {
    match graph {
        Value::Object(object) => {
            object.retain(|_, value| !value.is_null());
            if object.get("kind").and_then(Value::as_str) == Some("loop")
                && object
                    .get("maxIterationsInput")
                    .is_some_and(Value::is_array)
            {
                object.remove("maxIterations");
            }
            // Label sets are ordered by the protocol on deserialization.
            if object.get("kind").and_then(Value::as_str) == Some("enum") {
                sort_labels(object.get_mut("values"));
            }
            sort_labels(object.get_mut("labels"));
            if let Some(signals) = object.get_mut("signals").and_then(Value::as_object_mut) {
                signals.values_mut().for_each(|set| sort_labels(Some(set)));
            }
            object.sort_keys();
            object.values_mut().for_each(normalize);
        }
        Value::Array(array) => array.iter_mut().for_each(normalize),
        _ => {}
    }
}

fn sort_labels(set: Option<&mut Value>) {
    if let Some(values) = set.and_then(Value::as_array_mut) {
        values.sort_unstable_by(|a, b| a.as_str().cmp(&b.as_str()));
    }
}

pub(super) fn graph_id(graph: &Value) -> String {
    let mut canonical = graph.clone();
    normalize(&mut canonical);
    format!("{:x}", Sha256::digest(canonical.to_string()))
}

/// The executable structure alone: node names, kinds and stages, and control-flow
/// edges. Editing a prompt, script or policy keeps it, so in-flight runs still match.
fn fingerprint(nodes: &[Value], edges: &Edges) -> String {
    let mut shape: Vec<_> = nodes
        .iter()
        .map(|n| (n["name"].as_str(), n["kind"].as_str(), n["stage"].as_u64()))
        .collect();
    shape.sort_unstable();
    format!(
        "{:x}",
        Sha256::digest(serde_json::json!([shape, edges]).to_string())
    )
}

/// Topology of an admitted definition whose executable nodes were already projected.
pub(super) fn topology_id(root: &Value, nodes: &[Value]) -> Option<String> {
    let mut edges = Edges::new();
    flow(root, &mut edges)?;
    Some(fingerprint(nodes, &edges))
}

fn directory(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|meta| meta.is_dir())
}

fn candidates(root: &Path) -> Option<Vec<PathBuf>> {
    let base = root.join(".zeroshot");
    let profiles = base.join("profiles");
    if !directory(&base) || !directory(&profiles) {
        return None;
    }
    let mut dirs = Vec::new();
    for (index, item) in fs::read_dir(profiles).ok()?.enumerate() {
        if index >= MAX_ENTRIES {
            return None;
        }
        let entry = item.ok()?;
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            dirs.push(entry.path());
        }
    }
    dirs.sort();
    Some(dirs)
}

fn read(path: &Path, remaining: &mut u64) -> Option<Value> {
    let metadata = path.symlink_metadata().ok()?;
    let bound = FILE_LIMIT.min(*remaining);
    if !metadata.is_file() || metadata.len() > bound {
        return None;
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).ok()?;
    let mut input = Vec::new();
    let size = file.take(bound + 1).read_to_end(&mut input).ok()? as u64;
    *remaining = remaining.saturating_sub(size);
    if size > bound {
        return None;
    }
    serde_json::from_slice(&input).ok()
}

/// Called once per town from the slow metadata worker, after the local map.
pub(crate) fn discover_typed(entry: &mut schema::Factory) {
    // Authored profiles need a checkout; bare repositories can still provide Git history.
    let root = entry
        .checkout_root
        .as_ref()
        .map(|root| root.as_deref())
        .unwrap_or(entry.repo_root.as_deref());
    let Some(paths) = root.and_then(|root| candidates(Path::new(root))) else {
        return;
    };
    let mut remaining = REPO_LIMIT;
    let profiles = paths
        .iter()
        .filter_map(|dir| {
            let name = dir.file_name()?.to_str()?;
            profile(name, &read(&dir.join("graph.json"), &mut remaining)?)
        })
        .take(MAX_PROFILES)
        .collect::<Vec<_>>();
    if !profiles.is_empty() {
        let existing = entry.graph_profiles.get_or_insert_with(Vec::new);
        for item in profiles {
            if existing.len() < MAX_PROFILES
                && !existing
                    .iter()
                    .any(|cur| cur.name == item.name && cur.graph_id == item.graph_id)
            {
                existing.push(item);
            }
        }
    }
}

fn label(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

fn display_name(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty() && trimmed.len() <= 128 && !trimmed.chars().any(char::is_control)
}

pub(super) fn profile(name: &str, graph: &Value) -> Option<GraphProfile> {
    if !label(name) {
        return None;
    }
    project_graph_profile(name, graph, None)
}

/// Project any Zeroshot `GraphSpec` JSON into a World `GraphProfile` foundry blueprint.
///
/// Accepts human display names (such as hosted Platform factory names) and optionally
/// annotates each station node with its configured runtime model from `runtime.nodes`.
pub fn project_graph_profile(
    name: &str,
    graph: &Value,
    runtime_nodes: Option<&Value>,
) -> Option<GraphProfile> {
    let root = graph.get("root")?;
    let mut nodes = vec![];
    let mut truncated = false;
    graph_nodes(root, 0, &mut nodes, &mut truncated);
    if truncated || nodes.is_empty() || !display_name(name) {
        return None;
    }
    let mut names = BTreeSet::new();
    if !nodes.iter().all(|node| {
        node["name"]
            .as_str()
            .is_some_and(|n| label(n) && names.insert(n))
    }) {
        return None;
    }
    if let Some(bindings) = runtime_nodes.and_then(Value::as_object) {
        for node in &mut nodes {
            if let Some(node_name) = node["name"].as_str()
                && let Some(model) = bindings
                    .get(node_name)
                    .and_then(|binding| binding.get("model"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            {
                node["model"] = Value::String(model.to_owned());
            }
        }
    }
    let mut edges = Edges::new();
    flow(root, &mut edges)?;
    let topology_id = fingerprint(&nodes, &edges);
    let edges = edges
        .into_iter()
        .map(|(from, to, repeat)| GraphEdge {
            from: from.to_owned(),
            to: to.to_owned(),
            r#loop: repeat.then_some(true),
            ..Default::default()
        })
        .collect();
    Some(GraphProfile {
        name: name.trim().into(),
        graph_id: graph_id(graph),
        topology_id: Some(topology_id),
        nodes: serde_json::from_value(Value::Array(nodes)).ok()?,
        edges,
        ..Default::default()
    })
}

// An executable path may pass straight through an empty map. A terminal
// result, on the other hand, never continues to the next station or retry.
#[derive(Default)]
struct Flow<'a> {
    first: Vec<&'a str>,
    last: Vec<&'a str>,
    bypass: bool,
}
type Edges<'a> = BTreeSet<(&'a str, &'a str, bool)>;

fn connect<'a>(
    edges: &mut Edges<'a>,
    from: &[&'a str],
    to: &[&'a str],
    repeat: bool,
) -> Option<()> {
    for &a in from {
        for &b in to {
            edges.insert((a, b, repeat));
            if edges.len() > MAX_EDGES {
                return None;
            }
        }
    }
    Some(())
}

fn sequence<'a>(node: &'a Value, edges: &mut Edges<'a>) -> Option<Flow<'a>> {
    let mut result = Flow {
        bypass: true,
        ..Default::default()
    };
    for child in children(node) {
        let next = flow(child, edges)?;
        connect(edges, &result.last, &next.first, false)?;
        if result.bypass {
            result.first.extend(next.first);
        }
        if !next.bypass {
            result.last.clear();
        }
        result.last.extend(next.last);
        result.bypass &= next.bypass;
    }
    Some(result)
}

fn branches<'a>(node: &'a Value, edges: &mut Edges<'a>) -> Option<Flow<'a>> {
    let mut result = Flow::default();
    let mut skipped = 0;
    let branches = children(node);
    let count = branches.len();
    for child in branches {
        let branch = flow(child, edges)?;
        result.first.extend(branch.first);
        result.last.extend(branch.last);
        skipped += usize::from(branch.bypass);
    }
    let required = match node["join"]["kind"].as_str() {
        Some("all") => count,
        Some("quorum") => node["join"]["count"].as_u64()? as usize,
        _ => 1,
    };
    result.bypass = skipped >= required;
    Some(result)
}

fn repeated<'a>(node: &'a Value, edges: &mut Edges<'a>) -> Option<Flow<'a>> {
    let mut body = flow(&node["body"], edges)?;
    if node["kind"] == "map" {
        body.bypass = true;
    } else if node["maxIterations"] != 1 || node["maxIterationsInput"].is_array() {
        connect(edges, &body.last, &body.first, true)?;
    }
    Some(body)
}

fn flow<'a>(node: &'a Value, edges: &mut Edges<'a>) -> Option<Flow<'a>> {
    match node["kind"].as_str() {
        Some("step" | "verifier") => {
            let name = node["name"].as_str()?;
            Some(Flow {
                first: vec![name],
                last: vec![name],
                bypass: false,
            })
        }
        Some("seq") => sequence(node, edges),
        Some("par" | "choice") => branches(node, edges),
        Some("loop" | "map") => repeated(node, edges),
        Some("profile") => flow(&node["body"], edges),
        Some("fail" | "succeed") => Some(Flow::default()),
        _ => None,
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
fn discover(entry: &mut Value) {
    if let Some(mut typed) = schema::field(entry) {
        discover_typed(&mut typed);
        *entry = schema::value(typed);
    }
}
