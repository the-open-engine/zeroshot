use super::*;
use openengine_cluster_protocol::{GraphSpec, RunProfileName, RuntimePlan};
use serde_json::json;
use crate::native_v2_admission::{
    NativeV2Admission,
    profile_expansion::{expand_profile_graph, expand_profile_imports},
};
use crate::native_v2_candidate::test_support::{full_graph, success_node};

fn definition(children: Vec<Value>) -> (GraphSpec, RuntimePlan) {
    let mut children = children;
    children.push(success_node());
    let graph = full_graph(children);
    let mut nodes = serde_json::Map::new();
    for child in openengine_cluster_server::graph_verifier::graph_node_children(&graph.root) {
        if let GraphNode::Step(step) = child {
            nodes.insert(
                step.name.to_string(),
                json!({"kind":"agent","model":"fixture-model"}),
            );
        }
    }
    (
        graph,
        serde_json::from_value(
            json!({"harness":"codex","provider":"openai","size":"host","nodes":nodes}),
        )
        .unwrap(),
    )
}

fn worker(name: &str, reference: &str, context: &str) -> Value {
    let replies = crate::native_v2_delivery::contract::review_responses_schema().unwrap();
    json!({"kind":"step","name":name,"worker":reference,"instructions":"Exercise the same worker prompt and reply carrier.",
        "input":{"kind":"null"},"output":{"kind":"record","fields":{
            "reviewResponses":{"type":replies,"required":true},
            context:{"type":{"kind":"string"},"required":false}
        }},"inputBindings":[],"writeBindings":[],"attempts":1})
}

fn import(name: &str, profile: &str) -> Value {
    json!({"kind":"profile","name":name,"profile":profile})
}

fn steps<'a>(node: &'a GraphNode, output: &mut Vec<&'a openengine_cluster_protocol::StepNode>) {
    if let GraphNode::Step(step) = node {
        output.push(step);
    }
    for child in openengine_cluster_server::graph_verifier::graph_node_children(node) {
        steps(child, output);
    }
}

#[tokio::test]
async fn software_review_responses_follow_frozen_profile_identity_without_merging_contracts() {
    let software = "builtin.agent.software-worker@1";
    let catalog = BTreeMap::from([
        (
            RunProfileName::new("leaf").unwrap(),
            definition(vec![worker("worker", software, "contextA")]),
        ),
        (
            RunProfileName::new("other").unwrap(),
            definition(vec![worker("worker", software, "contextB")]),
        ),
        (
            RunProfileName::new("custom").unwrap(),
            definition(vec![worker("worker", "custom.worker@1", "contextA")]),
        ),
        (
            RunProfileName::new("middle").unwrap(),
            definition(vec![import("inner", "leaf"), import("different", "other")]),
        ),
    ]);
    let (graph, runtime) = definition(vec![
        worker("direct", software, "contextA"),
        import("first", "leaf"),
        import("second", "leaf"),
        import("nested", "middle"),
        import(&"a".repeat(120), "middle"),
        import("unrelated", "custom"),
    ]);
    let graph_only =
        expand_profile_graph(graph.clone(), |name| Ok(catalog.get(name).cloned())).unwrap();
    let (graph, runtime) =
        expand_profile_imports(graph, runtime, None, |name| Ok(catalog.get(name).cloned()))
            .unwrap();
    assert_eq!(graph_only, graph);
    // Admission must continue allowing imported software workers with different contracts.
    NativeV2Admission
        .validate_profile(
            &graph,
            &runtime,
            crate::native_v2_admission::DeliveryPolicy::Optional,
        )
        .await
        .unwrap();
    let submission = NativeV2Admission
        .admit(crate::native_v2_contract::RunSubmission {
            profile_name: None,
            environment_name: None,
            workspace: None,
            context_sources: Vec::new(),
            environment: None,
            title: openengine_cluster_protocol::RunTitle::new("Imported worker identity").unwrap(),
            graph,
            initial_input: Value::Null,
            runtime: runtime.clone(),
            source: None,
            submission_key: openengine_cluster_protocol::IdempotencyKey::new(
                "profile-worker-identity",
            )
            .unwrap(),
        })
        .await
        .unwrap();
    let frozen = serde_json::to_vec(&submission).unwrap();
    let plan = NodeRolePlan::from_admitted(&submission).unwrap();
    let mut declarations = Vec::new();
    steps(&submission.graph.root, &mut declarations);
    assert_eq!(declarations.len(), 8);
    let malformed = json!([{"threadId":"internalFeedback","version":"a".repeat(40),"disposition":"addressed","response":"Verified."}]);
    let valid = json!([{"threadId":"externalThread","version":"a".repeat(64),"disposition":"addressed","response":"Verified."}]);
    for step in declarations {
        let expected = step.name.as_str() != "unrelated.worker";
        let mut invocation = request("run", "worker1", (1, 1)).invocation;
        invocation.reference.node = step.name.clone();
        invocation.worker = step.worker.clone();
        invocation.instructions = step.instructions.clone();
        invocation.binding = runtime.nodes()[&step.name].clone();
        let resolved = plan.resolve(&invocation).unwrap();
        assert_eq!(resolved.software_worker, expected, "{}", step.name);
        if step.name.as_str() != "direct" {
            assert!(step.worker.as_str().starts_with("profile."));
        }
        for (replies, correction) in [
            (malformed.clone(), expected),
            (valid.clone(), false),
            (json!([]), false),
        ] {
            let response = resolve_agent_response_with_dialect(
                &resolved.response,
                &json!({"response":{"reviewResponses":replies}}).to_string(),
                ProviderSchemaDialect::Standard,
                Some(response::AgentResponseContext {
                    software_worker: resolved.software_worker,
                    filepaths: std::path::Path::new(".").into(),
                }),
            )
            .unwrap();
            assert_eq!(
                matches!(response, AgentResponse::Correction { .. }),
                correction,
                "{}",
                step.name
            );
        }
    }
    assert_eq!(serde_json::to_vec(&submission).unwrap(), frozen);
}
