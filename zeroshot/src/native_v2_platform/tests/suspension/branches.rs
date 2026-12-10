use super::*;
use openengine_cluster_protocol::{InboxListParams, InboxShowParams, RunResumeFrom};

pub(super) fn mapped_request() -> RunSubmitParams {
    let mut request = wait_request();
    let ask_graph = serde_json::to_value(requests::ask_request().submission.graph).assert_value();
    let mut graph = serde_json::to_value(&request.submission.graph).assert_value();
    let mut ask = ask_graph["root"]["children"][0].clone();
    ask["timeoutMs"] = json!(86_400_000);
    ask["inputBindings"][0]["value"] = json!({"source":"item","path":["value"]});
    let state = json!({"kind":"record","fields":{"items":{"required":true,"type":{"kind":"array","items":{"kind":"record","fields":{"value":{"type":{"kind":"string"},"required":true}}}}}}});
    let worker = graph["root"]["children"][1].clone();
    graph["root"]["children"] = json!([{"kind":"par","name":"outer","state":state,"promotedStatePaths":[],"join":{"kind":"all"},"branches":[{
        "kind":"map","name":"tasks","state":state,"maxItems":2,"over":{"source":"state","path":["items"]},"promotedStatePaths":[],
        "body":{"kind":"seq","name":"task","state":state,"promotedStatePaths":[],"children":[ask,worker]}
    }]},graph["root"]["children"][2]]);
    graph["root"]["state"] = state.clone();
    graph["initialInput"] = state;
    request.submission.graph = serde_json::from_value(graph).expect("well-formed mapped request");
    request.submission.initial_input = json!({"items":[{"value":"first"},{"value":"second"}]});
    request
}

pub(super) fn answer(run: &RunId, id: openengine_cluster_protocol::VectorId) -> RunResumeParams {
    let mut params = resume_params(run);
    params.from = Some(RunResumeFrom::Answer {
        request_id: Some(id),
        signals: serde_json::from_value(json!({"decision":"approved"})).assert_value(),
        output: json!({}),
    });
    params
}

pub(super) fn live_answer(
    run: &RunId,
    id: openengine_cluster_protocol::VectorId,
) -> RunResumeParams {
    let mut params = answer(run, id);
    params.successor_run_id = run.clone();
    params.connections.clear();
    params
}

async fn paged_request_ids(
    controller: &NativeV2PlatformController,
) -> (
    openengine_cluster_protocol::VectorId,
    openengine_cluster_protocol::VectorId,
) {
    let first = controller
        .inbox_list(InboxListParams {
            limit: Some(1),
            after: None,
        })
        .await
        .assert_value();
    let second = controller
        .inbox_list(InboxListParams {
            limit: Some(1),
            after: first.next_after.clone(),
        })
        .await
        .assert_value();
    assert!(first.next_after.is_some() && second.next_after.is_none());
    let id = |row: &openengine_cluster_protocol::InboxEntry| row.request_id.clone();
    let first = id(&first.requests[0]);
    let second = id(&second.requests[0]);
    assert_ne!(first, second);
    (first, second)
}

#[tokio::test]
async fn mapped_requests_wake_independently_and_accept_answers_while_a_sibling_runs() {
    let driver = Arc::new(FakeDriver::new(Behavior::Hang));
    let (ledger, _, runtime) = runtime_parts(driver.clone());
    let mut allocator = SuspensionAllocator::new(runtime);
    allocator.store = Arc::new(SuspensionStore {
        retained_ledger: true,
        ..Default::default()
    });
    let store = allocator.store.clone();
    let controller = NativeV2PlatformController::new_with_delivery_policy(
        ledger.clone(),
        Arc::new(allocator),
        DeliveryPolicy::Optional,
    )
    .await
    .assert_value();
    let run = submit_test_request(&controller, mapped_request())
        .await
        .expect("mapped request admission")
        .run_id;
    requests::suspended(&controller, &run).await;
    let (first, second) = paged_request_ids(&controller).await;
    let question = controller
        .inbox_show(InboxShowParams {
            run_id: run.clone(),
            part_id: None,
            request_id: Some(second.clone()),
        })
        .await
        .assert_value();
    assert_eq!(question.request.text, "second");
    let successor = controller
        .resume(answer(&run, second))
        .await
        .assert_value()
        .current_part_id;
    tokio::time::timeout(Duration::from_secs(5), async {
        while driver.starts.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the answered item must start its worker");
    let pending = controller
        .inbox_list(InboxListParams {
            ..Default::default()
        })
        .await
        .assert_value();
    assert_eq!(pending.requests.len(), 1);
    assert_eq!(&pending.requests[0].request_id, &first);
    let live = live_answer(&successor, first);
    let receipt = controller.resume(live.clone()).await.assert_value();
    assert_eq!(receipt.current_part_id, successor);
    tokio::time::timeout(Duration::from_secs(5), async {
        while driver.starts.load(Ordering::SeqCst) < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .assert_value();
    assert_eq!(
        controller.resume(live).await.assert_value().current_part_id,
        successor
    );
    assert!(
        controller
            .inbox_list(InboxListParams {
                ..Default::default()
            })
            .await
            .assert_value()
            .requests
            .is_empty()
    );
    assert_eq!(ledger.list().await.assert_value().len(), 2);
    driver.release_workers.send_replace(true);
    assert!(matches!(
        terminal(&controller, &successor).await,
        TerminalResult::Succeeded { .. }
    ));
    assert_eq!(driver.starts.load(Ordering::SeqCst), 2);
    let entries = store.entries.lock().unwrap();
    let outer: Vec<_> = entries
        .iter()
        .filter(|(boundary, _)| boundary.node.as_str() == "outer")
        .collect();
    assert_eq!(outer.len(), 1);
    assert_eq!(outer[0].1, 0);
}

#[tokio::test]
async fn live_answers_check_revision_under_the_answer_turn_and_replay_committed_receipts() {
    let driver = Arc::new(FakeDriver::new(Behavior::Hang));
    let (ledger, _, runtime) = runtime_parts(driver.clone());
    let mut allocator = SuspensionAllocator::new(runtime);
    allocator.store = Arc::new(SuspensionStore {
        retained_ledger: true,
        ..Default::default()
    });
    let controller = NativeV2PlatformController::new_with_delivery_policy(
        ledger.clone(),
        Arc::new(allocator),
        DeliveryPolicy::Optional,
    )
    .await
    .assert_value();
    let run = submit_test_request(&controller, mapped_request())
        .await
        .assert_value()
        .run_id;
    requests::suspended(&controller, &run).await;
    let (first, second) = paged_request_ids(&controller).await;
    let successor = controller
        .resume(answer(&run, second))
        .await
        .assert_value()
        .current_part_id;
    tokio::time::timeout(Duration::from_secs(5), driver.wait_started())
        .await
        .assert_value();
    let Some(RuntimeSlot::Running(engine)) =
        controller.runtimes.lock().await.get(&successor).cloned()
    else {
        panic!("the successor must be running its answered branch");
    };
    let turn = engine.branch_answer_turn().await;
    let context = ConnectionContext::default();
    let observed =
        ClusterBackend::run_status(&controller, &context, RunStatusParams::new(run.clone()))
            .await
            .assert_value();
    let mut params = live_answer(&run, first.clone());
    params.if_revision = Some(observed.at_cursor);
    let attempt = ClusterBackend::run_resume(&controller, &context, params.clone());
    tokio::pin!(attempt);
    assert!(futures_util::poll!(&mut attempt).is_pending());
    // Advance the actual ledger while the answer is queued for its turn. Checking the
    // revision before acquiring that turn would accept the now-stale answer.
    ClusterBackend::run_steer(
        &controller,
        &context,
        serde_json::from_value(json!({
            "runId":run, "text":"Keep the unanswered question open", "mode":"standing",
        }))
        .assert_value(),
    )
    .await
    .assert_value();
    let before = ledger
        .get(&successor)
        .await
        .assert_value()
        .unwrap()
        .snapshot
        .cursor;
    drop(turn);
    let error = attempt.await.assert_error();
    assert_eq!(error.code, openengine_cluster_protocol::RUN_CONFLICT);
    assert!(!format!("{error:?}").contains(successor.as_str()));
    assert_eq!(
        ledger
            .get(&successor)
            .await
            .assert_value()
            .unwrap()
            .snapshot
            .cursor,
        before,
        "a stale answer must not append acceptance or completion events",
    );
    let query = InboxShowParams {
        run_id: run.clone(),
        part_id: None,
        request_id: Some(first),
    };
    let pending = ClusterBackend::inbox_show(&controller, &context, query.clone())
        .await
        .assert_value();
    assert_eq!(
        pending.state,
        openengine_cluster_protocol::RequestState::Pending
    );
    assert!(
        pending.answer.is_none() && pending.answered_by.is_none() && pending.answered_at.is_none()
    );
    assert_eq!(driver.starts.load(Ordering::SeqCst), 1);
    assert_eq!(ledger.list().await.assert_value().len(), 2);
    params.if_revision = Some(
        ClusterBackend::run_status(&controller, &context, RunStatusParams::new(run.clone()))
            .await
            .assert_value()
            .at_cursor,
    );
    assert_eq!(
        ClusterBackend::run_resume(&controller, &context, params.clone())
            .await
            .assert_value()
            .run_id,
        run,
    );
    let accepted = ClusterBackend::inbox_show(&controller, &context, query.clone())
        .await
        .assert_value();
    assert_eq!(
        accepted.state,
        openengine_cluster_protocol::RequestState::Answered
    );
    assert!(
        accepted.answer.is_some()
            && accepted.answered_by.is_some()
            && accepted.answered_at.is_some()
    );
    // A lost acknowledgement is retried with the original precondition. The winning
    // receipt must replay even though acceptance itself advanced the revision.
    assert_eq!(
        ClusterBackend::run_resume(&controller, &context, params)
            .await
            .assert_value()
            .run_id,
        run,
    );
    assert_eq!(
        ClusterBackend::inbox_show(&controller, &context, query)
            .await
            .assert_value(),
        accepted,
    );
    driver.release_workers.send_replace(true);
    assert!(matches!(
        terminal(&controller, &successor).await,
        TerminalResult::Succeeded { .. }
    ));
    assert_eq!(driver.starts.load(Ordering::SeqCst), 2);
    assert_eq!(ledger.list().await.assert_value().len(), 2);
}

#[tokio::test]
async fn mapped_waits_keep_absolute_deadlines_and_completed_siblings_across_successors() {
    let driver = Arc::new(FakeDriver::new(Behavior::Complete));
    let (ledger, _, runtime) = runtime_parts(driver.clone());
    let clock = Arc::new(AtomicU64::new(1000));
    let mut allocator = SuspensionAllocator::new(runtime);
    allocator.policy = crate::native_v2_wait::WaitPolicy {
        wall_clock: {
            let clock = clock.clone();
            Arc::new(move || UnixTimestampMillis::new(clock.load(Ordering::SeqCst)).assert_value())
        },
        in_place_threshold: Some(Duration::from_millis(1)),
    };
    allocator.store = Arc::new(SuspensionStore {
        retained_ledger: true,
        ..Default::default()
    });
    let controller = NativeV2PlatformController::new_with_delivery_policy(
        ledger.clone(),
        Arc::new(allocator),
        DeliveryPolicy::Optional,
    )
    .await
    .assert_value();
    let mut submission = mapped_request();
    let mut graph = serde_json::to_value(&submission.submission.graph).assert_value();
    let mut timer =
        serde_json::to_value(&wait_request().submission.graph).assert_value()["root"]["children"]
            [0]
        .clone();
    timer["inputBindings"][0]["value"] = json!({"source":"item","path":["value"]});
    graph["root"]["children"][0]["branches"][0]["body"]["children"][0] = timer;
    let schema = json!({"kind":"record","fields":{"items":{"required":true,"type":{"kind":"array","items":{"kind":"record","fields":{"value":{"type":{"kind":"integer"},"required":true}}}}}}});
    graph["initialInput"] = schema.clone();
    graph["root"]["state"] = schema.clone();
    graph["root"]["children"][0]["state"] = schema.clone();
    graph["root"]["children"][0]["branches"][0]["state"] = schema.clone();
    graph["root"]["children"][0]["branches"][0]["body"]["state"] = schema;
    submission.submission.graph =
        serde_json::from_value(graph).expect("well-formed mapped request");
    submission.submission.initial_input = json!({"items":[{"value":100},{"value":200}]});
    let run = submit_test_request(&controller, submission)
        .await
        .expect("mapped wait admission")
        .run_id;
    let due = |status: RunStatusResult| match status.status {
        RunStatus::Suspended { suspension, .. } => suspension.due_at().assert_value().get(),
        other => panic!("unexpected status {other:?}"),
    };
    assert_eq!(due(requests::suspended(&controller, &run).await), 1100);
    assert!(controller.resume(resume_params(&run)).await.is_err());
    clock.store(1100, Ordering::SeqCst);
    let next = controller
        .resume(resume_params(&run))
        .await
        .assert_value()
        .current_part_id;
    assert_eq!(due(requests::suspended(&controller, &next).await), 1200);
    assert_eq!(driver.starts.load(Ordering::SeqCst), 1);
    clock.store(1200, Ordering::SeqCst);
    let mut resume = resume_params(&next);
    resume.successor_run_id = RunId::new("final-timer");
    let last = controller
        .resume(resume)
        .await
        .assert_value()
        .current_part_id;
    assert!(matches!(
        terminal(&controller, &last).await,
        TerminalResult::Succeeded { .. }
    ));
    assert_eq!(driver.starts.load(Ordering::SeqCst), 2);
}

fn requests_with_timeout_route() -> RunSubmitParams {
    let mut submission = mapped_request();
    submission.submission.initial_input = json!({"items":[
        {"value":"one"},{"value":"two"},{"value":"three"},{"value":"four"}
    ]});
    let mut graph = serde_json::to_value(&submission.submission.graph).unwrap();
    let map = &mut graph["root"]["children"][0]["branches"][0];
    map["maxItems"] = json!(4);
    let body = &mut map["body"];
    let worker = body["children"][1].take();
    let mut on_timeout = worker.clone();
    on_timeout["name"] = json!("timed_out");
    body["children"][1] = json!({
        "kind":"choice", "name":"after_answer", "state":body["state"], "promotedStatePaths":[],
        "branches":[{"when":{"kind":"in","value":{"name":"wait","source":"error","field":null},"labels":["timeout"]},"node":on_timeout}],
        "otherwise":worker
    });
    submission.submission.graph = serde_json::from_value(graph).unwrap();
    let nodes = &mut submission.submission.runtime.nodes;
    nodes.insert(
        NodeName::new("timed_out").unwrap(),
        nodes[&NodeName::new("worker").unwrap()].clone(),
    );
    submission
}

async fn pending_inbox(
    controller: &NativeV2PlatformController,
) -> Vec<openengine_cluster_protocol::InboxEntry> {
    controller
        .inbox_list(InboxListParams {
            ..Default::default()
        })
        .await
        .unwrap()
        .requests
}

async fn answer_while_preparing(
    controller: &NativeV2PlatformController,
    successor: &RunId,
    request_id: openengine_cluster_protocol::VectorId,
    gate: watch::Sender<bool>,
) {
    assert!(matches!(
        tokio::time::timeout(
            Duration::from_secs(2),
            controller.resume(live_answer(
                successor,
                openengine_cluster_protocol::VectorId::new("not-published").unwrap()
            ))
        )
        .await
        .expect("unknown IDs must not wait for preparation"),
        Err(NativeV2PlatformError::NeedsContinuation)
    ));
    let second = controller.resume(live_answer(successor, request_id));
    tokio::pin!(second);
    assert!(
        tokio::time::timeout(Duration::from_millis(20), &mut second)
            .await
            .is_err()
    );
    gate.send_replace(true);
    let receipt = tokio::time::timeout(Duration::from_secs(5), second)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&receipt.current_part_id, successor);
}

async fn assert_completed_routes(
    controller: &NativeV2PlatformController,
    successor: &RunId,
    late: &openengine_cluster_protocol::VectorId,
    sibling: &openengine_cluster_protocol::VectorId,
) {
    let vectors = controller
        .vectors(RunVectorsParams {
            run_id: successor.clone(),
            part_id: Some(successor.clone()),
            after: None,
            limit: None,
        })
        .await
        .unwrap();
    use openengine_cluster_protocol::RunVectorSummaryContent;
    let expiries: Vec<_> = vectors
        .vectors
        .iter()
        .filter_map(|v| match &v.content {
            RunVectorSummaryContent::Expiry { request_id } => Some(request_id),
            _ => None,
        })
        .collect();
    assert_eq!(expiries, [late, sibling]);
    assert!(!vectors.vectors.iter().any(|v| matches!(&v.content, RunVectorSummaryContent::Answer {request_id} if request_id == late || request_id == sibling)));
    let finished = controller
        .ledger
        .get(successor)
        .await
        .unwrap()
        .unwrap()
        .snapshot;
    for name in ["worker", "timed_out"] {
        assert_eq!(
            finished
                .executions
                .values()
                .filter(|node| node.reference.node.as_str() == name)
                .count(),
            2,
            "{name}"
        );
    }
}

#[tokio::test]
async fn addressed_answers_and_deadlines_across_a_preparing_successor() {
    let driver = Arc::new(FakeDriver::new(Behavior::Hang));
    let (ledger, _, runtime) = runtime_parts(driver.clone());
    let mut allocator = SuspensionAllocator::new(runtime);
    let clock = Arc::new(AtomicU64::new(1000));
    allocator.policy.wall_clock = {
        let clock = clock.clone();
        Arc::new(move || UnixTimestampMillis::new(clock.load(Ordering::SeqCst)).unwrap())
    };
    let gate = watch::channel(false).0;
    allocator.preparation_gate = Some(gate.clone());
    allocator.store = Arc::new(SuspensionStore {
        retained_ledger: true,
        ..Default::default()
    });
    let controller = NativeV2PlatformController::new_with_delivery_policy(
        ledger.clone(),
        Arc::new(allocator),
        DeliveryPolicy::Optional,
    )
    .await
    .unwrap();
    let run = submit_test_request(&controller, requests_with_timeout_route())
        .await
        .unwrap()
        .run_id;
    requests::suspended(&controller, &run).await;
    let rows = pending_inbox(&controller).await;
    assert_eq!(rows.len(), 4);
    assert!(
        controller
            .inbox_show(RunStatusParams::new(run.clone()))
            .await
            .unwrap_err()
            .to_string()
            .contains("several requests are pending; select a request ID")
    );
    let successor = controller
        .resume(answer(&run, rows[0].request_id.clone()))
        .await
        .unwrap()
        .current_part_id;
    let pending = pending_inbox(&controller).await;
    assert_eq!(pending.len(), 3);
    assert_eq!(pending[0].request_id, rows[1].request_id);
    answer_while_preparing(&controller, &successor, pending[0].request_id.clone(), gate).await;
    tokio::time::timeout(Duration::from_secs(5), driver.wait_started())
        .await
        .expect("a sibling is executing when the deadline is reached");
    let late = pending[1].request_id.clone();
    let sibling = pending[2].request_id.clone();
    clock.store(pending[1].expires_at.get(), Ordering::SeqCst);
    let mut reply = live_answer(&successor, late.clone());
    if let Some(RunResumeFrom::Answer { output, .. }) = &mut reply.from {
        *output = json!({"invalid_for_this_request":true});
    }
    assert_eq!(
        controller
            .resume(reply.clone())
            .await
            .unwrap_err()
            .to_string(),
        "request expired"
    );
    assert!(controller.resume(reply).await.is_err());
    let snapshot = ledger.get(&successor).await.unwrap().unwrap().snapshot;
    let holds: Vec<_> = crate::v2_run_ledger::inbox::branch_holds(&snapshot)
        .filter_map(|hold| match hold {
            RunSuspension::Request { request, .. } => Some(&request.id),
            _ => None,
        })
        .collect();
    assert_eq!(holds, [&sibling]);
    assert_eq!(
        controller
            .resume(live_answer(&successor, sibling.clone()))
            .await
            .unwrap_err()
            .to_string(),
        "request expired"
    );
    driver.release_workers.send_replace(true);
    assert!(matches!(
        terminal(&controller, &successor).await,
        TerminalResult::Succeeded { .. }
    ));
    assert_completed_routes(&controller, &successor, &late, &sibling).await;
    assert_eq!(driver.starts.load(Ordering::SeqCst), 4);
    assert_eq!(ledger.list().await.unwrap().len(), 2);
}

async fn completing_branch_controller() -> NativeV2PlatformController {
    let (ledger, _, runtime) = runtime_parts(Arc::new(FakeDriver::new(Behavior::Complete)));
    let mut allocator = SuspensionAllocator::new(runtime);
    allocator.store = Arc::new(SuspensionStore {
        retained_ledger: true,
        ..Default::default()
    });
    NativeV2PlatformController::new_with_delivery_policy(
        ledger,
        Arc::new(allocator),
        DeliveryPolicy::Optional,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn any_join_voids_the_other_parked_question() {
    let controller = completing_branch_controller().await;
    let mut submission = requests::ask_request();
    let mut graph = serde_json::to_value(&submission.submission.graph).unwrap();
    let mut first = graph["root"]["children"][0].clone();
    first["timeoutMs"] = json!(86_400_000);
    let mut other = first.clone();
    other["name"] = json!("second_question");
    graph["root"]["children"] = json!([{"kind":"par","name":"race","state":graph["root"]["state"],
        "promotedStatePaths":[],"join":{"kind":"any"},"branches":[first,other]},
        graph["root"]["children"][1]["otherwise"], graph["root"]["children"][2]]);
    submission.submission.graph = serde_json::from_value(graph).unwrap();
    let mut plan = serde_json::to_value(&submission.submission.runtime).unwrap();
    plan["nodes"]["second_question"] = json!({"kind":"request"});
    submission.submission.runtime = serde_json::from_value(plan).unwrap();
    let run = submit_test_request(&controller, submission)
        .await
        .unwrap()
        .run_id;
    requests::suspended(&controller, &run).await;
    let rows = pending_inbox(&controller).await;
    assert_eq!(rows.len(), 2);
    assert_eq!(
        controller
            .inbox_list(InboxListParams::default())
            .await
            .unwrap()
            .requests
            .len(),
        2
    );
    let successor = controller
        .resume(answer(&run, rows[0].request_id.clone()))
        .await
        .unwrap()
        .current_part_id;
    assert!(matches!(
        terminal(&controller, &successor).await,
        TerminalResult::Succeeded { .. }
    ));
    let loser = controller
        .inbox_show(InboxShowParams {
            run_id: successor.clone(),
            part_id: None,
            request_id: Some(rows[1].request_id.clone()),
        })
        .await
        .unwrap();
    let pinned = ClusterBackend::inbox_show(
        &controller,
        &ConnectionContext::default(),
        InboxShowParams {
            run_id: run.clone(),
            part_id: None,
            request_id: Some(rows[1].request_id.clone()),
        },
    )
    .await
    .unwrap();
    assert_eq!(pinned.run_id, run);
    assert!(pinned.successor_run_id.is_none());
    assert!(
        !serde_json::to_string(&pinned)
            .unwrap()
            .contains(successor.as_str())
    );
    assert_eq!(pinned.state, loser.state);
    assert_eq!(
        loser.state,
        openengine_cluster_protocol::RequestState::Stopped
    );
    assert!(
        controller
            .resume(live_answer(&successor, rows[1].request_id.clone()))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn named_inbox_retains_later_answers_and_rejects_private_aliases() {
    let controller = completing_branch_controller().await;
    let run = submit_test_request(&controller, mapped_request())
        .await
        .unwrap()
        .run_id;
    requests::suspended(&controller, &run).await;
    let rows = controller
        .inbox_list(InboxListParams {
            ..Default::default()
        })
        .await
        .unwrap()
        .requests;
    let middle = controller
        .resume(answer(&run, rows[0].request_id.clone()))
        .await
        .unwrap()
        .current_part_id;
    requests::suspended(&controller, &middle).await;
    let id = rows[1].request_id.clone();
    let mut last_answer = answer(&middle, id.clone());
    last_answer.successor_run_id = RunId::new("final-answer");
    let latest = controller
        .resume(last_answer)
        .await
        .unwrap()
        .current_part_id;
    assert!(matches!(
        terminal(&controller, &latest).await,
        TerminalResult::Succeeded { .. }
    ));
    let pinned = ClusterBackend::inbox_show(
        &controller,
        &ConnectionContext::default(),
        InboxShowParams {
            run_id: run.clone(),
            part_id: None,
            request_id: Some(id.clone()),
        },
    )
    .await
    .unwrap();
    assert_eq!(pinned.run_id, run);
    assert!(pinned.answer.is_some());
    assert!(pinned.answered_by.is_some());
    assert!(pinned.answered_at.is_some());
    assert!(
        ClusterBackend::inbox_show(
            &controller,
            &ConnectionContext::default(),
            InboxShowParams {
                run_id: latest,
                part_id: None,
                request_id: Some(id)
            }
        )
        .await
        .is_err()
    );
    let value = serde_json::to_value(&pinned).unwrap();
    assert!(value.get("partId").is_none());
    assert!(value.get("successorPartId").is_none());
    assert_eq!(
        pinned.state,
        openengine_cluster_protocol::RequestState::Answered
    );
}
