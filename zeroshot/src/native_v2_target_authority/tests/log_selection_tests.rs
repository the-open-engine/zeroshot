//! Bounded log reads through the authenticated private WebSocket route.
use super::*;
use openengine_cluster_client::{
    RunSubscriptionClient, RunSubscriptionEvent, RunSubscriptionEventStream, SubscriptionTransport,
};
use openengine_cluster_protocol::{
    Cursor, LogLevel, RunLogEventNotification, RunLogsParams, SubscriptionCloseReason,
    LOG_SELECTION_KIND,
};
use crate::v2_run_ledger::cursor_for;
use std::time::Duration;

fn log(execution: Option<ExecutionId>, message: impl Into<String>) -> RunEvent {
    RunEvent::SafeLog {
        diagnostic: None,
        execution,
        timestamp: UnixTimestampMillis::new(1_700_000_000_123).assert_value(),
        stream: SafeLogStream::Output,
        line: SafeLogLine::new(message.into()).assert_value(),
    }
}

async fn append(fixture: &HistoryServer, events: Vec<RunEvent>) {
    fixture
        .factory
        .ledger
        .append(&run_id(), events)
        .await
        .assert_value();
}

async fn active_worker(fixture: &HistoryServer) {
    append(
        fixture,
        vec![
            RunEvent::RunStarted,
            RunEvent::NodeStarted {
                reference: reference(),
                occurrence: StructuralOccurrence {
                    node: reference().node,
                    map_indices: vec![],
                },
                attempt: PositiveInteger::new(1).assert_value(),
                input: json!({"task":"Inspect native history"}),
            },
        ],
    )
    .await;
}

async fn next<T: SubscriptionTransport>(
    stream: &mut RunSubscriptionEventStream<'_, T, RunLogEventNotification>,
) -> RunSubscriptionEvent<RunLogEventNotification> {
    tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("private logs must make progress")
        .assert_value()
        .assert_value()
}

async fn drain<T: SubscriptionTransport>(
    stream: &mut RunSubscriptionEventStream<'_, T, RunLogEventNotification>,
) -> Vec<RunLogEventNotification> {
    let mut records: Vec<RunLogEventNotification> = Vec::new();
    loop {
        match next(stream).await {
            RunSubscriptionEvent::Event(event) => records.push(event),
            RunSubscriptionEvent::Closed {
                reason,
                last_delivered_cursor,
            } => {
                assert_eq!(reason, SubscriptionCloseReason::Done);
                assert_eq!(
                    last_delivered_cursor,
                    records.last().map(|e| e.cursor.clone())
                );
                assert!(stream.next().await.is_none());
                return records;
            }
        }
    }
}

#[tokio::test]
async fn idle_active_and_empty_execution_snapshots_close_with_done() {
    let fixture = HistoryServer::new().await;
    fixture.create_run().await;
    let endpoint = format!("ws://{}{OECP_PATH}", fixture.address);
    assert!(tokio_tungstenite::connect_async(&endpoint).await.is_err());
    let transport = connect_transport(&endpoint, Some(&fixture.token)).await;
    let subscriptions = RunSubscriptionClient::new(&transport);
    let mut empty = RunLogsParams::new(run_id());
    empty.no_follow = true;
    let (receipt, mut logs) = subscriptions.run_logs(empty).await.assert_value();
    assert_eq!(receipt.at_cursor, cursor_for(0));
    assert_eq!(receipt.through_cursor, Some(cursor_for(0)));
    assert!(drain(&mut logs).await.is_empty());
    active_worker(&fixture).await;
    let discovery = target_discovery(fixture.address).await;
    assert_eq!(
        discovery.extensions.log_selection.assert_value().kind,
        LOG_SELECTION_KIND
    );
    assert!(discovery.extensions.deferred_provider_access.is_none());

    for tail in [None, Some(1), Some(10_000)] {
        let mut params = RunLogsParams::new(run_id());
        params.no_follow = true;
        params.tail = tail;
        params.execution = Some(reference().public_execution().assert_value());
        let (receipt, mut logs) = subscriptions.run_logs(params).await.assert_value();
        assert_eq!(receipt.through_cursor, Some(cursor_for(2)));
        assert_eq!(
            receipt.at_cursor,
            cursor_for(if tail.is_some() { 2 } else { 0 })
        );
        assert!(drain(&mut logs).await.is_empty());
    }
    // Existing run-wide output does not turn an empty execution match into a record.
    append(&fixture, vec![log(None, "system output")]).await;
    let mut params = RunLogsParams::new(run_id());
    params.no_follow = true;
    params.tail = Some(1);
    params.execution = Some(reference().public_execution().assert_value());
    let (receipt, mut logs) = subscriptions.run_logs(params).await.assert_value();
    assert_eq!(receipt.at_cursor, cursor_for(3));
    assert_eq!(receipt.through_cursor, Some(cursor_for(3)));
    assert!(drain(&mut logs).await.is_empty());
}

#[tokio::test]
async fn registered_discovery_keeps_deferred_access_and_log_selection() {
    let factory = Arc::new(HistoryFactory::default());
    let target = Arc::new(NativeV2TargetAuthority::new(factory.clone()));
    let listener = TcpListener::bind("127.0.0.1:0").await.assert_value();
    let address = listener.local_addr().assert_value();
    let server = Arc::new(
        NativeV2TargetServer::new_registered(
            target,
            identity(),
            format!("ws://{address}{OECP_PATH}"),
            None,
        )
        .assert_value(),
    );
    let task = tokio::spawn(server.serve(listener));
    let discovery = target_discovery(address).await;
    task.abort();
    assert_eq!(
        discovery
            .extensions
            .deferred_provider_access
            .assert_value()
            .kind,
        openengine_cluster_protocol::DEFERRED_PROVIDER_ACCESS_KIND
    );
    assert_eq!(
        discovery.extensions.log_selection.assert_value().kind,
        LOG_SELECTION_KIND
    );
    assert_eq!(factory.creates.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn filtered_tail_pages_snapshot_boundary_and_reconnects_are_exact() {
    let fixture = HistoryServer::new().await;
    fixture.create_run().await;
    active_worker(&fixture).await;
    let count = MAX_REPLAY_EVENTS * 2 + 7;
    let mut events = Vec::new();
    for i in 0..count {
        events.push(log(Some(reference().execution), format!("worker-{i}")));
        events.push(log(None, format!("system-{i}")));
    }
    events.push(RunEvent::RunTokenUsageObserved { usage: None });
    append(&fixture, events).await;
    let transport = connect_transport(
        &format!("ws://{}{OECP_PATH}", fixture.address),
        Some(&fixture.token),
    )
    .await;
    let subscriptions = RunSubscriptionClient::new(&transport);
    let mut params = RunLogsParams::new(run_id());
    params.no_follow = true;
    // Select enough matching records to replay across multiple ledger pages.
    params.tail = Some((MAX_REPLAY_EVENTS + 3) as u32);
    params.execution = Some(reference().public_execution().assert_value());
    let (receipt, mut logs) = subscriptions.run_logs(params.clone()).await.assert_value();
    assert_eq!(
        receipt.through_cursor,
        Some(cursor_for(3 + 2 * count as u64))
    );
    assert_eq!(
        receipt.at_cursor,
        cursor_for(2 + 2 * (count - MAX_REPLAY_EVENTS - 3) as u64)
    );
    // The captured inclusive boundary is a non-log event on a still-active task.
    append(
        &fixture,
        vec![log(Some(reference().execution), "after-boundary")],
    )
    .await;
    let records = drain(&mut logs).await;
    assert_eq!(records.len(), MAX_REPLAY_EVENTS + 3);
    for (offset, event) in records.iter().enumerate() {
        let i = count - records.len() + offset;
        assert_eq!(event.record.message.as_str(), format!("worker-{i}"));
        assert_eq!(event.cursor, cursor_for(3 + 2 * i as u64));
        assert_eq!(event.run_id, run_id());
        assert!(
            serde_json::to_value(event)
                .assert_value()
                .get("partId")
                .is_none()
        );
        assert_eq!(event.execution, params.execution);
        assert_eq!(event.timestamp.get(), 1_700_000_000_123);
        assert_eq!(event.record.level, LogLevel::Info);
    }
    // A fresh connection resumes either before any record or after a consumed prefix.
    let reconnected = connect_transport(
        &format!("ws://{}{OECP_PATH}", fixture.address),
        Some(&fixture.token),
    )
    .await;
    let reconnect = RunSubscriptionClient::new(&reconnected);
    for consumed in [0, 1, records.len()] {
        params.tail = None;
        params.from_cursor = Some(if consumed == 0 {
            receipt.at_cursor.clone()
        } else {
            records[consumed - 1].cursor.clone()
        });
        params.through_cursor = receipt.through_cursor.clone();
        let (resumed, mut logs) = reconnect.run_logs(params.clone()).await.assert_value();
        assert_eq!(resumed.at_cursor, params.from_cursor.clone().assert_value());
        assert_eq!(resumed.through_cursor, receipt.through_cursor);
        let replay = drain(&mut logs).await;
        assert_eq!(
            replay.iter().map(|e| &e.cursor).collect::<Vec<_>>(),
            records[consumed..]
                .iter()
                .map(|e| &e.cursor)
                .collect::<Vec<_>>()
        );
    }
    // Apply the exclusive lower bound before the tail count, even across pages.
    params.through_cursor = None;
    params.tail = Some(20);
    params.from_cursor = Some(records[records.len() - 2].cursor.clone());
    let (_, mut logs) = subscriptions.run_logs(params).await.assert_value();
    let messages = drain(&mut logs).await;
    assert_eq!(
        messages
            .iter()
            .map(|e| e.record.message.as_str())
            .collect::<Vec<_>>(),
        vec![format!("worker-{}", count - 1), "after-boundary".to_owned()]
    );
}

#[tokio::test]
async fn tail_and_plain_replay_follow_without_gaps_or_duplicates() {
    let fixture = HistoryServer::new().await;
    fixture.create_run().await;
    active_worker(&fixture).await;
    append(&fixture, vec![log(None, "a"), log(None, "b")]).await;
    let transport = connect_transport(
        &format!("ws://{}{OECP_PATH}", fixture.address),
        Some(&fixture.token),
    )
    .await;
    let subscriptions = RunSubscriptionClient::new(&transport);
    let mut params = RunLogsParams::new(run_id());
    params.tail = Some(1);
    let (receipt, mut tail) = subscriptions.run_logs(params).await.assert_value();
    assert_eq!(receipt.at_cursor, cursor_for(3));
    assert!(receipt.through_cursor.is_none());
    let (plain_receipt, mut plain) = subscriptions
        .run_logs(RunLogsParams::new(run_id()))
        .await
        .assert_value();
    assert_eq!(plain_receipt.at_cursor, cursor_for(0));
    assert!(plain_receipt.through_cursor.is_none());
    append(&fixture, vec![log(None, "c")]).await;
    for (stream, expected) in [
        (&mut tail, vec!["b", "c"]),
        (&mut plain, vec!["a", "b", "c"]),
    ] {
        for message in expected {
            let RunSubscriptionEvent::Event(record) = next(stream).await else {
                panic!("logs must continue following the active task");
            };
            assert_eq!(record.record.message.as_str(), message);
        }
    }
    append(&fixture, vec![log(None, "d\n\u{1b}[31m")]).await;
    for stream in [&mut tail, &mut plain] {
        let RunSubscriptionEvent::Event(record) = next(stream).await else {
            panic!("expected live log");
        };
        assert_eq!(record.record.message.as_str(), "d\\n\\u{1b}[31m");
        assert_eq!(record.cursor, cursor_for(6));
    }
}

#[tokio::test]
async fn invalid_counts_and_cursor_ranges_are_refused() {
    let fixture = HistoryServer::new().await;
    fixture.create_run().await;
    active_worker(&fixture).await;
    let transport = connect_transport(
        &format!("ws://{}{OECP_PATH}", fixture.address),
        Some(&fixture.token),
    )
    .await;
    let subscriptions = RunSubscriptionClient::new(&transport);
    for tail in [0, 10_001, u32::MAX] {
        let mut params = RunLogsParams::new(run_id());
        params.tail = Some(tail);
        assert!(matches!(
            subscriptions.run_logs(params).await,
            Err(ClientError::Rpc(_))
        ));
    }
    for (from, through, no_follow) in [
        ("v2:2", "v2:1", true),
        ("v2:0", "v2:999", true),
        ("v2:999", "v2:2", true),
        ("v2:01", "v2:2", true),
        ("v2:0", "v2:02", true),
        ("bad", "v2:2", true),
        ("v2:0", "bad", true),
        ("v2:0", "v2:2", false),
        ("v2:18446744073709551616", "v2:2", true),
    ] {
        let mut params = RunLogsParams::new(run_id());
        params.no_follow = no_follow;
        params.from_cursor = Some(Cursor::new(from));
        params.through_cursor = Some(Cursor::new(through));
        assert!(
            matches!(
                subscriptions.run_logs(params).await,
                Err(ClientError::Rpc(_))
            ),
            "accepted invalid range {from}..{through}, noFollow={no_follow}"
        );
    }
}

struct LinkedTasks;

#[async_trait]
impl CapsuleAllocator for LinkedTasks {
    async fn claim_controller(
        &self,
        run: &RunId,
    ) -> Result<Arc<dyn ExclusiveControllerClaim>, ControllerClaimUnavailable> {
        NoAllocation.claim_controller(run).await
    }

    async fn allocate(
        &self,
        request: crate::native_v2_platform::CapsuleAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, CapsuleAllocationUnavailable> {
        NoAllocation.allocate(request).await
    }

    async fn destroy_or_confirm_absent(
        &self,
        run: &RunId,
        exit: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        NoAllocation.destroy_or_confirm_absent(run, exit).await
    }

    async fn workspace_recovery(
        &self,
        run: &RunId,
    ) -> openengine_cluster_protocol::WorkspaceRecovery {
        openengine_cluster_protocol::WorkspaceRecovery {
            successor_run_id: (run == &run_id()).then(other_run_id),
            resumed_from: (run == &other_run_id()).then(run_id),
            ..Default::default()
        }
    }
}

#[tokio::test]
async fn private_selection_stays_on_the_exact_task_and_rejects_foreign_positions() {
    use openengine_cluster_protocol::{RunVector, RunVectorContent};
    use crate::native_v2_observability::{NativeV2Observability, lineage::run_position};

    let allocator = Arc::new(LinkedTasks);
    let fixture = HistoryServer::with_factory(Arc::new(HistoryFactory {
        allocator: Some(allocator.clone()),
        ..Default::default()
    }))
    .await;
    fixture.create_run().await;
    append(&fixture, vec![RunEvent::RunStarted, log(None, "root")]).await;
    let mut admitted = fixture
        .factory
        .ledger
        .get(&run_id())
        .await
        .assert_value()
        .assert_value()
        .admitted;
    admitted.public_run_id = Some(run_id());
    fixture
        .factory
        .ledger
        .create_or_get(CreateRun {
            run_id: other_run_id(),
            submission_key: IdempotencyKey::new("child").assert_value(),
            submission_digest: Sha256Digest::new("b".repeat(64)).assert_value(),
            admitted,
        })
        .await
        .assert_value();
    fixture
        .factory
        .ledger
        .append(
            &other_run_id(),
            vec![
                RunEvent::Vector {
                    vector: RunVector {
                        id: openengine_cluster_protocol::VectorId::new("continuation")
                            .assert_value(),
                        run_id: other_run_id(),
                        created_at: UnixTimestampMillis::MIN,
                        content: RunVectorContent::Continuation {
                            resumed_from: run_id(),
                            checkpoint_id: None,
                            history_through: Some(Cursor::new(format!(
                                "{}@v2:2",
                                run_id().as_str()
                            ))),
                        },
                    },
                },
                RunEvent::RunStarted,
                log(None, "child"),
            ],
        )
        .await
        .assert_value();
    // The fixture really has traversable lineage on the public observability route.
    let public = NativeV2Observability::new(fixture.factory.ledger.clone())
        .with_workspace_recovery(allocator);
    let mut params = RunLogsParams::new(run_id());
    params.no_follow = true;
    params.tail = Some(1);
    let (_, mut public_logs) = public.logs(params.clone()).await.assert_value();
    assert_eq!(
        public_logs
            .recv()
            .await
            .assert_value()
            .assert_value()
            .record
            .message
            .as_str(),
        "child"
    );

    let endpoint = format!("ws://{}{OECP_PATH}", fixture.address);
    let mut unauthorized = endpoint.clone().into_client_request().assert_value();
    unauthorized.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {}", "b".repeat(64))).assert_value(),
    );
    assert!(
        tokio_tungstenite::connect_async(unauthorized)
            .await
            .is_err()
    );
    let transport = connect_transport(&endpoint, Some(&fixture.token)).await;
    let subscriptions = RunSubscriptionClient::new(&transport);
    let (receipt, mut private_logs) = subscriptions.run_logs(params.clone()).await.assert_value();
    assert_eq!(receipt.through_cursor, Some(cursor_for(2)));
    let records = drain(&mut private_logs).await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].record.message.as_str(), "root");
    for foreign in [
        Cursor::new(format!("{}@v2:1", other_run_id().as_str())),
        run_position(&run_id(), &other_run_id(), &cursor_for(1)),
    ] {
        for upper in [false, true] {
            let mut invalid = params.clone();
            if upper {
                invalid.through_cursor = Some(foreign.clone());
            } else {
                invalid.from_cursor = Some(foreign.clone());
            }
            assert!(matches!(
                subscriptions.run_logs(invalid).await,
                Err(ClientError::Rpc(_))
            ));
        }
    }
    // Qualified cursors for this task normalize to the single-ledger wire position.
    params.tail = None;
    params.from_cursor = Some(Cursor::new(format!("{}@v2:1", run_id().as_str())));
    params.through_cursor = Some(Cursor::new(format!("{}@v2:2", run_id().as_str())));
    let (receipt, mut logs) = subscriptions.run_logs(params).await.assert_value();
    assert_eq!(receipt.at_cursor, cursor_for(1));
    assert_eq!(receipt.through_cursor, Some(cursor_for(2)));
    assert_eq!(drain(&mut logs).await.len(), 1);
}
