//! Editor metadata for implementations supported by the native host. Contracts and delivery
//! bindings are materialized by the existing template factories, not authored by the browser.
use openengine_cluster_protocol::{GraphNode, GraphSpec, SessionScope};
use openengine_cluster_server::graph_verifier::graph_node_children;
use serde_json::{json, Value};

use crate::native_v2_contract::{
    GIT_DELIVERY_MERGE_V2_WORKER_REF, GIT_DELIVERY_MERGE_V3_WORKER_REF,
    GIT_DELIVERY_MERGE_WORKER_REF, GIT_DELIVERY_PR_V2_WORKER_REF, GIT_DELIVERY_PR_WORKER_REF,
    GIT_DELIVERY_PUSH_WORKER_REF,
};

use super::{WorkspaceError as ApiError, BuiltinGraphTemplate, TemplateDelivery};

pub(super) fn templates(workspace_checkpoint_opt_out: bool) -> Result<Vec<Value>, ApiError> {
    let mut result = Vec::new();
    for template in BuiltinGraphTemplate::all() {
        let deliveries = match template {
            BuiltinGraphTemplate::SingleWorker => &[TemplateDelivery::None][..],
            BuiltinGraphTemplate::SoftwareChange => &[
                TemplateDelivery::PullRequest,
                TemplateDelivery::None,
                TemplateDelivery::Push,
                TemplateDelivery::Merge,
            ][..],
            BuiltinGraphTemplate::AutoResearch => {
                &[TemplateDelivery::None, TemplateDelivery::Push][..]
            }
            BuiltinGraphTemplate::IssueReview => {
                &[TemplateDelivery::Comment, TemplateDelivery::None][..]
            }
            BuiltinGraphTemplate::PrReview
            | BuiltinGraphTemplate::CodeReview
            | BuiltinGraphTemplate::CodeReviewFocused => &[TemplateDelivery::Comment][..],
        };
        for delivery in deliveries {
            let graph = materialize(*template, *delivery)?;
            let bindings = template_bindings(*template, *delivery, &graph)?;
            let runtime = super::template_runtime::for_template(
                *template,
                *delivery,
                &graph,
                workspace_checkpoint_opt_out,
            )?;
            let setup = super::profile_setup(json!({"runtime":runtime}))?;
            result.push(json!({
                "id":format!("{}:{}", template.name(), delivery.name()),
                "name":template.name(),
                "delivery":delivery.name(),
                "label":template_label(*template, *delivery),
                "graph":graph,
                "runtimeBindings":bindings,
                "description":super::template_runtime::description(*template),
                "runtime":runtime,
                "requirements":setup["requirements"],
            }));
        }
    }
    Ok(result)
}

fn template_bindings(
    template: BuiltinGraphTemplate,
    delivery: TemplateDelivery,
    graph: &GraphSpec,
) -> Result<serde_json::Map<String, Value>, ApiError> {
    let mut bindings = serde_json::Map::new();
    let mut pending = vec![&graph.root];
    while let Some(node) = pending.pop() {
        let scope = template.default_session_scope(node.name().as_str());
        if scope != SessionScope::Execution {
            bindings.insert(
                node.name().to_string(),
                json!({"kind":"agent", "model":"", "sessionScope":scope}),
            );
        }
        pending.extend(graph_node_children(node));
    }
    if let Some((name, binding)) = template
        .delivery_runtime_binding(delivery)
        .map_err(internal)?
    {
        bindings.insert(
            name.to_string(),
            serde_json::to_value(binding).map_err(internal)?,
        );
    }
    Ok(bindings)
}

pub(super) fn workers() -> Result<Vec<Value>, ApiError> {
    let mut result = vec![json!({
        "id":"agent",
        "label":"Agent",
        "runtimeKind":"agent",
        "workerRefs":[],
        "runtimeBinding":{"kind":"agent","model":""},
    })];
    for (id, label, delivery, refs) in [
        (
            "git_delivery_push",
            "Git delivery · push",
            TemplateDelivery::Push,
            vec![GIT_DELIVERY_PUSH_WORKER_REF],
        ),
        (
            "git_delivery_pr",
            "Git delivery · pull request",
            TemplateDelivery::PullRequest,
            vec![GIT_DELIVERY_PR_V2_WORKER_REF, GIT_DELIVERY_PR_WORKER_REF],
        ),
        (
            "git_delivery_merge",
            "Git delivery · merge",
            TemplateDelivery::Merge,
            vec![
                GIT_DELIVERY_MERGE_V3_WORKER_REF,
                GIT_DELIVERY_MERGE_V2_WORKER_REF,
                GIT_DELIVERY_MERGE_WORKER_REF,
            ],
        ),
    ] {
        let template = BuiltinGraphTemplate::SoftwareChange;
        let graph = materialize(template, delivery)?;
        let (name, binding) = template
            .delivery_runtime_binding(delivery)
            .map_err(internal)?
            .ok_or_else(|| ApiError::internal("Missing delivery binding.".into()))?;
        result.push(json!({
            "id":id,
            "label":label,
            "runtimeKind":"git_delivery",
            "workerRefs":refs,
            "node":named_node(&graph, name.as_str())?,
            "runtimeBinding":binding,
        }));
    }
    let template = BuiltinGraphTemplate::IssueReview;
    let delivery = TemplateDelivery::Comment;
    let graph = materialize(template, delivery)?;
    let (name, binding) = template
        .delivery_runtime_binding(delivery)
        .map_err(internal)?
        .ok_or_else(|| ApiError::internal("Missing comment delivery binding.".into()))?;
    result.push(json!({
        "id":"comment_delivery", "label":"Comment delivery", "runtimeKind":"comment_delivery",
        "workerRefs":[crate::native_v2_comment_delivery::COMMENT_DELIVERY_WORKER_REF],
        "node":named_node(&graph,name.as_str())?, "runtimeBinding":binding,
    }));
    use crate::{native_v2_request::inbox, native_v2_request as ask, native_v2_wait as wait};
    for (id, label, name, worker, input, output, signals) in [
        (
            "request_wait",
            "Wait",
            "wait",
            wait::WAIT_WORKER_REF,
            wait::input_schema(),
            json!({"kind":"null"}),
            json!(wait::signal_labels().map_err(internal)?),
        ),
        (
            "request_ask",
            "Ask a person",
            "request",
            ask::ASK_WORKER_REF,
            ask::input_schema(),
            json!({"kind":"record","fields":{}}),
            json!({"response":["answered"]}),
        ),
        (
            "request_inbox",
            "Wait for inbox",
            "inbox",
            inbox::INBOX_WORKER_REF,
            inbox::input_schema(),
            json!(inbox::output_schema().map_err(internal)?),
            json!(inbox::signal_labels().map_err(internal)?),
        ),
        (
            "handoff",
            "Handoff",
            "handoff",
            openengine_cluster_protocol::HANDOFF_WORKER_REF,
            Ok(openengine_cluster_protocol::PayloadType::Null),
            json!({"kind":"null"}),
            json!({"launch":["succeeded"]}),
        ),
        (
            "trigger",
            "Trigger",
            "trigger",
            openengine_cluster_protocol::TRIGGER_WORKER_REF,
            Ok(openengine_cluster_protocol::PayloadType::Null),
            json!({"kind":"record","fields":{"runId":{"required":true,"type":{"kind":"string"}}}}),
            json!({"launch":["accepted"]}),
        ),
    ] {
        let mut node = json!({
            "kind":"verifier", "name":name, "worker":worker,
            "input":input.map_err(internal)?, "output":output, "signals":signals,
            "diagnostic":wait::diagnostic_schema().map_err(internal)?,
            "inputBindings":[],"writeBindings":[],"attempts":1
        });
        if openengine_cluster_protocol::RunRelationship::from_worker(worker).is_some() {
            node["launch"] =
                json!({"profile":"child","environment":"default","workspace":{"kind":"fresh"}});
        }
        result.push(json!({
            "id":id, "label":label, "runtimeKind":"request",
            "workerRefs":[worker],"runtimeBinding":{"kind":"request"}, "node":node
        }));
    }
    result.push(decision_worker()?);
    Ok(result)
}

fn decision_worker() -> Result<Value, ApiError> {
    use openengine_cluster_protocol::{EnumLabel, NonEmptyEnumSet};
    use crate::native_v2_candidate::decision::contract;
    let options = NonEmptyEnumSet::new(
        ["simple", "complex"]
            .into_iter()
            .map(EnumLabel::new)
            .collect::<Result<Vec<_>, _>>()
            .map_err(internal)?,
    )
    .map_err(internal)?;
    Ok(json!({
        "id":"decision", "label":"Decision model", "runtimeKind":"decision", "workerRefs":[],
        "runtimeBinding": {"kind":"decision", "api":"systemone", "model":"", "minProbability":0.85,
            "uncertainLabel":"uncertain", "connections":{"decisions":["DECISION_ENDPOINT","DECISION_API_KEY"]}},
        "node": {"kind":"verifier", "name":"decision", "worker":"decision.classify@1",
            "instructions":"Classify this task. simple means an isolated edit with clear instructions; complex means work that needs investigation or architectural decisions.",
            "input":{"kind":"record","fields":{}}, "inputBindings":[], "writeBindings":[], "attempts":1,
            "output":contract::output_schema(&options).map_err(internal)?,
            "diagnostic":contract::diagnostic_schema().map_err(internal)?,
            "signals":{"route":["simple","complex","uncertain"]}},
    }))
}

fn materialize(
    template: BuiltinGraphTemplate,
    delivery: TemplateDelivery,
) -> Result<GraphSpec, ApiError> {
    template.materialize(delivery).map_err(internal)
}

fn named_node<'a>(graph: &'a GraphSpec, name: &str) -> Result<&'a GraphNode, ApiError> {
    let mut pending = vec![&graph.root];
    while let Some(node) = pending.pop() {
        if node.name().as_str() == name {
            return Ok(node);
        }
        pending.extend(graph_node_children(node));
    }
    Err(ApiError::internal("Missing template worker.".into()))
}

fn template_label(template: BuiltinGraphTemplate, delivery: TemplateDelivery) -> &'static str {
    match template {
        BuiltinGraphTemplate::SingleWorker => "Single worker",
        BuiltinGraphTemplate::SoftwareChange => software_change_label(delivery),
        BuiltinGraphTemplate::AutoResearch => {
            if delivery == TemplateDelivery::Push {
                "Auto research · push"
            } else {
                "Auto research"
            }
        }
        BuiltinGraphTemplate::IssueReview => {
            if delivery == TemplateDelivery::Comment {
                "Issue review · comment"
            } else {
                "Issue review"
            }
        }
        BuiltinGraphTemplate::PrReview => {
            if delivery == TemplateDelivery::Comment {
                "PR review · comment"
            } else {
                "PR review"
            }
        }
        BuiltinGraphTemplate::CodeReviewFocused => "Focused code review · comment",
        BuiltinGraphTemplate::CodeReview => {
            if delivery == TemplateDelivery::Comment {
                "Code review · comment"
            } else {
                "Code review"
            }
        }
    }
}
fn software_change_label(delivery: TemplateDelivery) -> &'static str {
    match delivery {
        TemplateDelivery::Push => "Software change · push",
        TemplateDelivery::PullRequest => "Software change · pull request",
        TemplateDelivery::Merge => "Software change · merge",
        _ => "Software change",
    }
}

fn internal(error: impl std::fmt::Display) -> ApiError {
    ApiError::internal(error.to_string())
}

#[cfg(test)]
#[path = "catalog/tests.rs"]
mod tests;
