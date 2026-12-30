use super::*;
use openengine_cluster_testkit::assertions::AssertValue;

#[test]
fn live_file_answer_authority_follows_nested_records_and_arrays() {
    let request = |output| {
        json!({"kind":"verifier","name":"approval","worker":ASK_WORKER_REF,
            "input":{"kind":"null"},"output":output,"signals":{},
            "diagnostic":{"kind":"null"},"attempts":1,
            "inputBindings":[],"writeBindings":[]})
    };
    let record =
        |value| json!({"kind":"record","fields":{"optional":{"required":false,"type":value}}});
    for leaf in ["filepath", "string", "null", "boolean", "integer", "number"] {
        let mut output = json!({"kind":leaf});
        for _ in 0..3 {
            output = record(output);
            let node = request(output.clone());
            let serial = serde_json::from_value(node.clone()).assert_value();
            assert!(!has_live_file_answers(&serial));
            assert_eq!(needs_live_file_inputs(&serial, true), leaf == "filepath");
            let parallel = json!({"kind":"par","name":"parallel","state":{"kind":"null"},
                "join":{"kind":"all"},"branches":[node],"promotedStatePaths":[]});
            assert_eq!(
                has_live_file_answers(&serde_json::from_value(parallel).assert_value()),
                leaf == "filepath",
                "{output}"
            );
            output = json!({"kind":"array","items":output});
        }
    }
}

fn suspension() -> RunSuspension {
    serde_json::from_value(json!({"reason":"request","node":"approval","createdAt":1000,
        "request":{"id":"request-1","text":"Review?","signals":{"decision":["approved","rejected"]},
        "output":{"kind":"record","fields":{"feedback":{"required":true,"type":{"kind":"string"}}}},"expiresAt":2000}})).assert_value()
}

#[test]
fn selected_values_keep_legacy_reads_and_serialized_event_limits() {
    use crate::native_v2_contract::{ExecutionId, ExecutionRef, NodeInstanceId};
    use crate::v2_run_ledger::{MAX_EVENT_BYTES, PendingRequest, validate_event};
    use openengine_cluster_protocol::MAX_REQUEST_DECLARATION_BYTES;
    let hold = suspension();
    let RunSuspension::Request { request, .. } = &hold else {
        panic!()
    };
    assert!(request.values.is_empty());
    assert!(
        serde_json::to_value(request)
            .unwrap()
            .get("values")
            .is_none()
    );
    let reference = ExecutionRef {
        origin_run_id: None,
        public_run_id: None,
        run_id: RunId::new("bound-run"),
        node: serde_json::from_value(json!("approval")).unwrap(),
        node_instance: NodeInstanceId::new(1).unwrap(),
        execution: ExecutionId::new(1).unwrap(),
    };
    let mut vector = serde_json::to_value(request).unwrap();
    vector.as_object_mut().unwrap().remove("id");
    vector["kind"] = json!("request");
    vector["node"] = json!("approval");
    vector["values"] = json!({"selection":""});
    let vector = crate::v2_run_ledger::vector_event(
        &reference.run_id,
        serde_json::from_value(vector).unwrap(),
    )
    .unwrap();
    for (event, pointer, maximum) in [
        (
            RunEvent::NodeStarted {
                reference,
                occurrence: crate::full_v1_reducer::StructuralOccurrence {
                    node: serde_json::from_value(json!("approval")).unwrap(),
                    map_indices: vec![],
                },
                attempt: openengine_cluster_protocol::PositiveInteger::new(1).unwrap(),
                input: json!({"text":"Review?", "selection":""}),
            },
            "/input/selection",
            MAX_EVENT_BYTES,
        ),
        (
            RunEvent::RequestPrepared {
                pending: PendingRequest {
                    branch: None,
                    suspension: hold.clone(),
                    paths: Default::default(),
                },
            },
            "/pending/suspension/request/values/selection",
            MAX_REQUEST_DECLARATION_BYTES,
        ),
        (
            vector,
            "/vector/values/selection",
            MAX_REQUEST_DECLARATION_BYTES,
        ),
        (
            RunEvent::Suspended { suspension: hold },
            "/suspension/request/values/selection",
            MAX_REQUEST_DECLARATION_BYTES,
        ),
    ] {
        for extra in [0, 1] {
            let mut wire = serde_json::to_value(&event).unwrap();
            let parent = pointer.rsplit_once('/').unwrap().0;
            if wire.pointer(parent).is_none() {
                let request = parent.strip_suffix("/values").unwrap();
                wire.pointer_mut(request).unwrap()["values"] = json!({});
            }
            let (parent, key) = pointer.rsplit_once('/').unwrap();
            wire.pointer_mut(parent).unwrap()[key] = json!("");
            let padding = maximum - serde_json::to_vec(&wire).unwrap().len() + extra;
            *wire.pointer_mut(pointer).unwrap() =
                json!("\\".repeat(padding / 2) + &"x".repeat(padding % 2));
            let event: RunEvent = serde_json::from_value(wire).unwrap();
            assert_eq!(serde_json::to_vec(&event).unwrap().len(), maximum + extra);
            assert_eq!(validate_event(&event).is_ok(), extra == 0, "{pointer}");
        }
    }
}
fn answer(value: serde_json::Value) -> RunResumeFrom {
    serde_json::from_value(value).assert_value()
}
#[test]
fn deadline_precedes_shape_and_is_strict() {
    let valid = answer(
        json!({"kind":"answer","signals":{"decision":"approved"},"output":{"feedback":"ok"}}),
    );
    assert!(matches!(
        resolve(
            &suspension(),
            Some(&valid),
            UnixTimestampMillis::new(1999).assert_value()
        )
        .assert_value(),
        RequestResolution::Answer { .. }
    ));
    for selection in [
        valid,
        answer(json!({"kind":"answer","signals":{},"output":null})),
        RunResumeFrom::Expiry { request_id: None },
    ] {
        assert_eq!(
            resolve(
                &suspension(),
                Some(&selection),
                UnixTimestampMillis::new(2000).assert_value()
            )
            .assert_value(),
            RequestResolution::Expiry { request_id: None }
        );
    }
    assert!(
        resolve(
            &suspension(),
            Some(&RunResumeFrom::Expiry { request_id: None }),
            UnixTimestampMillis::new(1999).assert_value()
        )
        .is_err()
    );
    assert_eq!(
        deadline(UnixTimestampMillis::new(1000).assert_value(), None)
            .assert_value()
            .get(),
        1000 + DEFAULT_DEADLINE_MILLIS
    );
    assert!(deadline(UnixTimestampMillis::MIN, Some(MAX_DEADLINE_MILLIS)).is_ok());
    assert!(deadline(UnixTimestampMillis::MIN, Some(MAX_DEADLINE_MILLIS + 1)).is_err());
}
#[test]
fn invalid_answers_name_the_offending_path() {
    for (signals, output, path) in [
        (json!({}), json!({"feedback":"ok"}), "signals.decision"),
        (
            json!({"decision":"other"}),
            json!({"feedback":"ok"}),
            "signals.decision",
        ),
        (
            json!({"decision":"approved","other":"x"}),
            json!({"feedback":"ok"}),
            "signals.other",
        ),
        (json!({"decision":"approved"}), json!({}), "feedback"),
        (
            json!({"decision":"approved"}),
            json!({"feedback":1}),
            "feedback",
        ),
        (
            json!({"decision":"approved"}),
            json!({"feedback":"ok","extra":true}),
            "extra",
        ),
    ] {
        let from = answer(json!({"kind":"answer","signals":signals,"output":output}));
        let error = resolve(
            &suspension(),
            Some(&from),
            UnixTimestampMillis::new(1999).assert_value(),
        )
        .unwrap_err();
        assert!(error.contains(path), "{error}");
    }
}

#[test]
fn filepath_answers_share_required_field_and_expiry_validation() {
    let mut suspension = suspension();
    let RunSuspension::Request { request, .. } = &mut suspension else {
        unreachable!()
    };
    request.output = serde_json::from_value(json!({"kind":"record","fields":{
        "data":{"required":true,"type":{"kind":"filepath"}},
        "optional":{"required":false,"type":{"kind":"filepath"}}
    }}))
    .unwrap();
    let signals = json!({"decision":"approved"});
    for data in [
        json!("local.csv"),
        json!({"kind":"staged","runId":"upload","operation":"upload"}),
        json!({"kind":"target","selection":{"address":{"scope":{"kind":"user"},"path":"data.csv"},"member":""}}),
    ] {
        let from = answer(json!({"kind":"answer","signals":signals,"output":{"data":data}}));
        assert!(
            resolve(
                &suspension,
                Some(&from),
                UnixTimestampMillis::new(1999).unwrap()
            )
            .is_ok()
        );
    }
    let missing = answer(json!({"kind":"answer","signals":signals,"output":{}}));
    assert!(
        resolve(
            &suspension,
            Some(&missing),
            UnixTimestampMillis::new(1999).unwrap()
        )
        .is_err()
    );
    assert_eq!(
        resolve(
            &suspension,
            Some(&missing),
            UnixTimestampMillis::new(2000).unwrap()
        )
        .unwrap(),
        RequestResolution::Expiry { request_id: None }
    );
}

#[test]
fn accepted_file_selection_and_actor_survive_runtime_hydration() {
    let mut hold = suspension();
    let RunSuspension::Request { request, .. } = &mut hold else {
        unreachable!()
    };
    request.output = serde_json::from_value(json!({"kind":"record","fields":{
        "data":{"required":true,"type":{"kind":"filepath"}}
    }}))
    .unwrap();
    let submitted = answer(json!({"kind":"answer","requestId":"request-1",
        "signals":{"decision":"approved"},
        "output":{"data":{"kind":"staged","runId":"upload-attempt","operation":"upload"}}}));
    let now = UnixTimestampMillis::new(1500).unwrap();
    let mut resolved = resolve(&hold, Some(&submitted), now).unwrap();
    let actor = openengine_cluster_protocol::VerifiedAnswerActor {
        answered_by: openengine_cluster_protocol::AnsweredBy {
            kind: openengine_cluster_protocol::AnswererKind::Service,
            id: None,
            display_name: openengine_cluster_protocol::RunLaunchName::new("Release service")
                .unwrap(),
        },
        subject: "private-service-subject".into(),
    };
    attest(&mut resolved, Some(&actor));
    let RequestResolution::Answer { answer, .. } = &mut resolved else {
        unreachable!()
    };
    answer.output = json!({"data":"/private/hydrated/input"});
    let persisted = serde_json::to_vec(&resolved).unwrap();
    let restored: RequestResolution = serde_json::from_slice(&persisted).unwrap();
    let RunSuspension::Request { request, .. } = &hold else {
        unreachable!()
    };
    let content = resolution_vector(request, &restored);
    let public = serde_json::to_value(&content).unwrap();
    assert_eq!(
        public["answer"]["output"],
        json!({"data":{"kind":"staged","runId":"upload-attempt","operation":"upload"}})
    );
    assert_eq!(public["answeredBy"]["displayName"], "Release service");
    assert_eq!(public["answeredAt"], 1500);
    assert!(!public.to_string().contains("private-service-subject"));
    assert!(!public.to_string().contains("/private/hydrated"));
    let WorkerOutcome::Verifier { output, .. } = restored.outcome() else {
        unreachable!()
    };
    assert_eq!(output, json!({"data":"/private/hydrated/input"}));
}

#[test]
fn attribution_is_not_an_answer_input_and_local_label_does_not_guess_a_person() {
    assert!(
        parse_answer(
            br#"{"signals":{},"output":{},"answeredBy":{"kind":"person","displayName":"Forged"}}"#
        )
        .is_err()
    );
    let from = answer(
        json!({"kind":"answer","signals":{"decision":"approved"},"output":{"feedback":"ok"}}),
    );
    let hold = suspension();
    let resolution = resolve(&hold, Some(&from), UnixTimestampMillis::new(1500).unwrap()).unwrap();
    let RunSuspension::Request { request, .. } = hold else {
        unreachable!()
    };
    let vector = serde_json::to_value(resolution_vector(&request, &resolution)).unwrap();
    assert_eq!(
        vector["answeredBy"]["displayName"],
        "Unidentified local caller"
    );
}

#[test]
fn answer_retries_preserve_signed_zero_and_integer_precision() {
    for (schema, first, second) in [
        (json!({"kind":"number"}), json!(-0.0), json!(0.0)),
        (
            json!({"kind":"integer"}),
            json!(9_007_199_254_740_992_u64),
            json!(9_007_199_254_740_993_u64),
        ),
        (
            json!({"kind":"array","items":{"kind":"number"}}),
            json!([-0.0]),
            json!([0.0]),
        ),
        (
            json!({"kind":"record","fields":{"values":{"required":true,"type":{
                "kind":"array","items":{"kind":"record","fields":{
                    "value":{"required":true,"type":{"kind":"number"}}
                }}
            }}}}),
            json!({"values":[{"value":-0.0}]}),
            json!({"values":[{"value":0.0}]}),
        ),
    ] {
        for (accepted, conflicting) in [(&first, &second), (&second, &first)] {
            let detail = serde_json::from_value(json!({
                "runId":"run-1","node":"approval","createdAt":1000,
                "request":{"id":"request-1","text":"Number?","signals":{},"expiresAt":2000,
                    "output":{"kind":"record","fields":{"value":{"required":true,"type":schema}}}},
                "state":"answered","answer":{"signals":{},"output":{"value":accepted}},
                "answeredBy":{"kind":"service","displayName":"Fixture service"},
                "answeredAt":1500
            }))
            .unwrap();
            let retry = |output| {
                answer(
                    json!({"kind":"answer","requestId":"request-1","signals":{},"output":{"value":output}}),
                )
            };
            assert!(replay_answer(&detail, &retry(accepted)).unwrap());
            assert_eq!(
                replay_answer(&detail, &retry(conflicting)).unwrap_err(),
                "Request already has a different accepted answer"
            );
        }
    }
}
