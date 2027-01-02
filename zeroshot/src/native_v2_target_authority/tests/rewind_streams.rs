//! Exercise rewind reset through the public WebSocket transport and Rust client.
use super::*;
use crate::native_v2_candidate::test_support::{full_graph, success_node_named};
use crate::native_v2_contract::NodeCompletion;
use crate::native_v2_runner::test_support::{node_started, request as node_request};
use crate::v2_run_ledger::{SafeLogLine, SafeLogStream};
use openengine_cluster_client::{RunSubscriptionClient, RunSubscriptionEvent};
use openengine_cluster_protocol::{
    Cursor, RunLogsParams, RunStatus, RunWatchParams, SubscriptionCloseReason, TerminalResult,
    VectorId, WorkerOutcome,
};
use std::time::Duration;

fn log(message: &str) -> RunEvent {
    RunEvent::SafeLog {
        execution: Some(ExecutionId::new(1).assert_value()),
        diagnostic: None,
        timestamp: UnixTimestampMillis::MIN,
        stream: SafeLogStream::Output,
        line: SafeLogLine::new(message).assert_value(),
    }
}

fn started(run: &RunId) -> RunEvent {
    node_started(
        &node_request(run.as_str(), "worker", (1, 1))
            .invocation
            .reference,
        Value::Null,
    )
}

fn completed(run: &RunId) -> RunEvent {
    RunEvent::NodeCompleted {
        completion: NodeCompletion {
            reference: node_request(run.as_str(), "worker", (1, 1))
                .invocation
                .reference,
            outcome: WorkerOutcome::Verified {
                output: Value::Null,
                artifacts: Vec::new(),
            },
        },
    }
}

#[tokio::test]
async fn surviving_delivered_positions_continue_across_rewinds() {
    // Exercise both public readers, including notifications already buffered by their first read.
    for suffix in ["unobserved", "buffered", "none"] {
        let ledger = Arc::new(FakeRunLedger::new());
        let allocator = Arc::new(RequestAllocator::default());
        let root = run_id();
        let child = other_run_id();
        let mut submission = request().submission;
        submission.graph = full_graph(vec![success_node_named("worker")]);
        submission.initial_input = Value::Null;
        let admitted = NativeV2Admission
            .admit_with_policy(submission, DeliveryPolicy::Optional)
            .await
            .assert_value();
        for id in [&root, &child] {
            let mut admitted = admitted.clone();
            admitted.public_run_id = Some(root.clone());
            ledger
                .create_or_get(CreateRun {
                    run_id: id.clone(),
                    submission_key: IdempotencyKey::new(id.as_str()).assert_value(),
                    submission_digest: Sha256Digest::new("c".repeat(64)).assert_value(),
                    admitted,
                })
                .await
                .assert_value();
        }
        ledger
            .append(
                &root,
                vec![RunEvent::RunStarted, started(&root), log("kept")],
            )
            .await
            .assert_value();
        if suffix == "buffered" {
            ledger
                .append(&root, vec![log("discarded"), completed(&root)])
                .await
                .assert_value();
        }
        let service = crate::native_v2_observability::NativeV2Observability::new(ledger.clone())
            .with_workspace_recovery(allocator.clone());
        let (_, mut watch) = service
            .watch(RunWatchParams {
                run_id: root.clone(),
                part_id: None,
                from_cursor: None,
            })
            .await
            .assert_value();
        let (_, mut logs) = service
            .logs(RunLogsParams {
                no_follow: false,
                tail: None,
                through_cursor: None,
                run_id: root.clone(),
                part_id: None,
                from_cursor: None,
                execution: None,
            })
            .await
            .assert_value();
        // Deliver only the prefix. Both readers may have scanned farther than this.
        for _ in 0..2 {
            watch.recv().await.assert_value().assert_value();
        }
        let kept = logs.recv().await.assert_value().assert_value();
        assert_eq!(kept.record.message.as_str(), "kept");
        let (_, mut filtered) = service
            .logs(RunLogsParams {
                no_follow: false,
                tail: None,
                through_cursor: None,
                run_id: root.clone(),
                part_id: None,
                from_cursor: None,
                execution: kept.execution,
            })
            .await
            .assert_value();
        assert_eq!(
            filtered
                .recv()
                .await
                .assert_value()
                .assert_value()
                .record
                .message
                .as_str(),
            "kept"
        );
        if suffix == "unobserved" {
            ledger
                .append(&root, vec![log("discarded"), completed(&root)])
                .await
                .assert_value();
        }
        ledger
            .append(
                &child,
                vec![
                    RunEvent::Vector {
                        vector: RunVector {
                            id: VectorId::new("rewind").assert_value(),
                            run_id: child.clone(),
                            created_at: UnixTimestampMillis::MIN,
                            content: RunVectorContent::Continuation {
                                resumed_from: root.clone(),
                                checkpoint_id: None,
                                history_through: Some(Cursor::new(format!(
                                    "{}@v2:3",
                                    root.as_str()
                                ))),
                            },
                        },
                    },
                    RunEvent::RunStarted,
                    started(&child),
                    log("replayed"),
                    completed(&child),
                    RunEvent::Terminal {
                        result: TerminalResult::Succeeded {
                            output: Value::Null,
                        },
                    },
                ],
            )
            .await
            .assert_value();
        allocator
            .claims
            .lock()
            .assert_value()
            .insert(root.clone(), child.clone());
        let next = tokio::time::timeout(Duration::from_secs(5), logs.recv())
            .await
            .assert_value()
            .assert_value()
            .assert_value();
        assert_eq!(next.record.message.as_str(), "replayed", "{suffix}");
        assert_eq!(next.run_id, root);
        assert!(logs.recv().await.assert_value().is_none());
        // The old execution ends at the cut; equal private counters in the new execution
        // must not make an execution-filtered subscription follow the replacement.
        assert!(filtered.recv().await.assert_value().is_none());
        // read_available also validates its buffered notifications before publishing them.
        let mut watched = Vec::new();
        for _ in 0..4 {
            watched.extend(watch.read_available().await.assert_value());
        }
        assert_eq!(watched.len(), 4, "{suffix}: {watched:?}");
        assert!(
            watched
                .iter()
                .all(|event| event.run_id == root && event.part_id == child)
        );
        assert!(matches!(
            watched.last().assert_value().status,
            RunStatus::Finished { .. }
        ));
    }
}

#[tokio::test]
async fn rewind_resets_open_streams_and_only_retained_positions_reconnect() {
    let ledger = Arc::new(FakeRunLedger::new());
    let allocator = Arc::new(RequestAllocator::default());
    let root = run_id();
    let child = other_run_id();
    // Start the controller before seeding live observations, so startup recovery does not
    // interpret the intentionally nonterminal fixture as an interrupted execution.
    let (_, endpoint, server) = direct_test_server(Arc::new(RequestFactory {
        ledger: ledger.clone(),
        allocator: allocator.clone(),
    }))
    .await;
    let (socket, _) = tokio_tungstenite::connect_async(&endpoint)
        .await
        .expect("connect fixture WebSocket");
    let transport = WebSocketTransport::new(socket);
    let subscriptions = RunSubscriptionClient::new(&transport);
    let mut submission = request().submission;
    submission.graph = full_graph(vec![success_node_named("worker")]);
    submission.initial_input = Value::Null;
    let admitted = NativeV2Admission
        .admit_with_policy(submission, DeliveryPolicy::Optional)
        .await
        .expect("fixture must admit without a delivery node");
    for id in [&root, &child] {
        let mut admitted = admitted.clone();
        if id == &child {
            admitted.public_run_id = Some(root.clone());
        }
        ledger
            .create_or_get(CreateRun {
                run_id: id.clone(),
                submission_key: IdempotencyKey::new(id.as_str()).assert_value(),
                submission_digest: Sha256Digest::new("c".repeat(64)).assert_value(),
                admitted,
            })
            .await
            .assert_value();
    }
    // Keep the old source nonterminal so both transport pumps are still following it.
    ledger
        .append(
            &root,
            vec![
                RunEvent::RunStarted,
                started(&root),
                log("kept"),
                log("discarded"),
                completed(&root),
            ],
        )
        .await
        .assert_value();
    let (_, mut watch) = subscriptions
        .run_watch(RunWatchParams {
            run_id: root.clone(),
            part_id: None,
            from_cursor: None,
        })
        .await
        .expect("open run watch");
    let (_, mut logs) = subscriptions
        .run_logs(RunLogsParams {
            no_follow: false,
            tail: None,
            through_cursor: None,
            run_id: root.clone(),
            part_id: None,
            from_cursor: None,
            execution: None,
        })
        .await
        .assert_value();
    let deadline = Duration::from_secs(5);
    let mut discarded_watch = None;
    // RunStarted, NodeStarted, NodeCompleted: the final observed state is in the removed suffix.
    for _ in 0..3 {
        let item = tokio::time::timeout(deadline, watch.next())
            .await
            .assert_value()
            .assert_value()
            .assert_value();
        let RunSubscriptionEvent::Event(event) = item else {
            panic!("watch closed early")
        };
        assert_eq!(event.run_id, root);
        discarded_watch = Some(event.cursor);
    }
    let mut positions = Vec::new();
    let mut execution = None;
    for expected in ["kept", "discarded"] {
        let item = tokio::time::timeout(deadline, logs.next())
            .await
            .assert_value()
            .assert_value()
            .assert_value();
        let RunSubscriptionEvent::Event(event) = item else {
            panic!("logs closed early")
        };
        assert_eq!(event.run_id, root);
        assert_eq!(event.record.message.as_str(), expected);
        execution = event.execution;
        positions.push(event.cursor);
    }
    let (_, mut filtered) = subscriptions
        .run_logs(RunLogsParams {
            no_follow: false,
            tail: None,
            through_cursor: None,
            run_id: root.clone(),
            part_id: None,
            from_cursor: None,
            execution: Some(execution.expect("logs identify the running execution")),
        })
        .await
        .expect("open execution-filtered logs");
    for expected in ["kept", "discarded"] {
        let item = tokio::time::timeout(deadline, filtered.next())
            .await
            .assert_value()
            .assert_value()
            .assert_value();
        assert!(matches!(item, RunSubscriptionEvent::Event(event)
            if event.record.message.as_str() == expected));
    }
    let continuation = RunEvent::Vector {
        vector: RunVector {
            id: VectorId::new("rewind").assert_value(),
            run_id: child.clone(),
            created_at: UnixTimestampMillis::MIN,
            content: RunVectorContent::Continuation {
                resumed_from: root.clone(),
                checkpoint_id: None,
                history_through: Some(Cursor::new(format!("{}@v2:3", root.as_str()))),
            },
        },
    };
    ledger
        .append(
            &child,
            vec![
                continuation,
                RunEvent::RunStarted,
                started(&child),
                log("replayed"),
                completed(&child),
                RunEvent::Terminal {
                    result: TerminalResult::Succeeded {
                        output: Value::Null,
                    },
                },
            ],
        )
        .await
        .assert_value();
    allocator
        .claims
        .lock()
        .assert_value()
        .insert(root.clone(), child);
    // The Rust client receives a typed close, not an unavailable-source or transport error.
    loop {
        let item = tokio::time::timeout(deadline, watch.next())
            .await
            .assert_value()
            .assert_value()
            .assert_value();
        match item {
            RunSubscriptionEvent::Event(event) => {
                assert!(!matches!(event.status, RunStatus::Finished { .. }));
            }
            RunSubscriptionEvent::Closed { reason, .. } => {
                assert_eq!(reason, SubscriptionCloseReason::HistoryReset);
                break;
            }
        }
    }
    let close = tokio::time::timeout(deadline, logs.next())
        .await
        .assert_value()
        .assert_value()
        .assert_value();
    assert!(matches!(
        close,
        RunSubscriptionEvent::Closed {
            reason: SubscriptionCloseReason::HistoryReset,
            ..
        }
    ));
    assert!(logs.next().await.is_none());
    let close = tokio::time::timeout(deadline, filtered.next())
        .await
        .assert_value()
        .assert_value()
        .assert_value();
    assert!(matches!(
        close,
        RunSubscriptionEvent::Closed {
            reason: SubscriptionCloseReason::HistoryReset,
            ..
        }
    ));
    let (retained, discarded): (Cursor, Cursor) = (positions.remove(0), positions.remove(0));
    let (_, mut replay) = subscriptions
        .run_logs(RunLogsParams {
            no_follow: false,
            tail: None,
            through_cursor: None,
            run_id: root.clone(),
            part_id: None,
            from_cursor: Some(retained),
            execution: None,
        })
        .await
        .assert_value();
    let item = tokio::time::timeout(deadline, replay.next())
        .await
        .assert_value()
        .assert_value()
        .assert_value();
    assert!(matches!(item, RunSubscriptionEvent::Event(event)
        if event.run_id == root && event.record.message.as_str() == "replayed"));
    assert!(
        subscriptions
            .run_watch(RunWatchParams {
                run_id: root.clone(),
                part_id: None,
                from_cursor: discarded_watch,
            })
            .await
            .is_err()
    );
    assert!(
        subscriptions
            .run_logs(RunLogsParams {
                no_follow: false,
                tail: None,
                through_cursor: None,
                run_id: root,
                part_id: None,
                from_cursor: Some(discarded),
                execution: None,
            })
            .await
            .is_err()
    );
    server.abort();
}

#[tokio::test]
async fn direct_logs_select_snapshot_tail_and_follow_on_the_public_transport() {
    let ledger = Arc::new(FakeRunLedger::new());
    let allocator = Arc::new(RequestAllocator::default());
    let root = run_id();
    let (address, endpoint, server) = direct_test_server(Arc::new(RequestFactory {
        ledger: ledger.clone(),
        allocator,
    }))
    .await;
    assert_eq!(
        target_discovery(address)
            .await
            .extensions
            .log_selection
            .assert_value()
            .kind,
        openengine_cluster_protocol::LOG_SELECTION_KIND
    );
    let transport = connect_transport(&endpoint, None).await;
    let subscriptions = RunSubscriptionClient::new(&transport);
    let mut submission = request().submission;
    submission.graph = full_graph(vec![success_node_named("worker")]);
    submission.initial_input = Value::Null;
    let admitted = NativeV2Admission
        .admit_with_policy(submission, DeliveryPolicy::Optional)
        .await
        .assert_value();
    ledger
        .create_or_get(CreateRun {
            run_id: root.clone(),
            submission_key: IdempotencyKey::new(root.as_str()).assert_value(),
            submission_digest: Sha256Digest::new("c".repeat(64)).assert_value(),
            admitted,
        })
        .await
        .assert_value();
    ledger
        .append(&root, vec![RunEvent::RunStarted, started(&root)])
        .await
        .assert_value();
    let count = crate::v2_run_ledger::MAX_REPLAY_EVENTS * 2 + 7;
    for start in (0..count).step_by(100) {
        ledger
            .append(
                &root,
                (start..(start + 100).min(count))
                    .map(|i| log(&format!("log-{i}")))
                    .collect(),
            )
            .await
            .assert_value();
    }
    ledger
        .append(&root, vec![RunEvent::RunTokenUsageObserved { usage: None }])
        .await
        .assert_value();
    let mut params = RunLogsParams::new(root.clone());
    params.no_follow = true;
    params.tail = Some(20);
    let (receipt, mut logs) = subscriptions.run_logs(params).await.assert_value();
    assert!(receipt.through_cursor.is_some());
    ledger
        .append(&root, vec![log("later")])
        .await
        .assert_value();
    for i in count - 20..count {
        let event = tokio::time::timeout(Duration::from_secs(3), logs.next())
            .await
            .assert_value()
            .assert_value()
            .assert_value();
        let RunSubscriptionEvent::Event(event) = event else {
            panic!("closed selected logs early");
        };
        assert_eq!(event.record.message.as_str(), format!("log-{i}"));
    }
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(3), logs.next())
            .await
            .assert_value()
            .assert_value(),
        Ok(RunSubscriptionEvent::Closed {
            reason: SubscriptionCloseReason::Done,
            ..
        })
    ));
    let mut params = RunLogsParams::new(root.clone());
    params.tail = Some(1);
    let (_, mut logs) = subscriptions.run_logs(params).await.assert_value();
    let RunSubscriptionEvent::Event(event) = logs.next().await.assert_value().assert_value() else {
        panic!("missing tail");
    };
    assert_eq!(event.record.message.as_str(), "later");
    ledger.append(&root, vec![log("live")]).await.assert_value();
    let RunSubscriptionEvent::Event(event) =
        tokio::time::timeout(Duration::from_secs(3), logs.next())
            .await
            .assert_value()
            .assert_value()
            .assert_value()
    else {
        panic!("missing live output");
    };
    assert_eq!(event.record.message.as_str(), "live");
    server.abort();
}

async fn add_handoff_part(factory: &RequestFactory, parts: &[&RunId], index: usize, label: &str) {
    let root = parts[0];
    let part = parts[index];
    let previous = parts[..index].last().copied();
    let finished = index + 1 == parts.len();
    let mut submission = request().submission;
    submission.graph = full_graph(vec![success_node_named("worker")]);
    submission.initial_input = Value::Null;
    let mut admitted = NativeV2Admission
        .admit_with_policy(submission, DeliveryPolicy::Optional)
        .await
        .assert_value();
    admitted.public_run_id = Some(root.clone());
    factory
        .ledger
        .create_or_get(CreateRun {
            run_id: part.clone(),
            submission_key: IdempotencyKey::new(part.as_str()).assert_value(),
            submission_digest: Sha256Digest::new("f".repeat(64)).assert_value(),
            admitted,
        })
        .await
        .assert_value();
    let mut events = Vec::new();
    if let Some(previous) = previous {
        events.push(
            crate::v2_run_ledger::vector_event(
                part,
                RunVectorContent::Continuation {
                    resumed_from: previous.clone(),
                    checkpoint_id: None,
                    history_through: None,
                },
            )
            .assert_value(),
        );
    }
    events.extend([
        RunEvent::RunStarted,
        started(part),
        log(label),
        completed(part),
    ]);
    events.push(if finished {
        RunEvent::Terminal {
            result: TerminalResult::Succeeded {
                output: Value::Null,
            },
        }
    } else {
        RunEvent::Suspended {
            suspension: RunSuspension::Handoff {
                node: NodeName::new("worker").assert_value(),
                created_at: UnixTimestampMillis::MIN,
                child_run_id: RunId::new(uuid::Uuid::now_v7().to_string()),
                handoff_children: vec![],
            },
        }
    });
    factory.ledger.append(part, events).await.assert_value();
    if let Some(previous) = previous {
        factory
            .allocator
            .claims
            .lock()
            .assert_value()
            .insert(previous.clone(), part.clone());
    }
}

#[tokio::test]
async fn registered_handoff_streams_and_dispatch_pages_share_one_cursor_after_two_wakes() {
    use crate::native_v2_cli::{CliSubscription, CliSubscriptionItem};
    use crate::native_v2_observability::{history, run_position};
    use crate::native_v2_target::TargetEndpoint;
    use crate::v2_run_ledger::cursor_for;
    let factory = Arc::new(RequestFactory {
        ledger: Arc::new(FakeRunLedger::new()),
        allocator: Arc::new(RequestAllocator::default()),
    });
    let target = Arc::new(NativeV2TargetAuthority::new(factory.clone()));
    let controller = target.controller().await.assert_value();
    let listener = TcpListener::bind("127.0.0.1:0").await.assert_value();
    let address = listener.local_addr().assert_value();
    let server = NativeV2TargetServer::new_registered(
        target,
        identity(),
        format!("ws://{address}{OECP_PATH}"),
        None,
    )
    .assert_value();
    let task = tokio::spawn(Arc::new(server).serve(listener));
    let endpoint = TargetEndpoint::reverse(&format!("http://{address}"), "relay").assert_value();
    let client = endpoint.client();
    let root = run_id();
    let second = other_run_id();
    let third = RunId::new(uuid::Uuid::now_v7().to_string());
    let position = |at| run_position(&root, &root, &cursor_for(at));
    let parts = [&root, &second, &third];
    add_handoff_part(&factory, &parts, 0, "initial").await;
    let mut watch = client
        .watch(RunWatchParams {
            run_id: root.clone(),
            part_id: None,
            from_cursor: Some(position(5)),
        })
        .await
        .assert_value();
    add_handoff_part(&factory, &parts, 1, "second").await;
    let parked = client
        .status(RunStatusParams::new(root.clone()))
        .await
        .assert_value();
    assert_eq!(parked.at_cursor, position(11));
    let assignment =
        crate::native_v2_target_authority::registered::Assignment::load(&controller, &root)
            .await
            .assert_value();
    let mut guard = parked.at_cursor;
    assignment.local(&mut guard).assert_value();
    assert_eq!(guard, run_position(&root, &second, &cursor_for(6)));
    assert!(assignment.local(&mut guard).is_err());
    add_handoff_part(&factory, &parts, 2, "third").await;
    let status = client
        .status(RunStatusParams::new(root.clone()))
        .await
        .assert_value();
    assert_eq!(status.at_cursor, position(17));
    let receipt = client
        .force(openengine_cluster_protocol::RunForceParams::new(
            root.clone(),
        ))
        .await
        .assert_value();
    assert_eq!(receipt.at_cursor, status.at_cursor);
    let mut last = None;
    while let Some(CliSubscriptionItem::Event(event)) =
        tokio::time::timeout(Duration::from_secs(3), watch.next())
            .await
            .assert_value()
            .assert_value()
    {
        last = Some(event.cursor);
    }
    assert_eq!(last, Some(status.at_cursor));
    let mut logs = client
        .logs(RunLogsParams {
            from_cursor: Some(position(9)),
            ..RunLogsParams::new(root.clone())
        })
        .await
        .assert_value();
    let Some(CliSubscriptionItem::Event(event)) = logs.next().await.assert_value() else {
        panic!("missing log after reconnect")
    };
    assert_eq!(event.record.message.as_str(), "third");
    assert_eq!(event.cursor, position(15));
    let definition = endpoint.history_definition(&root).await.assert_value();
    assert_eq!(definition["cursor"], "v2:17");
    assert_eq!(definition["runId"], json!(root));
    let mut after = cursor_for(0);
    for expected in [5, 11, 17] {
        let page: history::HistoryPage = serde_json::from_value(
            endpoint
                .history_page(&root, Some(after.clone()))
                .await
                .assert_value(),
        )
        .assert_value();
        history::validate_history_page(&page, &after).assert_value();
        assert_eq!(page.next_cursor, cursor_for(expected));
        assert_eq!(page.head_cursor, cursor_for(17));
        assert_eq!(
            page.events
                .iter()
                .filter(|r| r["event"]["kind"] == "node_started")
                .count(),
            1
        );
        after = page.next_cursor;
    }
    task.abort();
}
