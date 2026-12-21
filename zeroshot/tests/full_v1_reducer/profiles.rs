use super::*;

fn profile(body: Value, initial_input: Value) -> Value {
    json!({
        "kind":"profile","name":"call","profile":"called","body":body,
        "initialInput":initial_input
    })
}

fn parallel_profile(terminal: Value) -> Value {
    let input = json!({"kind":"record","fields":{}});
    profile(
        sequence(
            "called_root",
            vec![
                json!({
                    "kind":"par","name":"child_parallel","state":input,
                    "branches":[
                        sequence("gate_path", vec![verifier("gate",1), terminal]),
                        step("sibling",1)
                    ],
                    "promotedStatePaths":[],"join":{"kind":"all"}
                }),
                succeed("child_fallback"),
            ],
        ),
        input,
    )
}

fn start_profile(graph: &VerifiedGraph) -> Vec<DurableExecution> {
    reduce(graph, &json!({}), &[])
        .decisions
        .into_iter()
        .filter_map(|decision| match decision {
            Decision::Dispatch {
                execution,
                node_instance,
                occurrence,
                ..
            } => Some(active(
                execution.get(),
                node_instance.get(),
                occurrence.node.as_str(),
                execution.get(),
            )),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn profile_success_continues_at_early_terminal_and_preserves_loser_replay() {
    let graph = verified(
        sequence(
            "root",
            vec![
                parallel_profile(succeed("child_success")),
                step("after_call", 1),
                succeed("run_success"),
            ],
        ),
        json!({}),
    )
    .await;
    let mut history = start_profile(&graph);
    assert_eq!(history.len(), 2);
    history
        .iter_mut()
        .find(|execution| execution.occurrence.node.as_str() == "gate")
        .assert_value()
        .state = DurableExecutionState::Settled {
        position: HistoryPosition::new(3).assert_value(),
        outcome: verdict("accepted"),
    };
    let early = reduce(&graph, &json!({}), &history);
    assert_eq!(early.terminal, None);
    let sibling = history
        .iter_mut()
        .find(|execution| execution.occurrence.node.as_str() == "sibling")
        .assert_value();
    assert!(early.decisions.iter().any(|decision| matches!(
        decision,
        Decision::VoidLoser { execution, reason: ExecutionVoidReason::ParallelJoin } if *execution == sibling.execution
    )));
    sibling.state = DurableExecutionState::Voided {
        position: HistoryPosition::new(4).assert_value(),
        reason: ExecutionVoidReason::ParallelJoin,
    };
    let replay = reduce(&graph, &json!({}), &history);
    assert_eq!(replay.terminal, None);
    assert!(
        !replay
            .decisions
            .iter()
            .any(|decision| matches!(decision, Decision::VoidLoser { .. }))
    );
    assert!(replay.decisions.iter().any(|decision| matches!(
        decision,
        Decision::Dispatch { occurrence, .. } if occurrence.node.as_str() == "after_call"
    )));
}

#[tokio::test]
async fn profile_failure_keeps_the_authored_reason() {
    let graph = verified(
        sequence(
            "root",
            vec![profile(
                json!({"kind":"fail","name":"child_failure","reason":"blocked"}),
                json!({"kind":"null"}),
            )],
        ),
        json!({}),
    )
    .await;
    let result = reduce(&graph, &json!({}), &[]);
    assert!(
        matches!(result.terminal, Some(TerminalProjection::Failed { reason, .. }) if reason.as_str() == "blocked")
    );
}

#[tokio::test]
async fn profile_can_project_null_input_from_record_state() {
    let graph = verified(
        sequence(
            "root",
            vec![
                profile(succeed("child_success"), json!({"kind":"null"})),
                succeed("run_success"),
            ],
        ),
        json!({}),
    )
    .await;
    assert_eq!(
        reduce(&graph, &json!({}), &[]).terminal,
        Some(TerminalProjection::Succeeded {
            output: Value::Null
        })
    );
}

fn replay_profile(graph: &VerifiedGraph, input: &Value, history: &[DurableExecution]) -> Reduction {
    FullV1Reducer::native_v2(graph)
        .with_dispatch_limit(1)
        .reduce(ReductionInput {
            initial_input: input,
            executions: history,
            next_node_instance: history
                .iter()
                .map(|execution| execution.node_instance.get())
                .max()
                .unwrap_or(0)
                + 1,
            next_execution: history.len() as u64 + 1,
        })
        .assert_value()
}

#[tokio::test]
async fn nested_profiles_replay_distinct_map_visits_in_each_loop_round() {
    let empty = json!({"kind":"record","fields":{}});
    let indexes = required_array_record(&[("items", "null")]);
    let mut inner = profile(
        sequence(
            "inner_root",
            vec![step("child_work", 1), succeed("inner_done")],
        ),
        empty.clone(),
    );
    *inner.get_mut("name").assert_value() = json!("inner_call");
    let outer = profile(
        sequence("outer_root", vec![inner, succeed("outer_done")]),
        empty,
    );
    let mapped = json!({
        "kind":"map","name":"mapped","state":indexes,"body":outer,
        "over":{"source":"state","path":["items"]},"maxItems":1,"promotedStatePaths":[]
    });
    let repeated = json!({
        "kind":"loop","name":"repeated","state":indexes,"body":mapped,
        "maxIterations":2,"promotedStatePaths":[]
    });
    let root = json!({
        "kind":"seq","name":"root","state":indexes,
        "children":[repeated, succeed("run_done")],"promotedStatePaths":[]
    });
    let graph = verified(root, json!({})).await;
    let input = json!({"items":[null,null]});
    let mut history = Vec::new();
    for (visit, (item, round)) in [(0, 1), (1, 1), (0, 2), (1, 2)].into_iter().enumerate() {
        let reduction = replay_profile(&graph, &input, &history);
        let dispatches = reduction
            .decisions
            .iter()
            .filter(|decision| matches!(decision, Decision::Dispatch { .. }))
            .collect::<Vec<_>>();
        let [
            Decision::Dispatch {
                occurrence,
                execution,
                node_instance,
                attempt,
                iteration,
                ..
            },
        ] = dispatches.as_slice()
        else {
            panic!("expected one child dispatch, got {dispatches:?}");
        };
        assert_eq!(occurrence.node.as_str(), "child_work");
        assert_eq!(occurrence.map_indices, [item]);
        assert_eq!(attempt.get(), 1);
        assert_eq!(*iteration, round);
        let position = visit as u64 * 2 + 2;
        history.push(settled(
            SettledSpec::new(execution.get(), node_instance.get(), "child_work")
                .map_indices(vec![item])
                .dispatched(position - 1)
                .position(position),
            success(1),
        ));
    }
    assert_eq!(
        replay_profile(&graph, &input, &history).terminal,
        Some(TerminalProjection::Succeeded {
            output: Value::Null
        })
    );
}

#[tokio::test]
async fn profile_discards_the_child_state_and_terminal_output() {
    let payload = json!({
        "kind":"record","fields":{"value":{"type":{"kind":"integer"},"required":true}}
    });
    let output = |name| {
        json!({
            "kind":"succeed","name":name,"output":payload,
            "bindings":[{"target":["value"],"value":{"source":"state","path":["value"]}}]
        })
    };
    let child = json!({
        "kind":"seq","name":"child_root","state":payload,
        "children":[promoted_integer_step("child_work", "value"), output("child_done")],
        "promotedStatePaths":[["value"]]
    });
    let root = json!({
        "kind":"seq","name":"root","state":payload,
        "children":[profile(child, payload.clone()), output("run_done")],"promotedStatePaths":[]
    });
    let graph = verified(root, json!({})).await;
    let history = [settled(
        SettledSpec::new(1, 1, "child_work")
            .dispatched(1)
            .position(2),
        success(99),
    )];

    assert_eq!(
        replay_profile(&graph, &json!({"value":1}), &history).terminal,
        Some(TerminalProjection::Succeeded {
            output: json!({"value":1})
        })
    );
}

fn integer_record(name: &str) -> Value {
    json!({"kind":"record","fields":{name:{"type":{"kind":"integer"},"required":true}}})
}

fn return_integer(name: &str, source: &str) -> Value {
    json!({"kind":"succeed","name":name,"output":integer_record("value"),
        "bindings":[{"target":["value"],"value":{"source":"state","path":[source]}}]})
}

fn exporting_profile(body: Value, input: Value, target: &str) -> Value {
    let mut call = profile(body, input);
    call["writeBindings"] =
        json!([{"target":[target],"value":{"node":"call","channel":"out","path":["value"]}}]);
    call
}

#[tokio::test]
async fn profile_exports_the_actual_completion_to_a_consumer_and_frozen_replay() {
    let input = json!({"kind":"record","fields":{
        "seed":{"type":{"kind":"integer"},"required":true},
        "alternate":{"type":{"kind":"integer"},"required":true}
    }});
    let child = json!({"kind":"seq","name":"child","state":input,"promotedStatePaths":[],"children":[
        promoted_integer_step("child_work", "seed"), verifier("gate", 1),
        {"kind":"choice","name":"route","state":input,"promotedStatePaths":[],
            "branches":[{"when":{"kind":"in","value":{"source":"signal","name":"gate","field":"verdict"},"labels":["accepted"]},"node":return_integer("first_done","seed")}],
            "otherwise":return_integer("other_done","alternate")}
    ]});
    let mut parent_state = input.clone();
    parent_state["fields"]["result"] = json!({"type":{"kind":"integer"},"required":false});
    let mut consumer = step("consumer", 1);
    consumer["worker"] = json!("worker.consume@1");
    consumer["input"] = integer_record("value");
    consumer["inputBindings"] =
        json!([{"target":["value"],"value":{"source":"state","path":["result"]}}]);
    let root = json!({"kind":"seq","name":"root","state":parent_state,"promotedStatePaths":[],"children":[
        exporting_profile(child, input, "result"), consumer, return_integer("run_done","result")
    ]});
    let graph = verified(root, json!({})).await;
    // Recovery uses the frozen compiled definition; it never resolves the saved name again.
    let mut restored = graph.clone();
    restored.compiled_ir =
        serde_json::from_slice(&serde_json::to_vec(&graph.compiled_ir).assert_value())
            .assert_value();
    let input = json!({"seed":1,"alternate":7});
    for (label, expected) in [("accepted", 99), ("rejected", 7)] {
        let history = [
            settled(
                SettledSpec::new(11, 1, "child_work")
                    .dispatched(1)
                    .position(2),
                success(99),
            ),
            settled(
                SettledSpec::new(21, 2, "gate").dispatched(3).position(4),
                verdict(label),
            ),
        ];
        for reducer in [
            FullV1Reducer::new(&restored),
            FullV1Reducer::native_v2(&restored),
        ] {
            let reduction_input = || ReductionInput {
                initial_input: &input,
                executions: &history,
                next_execution: 22,
                next_node_instance: 3,
            };
            let plain = reducer.reduce(reduction_input()).assert_value();
            let traced = reducer.reduce_with_trace(reduction_input()).assert_value();
            assert_eq!(plain, traced.reduction);
            assert!(plain.decisions.iter().any(|decision| matches!(decision,
                Decision::Dispatch { occurrence, input, .. } if occurrence.node.as_str()=="consumer" && *input==json!({"value":expected})
            )), "{plain:?}");
        }
    }
}

#[tokio::test]
async fn profile_result_writes_reexport_through_nested_profiles_and_maps_in_loops() {
    let seed = integer_record("seed");
    let child = json!({"kind":"seq","name":"leaf","state":seed,"promotedStatePaths":[],"children":[
        promoted_integer_step("child_work","seed"),return_integer("leaf_done","seed")
    ]});
    let mut inner = exporting_profile(child, seed.clone(), "seed");
    inner["name"] = json!("inner_call");
    inner["writeBindings"][0]["value"]["node"] = json!("inner_call");
    let outer_body = json!({"kind":"seq","name":"middle","state":seed,"promotedStatePaths":[],"children":[inner,return_integer("middle_done","seed")]});
    let mut state = seed.clone();
    state["fields"]["items"] =
        json!({"type":{"kind":"array","items":{"kind":"null"}},"required":true});
    state["fields"]["results"] =
        json!({"type":{"kind":"array","items":{"kind":"integer"}},"required":false});
    let root = json!({"kind":"seq","name":"root","state":state,"promotedStatePaths":[],"children":[
        {"kind":"loop","name":"repeat","state":state,"maxIterations":2,"promotedStatePaths":[["results"]],
            "body":{"kind":"map","name":"mapped","state":state,"maxItems":1,"over":{"source":"state","path":["items"]},"promotedStatePaths":[["results"]],
                "body":exporting_profile(outer_body,seed,"results")}},
        {"kind":"succeed","name":"run_done","output":{"kind":"record","fields":{"values":{"type":{"kind":"array","items":{"kind":"integer"}},"required":true}}},
            "bindings":[{"target":["values"],"value":{"source":"state","path":["results"]}}]}
    ]});
    let graph = verified(root, json!({})).await;
    for (items, expected) in [
        (json!([]), json!([])),
        (json!([null, null]), json!([21, 22])),
    ] {
        let input = json!({"seed":0,"items":items});
        let mut history = Vec::new();
        for value in
            [11, 12, 21, 22]
                .into_iter()
                .take(if items.as_array().assert_value().is_empty() {
                    0
                } else {
                    4
                })
        {
            let reduction = replay_profile(&graph, &input, &history);
            let Decision::Dispatch {
                execution,
                node_instance,
                occurrence,
                iteration,
                ..
            } = reduction
                .decisions
                .iter()
                .find(|decision| matches!(decision, Decision::Dispatch { .. }))
                .assert_value()
            else {
                panic!("missing dispatch");
            };
            assert_eq!(*iteration, if value < 20 { 1 } else { 2 });
            let position = history.len() as u64 * 2 + 1;
            history.push(settled(
                SettledSpec::new(
                    execution.get(),
                    node_instance.get(),
                    occurrence.node.as_str(),
                )
                .map_indices(occurrence.map_indices.clone())
                .dispatched(position)
                .position(position + 1),
                success(value),
            ));
        }
        assert_eq!(
            replay_profile(&graph, &input, &history).terminal,
            Some(TerminalProjection::Succeeded {
                output: json!({"values":expected})
            })
        );
    }
}
