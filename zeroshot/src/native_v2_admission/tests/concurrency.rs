use super::*;

fn state() -> Value {
    json!({"kind":"record","fields":{
        "items":{"type":{"kind":"array","items":{"kind":"null"}},"required":true}
    }})
}

fn writer() -> Value {
    null_step("writer", "agent.writer@1")
}

fn delivery() -> Value {
    delivery_verifier("deliver", DeliveryMode::PullRequest)
}

fn git_return() -> Value {
    json!({
        "kind":"verifier","name":"return_code","worker":openengine_cluster_protocol::HANDOFF_WORKER_REF,
        "launch":{"profile":"build","environment":"linux",
            "workspace":{"kind":"parent_checkout","returnChanges":true}},
        "input":{"kind":"null"},"output":{"kind":"null"},"inputBindings":[],"writeBindings":[],
        "attempts":1,"signals":{"launch":["succeeded"]},
        "diagnostic":crate::native_v2_wait::diagnostic_schema().assert_value()
    })
}

fn parallel(left: Value, right: Value) -> Value {
    json!({"kind":"par","name":"parallel","state":state(),
        "branches":[left,right],"promotedStatePaths":[],"join":{"kind":"all"}})
}

fn sequence(children: Vec<Value>) -> Value {
    json!({"kind":"seq","name":"sequence","state":state(),
        "children":children,"promotedStatePaths":[]})
}

fn mapped(name: &str, maximum: u64, body: Value) -> Value {
    json!({"kind":"map","name":name,"state":state(),"body":body,
        "over":{"source":"state","path":["items"]},"maxItems":maximum,
        "promotedStatePaths":[]})
}

fn looped(body: Value) -> Value {
    json!({"kind":"loop","name":"loop","state":state(),"body":body,
        "maxIterations":2,"promotedStatePaths":[]})
}

fn choice(branch: Value, otherwise: Option<Value>) -> Value {
    json!({"kind":"choice","name":"choice","state":state(),"branches":[{
        "when":{"kind":"in","value":{"name":"reader","source":"signal","field":"verdict"},
            "labels":["accepted"]},"node":branch
    }],"otherwise":otherwise,"promotedStatePaths":[]})
}

fn request(node: Value) -> RunSubmission {
    let graph = graph(vec![
        null_verifier("reader", "agent.reader@1"),
        node,
        succeed("done"),
    ]);
    let nodes = executable_declarations(&graph.root)
        .into_iter()
        .map(|declaration| {
            let binding = if declaration.name == named("deliver") {
                delivery_binding()
            } else if declaration.name == named("return_code") {
                NodeRuntimeBinding::Request {}
            } else {
                binding("claude-sonnet-5", None)
            };
            (declaration.name, binding)
        })
        .collect();
    submission(graph, nodes)
}

#[tokio::test]
async fn only_verifiers_can_launch_and_stack_profiles_cannot_suspend_for_children() {
    for worker in [
        openengine_cluster_protocol::HANDOFF_WORKER_REF,
        openengine_cluster_protocol::TRIGGER_WORKER_REF,
    ] {
        let mut step = null_step("return_code", worker);
        step["instructions"] = Value::Null;
        step["timeoutMs"] = Value::Null;
        assert_rejected(
            request(sequence(vec![step, delivery()])),
            NativeV2AdmissionError::InvalidRuntimeBinding {
                node: named("return_code"),
                detail: "run launches require a verifier with the request binding".to_owned(),
            },
        )
        .await;
    }
    let profile = request(sequence(vec![git_return(), delivery()]));
    assert!(matches!(
        NativeV2Admission.validate_stack_profile(
            &profile.graph,
            &profile.runtime,
            StackDelivery::StackedPullRequests
        ).await,
        Err(NativeV2AdmissionError::InvalidRuntimeBinding { node, .. }) if node == named("return_code")
    ));
}

#[tokio::test]
async fn delivery_must_follow_the_outermost_return_boundary() {
    for node in [
        sequence(vec![delivery(), git_return()]),
        parallel(delivery(), git_return()),
        parallel(sequence(vec![git_return(), delivery()]), succeed("early")),
        looped(choice(delivery(), Some(git_return()))),
    ] {
        assert_rejected(
            request(node),
            NativeV2AdmissionError::ConcurrentDelivery {
                delivery: named("deliver"),
                writer: named("return_code"),
            },
        )
        .await;
    }
    for node in [
        sequence(vec![git_return(), delivery()]),
        sequence(vec![parallel(git_return(), writer()), delivery()]),
        sequence(vec![mapped("each", 2, git_return()), delivery()]),
        choice(delivery(), Some(git_return())),
    ] {
        validate_delivery_concurrency(&graph(vec![node]).root).assert_value();
    }
}

async fn assert_rejected(request: RunSubmission, expected: NativeV2AdmissionError) {
    for policy in [DeliveryPolicy::Optional, DeliveryPolicy::Required] {
        assert_eq!(
            NativeV2Admission
                .validate_profile(&request.graph, &request.runtime, policy)
                .await,
            Err(expected.clone()),
        );
        assert_eq!(
            NativeV2Admission
                .validate_intent(&submission_intent(&request), policy)
                .await,
            Err(expected.clone()),
        );
        assert_eq!(
            NativeV2Admission
                .admit_with_policy(request.clone(), policy)
                .await,
            Err(expected.clone()),
        );
    }
}

#[tokio::test]
async fn rejects_delivery_parallel_with_writers_through_nested_groups() {
    for node in [
        parallel(delivery(), writer()),
        parallel(writer(), delivery()),
        parallel(looped(delivery()), choice(writer(), None)),
        parallel(
            choice(null_verifier("other", "agent.other@1"), Some(delivery())),
            writer(),
        ),
        parallel(sequence(vec![delivery()]), mapped("each", 2, writer())),
    ] {
        assert_rejected(
            request(node),
            NativeV2AdmissionError::ConcurrentDelivery {
                delivery: named("deliver"),
                writer: named("writer"),
            },
        )
        .await;
    }
}

#[tokio::test]
async fn rejects_delivery_repeated_by_concurrent_maps_through_nested_groups() {
    for body in [
        delivery(),
        looped(delivery()),
        choice(delivery(), None),
        choice(null_verifier("other", "agent.other@1"), Some(delivery())),
        sequence(vec![writer(), delivery()]),
    ] {
        assert_rejected(
            request(mapped("each", 2, body)),
            NativeV2AdmissionError::ConcurrentMapDelivery {
                map: named("each"),
                delivery: named("deliver"),
            },
        )
        .await;
    }
    assert_rejected(
        request(mapped("outer", 1, mapped("inner", 2, delivery()))),
        NativeV2AdmissionError::ConcurrentMapDelivery {
            map: named("inner"),
            delivery: named("deliver"),
        },
    )
    .await;
}

#[tokio::test]
async fn admits_delivery_after_joined_writers_and_in_sequential_groups() {
    for node in [
        sequence(vec![
            parallel(writer(), null_step("other", "agent.other@1")),
            delivery(),
        ]),
        sequence(vec![mapped("each", 2, writer()), delivery()]),
        looped(sequence(vec![writer(), delivery()])),
        choice(writer(), Some(delivery())),
    ] {
        assert_concurrent_admission(request(node), DeliveryPolicy::Required).await;
    }
}

#[tokio::test]
async fn delivery_cannot_overlap_a_reviewer_of_the_shared_workspace() {
    assert_rejected(
        request(parallel(
            delivery(),
            null_verifier("other", "agent.other@1"),
        )),
        NativeV2AdmissionError::ConcurrentDelivery {
            delivery: named("deliver"),
            writer: named("other"),
        },
    )
    .await;
}

#[tokio::test]
async fn serial_concurrency_does_not_authorize_repeated_map_delivery() {
    for node in [
        mapped("each", 1, delivery()),
        mapped("outer", 1, mapped("each", 1, delivery())),
    ] {
        let mut request = request(node);
        request.runtime.max_concurrency =
            Some(openengine_cluster_protocol::PositiveInteger::new(1).assert_value());
        assert_rejected(
            request,
            NativeV2AdmissionError::ConcurrentMapDelivery {
                map: named("each"),
                delivery: named("deliver"),
            },
        )
        .await;
    }
}

#[tokio::test]
async fn admission_accepts_the_concurrency_ceiling_and_rejects_the_next_value() {
    for (limit, valid) in [(65536, true), (65537, false)] {
        let mut submission = request(writer());
        submission.runtime.max_concurrency =
            Some(openengine_cluster_protocol::PositiveInteger::new(limit).assert_value());
        let result = NativeV2Admission
            .validate_profile(
                &submission.graph,
                &submission.runtime,
                DeliveryPolicy::Optional,
            )
            .await;
        if valid {
            result.assert_value();
        } else {
            assert!(matches!(
                result,
                Err(NativeV2AdmissionError::InvalidRuntime(_))
            ));
        }
    }
}
