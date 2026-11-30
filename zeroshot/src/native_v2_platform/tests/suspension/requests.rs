use super::*;
use openengine_cluster_protocol::{
    InboxListParams, RequestState, RunResumeFrom, RunVectorSummaryContent,
};
pub(super) fn ask_request() -> RunSubmitParams {
    let mut request = wait_request();
    let mut graph = serde_json::to_value(&request.submission.graph).assert_value();
    let schema =
        json!({"kind":"record","fields":{"text":{"required":true,"type":{"kind":"string"}}}});
    graph["initialInput"] = schema.clone();
    graph["root"]["state"] = schema.clone();
    let node = &mut graph["root"]["children"][0];
    node["worker"] = json!(crate::native_v2_request::ASK_WORKER_REF);
    node["input"] = schema;
    node["output"] = json!({"kind":"record","fields":{}});
    node["signals"] = json!({"decision":["approved","rejected"]});
    node["timeoutMs"] = json!(1000);
    node["inputBindings"] = json!([{"target":["text"],"value":{"source":"state","path":["text"]}}]);
    let worker = graph["root"]["children"][1].clone();
    graph["root"]["children"][1] = json!({"kind":"choice","name":"timeout_route","state":graph["root"]["state"],"branches":[{"when":{"kind":"in","value":{"name":"wait","source":"error","field":null},"labels":["timeout"]},"node":{"kind":"succeed","name":"expired","output":{"kind":"null"},"bindings":[]}}],"otherwise":worker,"promotedStatePaths":[]});
    request.submission.graph = serde_json::from_value(graph).assert_value();
    request.submission.initial_input = json!({"text":"Approve?"});
    request
}
pub(super) async fn suspended(
    controller: &NativeV2PlatformController,
    run: &RunId,
) -> RunStatusResult {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let status = controller
                .status(RunStatusParams::new(run.clone()))
                .await
                .assert_value();
            if matches!(status.status, RunStatus::Suspended { .. }) {
                controller.wait_runtime_settled(run).await;
                return status;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .assert_value()
}
#[tokio::test]
async fn request_answer_at_deadline_is_timeout_and_before_it_is_accepted_once() {
    for expired in [false, true] {
        let driver = Arc::new(FakeDriver::new(Behavior::Complete));
        let (ledger, _, runtime) = runtime_parts(driver.clone());
        let clock = Arc::new(AtomicU64::new(1000));
        let allocator = Arc::new(SuspensionAllocator {
            runtime,
            policy: crate::native_v2_wait::WaitPolicy {
                wall_clock: {
                    let clock = clock.clone();
                    Arc::new(move || {
                        UnixTimestampMillis::new(clock.load(Ordering::SeqCst)).assert_value()
                    })
                },
                ..Default::default()
            },
            store: Arc::new(SuspensionStore::default()),
            successors: StdMutex::default(),
            preparation_gate: None,
        });
        let controller = NativeV2PlatformController::new_with_delivery_policy(
            ledger.clone(),
            allocator.clone(),
            DeliveryPolicy::Optional,
        )
        .await
        .assert_value();
        let run = submit_test_request(&controller, ask_request())
            .await
            .assert_value()
            .run_id;
        let status = suspended(&controller, &run).await;
        assert!(!status.workspace_recovery.recoverable);
        assert_eq!(driver.starts.load(Ordering::SeqCst), 0);
        let mut params = resume_params(&run);
        params.from = Some(RunResumeFrom::Answer {
            request_id: None,
            signals: serde_json::from_value(json!({"decision":"approved"})).assert_value(),
            output: json!({}),
        });
        let mut invalid = params.clone();
        invalid.from = None;
        invalid.connections.clear();
        assert!(
            controller
                .resume(invalid)
                .await
                .unwrap_err()
                .to_string()
                .contains("zeroshot answer")
        );
        let mut invalid = params.clone();
        invalid.from = Some(RunResumeFrom::Answer {
            request_id: None,
            signals: Default::default(),
            output: json!({}),
        });
        assert!(
            controller
                .resume(invalid)
                .await
                .unwrap_err()
                .to_string()
                .contains("signals.decision")
        );
        assert_eq!(ledger.list().await.assert_value().len(), 1);
        clock.store(if expired { 2000 } else { 1999 }, Ordering::SeqCst);
        let list = controller
            .inbox_list(InboxListParams::default())
            .await
            .assert_value();
        assert_eq!(list.requests.len(), 1);
        let legacy = serde_json::to_value(&list.requests[0]).assert_value();
        assert_eq!(
            legacy,
            json!({"runId":run,"partId":run,"node":list.requests[0].node,
            "createdAt":list.requests[0].created_at,"expiresAt":list.requests[0].expires_at,
            "state":list.requests[0].state})
        );
        let enriched = controller
            .inbox_list(InboxListParams {
                include_request_ids: true,
                ..Default::default()
            })
            .await
            .assert_value();
        assert!(enriched.requests[0].request_id.is_some());
        assert_eq!(
            list.requests[0].state,
            if expired {
                RequestState::Expired
            } else {
                RequestState::Pending
            }
        );
        // Retained workspace ownership is published before the successor ledger is created.
        allocator
            .successors
            .lock()
            .assert_value()
            .insert(run.clone(), params.successor_run_id.clone());
        let starting = controller
            .inbox_show(RunStatusParams::new(run.clone()))
            .await
            .assert_value();
        assert_eq!(starting.state, list.requests[0].state);
        assert_eq!(
            starting.successor_run_id,
            Some(params.successor_run_id.clone())
        );
        assert_eq!(starting.request.text, "Approve?");
        assert!(
            ledger
                .get(&params.successor_run_id)
                .await
                .assert_value()
                .is_none()
        );
        assert_public_request_has_no_successor(&controller, &run).await;
        assert!(
            controller
                .protected_file_runs()
                .await
                .assert_value()
                .contains(&run)
        );
        allocator.successors.lock().assert_value().remove(&run);
        let result = controller.resume(params.clone()).await;
        if expired {
            let error = result.unwrap_err();
            assert!(error.to_string().contains("expired"), "{error}");
        } else {
            result.assert_value();
        }
        assert!(matches!(
            terminal(&controller, &params.successor_run_id).await,
            TerminalResult::Succeeded { .. }
        ));
        assert_eq!(
            driver.starts.load(Ordering::SeqCst),
            if expired { 0 } else { 1 }
        );
        let tail = ledger
            .snapshot_and_tail(&params.successor_run_id, None)
            .await
            .assert_value();
        assert_eq!(
            tail.events
                .iter()
                .filter(|record| matches!(&record.event,
            RunEvent::SafeLog { line, .. } if line.as_str() == "Node wait failed: timeout"))
                .count(),
            usize::from(expired)
        );
        let old = controller
            .inbox_show(RunStatusParams::new(run.clone()))
            .await
            .assert_value();
        assert_eq!(old.successor_run_id, Some(params.successor_run_id.clone()));
        assert!(
            !controller
                .protected_file_runs()
                .await
                .assert_value()
                .contains(&run)
        );
        assert_eq!(
            old.state,
            if expired {
                RequestState::Expired
            } else {
                RequestState::Answered
            }
        );
        assert!(
            controller
                .inbox_list(InboxListParams::default())
                .await
                .assert_value()
                .requests
                .is_empty()
        );
        assert!(
            controller
                .inbox_show(RunStatusParams::new(params.successor_run_id.clone()))
                .await
                .is_err()
        );
        let vectors = controller
            .vectors(RunVectorsParams {
                part_id: None,
                run_id: params.successor_run_id.clone(),
                after: None,
                limit: None,
            })
            .await
            .assert_value();
        assert!(vectors.vectors.iter().any(|entry| matches!(
            (&entry.content, expired),
            (RunVectorSummaryContent::Expiry { .. }, true)
                | (RunVectorSummaryContent::Answer { .. }, false)
        )));
        assert!(
            controller
                .resume(params)
                .await
                .unwrap_err()
                .to_string()
                .contains("wait-successor")
        );
        assert_eq!(ledger.list().await.assert_value().len(), 2);
    }
}
async fn assert_public_request_has_no_successor(
    controller: &NativeV2PlatformController,
    run: &RunId,
) {
    let context = ConnectionContext::default();
    let list = ClusterBackend::run_list(controller, &context, RunListParams::default())
        .await
        .assert_value();
    assert_eq!(list.runs.len(), 1);
    let head = &list.runs[0];
    assert_eq!(&head.current_part_id, run);
    assert!(head.workspace_recovery.successor_run_id.is_none());
    let request = ClusterBackend::inbox_show(
        controller,
        &context,
        openengine_cluster_protocol::InboxShowParams::new(run.clone()),
    )
    .await
    .assert_value();
    assert!(request.successor_run_id.is_none());
}

#[tokio::test]
async fn host_requires_the_independent_request_opt_in() {
    let harness = harness(Behavior::Hang).await;
    assert!(matches!(
        submit_test_request(&harness.controller, ask_request()).await,
        Err(NativeV2PlatformError::Admission(_))
    ));
    assert!(harness.ledger.list().await.assert_value().is_empty());
}
#[tokio::test]
async fn lost_answer_successor_restarts_after_the_answer() {
    let driver = Arc::new(FakeDriver::new(Behavior::Hang));
    let (ledger, _, runtime) = runtime_parts(driver.clone());
    let store = Arc::new(SuspensionStore::default());
    let allocator = Arc::new(SuspensionAllocator {
        runtime: runtime.clone(),
        policy: Default::default(),
        store: store.clone(),
        successors: StdMutex::default(),
        preparation_gate: None,
    });
    let controller = NativeV2PlatformController::new_with_delivery_policy(
        ledger.clone(),
        allocator.clone(),
        DeliveryPolicy::Optional,
    )
    .await
    .assert_value();
    let run = submit_test_request(&controller, ask_request())
        .await
        .assert_value()
        .run_id;
    suspended(&controller, &run).await;
    let mut answer = resume_params(&run);
    answer.from = Some(RunResumeFrom::Answer {
        request_id: None,
        signals: serde_json::from_value(json!({"decision":"approved"})).assert_value(),
        output: json!({}),
    });
    controller.resume(answer.clone()).await.assert_value();
    let worker_starts = async |count| {
        tokio::time::timeout(Duration::from_secs(5), async {
            while driver.starts.load(Ordering::SeqCst) < count {
                tokio::task::yield_now().await;
            }
        })
        .await
        .assert_value();
    };
    worker_starts(1).await;
    runtime.lose_capsule();
    assert!(matches!(
        terminal(&controller, &answer.successor_run_id).await,
        TerminalResult::Failed { reason, .. } if reason.as_str() == "runtime_lost"
    ));
    let lost = ledger
        .get(&answer.successor_run_id)
        .await
        .assert_value()
        .assert_value();
    assert!(!lost.snapshot.execution_seed.is_empty());

    // The restart begins where the lost successor began: the request stays answered.
    store.restart.store(true, Ordering::SeqCst);
    let mut restart = resume_params(&answer.successor_run_id);
    restart.successor_run_id = RunId::new("restart");
    controller.resume(restart.clone()).await.assert_value();
    worker_starts(2).await;
    let restarted = ledger
        .get(&restart.successor_run_id)
        .await
        .assert_value()
        .assert_value();
    assert_eq!(
        restarted.snapshot.execution_seed,
        lost.snapshot.execution_seed
    );
    assert!(restarted.snapshot.suspension.is_none());
    assert!(
        controller
            .inbox_list(InboxListParams::default())
            .await
            .assert_value()
            .requests
            .is_empty()
    );
    let vectors = controller
        .vectors(RunVectorsParams {
            part_id: None,
            run_id: restart.successor_run_id.clone(),
            after: None,
            limit: None,
        })
        .await
        .assert_value();
    let count = |wanted: fn(&RunVectorSummaryContent) -> bool| {
        vectors
            .vectors
            .iter()
            .filter(|entry| wanted(&entry.content))
            .count()
    };
    assert_eq!(
        count(|content| matches!(content, RunVectorSummaryContent::Request { .. })),
        1
    );
    assert_eq!(
        count(|content| matches!(content, RunVectorSummaryContent::Answer { .. })),
        1
    );
    controller
        .force(RunForceParams::new(restart.successor_run_id))
        .await
        .assert_value();
}
