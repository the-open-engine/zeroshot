use super::*;
use crate::v2_run_ledger::{AppendResult, SnapshotAndTail};
use openengine_cluster_protocol::Cursor;
use std::sync::atomic::AtomicBool;

#[derive(Clone, Copy)]
enum FailurePoint {
    Version,
    Vector,
    PriorExecution,
    Reload,
    History,
}

struct InitializationLedger {
    inner: Arc<FakeRunLedger>,
    successor: RunId,
    point: FailurePoint,
    failed: AtomicBool,
}

impl InitializationLedger {
    fn fail_once(&self, run_id: &RunId, matches: bool) -> Result<(), RunLedgerError> {
        if run_id == &self.successor && matches && !self.failed.swap(true, Ordering::SeqCst) {
            return Err(RunLedgerError::Storage);
        }
        Ok(())
    }
}

#[async_trait]
impl RunLedger for InitializationLedger {
    async fn create_or_get(&self, request: CreateRun) -> Result<CreateRunOutcome, RunLedgerError> {
        self.inner.create_or_get(request).await
    }

    async fn get(&self, run_id: &RunId) -> Result<Option<StoredRun>, RunLedgerError> {
        self.fail_once(run_id, matches!(self.point, FailurePoint::Reload))?;
        self.inner.get(run_id).await
    }

    async fn get_by_submission_key(
        &self,
        key: &IdempotencyKey,
    ) -> Result<Option<StoredRun>, RunLedgerError> {
        self.inner.get_by_submission_key(key).await
    }

    async fn list(&self) -> Result<Vec<RunSummary>, RunLedgerError> {
        self.inner.list().await
    }

    async fn append(
        &self,
        run_id: &RunId,
        events: Vec<RunEvent>,
    ) -> Result<AppendResult, RunLedgerError> {
        self.fail_once(
            run_id,
            events.iter().any(|event| match self.point {
                FailurePoint::Version => matches!(event, RunEvent::SafeLog { line, .. }
                if line.as_str().starts_with("Zeroshot version: ")),
                FailurePoint::Vector => matches!(event, RunEvent::Vector { .. }),
                FailurePoint::PriorExecution => matches!(event, RunEvent::PriorExecution { .. }),
                FailurePoint::Reload | FailurePoint::History => false,
            }),
        )?;
        self.inner.append(run_id, events).await
    }

    async fn request_force_stop(&self, run_id: &RunId) -> Result<AppendResult, RunLedgerError> {
        self.inner.request_force_stop(run_id).await
    }

    async fn request_suspend(&self, run_id: &RunId) -> Result<AppendResult, RunLedgerError> {
        self.inner.request_suspend(run_id).await
    }

    async fn vector_cursor(
        &self,
        run_id: &RunId,
        id: &openengine_cluster_protocol::VectorId,
    ) -> Result<Cursor, RunLedgerError> {
        self.inner.vector_cursor(run_id, id).await
    }

    async fn snapshot_and_tail(
        &self,
        run_id: &RunId,
        after: Option<&Cursor>,
    ) -> Result<SnapshotAndTail, RunLedgerError> {
        self.fail_once(run_id, matches!(self.point, FailurePoint::History))?;
        self.inner.snapshot_and_tail(run_id, after).await
    }
}

async fn rejected_initialization_leaves_source_resumable(point: FailurePoint, suspended: bool) {
    let driver = Arc::new(FakeDriver::new(Behavior::Complete));
    let (inner, cleanup, runtime) = runtime_parts(driver.clone());
    let source = seed_controller_reconstructed_run(&inner, "initialization-source").await;
    // Keep one settled prerequisite in the suspended source's continuation.
    let execution = crate::full_v1_reducer::DurableExecution {
        origin_run_id: None,
        branch: None,
        delivery_state: None,
        dispatch_position: crate::full_v1_reducer::HistoryPosition::new(1).assert_value(),
        node_instance: crate::full_v1_reducer::NodeInstanceId::new(1).assert_value(),
        execution: crate::full_v1_reducer::ExecutionId::new(1).assert_value(),
        occurrence: crate::full_v1_reducer::StructuralOccurrence {
            node: NodeName::new("worker").assert_value(),
            map_indices: Vec::new(),
        },
        attempt: openengine_cluster_protocol::PositiveInteger::new(1).assert_value(),
        input: Value::Null,
        state: crate::full_v1_reducer::DurableExecutionState::Settled {
            position: crate::full_v1_reducer::HistoryPosition::new(2).assert_value(),
            outcome: WorkerOutcome::Verified {
                output: Value::Null,
                artifacts: Vec::new(),
            },
        },
    };
    inner
        .append(
            &source,
            vec![
                RunEvent::PriorExecution { execution },
                RunEvent::RunStarted,
                crate::v2_run_ledger::vector_event(&source, RunVectorContent::SuspendRequest {})
                    .assert_value(),
            ],
        )
        .await
        .assert_value();
    if suspended {
        inner
            .append(
                &source,
                vec![RunEvent::Suspended {
                    suspension: RunSuspension::Command {
                        node: NodeName::new("deliver").assert_value(),
                        created_at: UnixTimestampMillis::new(1).assert_value(),
                    },
                }],
            )
            .await
            .assert_value();
    } else {
        let stored = inner.get(&source).await.assert_value().assert_value();
        append_terminal_failure(
            inner.as_ref(),
            &stored,
            "worker_failed",
            WorkerOutcome::declared_failure(WorkerErrorCode::Crash),
        )
        .await
        .assert_value();
    }
    let before = inner.get(&source).await.assert_value().assert_value();
    let allocator = Arc::new(SuspensionAllocator::new(runtime));
    let ledger = Arc::new(InitializationLedger {
        inner: inner.clone(),
        successor: RunId::new("rejected-successor"),
        point,
        failed: AtomicBool::new(false),
    });
    let controller = NativeV2PlatformController::new(ledger.clone(), allocator.clone())
        .await
        .assert_value();
    let mut params = resume_params(&source);
    params.successor_run_id = ledger.successor.clone();
    assert!(controller.resume(params.clone()).await.is_err());
    assert!(ledger.failed.load(Ordering::SeqCst), "fault was exercised");
    controller.wait_runtime_settled(&ledger.successor).await;
    let failed = inner
        .get(&ledger.successor)
        .await
        .assert_value()
        .assert_value();
    assert_eq!(
        failed.snapshot.phase,
        crate::v2_run_ledger::RunPhase::Finished
    );
    assert!(matches!(failed.snapshot.terminal,
        Some(TerminalResult::Failed { reason, .. }) if reason.as_str() == "runtime_unavailable"));
    assert_eq!(
        inner.get(&source).await.assert_value().assert_value(),
        before
    );
    assert!(allocator.successors.lock().assert_value().is_empty());
    assert!(controller.runtimes.lock().await.is_empty());
    assert!(allocator.claim_controller(&ledger.successor).await.is_ok());
    assert_eq!(allocator.runtime.allocation_count(), 0);
    assert_eq!(driver.starts.load(Ordering::SeqCst), 0);
    assert_eq!(cleanup.exits(), vec![RunRuntimeExit::RuntimeLost]);
    assert!(
        controller
            .status(RunStatusParams::new(source.clone()))
            .await
            .assert_value()
            .workspace_recovery
            .recoverable
    );
    if !suspended {
        return;
    }

    params.successor_run_id = RunId::new("retry-successor");
    let resumed = controller.resume(params).await.assert_value();
    assert!(matches!(
        terminal(&controller, &resumed.run_id).await,
        TerminalResult::Succeeded { .. }
    ));
    let vectors = controller
        .vectors(RunVectorsParams {
            part_id: None,
            run_id: resumed.run_id,
            after: None,
            limit: None,
        })
        .await
        .assert_value()
        .vectors;
    assert_eq!(
        vectors.len(),
        2,
        "retry inherits once, then records continuation"
    );
    assert!(matches!(
        vectors[1].content,
        openengine_cluster_protocol::RunVectorSummaryContent::Continuation { .. }
    ));
    assert_eq!(
        driver.starts.load(Ordering::SeqCst),
        1,
        "settled worker is not repeated"
    );
}

#[tokio::test]
async fn vector_copy_failure_settles_successor_without_claiming_suspended_source() {
    rejected_initialization_leaves_source_resumable(FailurePoint::Vector, true).await;
}

#[tokio::test]
async fn prerequisite_failure_settles_successor_without_claiming_suspended_source() {
    rejected_initialization_leaves_source_resumable(FailurePoint::PriorExecution, true).await;
}

#[tokio::test]
async fn reload_failure_settles_successor_without_claiming_suspended_source() {
    rejected_initialization_leaves_source_resumable(FailurePoint::Reload, true).await;
}

#[tokio::test]
async fn version_failure_settles_successor_without_claiming_suspended_source() {
    rejected_initialization_leaves_source_resumable(FailurePoint::Version, true).await;
}

#[tokio::test]
async fn failed_run_resume_initialization_also_has_supervised_settlement() {
    for point in [
        FailurePoint::Vector,
        FailurePoint::Reload,
        FailurePoint::Version,
    ] {
        rejected_initialization_leaves_source_resumable(point, false).await;
    }
}

#[tokio::test]
async fn fresh_run_version_failure_also_releases_preparation_authority() {
    let driver = Arc::new(FakeDriver::new(Behavior::Complete));
    let (inner, cleanup, allocator) = runtime_parts(driver.clone());
    let request = request(Value::Null);
    let run_id = request.run_id.clone();
    let ledger = Arc::new(InitializationLedger {
        inner,
        successor: run_id.clone(),
        point: FailurePoint::Version,
        failed: AtomicBool::new(false),
    });
    let controller = NativeV2PlatformController::new(ledger.clone(), allocator.clone())
        .await
        .assert_value();
    let _ = submit_test_request(&controller, request).await;
    controller.wait_runtime_settled(&run_id).await;
    assert!(ledger.failed.load(Ordering::SeqCst));
    assert!(matches!(terminal(&controller, &run_id).await,
        TerminalResult::Failed { reason, .. } if reason.as_str() == "runtime_unavailable"));
    assert!(controller.runtimes.lock().await.is_empty());
    assert!(allocator.claim_controller(&run_id).await.is_ok());
    assert_eq!(driver.starts.load(Ordering::SeqCst), 0);
    assert_eq!(cleanup.exits(), vec![RunRuntimeExit::RuntimeLost]);
}

#[tokio::test]
async fn inbox_cursor_and_limit_do_not_load_histories_outside_the_page() {
    use openengine_cluster_protocol::InboxListParams;
    let driver = Arc::new(FakeDriver::new(Behavior::Complete));
    let (inner, _, runtime) = runtime_parts(driver);
    let ledger = Arc::new(InitializationLedger {
        inner,
        successor: RunId::new("inbox-c"),
        point: FailurePoint::History,
        failed: AtomicBool::new(true),
    });
    let allocator = Arc::new(SuspensionAllocator {
        runtime,
        policy: crate::native_v2_wait::WaitPolicy {
            wall_clock: Arc::new(|| UnixTimestampMillis::new(1000).assert_value()),
            ..Default::default()
        },
        store: Arc::new(SuspensionStore::default()),
        successors: StdMutex::default(),
        preparation_gate: None,
    });
    let controller = NativeV2PlatformController::new_with_delivery_policy(
        ledger.clone(),
        allocator,
        DeliveryPolicy::Optional,
    )
    .await
    .assert_value();
    for name in ["inbox-c", "inbox-a", "inbox-b"] {
        let mut request = super::requests::ask_request();
        request.run_id = RunId::new(name);
        request.submission.submission_key = IdempotencyKey::new(name).assert_value();
        let run = submit_test_request(&controller, request)
            .await
            .assert_value()
            .run_id;
        super::requests::suspended(&controller, &run).await;
    }
    ledger.failed.store(false, Ordering::SeqCst);
    let page = controller
        .inbox_list(InboxListParams {
            after: Some(RunId::new("inbox-a")),
            limit: Some(1),
        })
        .await
        .assert_value();
    assert_eq!(page.requests.len(), 1);
    assert_eq!(page.requests[0].run_id, RunId::new("inbox-b"));
    assert_eq!(page.next_after, Some(RunId::new("inbox-b")));
    assert!(
        !ledger.failed.load(Ordering::SeqCst),
        "list loaded the lookahead run's vector history"
    );
    let id = RunId::new("inbox-c");
    let open = controller
        .inbox_show(RunStatusParams::new(id.clone()))
        .await
        .assert_value();
    assert_eq!(open.request.text, "Approve?");
    assert!(
        !ledger.failed.load(Ordering::SeqCst),
        "open inbox/show read history"
    );
    assert!(
        ledger.snapshot_and_tail(&id, None).await.is_err(),
        "history failure was armed"
    );
}

#[tokio::test]
async fn watch_and_reconnect_match_status_when_a_successor_cannot_report_usage() {
    use openengine_cluster_protocol::{Cursor, RunWatchParams, TokenCount, TokenUsage};
    use crate::native_v2_contract::TokenUsageDelta;

    let (ledger, _, runtime) = runtime_parts(Arc::new(FakeDriver::new(Behavior::Hang)));
    let allocator = Arc::new(SuspensionAllocator::new(runtime));
    let controller = NativeV2PlatformController::new(ledger.clone(), allocator.clone())
        .await
        .assert_value();
    let root = request(Value::Null);
    let mut child = request(Value::Null);
    child.run_id = RunId::new("usage-child");
    child.submission.submission_key = IdempotencyKey::new("usage-child").assert_value();
    persist_request(ledger.as_ref(), &root).await;
    persist_request(ledger.as_ref(), &child).await;

    let known = TokenCount::new(9).assert_value();
    ledger
        .append(
            &root.run_id,
            vec![
                RunEvent::RunStarted,
                RunEvent::RunTokenUsageObserved {
                    usage: Some(TokenUsageDelta {
                        input_tokens: known,
                        output_tokens: known,
                        cache_read_input_tokens: Some(known),
                        cache_creation_input_tokens: Some(known),
                    }),
                },
                RunEvent::Suspended {
                    suspension: RunSuspension::Command {
                        node: NodeName::new("deliver").assert_value(),
                        created_at: UnixTimestampMillis::MIN,
                    },
                },
            ],
        )
        .await
        .assert_value();
    let open_watch = async |from_cursor: Option<Cursor>| {
        controller
            .watch(RunWatchParams {
                run_id: root.run_id.clone(),
                part_id: None,
                from_cursor,
            })
            .await
            .assert_value()
            .1
    };
    let mut live = open_watch(None).await;
    assert!(
        live.read_available()
            .await
            .assert_value()
            .iter()
            .any(|event| matches!(event.status, RunStatus::Suspended { .. }))
    );

    allocator
        .successors
        .lock()
        .assert_value()
        .insert(root.run_id.clone(), child.run_id.clone());
    ledger
        .append(
            &child.run_id,
            vec![
                RunEvent::RunStarted,
                RunEvent::RunTokenUsageObserved { usage: None },
                RunEvent::Terminal {
                    result: TerminalResult::Succeeded {
                        output: Value::Null,
                    },
                },
            ],
        )
        .await
        .assert_value();

    let status = ClusterBackend::run_status(
        &controller,
        &ConnectionContext::default(),
        RunStatusParams::new(root.run_id.clone()),
    )
    .await
    .assert_value();
    let RunStatus::Finished { metadata, .. } = &status.status else {
        panic!("expected finished")
    };
    assert_eq!(
        metadata.token_usage,
        Some(TokenUsage {
            input_tokens: known,
            output_tokens: known,
            cache_read_input_tokens: None,
            cache_creation_input_tokens: None,
            complete: false,
        })
    );
    let reconnect = open_watch(Some(crate::native_v2_observability::lineage::run_position(
        &root.run_id,
        &child.run_id,
        &Cursor::new("v2:1"),
    )))
    .await;
    for mut watch in [live, reconnect] {
        let terminal = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let event = watch.recv().await.assert_value().assert_value();
                if matches!(event.status, RunStatus::Finished { .. }) {
                    break event;
                }
            }
        })
        .await
        .assert_value();
        assert_eq!(terminal.status, status.status);
        assert_eq!(terminal.cursor, status.at_cursor);
    }
}

#[tokio::test]
async fn restored_file_answer_keeps_private_authority_after_ledger_reopen() {
    use crate::native_v2_hosting::HostedRequestContinuation;
    use crate::v2_run_ledger::{CreateRun, sqlite::SqliteRunLedger};
    use openengine_cluster_protocol::{
        RequestAnswer, RunResumeFrom, RunSuspension, VectorId, VerifiedAnswerActor,
        UnixTimestampMillis,
    };
    let harness = harness(Behavior::Complete).await;
    let run = seed_controller_reconstructed_run(&harness.ledger, "restored-file-answer").await;
    let source = harness.ledger.get(&run).await.unwrap().unwrap();
    let allocator = Arc::new(SuspensionAllocator::new(harness.allocator.clone()));
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("restored.sqlite");
    let ledger = Arc::new(SqliteRunLedger::open(&path).unwrap());
    let controller = NativeV2PlatformController::new_with_delivery_policy(
        ledger.clone(),
        allocator.clone(),
        DeliveryPolicy::Optional,
    )
    .await
    .unwrap();
    let mut stored = ledger
        .create_or_get(CreateRun {
            run_id: run.clone(),
            submission_key: source.submission_key,
            submission_digest: source.submission_digest,
            admitted: source.admitted,
        })
        .await
        .unwrap()
        .stored()
        .clone();
    let question = VectorId::new("restored-question").unwrap();
    let suspension: RunSuspension = serde_json::from_value(json!({"reason":"request","node":"worker","createdAt":1000,
        "request":{"id":question,"text":"Review file?","signals":{},"expiresAt":2000,
            "output":{"kind":"record","fields":{"file":{"required":true,"type":{"kind":"filepath"}}}}}})).unwrap();
    let original = RequestAnswer {
        signals: Default::default(),
        output: json!({"file":{"kind":"staged","runId":"released-upload","operation":"answer"}}),
    };
    let actor = VerifiedAnswerActor {
        subject: "private-verified-winner".into(),
        answered_by: serde_json::from_value(json!({"kind":"person","displayName":"Alex Rivera"}))
            .unwrap(),
    };
    let continuation = HostedRequestContinuation::validate_attested(
        suspension,
        RunResumeFrom::Answer {
            request_id: Some(question.clone()),
            signals: original.signals.clone(),
            output: json!({"file":"/private/frozen/report.txt"}),
        },
        (original.clone(), actor.clone()),
        UnixTimestampMillis::new(1500).unwrap(),
    )
    .unwrap();
    let RunSuspension::Request { request, node, .. } = &continuation.suspension else {
        unreachable!()
    };
    let request_event = crate::v2_run_ledger::vector_event_with_id(
        &run,
        openengine_cluster_protocol::RunVectorContent::Request {
            values: request.values.clone(),
            node: node.clone(),
            text: request.text.clone(),
            signals: request.signals.clone(),
            output: request.output.clone(),
            expires_at: request.expires_at,
            artifacts: Default::default(),
        },
        question.clone(),
    );
    let answer_event =
        crate::native_v2_request::resolution_event(&run, request, &continuation.resolution)
            .unwrap();
    let vectors = [request_event, answer_event]
        .into_iter()
        .map(|event| match event {
            RunEvent::Vector { vector } => vector,
            _ => unreachable!(),
        })
        .collect();
    controller
        .initialize_allocated(&mut stored, Vec::new(), (vectors, Some(continuation)))
        .await
        .unwrap();
    drop(controller);
    drop(ledger);
    let ledger = Arc::new(SqliteRunLedger::open(&path).unwrap());
    let controller = NativeV2PlatformController::new_with_delivery_policy(
        ledger.clone(),
        allocator.clone(),
        DeliveryPolicy::Optional,
    )
    .await
    .unwrap();
    let detail = crate::v2_run_ledger::inbox::show_selected(
        ledger.as_ref(),
        &run,
        crate::native_v2_runner::current_timestamp(),
        Some(&question),
    )
    .await
    .unwrap();
    assert_eq!(detail.answer.as_ref(), Some(&original));
    assert_eq!(detail.answered_by.as_ref(), Some(&actor.answered_by));
    assert_eq!(
        detail.answered_at.unwrap().get(),
        1500,
        "restore must not recheck expiry"
    );
    assert_eq!(
        detail.answer_subject.as_deref(),
        Some(actor.subject.as_str())
    );
    assert!(
        !serde_json::to_string(&detail)
            .unwrap()
            .contains(&actor.subject)
    );
    let mut retry = openengine_cluster_protocol::RunResumeParams::new(run.clone());
    retry.from = Some(RunResumeFrom::Answer {
        request_id: Some(question),
        signals: original.signals,
        output: original.output,
    });
    retry.answer_actor = Some(actor);
    let before = ledger.get(&run).await.unwrap().unwrap().snapshot.cursor;
    controller
        .resume(retry.clone())
        .await
        .expect("same actor replays without reading the released stage");
    retry.answer_actor.as_mut().unwrap().subject = "different-verified-actor".into();
    let error = controller.resume(retry).await.unwrap_err().to_string();
    assert!(error.contains("different file authority"), "{error}");
    assert_eq!(
        ledger.get(&run).await.unwrap().unwrap().snapshot.cursor,
        before
    );
    assert_eq!(harness.driver.starts.load(Ordering::SeqCst), 0);
    assert_eq!(harness.allocator.allocation_count(), 0);
    let events = ledger.snapshot_and_tail(&run, None).await.unwrap().events;
    assert_eq!(
        events
            .iter()
            .filter(|record| matches!(record.event, RunEvent::AnswerActorRecorded { .. }))
            .count(),
        1
    );
}
