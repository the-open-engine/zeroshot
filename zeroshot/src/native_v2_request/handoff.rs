//! Trusted transfer and parent-side integration of isolated Git workspaces.

use openengine_cluster_protocol::{GraphNode, NodeName, NodeRuntimeBinding, RuntimePlan};
use std::collections::BTreeMap;

pub(crate) fn reconciliation_binding<'a>(
    root: &'a GraphNode,
    runtime: &'a RuntimePlan,
) -> Option<&'a NodeRuntimeBinding> {
    let config = &runtime.global_agents().handoff_reconciliation;
    config.validate().ok()?;
    if let Some(binding) = runtime.handoff_reconciliation_runtime() {
        return Some(binding);
    }
    let node = config
        .source_node
        .as_ref()
        .or_else(|| first_agent(root, runtime.nodes(), false))
        .or_else(|| first_agent(root, runtime.nodes(), true))?;
    runtime
        .nodes()
        .get(node)
        .filter(|binding| matches!(binding, NodeRuntimeBinding::Agent { .. }))
}

pub(crate) fn first_agent<'a>(
    node: &'a GraphNode,
    bindings: &BTreeMap<NodeName, NodeRuntimeBinding>,
    verifiers: bool,
) -> Option<&'a NodeName> {
    let agent = matches!(
        bindings.get(node.name()),
        Some(NodeRuntimeBinding::Agent { .. })
    );
    match node {
        GraphNode::Step(step) if agent && !verifiers => return Some(&step.name),
        GraphNode::Verifier(verifier) if agent && verifiers && verifier.instructions.is_some() => {
            return Some(&verifier.name);
        }
        _ => {}
    }
    openengine_cluster_server::graph_verifier::graph_node_children(node)
        .into_iter()
        .find_map(|child| first_agent(child, bindings, verifiers))
}

/// First node that publishes its parent's checkout, optionally restricted to returning handoffs.
#[must_use]
pub fn publishing_node(root: &GraphNode, returning: bool) -> Option<&NodeName> {
    if let GraphNode::Verifier(node) = root
        && let Some(launch) = &node.launch
        && let openengine_cluster_protocol::LaunchWorkspace::ParentCheckout { return_changes } =
            launch.workspace
        && (!returning || return_changes)
    {
        return Some(&node.name);
    }
    openengine_cluster_server::graph_verifier::graph_node_children(root)
        .into_iter()
        .find_map(|child| publishing_node(child, returning))
}

mod git;
pub mod hosted;
mod reconciliation;
mod repair;
mod transfer;
pub use transfer::{LocalTransfer, authorize_return};
pub use reconciliation::reconcile;
pub use transfer::ReturnAuthority;
pub(crate) mod delivery;

use crate::execution::platform::{self, FileAccess};
use serde::{Serialize, de::DeserializeOwned};
use std::path::Path;

fn error(value: impl std::fmt::Display) -> String {
    value.to_string()
}

fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    match platform::private_file(path, FileAccess::Read) {
        Ok(file) => serde_json::from_reader(file).map(Some).map_err(error),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(error(e)),
    }
}

fn save(path: &Path, record: &impl Serialize) -> Result<(), String> {
    let parent = path.parent().ok_or("missing hand-off storage")?;
    let temporary = parent.join(uuid::Uuid::now_v7().to_string());
    let mut file = platform::private_file(&temporary, FileAccess::CreateNew).map_err(error)?;
    serde_json::to_writer(&mut file, record).map_err(error)?;
    file.sync_all().map_err(error)?;
    drop(file);
    platform::commit_file(&temporary, path, parent).map_err(error)
}

fn digest(value: &impl Serialize) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(error)?)
    ))
}

#[cfg(all(test, unix))]
mod tests;
