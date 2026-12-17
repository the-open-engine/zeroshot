use super::*;
use openengine_cluster_protocol::{
    InboxListParams, RequestState, RunResumeFrom, RunVectorSummaryContent,
};
pub(super) fn ask_request() -> RunSubmitParams {
    ask_with_timeout(1000)
}

fn ask_with_timeout(timeout_ms: u64) -> RunSubmitParams {
    ask_with_output(timeout_ms, json!({}))
}

fn ask_with_output(timeout_ms: u64, fields: Value) -> RunSubmitParams {
    let mut request = wait_request();
    let mut graph = serde_json::to_value(&request.submission.graph).assert_value();
    let schema =
        json!({"kind":"record","fields":{"text":{"required":true,"type":{"kind":"string"}}}});
    graph["initialInput"] = schema.clone();
    graph["root"]["state"] = schema.clone();
    let node = &mut graph["root"]["children"][0];
    node["worker"] = json!(crate::native_v2_request::ASK_WORKER_REF);
    node["input"] = schema;
    node["output"] = json!({"kind":"record","fields":fields});
    node["signals"] = json!({"decision":["approved","rejected"]});
    node["timeoutMs"] = json!(timeout_ms);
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
        let RunStatus::Suspended {
            suspension: openengine_cluster_protocol::RunSuspension::Request { ref request, .. },
            ..
        } = status.status
        else {
            panic!("request suspension")
        };
        params.from = Some(RunResumeFrom::Answer {
            request_id: Some(request.id.clone()),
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
        assert_eq!(list.requests.len(), usize::from(!expired));
        let private = controller
            .inbox_list_private(InboxListParams::default())
            .await
            .unwrap();
        assert_eq!(private.requests.len(), 1);
        assert_eq!(private.requests[0].request_id, request.id);
        assert_eq!(private.requests[0].state == RequestState::Expired, expired);
        if let Some(row) = list.requests.first() {
            let value = serde_json::to_value(row).assert_value();
            assert_eq!(
                value,
                json!({"runId":run,"requestId":request.id,"node":"wait",
                "createdAt":1000,"expiresAt":request.expires_at,"state":"pending"})
            );
        }
        let enriched = controller
            .inbox_list(InboxListParams {
                ..Default::default()
            })
            .await
            .assert_value();
        assert_eq!(enriched, list);
        let expected_state = if expired {
            RequestState::Expired
        } else {
            RequestState::Pending
        };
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
        assert_eq!(starting.state, expected_state);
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
        let vectors = ClusterBackend::run_vectors(
            &controller,
            &ConnectionContext::default(),
            RunVectorsParams {
                part_id: None,
                run_id: run.clone(),
                after: None,
                limit: None,
            },
        )
        .await
        .assert_value();
        assert!(vectors.vectors.iter().any(|entry| matches!(
            (&entry.content, expired),
            (RunVectorSummaryContent::Expiry { .. }, true)
                | (RunVectorSummaryContent::Answer { .. }, false)
        )));
        if expired {
            let error = controller.resume(params).await.unwrap_err();
            assert!(!error.to_string().contains("wait-successor"));
        } else {
            let retried = controller.resume(params).await.assert_value();
            assert_eq!(retried.run_id, run);
        }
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
async fn lost_answer_successor_restarts_at_the_original_request() {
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
    // Root restart reaches the original request again and hides the discarded answer.
    store.restart.store(true, Ordering::SeqCst);
    let mut restart = resume_params(&answer.successor_run_id);
    restart.successor_run_id = RunId::new("restart");
    controller.resume(restart.clone()).await.assert_value();
    suspended(&controller, &restart.successor_run_id).await;
    let restarted = ledger
        .get(&restart.successor_run_id)
        .await
        .assert_value()
        .assert_value();
    assert!(restarted.snapshot.execution_seed.is_empty());
    assert!(restarted.snapshot.suspension.is_some());
    assert_eq!(
        controller
            .inbox_list(InboxListParams::default())
            .await
            .assert_value()
            .requests
            .len(),
        1
    );
    let vectors = ClusterBackend::run_vectors(
        &controller,
        &ConnectionContext::default(),
        RunVectorsParams {
            part_id: None,
            run_id: run.clone(),
            after: None,
            limit: None,
        },
    )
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
        0
    );
    controller
        .force(RunForceParams::new(restart.successor_run_id))
        .await
        .assert_value();
}

const GRACE: Duration = Duration::from_secs(900);

struct LiveQuestions {
    controller: NativeV2PlatformController,
    run: RunId,
    runtime: Arc<FakeAllocator>,
    store: Arc<SuspensionStore>,
    questions: Vec<openengine_cluster_protocol::InboxEntry>,
}

impl LiveQuestions {
    async fn start(submission: RunSubmitParams, count: usize) -> Self {
        let (ledger, _, runtime) = runtime_parts(Arc::new(FakeDriver::new(Behavior::Complete)));
        let mut allocator = SuspensionAllocator::new(runtime.clone());
        allocator.store = Arc::new(SuspensionStore {
            live_files: Some(Arc::new(live_files::ReplayedFile::default())),
            ..Default::default()
        });
        tokio::time::pause();
        let start = tokio::time::Instant::now();
        allocator.policy.in_place_threshold = Some(GRACE);
        allocator.policy.wall_clock = Arc::new(move || {
            UnixTimestampMillis::new(1000 + u64::try_from(start.elapsed().as_millis()).unwrap())
                .unwrap()
        });
        let store = allocator.store.clone();
        let controller = NativeV2PlatformController::new_with_delivery_policy(
            ledger,
            Arc::new(allocator),
            DeliveryPolicy::Optional,
        )
        .await
        .unwrap();
        let run = submit_test_request(&controller, submission)
            .await
            .unwrap()
            .run_id;
        // The allocator can finish on a blocking thread. Bound the wait in real time
        // while keeping the simulated question clock still.
        let issued = std::time::Instant::now();
        while issued.elapsed() < Duration::from_secs(5) {
            let questions = controller
                .inbox_list(InboxListParams::default())
                .await
                .unwrap()
                .requests;
            if questions.len() == count {
                let live = Self {
                    controller,
                    run,
                    runtime,
                    store,
                    questions,
                };
                live.assert_running().await;
                return live;
            }
            tokio::task::yield_now().await;
        }
        panic!("expected {count} questions in the live inbox");
    }

    async fn assert_running(&self) {
        let status = self
            .controller
            .status(RunStatusParams::new(self.run.clone()))
            .await
            .unwrap();
        assert!(
            matches!(status.status, RunStatus::Running { .. }),
            "{status:?}"
        );
        assert!(self.store.published.lock().unwrap().is_empty());
    }

    async fn assert_finished_in_place(&self) {
        tokio::time::resume();
        assert!(matches!(
            terminal(&self.controller, &self.run).await,
            TerminalResult::Succeeded { .. }
        ));
        assert_eq!(self.runtime.allocation_count(), 1);
        assert!(self.store.published.lock().unwrap().is_empty());
        assert!(
            self.controller
                .inbox_list(InboxListParams::default())
                .await
                .unwrap()
                .requests
                .is_empty()
        );
    }
}

#[tokio::test]
async fn quick_answers_finish_single_and_mapped_questions_on_the_original_capsule() {
    for (submission, count) in [
        (ask_with_timeout(1_800_000), 1),
        (branches::mapped_request(), 2),
    ] {
        let live = LiveQuestions::start(submission, count).await;
        tokio::time::advance(GRACE - Duration::from_millis(1)).await;
        for row in &live.questions {
            let answer = branches::live_answer(&live.run, row.request_id.clone());
            let receipt = live.controller.resume(answer).await.unwrap();
            assert_eq!(receipt.current_part_id, live.run);
        }
        live.assert_finished_in_place().await;
    }
}

#[tokio::test]
async fn unanswered_question_suspends_once_at_grace_or_explicit_suspend_and_can_resume() {
    for manual in [false, true] {
        let live = LiveQuestions::start(ask_with_timeout(1_800_000), 1).await;
        let id = live.questions[0].request_id.clone();
        if manual {
            live.controller
                .suspend(RunSuspendParams::new(live.run.clone()))
                .await
                .unwrap();
        } else {
            tokio::time::advance(GRACE - Duration::from_millis(1)).await;
            tokio::task::yield_now().await;
            live.assert_running().await;
            tokio::time::advance(Duration::from_millis(1)).await;
        }
        tokio::time::resume();
        let status = suspended(&live.controller, &live.run).await;
        assert!(matches!(status.status, RunStatus::Suspended {
            suspension: RunSuspension::Request { ref request, .. }, ..
        } if request.id == id && request.expires_at == live.questions[0].expires_at));
        let published = live.store.published.lock().unwrap().clone();
        assert_eq!(published.iter().filter(|v| v.id == id).count(), 1);
        assert_eq!(
            published
                .iter()
                .filter(|v| matches!(v.content, RunVectorContent::Suspension { .. }))
                .count(),
            1
        );
        let successor = live
            .controller
            .resume(branches::answer(&live.run, id))
            .await
            .unwrap()
            .current_part_id;
        assert_ne!(successor, live.run);
        assert!(matches!(
            terminal(&live.controller, &successor).await,
            TerminalResult::Succeeded { .. }
        ));
        assert_eq!(live.runtime.allocation_count(), 2);
    }
}

#[tokio::test]
async fn short_deadline_suspends_for_host_expiry_even_before_the_first_scan() {
    let live = LiveQuestions::start(ask_request(), 1).await;
    tokio::time::advance(Duration::from_millis(999)).await;
    live.assert_running().await;
    tokio::time::advance(Duration::from_millis(1)).await;
    tokio::time::resume();
    let status = suspended(&live.controller, &live.run).await;
    let id = &live.questions[0].request_id;
    assert!(matches!(status.status, RunStatus::Suspended {
        suspension: RunSuspension::Request { ref request, .. }, ..
    } if &request.id == id));
    let mut expiry = resume_params(&live.run);
    expiry.from = Some(RunResumeFrom::Expiry {
        request_id: Some(id.clone()),
    });
    let successor = expiry.successor_run_id.clone();
    let error = live.controller.resume(expiry).await.unwrap_err();
    assert!(error.to_string().contains("expired"), "{error}");
    assert!(matches!(
        terminal(&live.controller, &successor).await,
        TerminalResult::Succeeded { .. }
    ));
}

#[tokio::test]
async fn accepted_file_answer_can_retry_across_its_deadline() {
    struct Host(UnixTimestampMillis);
    #[async_trait]
    impl crate::native_v2_platform::HostedLiveAnswerAdmission for Host {
        async fn accept(
            &self,
            _: &RunSuspension,
        ) -> Result<UnixTimestampMillis, NativeV2PlatformError> {
            Ok(self.0)
        }
    }
    let submission = ask_with_output(
        1000,
        json!({"report":{"type":{"kind":"filepath"},"required":true}}),
    );
    let live = LiveQuestions::start(submission, 1).await;
    let row = &live.questions[0];
    let host = Arc::new(Host(row.created_at));
    let mut answer = branches::live_answer(&live.run, row.request_id.clone());
    if let Some(RunResumeFrom::Answer { output, .. }) = &mut answer.from {
        *output = json!({"report":"report.csv"});
    }
    let initial = live
        .controller
        .apply_hosted_live_answer(&answer, host.clone())
        .await
        .unwrap_err();
    assert!(initial.to_string().contains("pin failed"), "{initial}");
    tokio::time::advance(GRACE).await;
    tokio::task::yield_now().await;
    live.assert_running().await;
    let mut expiry = answer.clone();
    expiry.from = Some(RunResumeFrom::Expiry {
        request_id: Some(row.request_id.clone()),
    });
    assert!(live.controller.resume(expiry).await.is_err());
    live.store.live_files.as_ref().unwrap().release.notify_one();
    live.controller
        .apply_hosted_live_answer(&answer, host)
        .await
        .unwrap();
    live.assert_finished_in_place().await;
    let detail = live
        .controller
        .hosted_request_detail(&live.run, &row.request_id)
        .await
        .unwrap();
    assert_eq!(detail.state, RequestState::Answered);
    assert_eq!(detail.answered_at, Some(row.created_at));
}
