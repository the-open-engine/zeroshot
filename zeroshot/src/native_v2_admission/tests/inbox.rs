use super::*;
use crate::native_v2_request::inbox;

fn waiter() -> Value {
    inbox::tests::waiter("receive")
}

async fn check(
    node: Value,
    supported: bool,
    checkpoints: bool,
) -> Result<AdmittedRun, NativeV2AdmissionError> {
    let graph = graph(vec![node, succeed("done")]);
    let mut request = submission(
        graph,
        BTreeMap::from([(named("receive"), NodeRuntimeBinding::Request {})]),
    );
    request.runtime.workspace_checkpoints = checkpoints;
    let harnesses = crate::harnesses::HarnessRegistry::local();
    let mut context = NativeV2AdmissionContext::new(&harnesses, DeliveryPolicy::Optional);
    context.request_inbox = supported;
    NativeV2Admission.admit_with_context(request, context).await
}

#[tokio::test]
async fn inbox_requires_authenticated_host_support_and_checkpoints() {
    check(waiter(), true, true).await.assert_value();
    assert!(check(waiter(), false, true).await.is_err());
    assert!(check(waiter(), true, false).await.is_err());
}

#[tokio::test]
async fn inbox_accepts_recursive_groups() {
    for group in groups_with_builtin(items_state(), waiter()) {
        let graph = graph(vec![group, succeed("done")]);
        let request = submission(
            graph.clone(),
            BTreeMap::from([(named("receive"), NodeRuntimeBinding::Request {})]),
        );
        let harnesses = crate::harnesses::HarnessRegistry::local();
        let mut context = NativeV2AdmissionContext::new(&harnesses, DeliveryPolicy::Optional);
        context.request_inbox = true;
        NativeV2Admission
            .validate_profile_with_context(&graph, &request.runtime, context)
            .await
            .assert_value();
    }
}

#[tokio::test]
async fn inbox_refuses_contract_changes_artifacts_instructions_and_excessive_deadlines() {
    for (field, value) in [
        ("attempts", json!(2)),
        ("instructions", json!("wait")),
        ("timeoutMs", json!(2592000001_u64)),
        ("signals", json!({"inbox":["received"]})),
        ("output", json!({"kind":"null"})),
        (
            "artifacts",
            json!({"file":{"kind":"literal","path":"file.txt"}}),
        ),
        (
            "input",
            json!({"kind":"record","fields":{"ownerId":{"type":{"kind":"string"},"required":false}}}),
        ),
    ] {
        let mut node = waiter();
        node[field] = value;
        assert!(
            check(node, true, true).await.is_err(),
            "accepted invalid {field}"
        );
    }
    for timeout in [1, 120000, 2592000000_u64] {
        let mut node = waiter();
        node["timeoutMs"] = json!(timeout);
        check(node, true, true).await.assert_value();
    }
}

#[tokio::test]
async fn inbox_documented_campaign_has_a_valid_filtered_map_and_routes_both_results() {
    let graph: GraphSpec = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../docs/assets/request-inbox/campaign.graph.json"
    )))
    .unwrap_or_else(|error| panic!("campaign graph must decode: {error}"));
    let nodes = super::super::validation::executable_declarations(&graph.root);
    let bindings = nodes
        .into_iter()
        .map(|node| {
            let binding = if node.worker.as_str() == inbox::INBOX_WORKER_REF {
                NodeRuntimeBinding::Request {}
            } else {
                binding("caller-model", None)
            };
            (node.name, binding)
        })
        .collect();
    let mut request = submission(graph, bindings);
    request.initial_input = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../docs/assets/request-inbox/campaign.input.json"
    )))
    .assert_value();
    let harnesses = crate::harnesses::HarnessRegistry::local();
    let mut context = NativeV2AdmissionContext::new(&harnesses, DeliveryPolicy::Optional);
    context.request_inbox = true;
    NativeV2Admission
        .admit_with_context(request, context)
        .await
        .assert_value();
}
