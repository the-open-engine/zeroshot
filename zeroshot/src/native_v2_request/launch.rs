//! Shared supervisor-to-controller invocation contract. The authenticated host supplies
//! physical ownership. The visit identifies one logical dispatch across continuations.
use async_trait::async_trait;
use openengine_cluster_protocol::{
    ExecutionRef, LaunchChoice, NodeName, RunId, RunLaunch, RunRelationship,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LaunchVisit {
    pub parent_run_id: RunId,
    pub execution: ExecutionRef,
    pub node: NodeName,
    pub kind: RunRelationship,
    pub choice: LaunchChoice,
    pub launch: RunLaunch,
    pub input: Value,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    deny_unknown_fields,
    tag = "status",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum LaunchReply {
    /// The authenticated runner must finish staging inputs before admission.
    UploadInputs,
    Accepted {
        run_id: RunId,
    },
    Succeeded {
        run_id: RunId,
        output: Value,
    },
    Failed {
        run_id: RunId,
        reason: String,
    },
    Refused {
        reason: String,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum LaunchError {
    #[error("controller does not support run invocation")]
    Unsupported,
    #[error("hand-off reconciliation failed")]
    Reconciliation,
    #[error("run controller temporarily unavailable")]
    Unavailable,
    #[error("obsolete run controller or visit")]
    Obsolete,
}

/// Both private callbacks are bound to the same enrolled runner and Cloud assignment.
pub trait RegisteredController:
    RunLaunchController + super::handoff::hosted::GitLaunchPort
{
}

pub type LaunchFactory =
    std::sync::Arc<dyn Fn(&RunId) -> std::sync::Arc<dyn RegisteredController> + Send + Sync>;

/// Run-scoped capabilities for reconciliation. The supervisor owns the current
/// execution identity even when a retained visit came from an earlier attempt.
#[derive(Clone)]
pub struct Reconciliation {
    pub(crate) run_id: RunId,
    pub(crate) ledger: std::sync::Arc<dyn crate::v2_run_ledger::RunLedger>,
    pub(crate) cancellation: tokio::sync::watch::Receiver<bool>,
}

#[async_trait]
pub trait RunLaunchController: Send + Sync {
    /// Optional private transfer channel for a registered parent.
    fn registered_files(&self) -> Option<&dyn crate::native_v2_files::launch::RegisteredFiles> {
        None
    }

    /// Submit once or observe the immutable receipt for this exact execution.
    async fn sync(&self, visit: &LaunchVisit) -> Result<LaunchReply, LaunchError>;
    /// Apply successful returns selected by the reducer, in deterministic graph order.
    async fn reconcile(
        &self,
        retained: &[LaunchVisit],
        _context: Reconciliation,
    ) -> Result<(), LaunchError> {
        if retained.is_empty() {
            Ok(())
        } else {
            Err(LaunchError::Unsupported)
        }
    }
    /// Invalidate an attached visit before requesting cancellation.
    async fn abandon(&self, visit: &LaunchVisit) -> Result<(), LaunchError>;
}

use openengine_cluster_protocol::{
    GraphNode, GraphSpec, LaunchWorkspace, VerifierNode, PayloadType, FieldName, WorkerOutcome,
    EnumLabel, RecordField,
};
use openengine_cluster_server::graph_verifier::graph_node_children;
use crate::v2_run_ledger::RunEvent;

#[must_use]
pub fn nodes(root: &GraphNode) -> Vec<&VerifierNode> {
    match root {
        GraphNode::Verifier(v) if v.launch.is_some() => vec![v],
        _ => graph_node_children(root)
            .into_iter()
            .flat_map(nodes)
            .collect(),
    }
}

/// Rebuild the visit from a durable dispatch, including its original opaque identity.
pub fn dispatch_visit(
    parent: &RunId,
    root: &GraphNode,
    event: &RunEvent,
) -> Result<LaunchVisit, String> {
    let RunEvent::NodeStarted {
        reference, input, ..
    } = event
    else {
        return Err("expected a node start".into());
    };
    from_execution(parent, root, reference, input)
}

pub(crate) fn from_execution(
    parent: &RunId,
    root: &GraphNode,
    reference: &crate::native_v2_contract::ExecutionRef,
    input: &Value,
) -> Result<LaunchVisit, String> {
    let node =
        crate::native_v2_request::find(root, &reference.node).ok_or("unknown launch node")?;
    visit(parent, &reference.public_execution()?, node, input)
}

fn accepts_empty_record(schema: &PayloadType) -> bool {
    matches!(schema, PayloadType::Record { fields } if fields.values().all(|field| !field.required))
}

/// Materialize an omitted input before file staging and submission on either controller.
pub fn child_input(schema: &PayloadType, input: &Value) -> Value {
    if input.is_null() && accepts_empty_record(schema) {
        serde_json::json!({})
    } else {
        input.clone()
    }
}

pub fn visit(
    parent: &RunId,
    execution: &ExecutionRef,
    node: &VerifierNode,
    bound: &Value,
) -> Result<LaunchVisit, String> {
    let launch = node.launch.as_deref().ok_or("missing launch declaration")?;
    let kind = RunRelationship::from_worker(node.worker.as_str()).ok_or("not a run invocation")?;
    let empty = serde_json::json!({});
    let bound = if bound.is_null() && matches!(node.input, PayloadType::Record { .. }) {
        &empty
    } else {
        bound
    };
    node.input
        .validate_value(bound)
        .map_err(|_| "invalid launch input")?;
    let profile = bound
        .get("profile")
        .and_then(Value::as_str)
        .unwrap_or(launch.profile.as_str());
    let environment = bound
        .get("environment")
        .and_then(Value::as_str)
        .unwrap_or(launch.environment.as_str());
    let (profile, environment) = launch
        .candidates()
        .find(|(p, e)| p.as_str() == profile && e.as_str() == environment)
        .ok_or("profile and environment pair was not admitted")?;
    Ok(LaunchVisit {
        parent_run_id: parent.clone(),
        execution: execution.clone(),
        node: node.name.clone(),
        kind,
        choice: LaunchChoice {
            profile: profile.clone(),
            environment: environment.clone(),
        },
        launch: launch.clone(),
        input: bound.get("input").cloned().unwrap_or(Value::Null),
    })
}

fn label(kind: RunRelationship) -> &'static str {
    match kind {
        RunRelationship::Handoff => "succeeded",
        RunRelationship::Trigger => "accepted",
    }
}

pub(crate) fn outcome(
    kind: RunRelationship,
    output: Value,
) -> Result<WorkerOutcome, openengine_cluster_protocol::ContractValueError> {
    Ok(WorkerOutcome::Verifier {
        output,
        signals: [(FieldName::new("launch")?, EnumLabel::new(label(kind))?)].into(),
        diagnostic: serde_json::json!({"message":label(kind)}),
        artifacts: Vec::new(),
    })
}

pub(crate) fn validate_declaration(node: &VerifierNode) -> Result<(), String> {
    let Some(kind) = RunRelationship::from_worker(node.worker.as_str()) else {
        return if node.launch.is_some() {
            Err("launch requires a Handoff or Trigger worker".into())
        } else {
            Ok(())
        };
    };
    let launch = node
        .launch
        .as_deref()
        .ok_or("a launch declaration is required")?;
    if node.timeout_ms.is_some()
        || !node.artifacts.is_empty()
        || node.instructions.is_some()
        || node.attempts.get() != 1
    {
        return Err("launch requires one attempt and forbids instructions, timeoutMs and verifier artifacts".into());
    }
    if !matches!(&node.input, PayloadType::Null)
        && !matches!(&node.input,PayloadType::Record{fields} if fields.iter().all(|(name,field)| match name.as_str(){
            "profile"|"environment"=> matches!(field.value_type,PayloadType::String | PayloadType::Enum{..}),
            "input"=>true,
            _=>false
        }))
    {
        return Err("launch input permits only profile, environment and input".into());
    }
    if serde_json::to_value(&node.signals).ok() != Some(serde_json::json!({"launch":[label(kind)]}))
        || crate::native_v2_wait::diagnostic_schema().ok().as_ref() != Some(&node.diagnostic)
    {
        return Err(format!(
            "launch requires the {} signal and message diagnostic",
            label(kind)
        ));
    }
    if launch
        .candidates()
        .collect::<std::collections::BTreeSet<_>>()
        .len()
        != launch.choices.len() + 1
    {
        return Err("duplicate launch profile/environment pair".into());
    }
    if let LaunchWorkspace::Repository {
        repository,
        branch,
        revision,
    } = &launch.workspace
        && (repository.trim().is_empty()
            || branch.is_some() && revision.is_some()
            || branch.as_deref().is_some_and(|s| s.trim().is_empty())
            || revision.as_deref().is_some_and(|s| {
                !matches!(s.len(), 40 | 64) || !s.bytes().all(|b| b.is_ascii_hexdigit())
            }))
    {
        return Err(
            "repository requires an authorized source and at most one branch or full commit".into(),
        );
    }
    if kind == RunRelationship::Trigger
        && (launch.workspace.returns_changes()
            || !launch.artifacts.is_empty()
            || !matches!(&node.output,PayloadType::Record{fields} if fields.len()==1 && fields.iter().any(|(name,field)|name.as_str()=="runId"&&field.required&&field.value_type==PayloadType::String)))
    {
        return Err("Trigger returns only a required string runId".into());
    }
    Ok(())
}

/// Validate each frozen candidate before admitting the parent. Nested profiles own
/// separate terminal values, so their success nodes do not enter this contract.
pub fn validate_child(node: &VerifierNode, graph: &GraphSpec) -> Result<(), String> {
    validate_declaration(node)?;
    let launch = node.launch.as_deref().ok_or("missing launch declaration")?;
    let input = match &node.input {
        PayloadType::Record { fields } => fields
            .iter()
            .find(|(k, _)| k.as_str() == "input")
            .map(|(_, f)| &f.value_type),
        _ => None,
    };
    if !input
        .unwrap_or(&PayloadType::Null)
        .is_subtype_of(&graph.initial_input)
        && !(input.is_none() && accepts_empty_record(&graph.initial_input))
    {
        return Err("bound child input does not match its initialInput".into());
    }
    if launch.workspace.returns_changes() {
        let mut modes = Vec::new();
        collect_delivery(&graph.root, &mut modes);
        if modes != [crate::native_v2_delivery::DeliveryMode::Push] {
            return Err("checkout and return requires exactly one push-only child delivery".into());
        }
    }
    if node.worker.as_str() == openengine_cluster_protocol::TRIGGER_WORKER_REF {
        return Ok(());
    }
    let mut exits = Vec::new();
    collect_success(&graph.root, &mut exits);
    if exits.is_empty() {
        return Err("handoff child requires an explicit success".into());
    }
    for exit in exits {
        let mut output = exit.output.clone();
        if !launch.artifacts.is_empty() {
            if output == PayloadType::Null {
                output = PayloadType::Record {
                    fields: Default::default(),
                };
            }
            let PayloadType::Record { fields } = &mut output else {
                return Err("returning artifacts requires null or record child output".into());
            };
            for name in &launch.artifacts {
                if !exit.artifacts.contains_key(name)
                    || fields
                        .insert(
                            name.clone(),
                            RecordField {
                                required: true,
                                value_type: PayloadType::Filepath,
                            },
                        )
                        .is_some()
                {
                    return Err(format!("missing or ambiguous return artifact {name}"));
                }
            }
        }
        if !output.is_subtype_of(&node.output) {
            return Err(format!(
                "child exit {} does not match handoff output",
                exit.name
            ));
        }
    }
    Ok(())
}

fn collect_success<'a>(
    root: &'a GraphNode,
    out: &mut Vec<&'a openengine_cluster_protocol::SucceedNode>,
) {
    match root {
        GraphNode::Succeed(node) => out.push(node),
        GraphNode::Profile(_) => {}
        _ => {
            for child in graph_node_children(root) {
                collect_success(child, out);
            }
        }
    }
}
fn collect_delivery(root: &GraphNode, out: &mut Vec<crate::native_v2_delivery::DeliveryMode>) {
    if let GraphNode::Verifier(node) = root
        && let Some(mode) = crate::native_v2_delivery::DeliveryMode::from_worker(&node.worker)
    {
        out.push(mode);
    }
    for child in graph_node_children(root) {
        collect_delivery(child, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn omitted_child_input_defaults_only_for_records_without_required_fields() {
        let mut record =
            json!({"kind":"record","fields":{"task":{"type":{"kind":"string"},"required":false}}});
        let optional: PayloadType =
            serde_json::from_value(record.clone()).expect("optional record");
        assert_eq!(child_input(&optional, &Value::Null), json!({}));
        let supplied = json!({"task":"test"});
        assert_eq!(child_input(&optional, &supplied), supplied);
        record["fields"]["task"]["required"] = json!(true);
        let required: PayloadType = serde_json::from_value(record).expect("required record");
        assert_eq!(child_input(&required, &Value::Null), Value::Null);
        assert_eq!(child_input(&PayloadType::Null, &Value::Null), Value::Null);
    }
}
