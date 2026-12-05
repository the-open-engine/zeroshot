use super::*;

/// Successful completion schemas in this scope, excluding nested profile calls.
#[must_use]
pub fn profile_completion_outputs(body: &GraphNode) -> Vec<&PayloadType> {
    match body {
        GraphNode::Succeed(node) => vec![&node.output],
        GraphNode::Profile(_) => Vec::new(),
        _ => child_nodes(body)
            .into_iter()
            .flat_map(profile_completion_outputs)
            .collect(),
    }
}

pub(super) fn collect_visible_descendant_names(
    branches: &NonEmptyVec<GraphNode>,
) -> BTreeSet<NodeName> {
    let mut names = BTreeSet::new();
    for branch in branches.as_slice() {
        collect_visible_names(branch, &mut names);
    }
    names
}

pub(super) fn collect_visible_names(node: &GraphNode, names: &mut BTreeSet<NodeName>) {
    names.insert(node.name().clone());
    if !matches!(node, GraphNode::Profile(_)) {
        for child in child_nodes(node) {
            collect_visible_names(child, names);
        }
    }
}

/// Returns the graph-visible children of `node` in authored order.
#[must_use]
pub fn child_nodes(node: &GraphNode) -> Vec<&GraphNode> {
    match node {
        GraphNode::Seq(group) => group.children.as_slice().iter().collect(),
        GraphNode::Choice(group) => group
            .branches
            .as_slice()
            .iter()
            .map(|branch| &branch.node)
            .chain(group.otherwise.iter().map(Box::as_ref))
            .collect(),
        GraphNode::Par(group) => group.branches.as_slice().iter().collect(),
        GraphNode::Loop(group) => vec![&group.body],
        GraphNode::Map(group) => vec![&group.body],
        GraphNode::Profile(profile) => profile.body.iter().map(Box::as_ref).collect(),
        GraphNode::Step(_)
        | GraphNode::Verifier(_)
        | GraphNode::Succeed(_)
        | GraphNode::Fail(_) => Vec::new(),
    }
}
