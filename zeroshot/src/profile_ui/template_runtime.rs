//! Explicit built-in runtime defaults; provider access still belongs to the native registry.

use openengine_cluster_protocol::{GraphNode, GraphSpec, RuntimePlan};
use openengine_cluster_server::graph_verifier::graph_node_children;
use serde_json::{json, Map, Value};

use super::{BuiltinGraphTemplate, TemplateDelivery, WorkspaceError};

pub(super) fn for_template(
    template: BuiltinGraphTemplate,
    delivery: TemplateDelivery,
    graph: &GraphSpec,
    workspace_checkpoint_opt_out: bool,
) -> Result<RuntimePlan, WorkspaceError> {
    let mut runtime = match template {
        BuiltinGraphTemplate::CodeReview | BuiltinGraphTemplate::CodeReviewFocused => {
            serde_json::from_str(include_str!(
                "../../../docs/assets/code-review/runtime.json"
            ))
        }
        BuiltinGraphTemplate::PrReview => {
            serde_json::from_str(include_str!("../../../docs/assets/pr-review/runtime.json"))
        }
        _ => Ok(json!({"harness":"codex", "provider":"openai", "nodes":{}})),
    }
    .map_err(internal)?;
    let object = runtime
        .as_object_mut()
        .ok_or_else(|| WorkspaceError::internal("A built-in runtime must be an object.".into()))?;
    // Machine size belongs to the target. Opt-out defaults require explicit host support.
    object.remove("size");
    if !workspace_checkpoint_opt_out {
        object.remove("workspaceCheckpoints");
    }
    let nodes = object["nodes"].as_object_mut().ok_or_else(|| {
        WorkspaceError::internal("A built-in runtime must contain node bindings.".into())
    })?;
    fill_bindings(&graph.root, template, nodes);
    if let Some((name, binding)) = template
        .delivery_runtime_binding(delivery)
        .map_err(internal)?
    {
        // Catalog delivery follows source selection; the docs file is a GitHub-specific example.
        nodes.insert(
            name.to_string(),
            serde_json::to_value(binding).map_err(internal)?,
        );
    }
    serde_json::from_value(runtime).map_err(internal)
}

fn fill_bindings(node: &GraphNode, template: BuiltinGraphTemplate, nodes: &mut Map<String, Value>) {
    match node {
        GraphNode::Step(_) | GraphNode::Verifier(_) => {
            nodes.entry(node.name().to_string()).or_insert_with(|| {
                json!({
                    "kind":"agent", "model":"gpt-6.1-sol", "effort":"high",
                    "sessionScope":template.default_session_scope(node.name().as_str()),
                })
            });
        }
        _ => {
            for child in graph_node_children(node) {
                fill_bindings(child, template, nodes);
            }
        }
    }
}

pub(super) fn description(template: BuiltinGraphTemplate) -> &'static str {
    match template {
        BuiltinGraphTemplate::SingleWorker => "Give one agent a focused task.",
        BuiltinGraphTemplate::SoftwareChange => "Turn a task into a reviewed software change.",
        BuiltinGraphTemplate::AutoResearch => {
            "Explore and test approaches to improve your project."
        }
        BuiltinGraphTemplate::IssueReview => "Find gaps and clarify what an issue needs.",
        BuiltinGraphTemplate::PrReview => "Reproduce changed behavior and check a pull request.",
        BuiltinGraphTemplate::CodeReviewFocused => {
            "Find bugs, regressions and severe inefficiencies in a pull request."
        }
        BuiltinGraphTemplate::CodeReview => {
            "Get a detailed code review from independent specialists."
        }
    }
}

fn internal(error: impl std::fmt::Display) -> WorkspaceError {
    WorkspaceError::internal(error.to_string())
}
