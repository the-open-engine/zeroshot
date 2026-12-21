use super::*;
use openengine_cluster_testkit::assertions::AssertError;

pub(crate) fn manifest() -> Value {
    json!({"title":"fix: repair checkout", "description":"Repair checkout.",
        "issueNumber":"208", "reviewResponses":[]})
}

fn response(version: Value) -> Value {
    json!({"threadId":"THREAD_1", "version":version,
        "disposition":"addressed", "response":"Repaired and verified."})
}

pub(crate) fn invalid_metadata() -> Vec<(&'static str, Value)> {
    let reply = response(json!("a".repeat(64)));
    vec![
        (
            "commit version",
            json!({"reviewResponses":[response(json!("a".repeat(40)))]}),
        ),
        (
            "text version",
            json!({"reviewResponses":[response(json!("repair-2"))]}),
        ),
        (
            "nonhex version",
            json!({"reviewResponses":[response(json!("z".repeat(64)))]}),
        ),
        (
            "duplicate thread",
            json!({"reviewResponses":[reply.clone(),reply]}),
        ),
        ("padded issue", json!({"issueNumber":"0208"})),
        (
            "start marker",
            json!({"description":"<!-- zeroshot-delivery:generated:v1:start -->"}),
        ),
        (
            "end marker",
            json!({"description":"<!-- zeroshot-delivery:generated:v1:end -->"}),
        ),
        (
            "numeric version",
            json!({"reviewResponses":[response(json!(1))]}),
        ),
        ("numeric issue", json!({"issueNumber":208})),
        ("boolean description", json!({"description":false})),
        ("object responses", json!({"reviewResponses":{}})),
    ]
}

pub(crate) fn expected_diagnostic(label: &str) -> &[&str] {
    match label {
        "commit version" | "text version" | "nonhex version" => &[
            "reviewResponses[0].version",
            "64 ASCII hexadecimal characters",
        ],
        "duplicate thread" => &["reviewResponses[1].threadId", "unique"],
        "padded issue" => &["issueNumber", "without leading zeros"],
        "start marker" | "end marker" => &["description", "reserved", "generated-body"],
        _ => &[], // Wrong JSON types are rejected by the graph schema or input decoder.
    }
}

pub(crate) fn response_bounds() -> Vec<(&'static str, Value, bool)> {
    let mut cases = Vec::new();
    for (field, value, valid) in [
        ("version", json!("é".repeat(32)), false),
        ("version", json!("a".repeat(63)), false),
        ("version", json!("a".repeat(65)), false),
        ("threadId", json!("x".repeat(2048)), true),
        ("threadId", json!("x".repeat(2049)), false),
        ("threadId", json!(""), false),
        ("threadId", json!("thread\n1"), false),
        ("response", json!("x".repeat(64 * 1024)), true),
        ("response", json!("x".repeat(64 * 1024 + 1)), false),
        ("response", json!(" \t\n"), false),
        ("response", json!("text\r"), false),
        ("response", json!("text\n\tmore"), true),
        ("disposition", json!("resolve_all"), false),
    ] {
        let mut reply = response(json!("a".repeat(64)));
        reply[field] = value;
        cases.push((field, json!([reply]), valid));
    }
    for (count, text_size, valid) in [(1000, 1, true), (1001, 1, false), (1000, 1100, false)] {
        let replies = (0..count)
            .map(|index| {
                let mut reply = response(json!("a".repeat(64)));
                reply["threadId"] = json!(format!("thread-{index}"));
                reply["response"] = json!("x".repeat(text_size));
                reply
            })
            .collect::<Vec<_>>();
        cases.push(("array bound", json!(replies), valid));
    }
    cases
}

pub(crate) fn metadata_graph(mode: DeliveryMode) -> GraphSpec {
    let text = json!({"type":{"kind":"string"},"required":true});
    let schema = json!({"kind":"record","fields":{
        "title":text,"description":text,"issueNumber":text,
        "reviewResponses":{"type":crate::native_v2_delivery::contract::review_responses_schema().assert_value(),"required":true}
    }});
    let mut delivery = delivery_verifier("deliver", mode);
    delivery["input"] = schema.clone();
    delivery["inputBindings"] = json!(
        ["title", "description", "issueNumber", "reviewResponses"]
            .map(|field| json!({"target":[field],"value":{"source":"state","path":[field]}}))
    );
    let mut value = serde_json::to_value(graph(vec![
        null_step("work", "agent.work@1"),
        null_verifier("review", "agent.review@1"),
        delivery,
        succeed("done"),
    ]))
    .assert_value();
    value["initialInput"] = schema.clone();
    value["root"]["state"] = schema;
    serde_json::from_value(value).assert_value()
}

pub(crate) fn metadata_nodes() -> BTreeMap<NodeName, NodeRuntimeBinding> {
    BTreeMap::from([
        (named("work"), binding("claude-sonnet-5", None)),
        (named("review"), binding("claude-sonnet-5", None)),
        (named("deliver"), delivery_binding()),
    ])
}

async fn check(request: RunSubmission, valid: bool, label: &str) {
    for policy in [DeliveryPolicy::Optional, DeliveryPolicy::Required] {
        let intent = NativeV2Admission
            .validate_intent(&submission_intent(&request), policy)
            .await;
        let admitted = NativeV2Admission
            .admit_with_policy(request.clone(), policy)
            .await;
        assert_eq!(intent.is_ok(), valid, "intent {label}: {intent:?}");
        assert_eq!(admitted.is_ok(), valid, "admit {label}: {admitted:?}");
        if !valid {
            for error in [
                intent.assert_error().to_string(),
                admitted.assert_error().to_string(),
            ] {
                for expected in expected_diagnostic(label) {
                    assert!(error.contains(expected), "{label}: {error}");
                }
            }
        }
    }
}

#[tokio::test]
async fn known_delivery_metadata_is_validated_before_execution() {
    for mode in [DeliveryMode::PullRequestV2, DeliveryMode::MergeV3] {
        let mut request = submission(metadata_graph(mode), metadata_nodes());
        request.initial_input = manifest();
        check(request.clone(), true, "internal feedback only").await;
        request.initial_input["reviewResponses"] = json!([response(json!("aB09".repeat(16)))]);
        check(request.clone(), true, "hex version").await;
        for (label, patch) in invalid_metadata() {
            request.initial_input = manifest();
            request
                .initial_input
                .as_object_mut()
                .assert_value()
                .extend(patch.as_object().assert_value().clone());
            check(request.clone(), false, label).await;
        }
        for (label, responses, valid) in response_bounds() {
            request.initial_input = manifest();
            request.initial_input["reviewResponses"] = responses;
            check(request.clone(), valid, label).await;
        }
    }
}

#[tokio::test]
async fn delivery_metadata_validates_nested_target_bindings() {
    for mode in [DeliveryMode::PullRequestV2, DeliveryMode::MergeV3] {
        for field in ["title", "description", "issueNumber", "reviewResponses"] {
            let mut value = serde_json::to_value(metadata_graph(mode)).assert_value();
            let delivery = &mut value["root"]["children"][2];
            let field_type = delivery["input"]["fields"][field]["type"].clone();
            delivery["input"]["fields"][field]["type"] = json!({"kind":"record","fields":{
                "value":{"type":field_type,"required":true}
            }});
            for binding in delivery["inputBindings"].as_array_mut().assert_value() {
                if binding["target"][0] == field {
                    binding["target"] = json!([field, "value"]);
                }
            }
            let mut request = submission(
                serde_json::from_value(value).assert_value(),
                metadata_nodes(),
            );
            request.initial_input = manifest();
            check(request, false, field).await;
        }
    }
}

#[tokio::test]
async fn delivery_metadata_follows_bindings_and_profile_projection() {
    for mode in [DeliveryMode::PullRequestV2, DeliveryMode::MergeV3] {
        let mut value = serde_json::to_value(metadata_graph(mode)).assert_value();
        let schema = value["initialInput"].clone();
        let caller = json!({"kind":"record","fields":{
            "metadata":{"type":schema,"required":true},
            "reviewResponses":{"type":{"kind":"string"},"required":true}
        }});
        value["initialInput"] = caller.clone();
        value["root"]["state"] = caller;
        for binding in value["root"]["children"][2]["inputBindings"]
            .as_array_mut()
            .assert_value()
        {
            let field = binding["target"][0].clone();
            binding["value"]["path"] = json!(["metadata", field]);
        }
        let body = value["root"].clone();
        // Expansion projects away the unrelated caller field before entering this body.
        let projected = json!({"kind":"record","fields":{
            "metadata":{"type":schema,"required":true}
        }});
        value["root"] = json!({"kind":"seq","name":"caller","state":value["initialInput"],
            "children":[{"kind":"profile","name":"imported","profile":"delivery",
                "body":body,"initialInput":projected},succeed("caller_done")],"promotedStatePaths":[]});
        // The body state must also omit the unrelated caller field.
        value["root"]["children"][0]["body"]["state"] = projected;
        let mut request = submission(
            serde_json::from_value(value).assert_value(),
            metadata_nodes(),
        );
        request.initial_input =
            json!({"metadata":manifest(), "reviewResponses":"unbound namesake"});
        check(request.clone(), true, "unbound namesake").await;
        request.initial_input["metadata"]["issueNumber"] = json!("0208");
        check(request, false, "renamed nested binding in profile").await;
    }
}

#[tokio::test]
async fn delivery_metadata_allows_values_produced_later_and_legacy_inputs() {
    for mode in [DeliveryMode::PullRequestV2, DeliveryMode::MergeV3] {
        let mut value = serde_json::to_value(metadata_graph(mode)).assert_value();
        let schema = value["initialInput"].clone();
        value["initialInput"] = json!({"kind":"record","fields":{}});
        let mut writer = null_step("work", "agent.work@1");
        writer["output"] = schema;
        writer["writeBindings"] =
            json!(["title","description","issueNumber","reviewResponses"].map(|field|
            json!({"target":[field],"value":{"node":"work","channel":"out","path":[field]}})));
        value["root"]["children"][0] = writer;
        let mut request = submission(
            serde_json::from_value(value).assert_value(),
            metadata_nodes(),
        );
        request.initial_input = json!({});
        check(request.clone(), true, "worker-produced metadata").await;
        // A known issue still needs validation when the other fields will be generated.
        let mut value = serde_json::to_value(&request.graph).assert_value();
        value["initialInput"] = json!({"kind":"record","fields":{
            "issueNumber":{"type":{"kind":"string"},"required":true}
        }});
        value["root"]["children"][0]["writeBindings"]
            .as_array_mut()
            .assert_value()
            .retain(|binding| binding["target"][0] != "issueNumber");
        request.graph = serde_json::from_value(value).assert_value();
        request.initial_input = json!({"issueNumber":"208"});
        check(request.clone(), true, "partially generated metadata").await;
        request.initial_input["issueNumber"] = json!("0208");
        check(request, false, "invalid known field in partial manifest").await;

        // Caller namesakes are projected away; the imported worker produces the metadata.
        let mut value = serde_json::to_value(metadata_graph(mode)).assert_value();
        let schema = value["initialInput"].clone();
        let mut writer = null_step("work", "agent.work@1");
        writer["output"] = schema;
        writer["writeBindings"] =
            json!(["title","description","issueNumber","reviewResponses"].map(|field|
            json!({"target":[field],"value":{"node":"work","channel":"out","path":[field]}})));
        value["root"]["children"][0] = writer;
        let body = value["root"].clone();
        value["root"] = json!({"kind":"seq","name":"caller","state":value["initialInput"],
            "children":[{"kind":"profile","name":"imported","profile":"delivery",
                "body":body,"initialInput":{"kind":"record","fields":{}}},succeed("caller_done")],
            "promotedStatePaths":[]});
        let mut request = submission(
            serde_json::from_value(value).assert_value(),
            metadata_nodes(),
        );
        request.initial_input = manifest();
        request.initial_input["issueNumber"] = json!("0208");
        check(request, true, "projected-away caller metadata").await;

        let mut request = submission(
            graph(vec![delivery_verifier("deliver", mode), succeed("done")]),
            BTreeMap::from([(named("deliver"), delivery_binding())]),
        );
        check(request.clone(), true, "legacy null").await;
        let schema = json!({"kind":"record","fields":{"issueNumber":{"type":{"kind":"string"},"required":true}}});
        let mut value = serde_json::to_value(&request.graph).assert_value();
        value["initialInput"] = schema.clone();
        value["root"]["state"] = schema.clone();
        value["root"]["children"][0]["input"] = schema;
        value["root"]["children"][0]["inputBindings"] =
            json!([{"target":["issueNumber"],"value":{"source":"state","path":["issueNumber"]}}]);
        request.graph = serde_json::from_value(value).assert_value();
        for issue in [
            "208",
            "https://github.com/acme/api/issues/12",
            "https://gitlab.example/acme/api/-/issues/12",
            "https://linear.app/acme/issue/ENG-42",
            "https://acme.atlassian.net/browse/PAY-412",
        ] {
            request.initial_input = json!({"issueNumber":issue});
            check(request.clone(), true, issue).await;
        }
        request.initial_input = json!({"issueNumber":""});
        check(request, false, "empty legacy issue").await;
    }
}
