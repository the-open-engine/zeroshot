use openengine_cluster_testkit::assertions::AssertError;
use super::*;

#[tokio::test]
async fn hosted_checkpoint_opt_out_rejects_request_and_wait_paths_including_imports() {
    let harnesses = crate::harnesses::HarnessRegistry::core();
    for worker in [
        crate::native_v2_request::ASK_WORKER_REF,
        crate::native_v2_wait::WAIT_WORKER_REF,
    ] {
        let mut leaf = ask();
        leaf["worker"] = json!(worker);
        let nested = json!({"kind":"seq", "name":"nested", "state":{"kind":"null"},
            "children":[leaf.clone()], "promotedStatePaths":[]});
        let imported = json!({"kind":"profile", "name":"imported", "profile":"saved",
            "initialInput":{"kind":"null"}, "body":nested.clone()});
        for node in [leaf, nested, imported] {
            let graph = graph(vec![node, succeed("done")]);
            let mut request = submission(
                graph.clone(),
                BTreeMap::from([(named("approval"), NodeRuntimeBinding::Request {})]),
            );
            request.runtime.workspace_checkpoints = false;
            for enabled in [false, true] {
                let mut context =
                    NativeV2AdmissionContext::new(&harnesses, DeliveryPolicy::Optional);
                context.hosted_workspace_checkpoint_opt_out = Some(enabled);
                // Local discarded-snapshot continuation authority must not bypass hosted policy.
                context.checkpointless_requests = true;
                let profile_error = NativeV2Admission
                    .validate_profile_with_context(&graph, &request.runtime, context)
                    .await
                    .assert_error();
                let run_error = NativeV2Admission
                    .admit_with_context(request.clone(), context)
                    .await
                    .assert_error();
                for error in [profile_error, run_error] {
                    let message = error.to_string();
                    assert!(
                        message.contains(if enabled {
                            "hosted request and wait nodes require"
                        } else {
                            "does not support disabling workspace checkpoints"
                        }),
                        "{message}"
                    );
                }
            }
        }
    }
}
fn ask() -> Value {
    json!({"kind":"verifier","name":"approval","worker":crate::native_v2_request::ASK_WORKER_REF,
        "input":crate::native_v2_request::input_schema().assert_value(),"output":{"kind":"record","fields":{}},
        "signals":{"decision":["approved","rejected"]},"diagnostic":crate::native_v2_wait::diagnostic_schema().assert_value(),
        "inputBindings":[{"target":["text"],"value":{"source":"state","path":["text"]}}],"writeBindings":[],"attempts":1})
}
async fn check(node: Value, checkpoints: bool) -> Result<(), NativeV2AdmissionError> {
    check_nodes(vec![node, succeed("done")], checkpoints).await
}
async fn check_nodes(nodes: Vec<Value>, checkpoints: bool) -> Result<(), NativeV2AdmissionError> {
    let mut value = serde_json::to_value(graph(nodes)).assert_value();
    let text = json!({"required":true,"type":{"kind":"string"}});
    value["initialInput"]["fields"]["text"] = text.clone();
    value["root"]["state"]["fields"]["text"] = text;
    let graph: GraphSpec = serde_json::from_value(value).assert_value();
    let bindings = executable_declarations(&graph.root)
        .into_iter()
        .map(|node| (node.name, NodeRuntimeBinding::Request {}))
        .collect();
    let mut request = submission(graph.clone(), bindings);
    request.initial_input = json!({"items":[],"text":"Approve?"});
    request.runtime.workspace_checkpoints = checkpoints;
    let profile = NativeV2Admission
        .validate_profile(&graph, &request.runtime, DeliveryPolicy::Optional)
        .await;
    let admitted = NativeV2Admission.admit(request).await;
    assert_eq!(
        profile.is_ok(),
        admitted.is_ok(),
        "profile: {profile:?}; admission: {admitted:?}"
    );
    profile
}

#[tokio::test]
async fn multiple_requests_and_choice_placement_are_accepted() {
    let mut second = ask();
    second["name"] = json!("second");
    let state =
        json!({"kind":"record","fields":{"text":{"required":true,"type":{"kind":"string"}}}});
    let choice = json!({"kind":"choice","name":"choose","state":state,"branches":[{
        "when":{"kind":"in","value":{"name":"approval","source":"signal","field":"decision"},"labels":["approved"]},
        "node":second}],"otherwise":succeed("skip"),"promotedStatePaths":[]});
    check_nodes(vec![ask(), choice, succeed("done")], true)
        .await
        .assert_value();
}
#[tokio::test]
async fn request_nodes_declare_their_own_signals_and_output() {
    let mut second = ask();
    second["name"] = json!("second");
    second["signals"] = json!({"colour":["blue","red"]});
    second["output"] = json!({"kind":"record","fields":{
        "count":{"required":true,"type":{"kind":"integer"}}}});
    check_nodes(vec![ask(), second, succeed("done")], true)
        .await
        .assert_value();

    // The exemption is for request nodes only: any other worker reused with a different contract
    // is still refused.
    let mut first = null_verifier("first", "agent.shared@1");
    let mut other = null_verifier("other", "agent.shared@1");
    first["signals"] = json!({"verdict":["accepted"]});
    other["signals"] = json!({"verdict":["accepted","rejected"]});
    let reused = graph(vec![first, other, succeed("done")]);
    let nodes = BTreeMap::from([
        (named("first"), binding("model", None)),
        (named("other"), binding("model", None)),
    ]);
    assert!(matches!(
        NativeV2Admission.admit(submission(reused, nodes)).await,
        Err(NativeV2AdmissionError::InconsistentWorkerReuse { .. })
    ));
}

#[tokio::test]
async fn request_inputs_accept_typed_selections_and_reject_invalid_bindings() {
    for required in [false, true] {
        let mut node = ask();
        node["input"]["fields"]["selected"] =
            json!({"required":required,"type":{"kind":"array","items":{"kind":"null"}}});
        node["inputBindings"]
            .as_array_mut()
            .unwrap()
            .push(json!({"target":["selected"],"value":{"source":"state","path":["items"]}}));
        check(node.clone(), true).await.unwrap();
        let mut invalid = node.clone();
        invalid["input"]["fields"]["selected"]["type"] = json!({"kind":"integer"});
        assert!(check(invalid, true).await.is_err());
        node["inputBindings"][1]["value"]["path"] = json!(["missing"]);
        assert!(check(node, true).await.is_err());
    }
}
#[tokio::test]
async fn request_contract_at_profile_and_run_admission() {
    let mut valid = ask();
    valid["timeoutMs"] = json!(crate::native_v2_request::MAX_DEADLINE_MILLIS);
    check(valid, true).await.assert_value();
    for (field, value) in [
        (
            "timeoutMs",
            json!(crate::native_v2_request::MAX_DEADLINE_MILLIS + 1),
        ),
        ("instructions", json!("ask")),
        ("attempts", json!(2)),
        ("input", json!({"kind":"null"})),
        (
            "input",
            json!({"kind":"record","fields":{"text":{"required":false,"type":{"kind":"string"}}}}),
        ),
        (
            "input",
            json!({"kind":"record","fields":{"text":{"required":true,"type":{"kind":"integer"}}}}),
        ),
        ("output", json!({"kind":"null"})),
        (
            "output",
            json!({"kind":"record","fields":{"nested":{"required":false,"type":{"kind":"record","fields":{}}}}}),
        ),
        (
            "output",
            json!({"kind":"record","fields":{"items":{"required":false,"type":{"kind":"array","items":{"kind":"string"}}}}}),
        ),
        ("kind", json!("step")),
    ] {
        let mut node = ask();
        node[field] = value;
        if field == "kind" {
            node.as_object_mut().assert_value().remove("signals");
            node.as_object_mut().assert_value().remove("diagnostic");
        }
        if field == "output" && node["output"]["kind"] == "record" {
            check(node, true).await.unwrap();
            continue;
        }
        let error = check(node, true).await.unwrap_err();
        assert!(error.to_string().contains("approval"), "{error}");
    }
    assert!(
        check(ask(), false)
            .await
            .unwrap_err()
            .to_string()
            .contains("approval")
    );
    let graph = graph(vec![ask(), succeed("done")]);
    let runtime = submission(
        graph.clone(),
        BTreeMap::from([(named("approval"), binding("model", None))]),
    )
    .runtime;
    assert!(
        NativeV2Admission
            .validate_profile(&graph, &runtime, DeliveryPolicy::Optional)
            .await
            .unwrap_err()
            .to_string()
            .contains("approval")
    );
    let runtime = submission(
        graph.clone(),
        BTreeMap::from([(named("approval"), NodeRuntimeBinding::Request {})]),
    )
    .runtime;
    for delivery in [StackDelivery::Merge, StackDelivery::StackedPullRequests] {
        assert!(
            NativeV2Admission
                .validate_stack_profile(&graph, &runtime, delivery)
                .await
                .unwrap_err()
                .to_string()
                .contains("approval")
        );
    }
}
#[tokio::test]
async fn request_under_parallel_or_map_is_accepted_at_both_boundaries() {
    let state = json!({"kind":"record","fields":{"items":{"type":{"kind":"array","items":{"kind":"null"}},"required":true},"text":{"type":{"kind":"string"},"required":true}}});
    for group in groups_with_builtin(state, ask()) {
        check(group, true).await.expect("nested request admission");
    }
}

#[tokio::test]
async fn artifact_declarations_accept_literals_and_reject_strings_and_missing_bindings() {
    let mut request = ask();
    request["artifacts"] = json!({"report":{"kind":"literal","path":"report"}});
    check(request.clone(), true).await.assert_value();
    for declaration in [
        json!({"kind":"literal","path":""}),
        json!({"kind":"binding","value":{"source":"state","path":["text"]}}),
        json!({"kind":"binding","value":{"source":"state","path":["missing"]}}),
    ] {
        request["artifacts"]["report"] = declaration;
        assert!(check(request.clone(), true).await.is_err());
    }
}
