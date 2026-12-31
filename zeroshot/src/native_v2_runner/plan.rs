use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NodeRole {
    Worker,
    Verifier,
    GitDelivery,
    CommentDelivery,
}

pub(super) struct ResolvedNodePlan {
    pub(super) software_worker: bool,
    pub(super) role: NodeRole,
    pub(super) response: NodeResponseContract,
    pub(super) provider_session_slot: u64,
}

#[derive(Clone, Debug)]
struct PlannedNode {
    software_worker: bool,
    worker: WorkerRef,
    instructions: Option<openengine_cluster_protocol::NodeInstructions>,
    binding: NodeRuntimeBinding,
    role: NodeRole,
    response: NodeResponseContract,
    provider_session_slot: u64,
}

/// Immutable authority for execution role and runtime binding, derived from admitted input.
#[derive(Clone, Debug)]
pub(super) struct NodeRolePlan {
    pub(super) delivery_forge: Option<Arc<openengine_cluster_protocol::SourceForgeIdentity>>,
    nodes: Arc<BTreeMap<NodeName, PlannedNode>>,
}

impl NodeRolePlan {
    pub(super) fn from_admitted(admitted: &AdmittedRun) -> Result<Self, NodeRunnerError> {
        let mut nodes = BTreeMap::new();
        collect_planned_nodes(
            &admitted.graph.root,
            admitted.runtime.nodes(),
            &mut nodes,
            None,
        )?;
        if nodes.len() != admitted.runtime.nodes().len() {
            return Err(NodeRunnerError::InvalidRole);
        }
        for (index, planned) in nodes.values_mut().enumerate() {
            planned.provider_session_slot =
                u64::try_from(index + 1).map_err(|_| NodeRunnerError::InvalidRole)?;
        }
        let delivery_forge = admitted
            .source
            .as_ref()
            .and_then(|source| source.remote.as_ref())
            .and_then(|remote| remote.forge.as_ref())
            .cloned()
            .map(Arc::new);
        Ok(Self {
            delivery_forge,
            nodes: Arc::new(nodes),
        })
    }

    pub(super) fn binding(&self, node: &NodeName) -> Option<&NodeRuntimeBinding> {
        self.nodes.get(node).map(|planned| &planned.binding)
    }

    pub(super) fn resolve(
        &self,
        invocation: &NodeInvocation,
    ) -> Result<ResolvedNodePlan, NodeRunnerError> {
        let planned = self
            .nodes
            .get(&invocation.reference.node)
            .ok_or(NodeRunnerError::InvalidRole)?;
        if planned.worker != invocation.worker
            || planned.instructions != invocation.instructions
            || planned.binding != invocation.binding
        {
            return Err(NodeRunnerError::InvalidRole);
        }
        Ok(ResolvedNodePlan {
            software_worker: planned.software_worker,
            role: planned.role,
            response: planned.response.clone(),
            provider_session_slot: planned.provider_session_slot,
        })
    }
}

fn collect_planned_nodes(
    node: &GraphNode,
    bindings: &BTreeMap<NodeName, NodeRuntimeBinding>,
    nodes: &mut BTreeMap<NodeName, PlannedNode>,
    namespace: Option<&NodeName>,
) -> Result<(), NodeRunnerError> {
    if let Some((name, worker, instructions, binding, role, response)) =
        planned_executable(node, bindings)?
    {
        if nodes
            .insert(
                name.clone(),
                PlannedNode {
                    software_worker: worker.as_str() == response::SOFTWARE_WORKER_REF
                        || namespace.is_some_and(|namespace| {
                            worker.as_str() == crate::native_v2_admission::profile_expansion::qualified_worker_reference(
                                namespace, response::SOFTWARE_WORKER_REF,
                            )
                        }),
                    worker: worker.clone(),
                    instructions: instructions.cloned(),
                    binding: binding.clone(),
                    role,
                    response,
                    provider_session_slot: 0,
                },
            )
            .is_some()
        {
            return Err(NodeRunnerError::InvalidRole);
        }
    }
    let namespace = match node {
        GraphNode::Profile(profile) => Some(&profile.name),
        _ => namespace,
    };
    for child in openengine_cluster_server::graph_verifier::graph_node_children(node) {
        collect_planned_nodes(child, bindings, nodes, namespace)?;
    }
    Ok(())
}

type PlannedExecutable<'a> = (
    &'a NodeName,
    &'a WorkerRef,
    Option<&'a openengine_cluster_protocol::NodeInstructions>,
    &'a NodeRuntimeBinding,
    NodeRole,
    NodeResponseContract,
);

fn planned_executable<'a>(
    node: &'a GraphNode,
    bindings: &'a BTreeMap<NodeName, NodeRuntimeBinding>,
) -> Result<Option<PlannedExecutable<'a>>, NodeRunnerError> {
    match node {
        GraphNode::Step(step) => planned_step(step, bindings).map(Some),
        GraphNode::Verifier(verifier) => planned_verifier(verifier, bindings).map(Some),
        _ => Ok(None),
    }
}

fn planned_step<'a>(
    step: &'a openengine_cluster_protocol::StepNode,
    bindings: &'a BTreeMap<NodeName, NodeRuntimeBinding>,
) -> Result<PlannedExecutable<'a>, NodeRunnerError> {
    let binding = bindings
        .get(&step.name)
        .ok_or(NodeRunnerError::InvalidRole)?;
    let instructions = match binding {
        NodeRuntimeBinding::Agent { .. } => Some(
            step.instructions
                .as_ref()
                .ok_or(NodeRunnerError::InvalidRole)?,
        ),
        NodeRuntimeBinding::Script { .. } if step.instructions.is_none() => None,
        _ => return Err(NodeRunnerError::InvalidRole),
    };
    Ok((
        &step.name,
        &step.worker,
        instructions,
        binding,
        NodeRole::Worker,
        NodeResponseContract::Worker {
            output: step.output.clone(),
        },
    ))
}

fn planned_verifier<'a>(
    verifier: &'a openengine_cluster_protocol::VerifierNode,
    bindings: &'a BTreeMap<NodeName, NodeRuntimeBinding>,
) -> Result<PlannedExecutable<'a>, NodeRunnerError> {
    let binding = bindings
        .get(&verifier.name)
        .ok_or(NodeRunnerError::InvalidRole)?;
    let (role, instructions) = planned_verifier_role(verifier, binding)?;
    Ok((
        &verifier.name,
        &verifier.worker,
        instructions,
        binding,
        role,
        NodeResponseContract::Verifier {
            output: verifier.output.clone(),
            signals: verifier.signals.clone(),
            diagnostic: verifier.diagnostic.clone(),
        },
    ))
}

fn planned_verifier_role<'a>(
    verifier: &'a openengine_cluster_protocol::VerifierNode,
    binding: &NodeRuntimeBinding,
) -> Result<
    (
        NodeRole,
        Option<&'a openengine_cluster_protocol::NodeInstructions>,
    ),
    NodeRunnerError,
> {
    match binding {
        NodeRuntimeBinding::IssueDelivery { .. }
        | NodeRuntimeBinding::Request {}
        | NodeRuntimeBinding::Script { .. }
            if verifier.instructions.is_none() =>
        {
            Ok((NodeRole::Verifier, None))
        }
        NodeRuntimeBinding::IssueDelivery { .. }
        | NodeRuntimeBinding::Request {}
        | NodeRuntimeBinding::Script { .. } => Err(NodeRunnerError::InvalidRole),
        NodeRuntimeBinding::Agent { .. } | NodeRuntimeBinding::Decision { .. } => Ok((
            NodeRole::Verifier,
            Some(
                verifier
                    .instructions
                    .as_ref()
                    .ok_or(NodeRunnerError::InvalidRole)?,
            ),
        )),
        NodeRuntimeBinding::GitDelivery { .. } if verifier.instructions.is_none() => {
            Ok((NodeRole::GitDelivery, None))
        }
        NodeRuntimeBinding::GitDelivery { .. } => Err(NodeRunnerError::InvalidRole),
        NodeRuntimeBinding::CommentDelivery { .. } if verifier.instructions.is_none() => {
            Ok((NodeRole::CommentDelivery, None))
        }
        NodeRuntimeBinding::CommentDelivery { .. } => Err(NodeRunnerError::InvalidRole),
    }
}
