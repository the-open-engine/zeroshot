use super::*;
use openengine_cluster_server::{
    admission::GraphVerifier,
    graph_verifier::ProductionGraphVerifier,
    worker_registry::{WorkerRegistry, WorkerRegistryError},
};
use crate::full_v1_reducer::{FullV1Reducer, ReductionInput, TerminalProjection};

struct NoWorkers;
#[async_trait::async_trait]
impl WorkerRegistry for NoWorkers {
    async fn resolve(
        &self,
        worker: &openengine_cluster_protocol::WorkerRef,
    ) -> Result<openengine_cluster_protocol::WorkerDescriptor, WorkerRegistryError> {
        Err(WorkerRegistryError::NotFound {
            worker: worker.clone(),
        })
    }
}

fn result_document() -> Value {
    let input =
        json!({"kind":"record","fields":{"seed":{"type":{"kind":"integer"},"required":true}}});
    let mut request = profile_request();
    request["graph"]["initialInput"] = input.clone();
    request["graph"]["root"] = json!({
        "kind":"succeed","name":"child_done", "output":{"kind":"record","fields":{"value":{"type":{"kind":"integer"},"required":true}}},
        "bindings":[{"target":["value"],"value":{"source":"state","path":["seed"]}}]
    });
    request["runtime"]["nodes"] = json!({});
    request
}

fn result_parent(child: &Value) -> Value {
    let mut parent = child.clone();
    parent["name"] = json!("parent");
    parent["graph"]["root"] = json!({"kind":"seq","name":"root","state":child["graph"]["initialInput"],"promotedStatePaths":[],"children":[
        {"kind":"profile","name":"call","profile":"browser-test"},
        {"kind":"succeed","name":"done","output":{"kind":"record","fields":{}},"bindings":[]}
    ]});
    parent
}

fn result_fields(body: Value) -> Value {
    let mut graph = result_document()["graph"].clone();
    graph["root"] = json!({"kind":"profile","name":"call","profile":"child","body":body,"initialInput":{"kind":"null"}});
    workspace::profile_outputs(&serde_json::from_value(graph).assert_value()).assert_value()["call"]
        .clone()
}

fn result_type<'a>(fields: &'a Value, path: &[&str]) -> Option<&'a Value> {
    fields
        .as_array()?
        .iter()
        .find(|field| field["path"] == json!(path))
        .map(|field| &field["type"])
}

#[tokio::test]
async fn nested_profile_result_paths_survive_incompatible_optional_siblings() {
    let root = openengine_cluster_testkit::TemporaryDirectory::for_test("nested-profile-results");
    let state = state(root.as_path().to_owned(), "https://local.example");
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-zeroshot-workspace",
        state.workspace.id.parse().assert_value(),
    );
    let left = compound_result_type();
    let mut right = left.clone();
    right["fields"]["count"]["type"] = json!({"kind":"string"});
    let initial = json!({"kind":"record","fields":{
        "left":{"type":left,"required":true},"right":{"type":right,"required":true}
    }});
    let terminal = |name, value_type, source| {
        json!({"kind":"succeed","name":name,
            "output":{"kind":"record","fields":{"data":{"type":value_type,"required":true}}},
            "bindings":[{"target":["data"],"value":{"source":"state","path":[source]}}]
        })
    };
    let mut child = result_document();
    child["graph"]["initialInput"] = initial.clone();
    let mut gate = profile_request()["graph"]["root"]["children"][0].clone();
    gate["name"] = json!("gate");
    gate["worker"] = json!("agent.gate@1");
    gate["kind"] = json!("verifier");
    gate["input"] = json!({"kind":"null"});
    gate["output"] = json!({"kind":"null"});
    gate["inputBindings"] = json!([]);
    gate["writeBindings"] = json!([]);
    gate["diagnostic"] = json!({"kind":"null"});
    gate["signals"] = json!({"verdict":["accepted","rejected"]});
    child["runtime"]["nodes"] = json!({"gate":{"kind":"agent","model":"opaque-model"}});
    child["graph"]["root"] = json!({"kind":"seq","name":"child","state":initial,"promotedStatePaths":[],"children":[gate,
        {"kind":"choice","name":"choose","state":initial,"promotedStatePaths":[],
            "branches":[{"when":{"kind":"in","value":{"source":"signal","name":"gate","field":"verdict"},"labels":["accepted"]},"node":terminal("left_done",left,"left")}],
            "otherwise":terminal("right_done",right,"right")}
    ]});
    let _ = save(
        State(state.clone()),
        headers,
        Ok(Bytes::from(child.to_string())),
    )
    .await
    .assert_value();
    let mut parent = result_parent(&child);
    parent["runtime"]["nodes"] = json!({});
    let document = json!({"graph":parent["graph"],"runtime":parent["runtime"]});
    let Json(outputs) =
        profile_outputs(State(state.clone()), Ok(Bytes::from(document.to_string())))
            .await
            .assert_value();
    assert_eq!(
        outputs,
        json!({"call":[{"path":["data","text"],"type":{"kind":"string"}}]})
    );
    let mut edit = document.clone();
    edit["action"] = json!({"kind":"connect","target":{"node":"done","input":"text"},"source":{"kind":"node_output","node":"call","channel":"out","path":["data","text"]}});
    let Json(authored) = data_author(State(state.clone()), Ok(Bytes::from(edit.to_string())))
        .await
        .assert_value();
    assert_eq!(
        authored["graph"]["root"]["children"][0]["writeBindings"][0]["value"]["path"],
        json!(["data", "text"])
    );
    assert!(
        authored["graph"]["root"]["children"][0]
            .get("body")
            .is_none()
    );
    assert_eq!(authored["runtime"], document["runtime"]);
    let Json(valid) = validate(State(state.clone()), Ok(Bytes::from(authored.to_string())))
        .await
        .assert_value();
    assert_eq!(valid, json!({"valid":true}));
    for path in [json!(["data"]), json!(["data", "count"])] {
        edit["action"]["source"]["path"] = path;
        assert!(
            data_author(State(state.clone()), Ok(Bytes::from(edit.to_string())))
                .await
                .is_err()
        );
    }
}

fn compound_result_type() -> Value {
    json!({"kind":"record","fields":{
        "text":{"type":{"kind":"string"},"required":true},
        "count":{"type":{"kind":"integer"},"required":false},
        "details":{"type":{"kind":"record","fields":{
            "score":{"type":{"kind":"integer"},"required":false}
        }},"required":false}
    }})
}

#[test]
fn compound_result_choices_preserve_optional_descendants_across_completions() {
    let terminal = |name, value| json!({"kind":"succeed","name":name,"output":value,"bindings":[]});
    let compound = compound_result_type();
    let output = json!({"kind":"record","fields":{
        "data":{"type":compound,"required":true},
        "rows":{"type":{"kind":"array","items":compound},"required":true},
        "optional":{"type":compound,"required":false}
    }});
    assert_eq!(
        result_fields(terminal("only", output.clone())),
        json!([
            {"path":["data"],"type":compound},
            {"path":["data","text"],"type":{"kind":"string"}},
            {"path":["rows"],"type":{"kind":"array","items":compound}}
        ])
    );

    let mut other = output.clone();
    other["fields"]["data"]["type"]["fields"]
        .as_object_mut()
        .assert_value()
        .remove("count");
    other["fields"]["data"]["type"]["fields"]["label"] =
        json!({"type":{"kind":"string"},"required":true});
    other["fields"]["rows"]["type"]["items"] = other["fields"]["data"]["type"].clone();
    let body = json!({"kind":"choice","name":"route","state":{"kind":"null"},"promotedStatePaths":[],
        "branches":[{"when":{"kind":"in","value":{"source":"signal","name":"gate","field":"verdict"},"labels":["accepted"]},"node":terminal("one",output)}],
        "otherwise":terminal("two",other)
    });
    let actual = result_fields(body.clone());
    let mut merged = compound.clone();
    merged["fields"]["label"] = json!({"type":{"kind":"string"},"required":false});
    assert_eq!(result_type(&actual, &["data"]), Some(&merged));
    assert_eq!(
        result_type(&actual, &["rows"]),
        Some(&json!({"kind":"array","items":merged}))
    );
    let value_type: openengine_cluster_protocol::PayloadType =
        serde_json::from_value(result_type(&actual, &["data"]).assert_value().clone())
            .assert_value();
    let array_type: openengine_cluster_protocol::PayloadType =
        serde_json::from_value(result_type(&actual, &["rows"]).assert_value().clone())
            .assert_value();
    for data in [
        json!({"text":"hello"}),
        json!({"text":"hello","count":7,"details":{"score":9}}),
        json!({"text":"hello","label":"other"}),
    ] {
        value_type.validate_value(&data).assert_value();
        array_type.validate_value(&json!([data])).assert_value();
    }
    // A compound field cannot silently lose an incompatible descendant either.
    let mut incompatible = body;
    incompatible["otherwise"]["output"]["fields"]["data"]["type"]["fields"]["count"] =
        json!({"type":{"kind":"string"},"required":false});
    let schema = result_fields(incompatible);
    assert!(result_type(&schema, &["data"]).is_none());
    assert_eq!(
        result_type(&schema, &["data", "text"]),
        Some(&json!({"kind":"string"}))
    );
    assert!(result_type(&schema, &["rows"]).is_some());
}

#[tokio::test]
async fn compound_profile_results_validate_with_optional_descendants_present_or_absent() {
    let root = openengine_cluster_testkit::TemporaryDirectory::for_test("compound-profile-results");
    let state = state(root.as_path().to_owned(), "https://local.example");
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-zeroshot-workspace",
        state.workspace.id.parse().assert_value(),
    );
    let compound = compound_result_type();
    let output = json!({"kind":"record","fields":{
        "data":{"type":compound,"required":true},
        "rows":{"type":{"kind":"array","items":compound},"required":true}
    }});
    let mut child = result_document();
    child["graph"]["initialInput"] = output.clone();
    child["graph"]["root"]["output"] = output.clone();
    child["graph"]["root"]["bindings"] = json!([
        {"target":["data"],"value":{"source":"state","path":["data"]}},
        {"target":["rows"],"value":{"source":"state","path":["rows"]}}
    ]);
    let _ = save(
        State(state.clone()),
        headers,
        Ok(Bytes::from(child.to_string())),
    )
    .await
    .assert_value();
    let parent = result_parent(&child);
    let mut document = json!({"graph":parent["graph"],"runtime":parent["runtime"]});
    let Json(outputs) =
        profile_outputs(State(state.clone()), Ok(Bytes::from(document.to_string())))
            .await
            .assert_value();
    assert_eq!(
        outputs,
        json!({"call":[
            {"path":["data"],"type":compound},
            {"path":["data","text"],"type":{"kind":"string"}},
            {"path":["rows"],"type":{"kind":"array","items":compound}}
        ]})
    );
    let action = |input, path| json!({"kind":"connect","target":{"node":"done","input":input},"source":{"kind":"node_output","node":"call","channel":"out","path":path}});
    let mut optional = document.clone();
    optional["action"] = action("count", json!(["data", "count"]));
    assert!(
        data_author(State(state.clone()), Ok(Bytes::from(optional.to_string())))
            .await
            .err()
            .assert_value()
            .message
            .contains("required")
    );
    for (input, path) in [
        ("result", json!(["data"])),
        ("rows", json!(["rows"])),
        ("text", json!(["data", "text"])),
    ] {
        document["action"] = action(input, path);
        let Json(authored) =
            data_author(State(state.clone()), Ok(Bytes::from(document.to_string())))
                .await
                .assert_value();
        document = authored;
    }
    assert_eq!(
        document["graph"]["root"]["children"][1]["output"]["fields"]["result"]["type"],
        compound
    );
    let terminal_type: openengine_cluster_protocol::PayloadType =
        serde_json::from_value(document["graph"]["root"]["children"][1]["output"].clone())
            .assert_value();
    let (frozen, _) = resolve_profiles(
        &state,
        serde_json::from_value(document).assert_value(),
        None,
    )
    .await
    .assert_value();
    let verified = ProductionGraphVerifier::new(NoWorkers)
        .verify(&frozen)
        .await
        .assert_value();
    for data in [
        json!({"text":"hello"}),
        json!({"text":"hello","count":7,"details":{"score":9}}),
    ] {
        let input = json!({"data":data,"rows":[data]});
        let reduction = FullV1Reducer::native_v2(&verified)
            .reduce(ReductionInput {
                initial_input: &input,
                executions: &[],
                next_execution: 1,
                next_node_instance: 1,
            })
            .assert_value();
        let Some(TerminalProjection::Succeeded { output }) = reduction.terminal else {
            panic!("Expected successful compound result");
        };
        assert_eq!(output, json!({"result":data,"rows":[data],"text":"hello"}));
        terminal_type.validate_value(&output).assert_value();
    }
}

#[test]
fn result_choices_exclude_optional_missing_incompatible_and_nested_fields() {
    let result = |label, count, optional| {
        json!({"kind":"record","fields":{
            "label":{"type":{"kind":"enum","values":[label]},"required":true},
            "count":{"type":{"kind":count},"required":true},
            "optional":{"type":{"kind":"string"},"required":optional}
        }})
    };
    let terminal =
        |name, output| json!({"kind":"succeed","name":name,"output":output,"bindings":[]});
    let first = result("one", "integer", true);
    let mut second = result("two", "number", false);
    second["fields"]["branchOnly"] = json!({"type":{"kind":"string"},"required":true});
    let body = json!({"kind":"seq","name":"child","state":{"kind":"null"},"promotedStatePaths":[],"children":[
        {"kind":"profile","name":"private","profile":"nested","initialInput":{"kind":"null"},
            "body":terminal("private_done",json!({"kind":"null"}))},
        {"kind":"choice","name":"route","state":{"kind":"null"},"promotedStatePaths":[],
            "branches":[{"when":{"kind":"in","value":{"source":"signal","name":"gate","field":"verdict"},"labels":["accepted"]},"node":terminal("one",first.clone())}],
            "otherwise":terminal("two",second)}
    ]});
    assert_eq!(
        result_fields(body.clone()),
        json!([
            {"path":["count"],"type":{"kind":"number"}},
            {"path":["label"],"type":{"kind":"enum","values":["one","two"]}}
        ])
    );
    let mut incompatible = body;
    incompatible["children"][1]["otherwise"]["output"]["fields"]["count"]["type"] =
        json!({"kind":"string"});
    assert!(result_type(&result_fields(incompatible), &["count"]).is_none());
    // Even one completion must not advertise its optional fields as guaranteed results.
    assert!(
        result_type(
            &result_fields(terminal("only", result("one", "integer", false))),
            &["optional"]
        )
        .is_none()
    );
}

#[tokio::test]
async fn saved_profile_result_connects_saves_reopens_and_runs_without_exposing_expansions() {
    result_round_trip(false).await;
}

#[tokio::test]
async fn fixed_loop_profile_result_connects_saves_reopens_and_runs() {
    result_round_trip(true).await;
}

async fn result_round_trip(in_loop: bool) {
    let root = openengine_cluster_testkit::TemporaryDirectory::for_test("profile-results");
    let state = state(root.as_path().to_owned(), "https://local.example");
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-zeroshot-workspace",
        state.workspace.id.parse().assert_value(),
    );
    let child = result_document();
    let _ = save(
        State(state.clone()),
        headers.clone(),
        Ok(Bytes::from(child.to_string())),
    )
    .await
    .assert_value();
    let mut parent = result_parent(&child);
    if in_loop {
        parent["graph"]["root"]["children"][0] = json!({
            "kind":"loop","name":"rounds","state":child["graph"]["initialInput"],
            "maxIterations":2,"promotedStatePaths":[],
            "body":parent["graph"]["root"]["children"][0]
        });
    }
    let document = json!({"graph":parent["graph"],"runtime":parent["runtime"]});
    let Json(outputs) =
        profile_outputs(State(state.clone()), Ok(Bytes::from(document.to_string())))
            .await
            .assert_value();
    assert_eq!(
        outputs,
        json!({"call":[{"path":["value"],"type":{"kind":"integer"}}]})
    );
    let mut edit = document.clone();
    edit["action"] = json!({"kind":"connect","target":{"node":"done","input":"value"},"source":{"kind":"node_output","node":"call","channel":"out","path":["value"]}});
    let Json(authored) = data_author(State(state.clone()), Ok(Bytes::from(edit.to_string())))
        .await
        .assert_value();
    assert_eq!(authored["runtime"], document["runtime"]);
    let activity = &authored["graph"]["root"]["children"][0];
    let reference = if in_loop { &activity["body"] } else { activity };
    assert!(reference.get("body").is_none());
    assert!(reference.get("initialInput").is_none());
    assert_eq!(
        reference["writeBindings"][0]["value"],
        json!({"node":"call","channel":"out","path":["value"]})
    );
    if in_loop {
        assert_eq!(
            activity["promotedStatePaths"],
            json!([reference["writeBindings"][0]["target"]])
        );
    }
    parent["graph"] = authored["graph"].clone();
    let Json(saved) = save(
        State(state.clone()),
        headers,
        Ok(Bytes::from(parent.to_string())),
    )
    .await
    .assert_value();
    let Json(reopened) = show(State(state.clone()), Path("parent".into()))
        .await
        .assert_value();
    assert_eq!(reopened, saved);
    assert_eq!(reopened["profile"]["graph"], authored["graph"]);
    let name = RunProfileName::new("parent").assert_value();
    let reopened = serde_json::from_value(json!({
        "graph":reopened["profile"]["graph"],"runtime":reopened["profile"]["runtime"]
    }))
    .assert_value();
    let (frozen, _) = resolve_profiles(&state, reopened, Some(name))
        .await
        .assert_value();
    let verified = ProductionGraphVerifier::new(NoWorkers)
        .verify(&frozen)
        .await
        .assert_value();
    let reduction = FullV1Reducer::native_v2(&verified)
        .reduce(ReductionInput {
            initial_input: &json!({"seed":42}),
            executions: &[],
            next_execution: 1,
            next_node_instance: 1,
        })
        .assert_value();
    assert_eq!(
        reduction.terminal,
        Some(TerminalProjection::Succeeded {
            output: json!({"value":42})
        })
    );

    // A client cannot use result discovery or data authoring to submit its own expansion.
    for route in ["profile-outputs", "data"] {
        let mut invalid = edit.clone();
        let activity = &mut invalid["graph"]["root"]["children"][0];
        let reference = if in_loop {
            &mut activity["body"]
        } else {
            activity
        };
        reference["body"] = child["graph"]["root"].clone();
        let result = if route == "data" {
            data_author(State(state.clone()), Ok(Bytes::from(invalid.to_string()))).await
        } else {
            invalid.as_object_mut().assert_value().remove("action");
            profile_outputs(State(state.clone()), Ok(Bytes::from(invalid.to_string()))).await
        };
        assert!(
            result
                .err()
                .assert_value()
                .message
                .contains("omit its expansion")
        );
    }
}

#[tokio::test]
async fn profile_result_authoring_preserves_incomplete_runtime_and_unrelated_edits() {
    let root = openengine_cluster_testkit::TemporaryDirectory::for_test("profile-result-drafts");
    let state = state(root.as_path().to_owned(), "https://local.example");
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-zeroshot-workspace",
        state.workspace.id.parse().assert_value(),
    );
    let child = result_document();
    let _ = save(
        State(state.clone()),
        headers,
        Ok(Bytes::from(child.to_string())),
    )
    .await
    .assert_value();
    let mut parent = result_parent(&child);
    let mut worker = profile_request()["graph"]["root"]["children"][0].clone();
    worker["output"] = child["graph"]["root"]["output"].clone();
    parent["graph"]["root"]["children"]
        .as_array_mut()
        .assert_value()
        .insert(1, worker);
    let input_action = json!({"kind":"run_input_field","name":"draft_input","type":{"kind":"string"},"required":false});
    let connect = json!({"kind":"connect","target":{"node":"done","input":"value"},"source":{"kind":"node_output","node":"call","channel":"out","path":["value"]}});
    for runtime in [
        json!({"harness":"","provider":"","nodes":{}}),
        json!({"harness":"codex","provider":"openai","nodes":{"worker":{"kind":"agent","model":""}}}),
        json!({}),
    ] {
        let document = json!({"graph":parent["graph"],"runtime":runtime});
        let Json(outputs) =
            profile_outputs(State(state.clone()), Ok(Bytes::from(document.to_string())))
                .await
                .assert_value();
        assert_eq!(
            outputs,
            json!({"call":[{"path":["value"],"type":{"kind":"integer"}}]})
        );
        for action in [&input_action, &connect] {
            let mut request = document.clone();
            request["action"] = action.clone();
            let Json(authored) =
                data_author(State(state.clone()), Ok(Bytes::from(request.to_string())))
                    .await
                    .assert_value();
            assert_eq!(authored["runtime"], runtime);
            assert!(
                authored["graph"]["root"]["children"][0]
                    .get("body")
                    .is_none()
            );
        }
        assert!(
            validate(State(state.clone()), Ok(Bytes::from(document.to_string())))
                .await
                .is_err()
        );

        // A missing, unrelated dependency must not block ordinary draft edits or worker outputs.
        let mut unrelated = document;
        unrelated["graph"]["root"]["children"][0]["profile"] = json!("not-saved");
        let mut worker_connect = connect.clone();
        worker_connect["source"]["node"] = json!("worker");
        for action in [&input_action, &worker_connect] {
            unrelated["action"] = action.clone();
            let Json(authored) =
                data_author(State(state.clone()), Ok(Bytes::from(unrelated.to_string())))
                    .await
                    .assert_value();
            assert_eq!(authored["runtime"], runtime);
            assert_eq!(
                authored["graph"]["root"]["children"][0]["profile"],
                "not-saved"
            );
        }
    }
}

#[tokio::test]
async fn profile_feedback_reuse_resolves_the_writer_and_preserves_existing_routes() {
    let root = openengine_cluster_testkit::TemporaryDirectory::for_test("profile-feedback");
    let state = state(root.as_path().to_owned(), "https://local.example");
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-zeroshot-workspace",
        state.workspace.id.parse().assert_value(),
    );
    let child = result_document();
    let _ = save(
        State(state.clone()),
        headers,
        Ok(Bytes::from(child.to_string())),
    )
    .await
    .assert_value();
    let mut donor = profile_request()["graph"]["root"]["children"][0].clone();
    donor["name"] = json!("draft");
    donor["worker"] = json!("agent.draft@1");
    donor["input"] = child["graph"]["initialInput"].clone();
    donor["inputBindings"] =
        json!([{"target":["seed"],"value":{"source":"state","path":["seed"]}}]);
    donor["writeBindings"] = json!([]);
    let mut consumer = donor.clone();
    consumer["name"] = json!("assemble");
    consumer["worker"] = json!("agent.assemble@1");
    consumer["input"] = json!({"kind":"null"});
    consumer["inputBindings"] = json!([]);
    let mut parent = result_parent(&child);
    let call = json!({"kind":"profile","name":"call","profile":"browser-test","writeBindings":[{"target":["seed"],"value":{"node":"call","channel":"out","path":["value"]}}]});
    parent["graph"]["root"]["children"][0] = json!({
        "kind":"loop","name":"rounds","state":child["graph"]["initialInput"],"maxIterations":2,"promotedStatePaths":[],
        "body":{"kind":"seq","name":"round","state":child["graph"]["initialInput"],"promotedStatePaths":[["seed"]],"children":[donor,consumer,call]}
    });
    parent["runtime"]["nodes"] = json!({"draft":{"kind":"agent","model":"opaque-model"},"assemble":{"kind":"agent","model":"opaque-model"}});
    for runtime in [parent["runtime"].clone(), json!({})] {
        let mut document = json!({"graph":parent["graph"],"runtime":runtime});
        let before = document.clone();
        document["action"] = json!({"kind":"connect","target":{"node":"assemble","input":"reused"},"source":{"kind":"loop_input","node":"draft","path":["seed"]}});
        let Json(authored) =
            data_author(State(state.clone()), Ok(Bytes::from(document.to_string())))
                .await
                .assert_value();
        let mut expected = before;
        let receiver = &mut expected["graph"]["root"]["children"][0]["body"]["children"][1];
        receiver["input"] = json!({"kind":"record","fields":{"reused":{"type":{"kind":"integer"},"required":true}}});
        receiver["inputBindings"] =
            json!([{"target":["reused"],"value":{"source":"state","path":["seed"]}}]);
        assert_eq!(authored, expected);
        if runtime.get("harness").is_some() {
            let _ = validate(State(state.clone()), Ok(Bytes::from(authored.to_string())))
                .await
                .assert_value();
        }
    }
}

fn error_sources(value: &Value, names: &mut std::collections::BTreeSet<String>) {
    match value {
        Value::Object(fields) => {
            if value["source"] == "error" {
                names.insert(value["name"].as_str().assert_value().to_owned());
            }
            for child in fields.values() {
                error_sources(child, names);
            }
        }
        Value::Array(items) => {
            for child in items {
                error_sources(child, names);
            }
        }
        _ => {}
    }
}

#[tokio::test]
async fn common_profile_choice_results_connect_and_preserve_mixed_worker_protection() {
    let root = openengine_cluster_testkit::TemporaryDirectory::for_test("profile-choice");
    let state = state(root.as_path().to_owned(), "https://local.example");
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-zeroshot-workspace",
        state.workspace.id.parse().assert_value(),
    );
    let child = result_document();
    let _ = save(
        State(state.clone()),
        headers,
        Ok(Bytes::from(child.to_string())),
    )
    .await
    .assert_value();
    for mixed in [false, true] {
        let mut gate = profile_request()["graph"]["root"]["children"][0].clone();
        gate["name"] = json!("gate");
        gate["worker"] = json!("agent.gate@1");
        gate["kind"] = json!("verifier");
        gate["diagnostic"] = json!({"kind":"null"});
        gate["signals"] = json!({"verdict":["accepted","rejected"]});
        gate["input"] = json!({"kind":"null"});
        gate["inputBindings"] = json!([]);
        gate["writeBindings"] = json!([]);
        let left = json!({"kind":"profile","name":"left","profile":"browser-test"});
        let mut right = json!({"kind":"profile","name":"right","profile":"browser-test"});
        let mut runtime = child["runtime"].clone();
        runtime["nodes"]["gate"] = json!({"kind":"agent","model":"opaque-model"});
        if mixed {
            right = profile_request()["graph"]["root"]["children"][0].clone();
            right["name"] = json!("right");
            right["worker"] = json!("agent.right@1");
            right["output"] = child["graph"]["root"]["output"].clone();
            right["input"] = json!({"kind":"null"});
            right["inputBindings"] = json!([]);
            right["writeBindings"] = json!([]);
            runtime["nodes"]["right"] = json!({"kind":"agent","model":"opaque-model"});
        }
        let choice = json!({
            "kind":"choice","name":"choose","state":child["graph"]["initialInput"],"promotedStatePaths":[],
            "branches":[{"when":{"kind":"in","value":{"source":"signal","name":"gate","field":"verdict"},"labels":["accepted"]},
                "node":{"kind":"seq","name":"left_branch","state":child["graph"]["initialInput"],"children":[left],"promotedStatePaths":[]}}],
            "otherwise":right
        });
        let mut parent = result_parent(&child);
        let done = parent["graph"]["root"]["children"][1].clone();
        parent["graph"]["root"]["children"] = json!([gate, choice, done]);
        let mut request = json!({"graph":parent["graph"],"runtime":runtime});
        request["action"] = json!({"kind":"connect","target":{"node":"done","input":"result"},"source":{"kind":"node_output","node":"choose","channel":"out","path":["value"]}});
        let Json(authored) =
            data_author(State(state.clone()), Ok(Bytes::from(request.to_string())))
                .await
                .assert_value();
        let route = &authored["graph"]["root"]["children"][1];
        assert!(
            route["branches"][0]["node"]["children"][0]
                .get("body")
                .is_none()
        );
        assert_eq!(
            route["branches"][0]["node"]["children"][0]["writeBindings"][0]["value"],
            json!({"node":"left","channel":"out","path":["value"]})
        );
        assert_eq!(
            route["otherwise"]["writeBindings"][0]["value"],
            json!({"node":"right","channel":"out","path":["value"]})
        );
        let mut errors = std::collections::BTreeSet::new();
        error_sources(&authored["graph"], &mut errors);
        assert_eq!(
            errors,
            if mixed {
                std::collections::BTreeSet::from(["right".to_owned()])
            } else {
                Default::default()
            }
        );
        assert_eq!(authored["runtime"], runtime);
        let _ = validate(State(state.clone()), Ok(Bytes::from(authored.to_string())))
            .await
            .assert_value();
    }
}

/// A saved profile hands on its result or ends the run itself, so nothing has to be handled before
/// a later step reads that result. That also holds in a group with outcome handling of its own,
/// for which the editor chooses nothing: an agent step there still needs its failure handled.
#[tokio::test]
async fn profile_result_is_readable_from_a_group_with_outcome_handling_of_its_own() {
    let root = openengine_cluster_testkit::TemporaryDirectory::for_test("profile-scope");
    let state = state(root.as_path().to_owned(), "https://local.example");
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-zeroshot-workspace",
        state.workspace.id.parse().assert_value(),
    );
    let child = result_document();
    let _ = save(
        State(state.clone()),
        headers,
        Ok(Bytes::from(child.to_string())),
    )
    .await
    .assert_value();
    let scope = &child["graph"]["initialInput"];
    let agent = |name: &str| {
        let mut agent = profile_request()["graph"]["root"]["children"][0].clone();
        agent["name"] = json!(name);
        agent["worker"] = json!(format!("agent.{name}@1"));
        agent["output"] = child["graph"]["root"]["output"].clone();
        agent["input"] = json!({"kind":"null"});
        agent["inputBindings"] = json!([]);
        agent["writeBindings"] = json!([]);
        agent
    };
    // The round ends the run when the reviser fails; nothing says what a failed drafter means.
    let handled = json!({
        "kind":"choice","name":"reviser_result","state":scope,"promotedStatePaths":[],
        "branches":[{
            "when":{"kind":"in","value":{"name":"reviser","source":"error","field":null},
                "labels":["crash","malformed","refusal","timeout"]},
            "node":{"kind":"fail","name":"reviser_failed","reason":"worker_failed"}
        }],
        "otherwise":{"kind":"profile","name":"again","profile":"browser-test"}
    });
    let round = json!({
        "kind":"seq","name":"round","state":scope,"promotedStatePaths":[],
        "children":[
            agent("drafter"),
            {"kind":"profile","name":"call","profile":"browser-test"},
            agent("reviser"),
            handled
        ]
    });
    let mut parent = result_parent(&child);
    let done = parent["graph"]["root"]["children"][1].clone();
    parent["graph"]["root"]["children"] = json!([
        {"kind":"loop","name":"rounds","state":scope,"maxIterations":2,"promotedStatePaths":[],"body":round},
        done
    ]);
    let mut runtime = child["runtime"].clone();
    for name in ["drafter", "reviser"] {
        runtime["nodes"][name] = json!({"kind":"agent","model":"opaque-model"});
    }
    let read = |node: &str| {
        let mut request = json!({"graph":parent["graph"],"runtime":runtime});
        request["action"] = json!({
            "kind":"connect","target":{"node":"done","input":"result"},
            "source":{"kind":"node_output","node":node,"channel":"out","path":["value"]}
        });
        data_author(State(state.clone()), Ok(Bytes::from(request.to_string())))
    };
    let Json(authored) = read("call").await.assert_value();
    let mut errors = std::collections::BTreeSet::new();
    error_sources(&authored["graph"], &mut errors);
    assert_eq!(
        errors,
        std::collections::BTreeSet::from(["reviser".to_owned()]),
        "no failure check is authored for a result that cannot fail"
    );
    assert_eq!(
        authored["graph"]["root"]["children"][0]["body"]["children"][1]["writeBindings"][0]["value"],
        json!({"node":"call","channel":"out","path":["value"]})
    );
    let _ = validate(State(state.clone()), Ok(Bytes::from(authored.to_string())))
        .await
        .assert_value();
    let refused = read("drafter").await.err().assert_value();
    assert!(
        refused
            .message
            .contains("configure its existing outcome handling explicitly"),
        "{}",
        refused.message
    );
}
