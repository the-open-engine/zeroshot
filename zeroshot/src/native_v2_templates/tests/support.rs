use openengine_cluster_testkit::fixture::run_size;
use std::collections::BTreeMap;

use openengine_cluster_protocol::{
    EnumLabel, FieldName, NodeName, NodeRuntimeBinding, PositiveInteger, ReasoningEffort,
    RuntimePlan, SessionScope, SourceBranchId, SourceRepositoryId, SourceRevisionId,
    ResolvedSource, WorkerErrorCode, WorkerOutcome,
};
use openengine_cluster_server::graph_verifier::graph_node_children;
use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::json;

use crate::full_v1_reducer::{
    DurableExecution, DurableExecutionState, ExecutionId, HistoryPosition, NodeInstanceId,
    StructuralOccurrence,
};
use crate::native_v2_contract::{CodexProvider, DeclaredConnections, ModelId};

use super::super::*;

pub(super) const REVIEW_CONTEXT: &str = "Shared candidate prepared; focused checks passed.";

pub(super) const CHANGE_TITLE: &str = "fix: repair checkout";
pub(super) const CHANGE_DESCRIPTION: &str = "Repair the checkout flow.";
pub(super) const REPAIRED_CHANGE_TITLE: &str = "fix: stabilize checkout";
pub(super) const REPAIRED_CHANGE_DESCRIPTION: &str =
    "Repair the checkout flow and stabilize its delivery checks.";

pub(super) fn executable_leaves(root: &GraphNode) -> Vec<&GraphNode> {
    let mut leaves = Vec::new();
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if matches!(node, GraphNode::Step(_) | GraphNode::Verifier(_)) {
            leaves.push(node);
        } else {
            pending.extend(graph_node_children(node));
        }
    }
    leaves
}

pub(super) fn assert_instruction_ownership(leaves: &[&GraphNode]) {
    for node in leaves {
        match node {
            GraphNode::Step(step) => assert!(step.instructions.is_some()),
            GraphNode::Verifier(verifier)
                if DeliveryMode::from_worker(&verifier.worker).is_some() =>
            {
                assert!(verifier.instructions.is_none());
            }
            GraphNode::Verifier(verifier) => assert!(verifier.instructions.is_some()),
            _ => assert!(
                matches!(node, GraphNode::Step(_) | GraphNode::Verifier(_)),
                "executable leaf helper returned a control node"
            ),
        }
    }
}

pub(super) fn runtime_for(
    template: BuiltinGraphTemplate,
    delivery: TemplateDelivery,
    leaves: &[&GraphNode],
) -> RuntimePlan {
    let mut nodes = leaves
        .iter()
        .filter(|node| match node {
            GraphNode::Verifier(verifier) => DeliveryMode::from_worker(&verifier.worker).is_none(),
            _ => true,
        })
        .map(|node| (node.name().clone(), agent_binding()))
        .collect::<BTreeMap<_, _>>();
    if let Some((name, binding)) = template.delivery_runtime_binding(delivery).assert_value() {
        nodes.insert(name, binding);
    }
    RuntimePlan::new(
        openengine_cluster_protocol::RuntimeLane::new("codex", (CodexProvider::OpenAi).name())
            .assert_value(),
        run_size("medium"),
        nodes,
    )
}

fn agent_binding() -> NodeRuntimeBinding {
    NodeRuntimeBinding::Agent {
        lane: None,
        model: ModelId::new("gpt-5.6").assert_value(),
        effort: Some(ReasoningEffort::Max),
        harness_config: None,
        context_window: None,
        max_tokens: None,
        session_scope: SessionScope::Execution,
        connections: DeclaredConnections::empty(),
    }
}

pub(super) fn resolved_source() -> ResolvedSource {
    ResolvedSource {
        repository: SourceRepositoryId::new("acme/project").assert_value(),
        branch: SourceBranchId::new("main").assert_value(),
        revision: SourceRevisionId::new("a".repeat(40)).assert_value(),
        remote: None,
    }
}

pub(super) fn accepted_review_history(delivery: TemplateDelivery) -> Vec<DurableExecution> {
    let acceptance_output = if delivery == TemplateDelivery::None {
        serde_json::Value::Null
    } else {
        change_manifest()
    };
    vec![
        settled_worker(),
        settled_review_execution_with_output(
            SettledExecutionSpec {
                execution: 2,
                node_instance: 2,
                node: "acceptance",
                settled_at: 2,
                input: default_review_input(),
            },
            ACCEPTED_LABEL,
            "requirements met",
            acceptance_output,
        ),
        settled_review(3, "code", ACCEPTED_LABEL, "implementation sound"),
    ]
}

pub(super) fn review_scope() -> serde_json::Value {
    json!({
        "baseRepository":"acme/project",
        "baseBranch":"main",
        "baseRevision":"a".repeat(40),
        "headRepository":"acme/project",
        "headBranch":"zeroshot/v2-test",
        "headRevision":"b".repeat(40)
    })
}

pub(super) fn default_review_input() -> serde_json::Value {
    json!({
        "task":"repair checkout",
        "deliveryFeedback":"",
        "reviewResponses":[],
        "reviewContext":REVIEW_CONTEXT,
        "reviewScope":review_scope()
    })
}

pub(super) fn change_manifest() -> serde_json::Value {
    json!({
        "title": CHANGE_TITLE,
        "description": CHANGE_DESCRIPTION
    })
}

pub(super) fn repaired_change_manifest() -> serde_json::Value {
    json!({
        "title": REPAIRED_CHANGE_TITLE,
        "description": REPAIRED_CHANGE_DESCRIPTION
    })
}

pub(super) fn delivery_input() -> serde_json::Value {
    json!({
        "title": CHANGE_TITLE,
        "description": CHANGE_DESCRIPTION,
        "issueNumber": "208",
        "reviewResponses": []
    })
}

pub(super) fn repaired_delivery_input() -> serde_json::Value {
    json!({
        "title": REPAIRED_CHANGE_TITLE,
        "description": REPAIRED_CHANGE_DESCRIPTION,
        "issueNumber": "208",
        "reviewResponses": []
    })
}

pub(super) fn settled_worker() -> DurableExecution {
    settled_agent(SettledExecutionSpec {
        execution: 1,
        node_instance: 1,
        node: "worker",
        settled_at: 1,
        input: json!({
            "task":"repair checkout", "phase":{},
            "acceptanceFeedback":"", "codeFeedback":"", "deliveryFeedback":""
        }),
    })
}

pub(super) fn settled_agent(spec: SettledExecutionSpec<'_>) -> DurableExecution {
    settled_execution(
        spec,
        WorkerOutcome::Verified {
            output: json!({"reviewResponses":[],"reviewContext":REVIEW_CONTEXT}),
            artifacts: Vec::new(),
        },
    )
}

pub(super) fn settled_failure(
    spec: SettledExecutionSpec<'_>,
    code: WorkerErrorCode,
) -> DurableExecution {
    settled_execution(spec, WorkerOutcome::declared_failure(code))
}

pub(super) fn settled_failure_attempt(
    spec: SettledExecutionSpec<'_>,
    code: WorkerErrorCode,
    attempt: u64,
) -> DurableExecution {
    let mut execution = settled_failure(spec, code);
    execution.attempt = PositiveInteger::new(attempt).assert_value();
    execution
}

pub(super) fn settled_review(
    execution: u64,
    node: &str,
    verdict: &str,
    diagnostic: &str,
) -> DurableExecution {
    settled_review_execution(
        SettledExecutionSpec {
            execution,
            node_instance: execution,
            node,
            settled_at: execution,
            input: default_review_input(),
        },
        verdict,
        diagnostic,
    )
}

pub(super) fn settled_review_execution(
    spec: SettledExecutionSpec<'_>,
    verdict: &str,
    diagnostic: &str,
) -> DurableExecution {
    settled_review_execution_with_output(spec, verdict, diagnostic, serde_json::Value::Null)
}

pub(super) fn settled_review_execution_with_output(
    spec: SettledExecutionSpec<'_>,
    verdict: &str,
    diagnostic: &str,
    output: serde_json::Value,
) -> DurableExecution {
    settled_execution(
        spec,
        WorkerOutcome::Verifier {
            output,
            signals: BTreeMap::from([(
                FieldName::new(VERDICT_FIELD).assert_value(),
                EnumLabel::new(verdict).assert_value(),
            )]),
            diagnostic: json!({DIAGNOSTIC_MESSAGE_FIELD:diagnostic}),
            artifacts: Vec::new(),
        },
    )
}

/// The named review outcomes that keep a reviewed head, as the template's reviewers publish them.
pub(super) const TRUNCATED_REVIEW_REASONS: [&str; 3] = TRUNCATED_LABELS;

pub(super) fn settled_truncated_review(
    spec: SettledExecutionSpec<'_>,
    reason: &str,
    diagnostic: &str,
    output: serde_json::Value,
) -> DurableExecution {
    settled_truncated_review_with_verdict(spec, (REJECTED_LABEL, reason), diagnostic, output)
}

pub(super) fn settled_truncated_accepted_review(
    spec: SettledExecutionSpec<'_>,
    reason: &str,
    diagnostic: &str,
    output: serde_json::Value,
) -> DurableExecution {
    settled_truncated_review_with_verdict(spec, (ACCEPTED_LABEL, reason), diagnostic, output)
}

fn settled_truncated_review_with_verdict(
    spec: SettledExecutionSpec<'_>,
    (verdict, reason): (&str, &str),
    diagnostic: &str,
    output: serde_json::Value,
) -> DurableExecution {
    settled_execution(
        spec,
        WorkerOutcome::Verifier {
            output,
            signals: BTreeMap::from([
                (
                    FieldName::new(VERDICT_FIELD).assert_value(),
                    EnumLabel::new(verdict).assert_value(),
                ),
                (
                    FieldName::new("truncated").assert_value(),
                    EnumLabel::new(reason).assert_value(),
                ),
            ]),
            diagnostic: json!({DIAGNOSTIC_MESSAGE_FIELD:diagnostic}),
            artifacts: Vec::new(),
        },
    )
}

pub(super) fn settled_delivery(
    spec: SettledExecutionSpec<'_>,
    mode: DeliveryMode,
    outcome: &str,
) -> DurableExecution {
    settled_delivery_with_diagnostic(spec, mode, outcome, "delivery outcome")
}

pub(super) fn settled_delivery_with_diagnostic(
    spec: SettledExecutionSpec<'_>,
    mode: DeliveryMode,
    outcome: &str,
    diagnostic: &str,
) -> DurableExecution {
    settled_execution(
        spec,
        WorkerOutcome::Verifier {
            output: delivery_receipt(mode, outcome),
            signals: BTreeMap::from([(
                FieldName::new(DELIVERY_SIGNAL_FIELD).assert_value(),
                EnumLabel::new(outcome).assert_value(),
            )]),
            diagnostic: json!({DIAGNOSTIC_MESSAGE_FIELD:diagnostic}),
            artifacts: Vec::new(),
        },
    )
}

pub(super) fn delivery_receipt(mode: DeliveryMode, outcome: &str) -> serde_json::Value {
    let (version, mode_name) = delivery_metadata(mode);
    let merge_revision = delivery_merge_revision(mode, outcome);
    let mut receipt = json!({
        "version":version,
        "mode":mode_name,
        "outcome":outcome,
        "repository":"acme/project",
        "targetBranch":"main",
        "headRevision":"b".repeat(40),
    });
    if mode_name == "push" {
        receipt["headBranch"] = json!("zeroshot/v2-test");
    } else {
        receipt["pullRequestId"] = json!("17");
        receipt["links"] = json!({});
    }
    if let Some(merge_revision) = merge_revision {
        receipt["mergeRevision"] = json!(merge_revision);
    }
    receipt
}

fn delivery_metadata(mode: DeliveryMode) -> (&'static str, &'static str) {
    match mode {
        DeliveryMode::Push => ("v1", "push"),
        DeliveryMode::PullRequest => ("v1", "pr"),
        DeliveryMode::PullRequestV2 => ("v2", "pr"),
        DeliveryMode::MergeV1 => ("v1", "merge"),
        DeliveryMode::Merge => ("v2", "merge"),
        DeliveryMode::MergeV3 => ("v3", "merge"),
    }
}

fn delivery_merge_revision(mode: DeliveryMode, outcome: &str) -> Option<String> {
    matches!(
        mode,
        DeliveryMode::MergeV1 | DeliveryMode::Merge | DeliveryMode::MergeV3
    )
    .then(|| {
        if outcome == crate::native_v2_delivery::DELIVERY_MERGED_LABEL {
            "c".repeat(40)
        } else {
            String::new()
        }
    })
}

pub(super) struct SettledExecutionSpec<'a> {
    pub(super) execution: u64,
    pub(super) node_instance: u64,
    pub(super) node: &'a str,
    pub(super) settled_at: u64,
    pub(super) input: serde_json::Value,
}

fn settled_execution(spec: SettledExecutionSpec<'_>, outcome: WorkerOutcome) -> DurableExecution {
    let dispatch_position = HistoryPosition::new(spec.settled_at * 2 - 1).assert_value();
    let node_instance = NodeInstanceId::new(spec.node_instance).assert_value();
    let execution = ExecutionId::new(spec.execution).assert_value();
    let occurrence = StructuralOccurrence {
        node: NodeName::new(spec.node).assert_value(),
        map_indices: Vec::new(),
    };
    let state = DurableExecutionState::Settled {
        position: HistoryPosition::new(spec.settled_at * 2).assert_value(),
        outcome,
    };
    DurableExecution {
        branch: None,
        delivery_state: None,
        dispatch_position,
        node_instance,
        execution,
        occurrence,
        attempt: PositiveInteger::new(1).assert_value(),
        input: spec.input,
        state,
    }
}
