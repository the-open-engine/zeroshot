use super::*;
use crate::v2_run_ledger::sqlite::SqliteRunLedger;
use crate::v2_run_ledger::{MAX_REPLAY_BYTES, MAX_REPLAY_EVENTS, cursor_for};
use openengine_cluster_protocol::UnixTimestampMillis;

async fn seed_replay(ledger: &dyn RunLedger, log_count: usize, message_bytes: usize) -> RunId {
    let run_id = RunId::new("bounded-replay");
    ledger
        .create_or_get(CreateRun {
            run_id: run_id.clone(),
            submission_key: IdempotencyKey::new("bounded-replay").assert_value(),
            submission_digest: Sha256Digest::new("a".repeat(64)).assert_value(),
            admitted: admitted_run(),
        })
        .await
        .assert_value();
    let worker = reference(&run_id, "worker", 1);
    ledger
        .append(&run_id, vec![RunEvent::RunStarted, started(&worker)])
        .await
        .assert_value();
    for start in (0..log_count).step_by(128) {
        let events = (start..(start + 128).min(log_count))
            .map(|index| RunEvent::SafeLog {
                diagnostic: None,
                execution: Some(worker.execution),
                timestamp: UnixTimestampMillis::new(1_700_000_000_000).assert_value(),
                stream: SafeLogStream::Output,
                line: SafeLogLine::new(format!("{index:08} {}", "x".repeat(message_bytes - 9)))
                    .assert_value(),
            })
            .collect();
        ledger.append(&run_id, events).await.assert_value();
    }
    finish_worker_run(ledger, &worker).await;
    run_id
}

#[tokio::test]
async fn sqlite_replay_pages_bound_bytes_and_events_without_skipping_the_terminal_tail() {
    for message_bytes in [64, 16 * 1024] {
        let ledger = SqliteRunLedger::open_in_memory().assert_value();
        let log_count = MAX_REPLAY_EVENTS * 3 + 7;
        let run_id = seed_replay(&ledger, log_count, message_bytes).await;
        let mut cursor = cursor_for(0);
        let mut count = 0;
        let mut pages = 0;
        loop {
            let tail = ledger
                .snapshot_and_tail(&run_id, Some(&cursor))
                .await
                .assert_value();
            assert!(tail.events.len() <= MAX_REPLAY_EVENTS);
            let bytes: usize = tail
                .events
                .iter()
                .map(|stored| serde_json::to_vec(&stored.event).assert_value().len())
                .sum();
            assert!(bytes <= MAX_REPLAY_BYTES);
            assert!(!tail.events.is_empty());
            for event in &tail.events {
                count += 1;
                assert_eq!(event.cursor, cursor_for(count));
            }
            cursor = tail.events.last().assert_value().cursor.clone();
            pages += 1;
            if cursor == tail.snapshot.cursor {
                break;
            }
        }
        assert_eq!(count as usize, log_count + 4);
        assert!(pages > 3);
    }
}

async fn assert_resumed_streams(ledger: Arc<dyn RunLedger>, run_id: RunId, log_count: usize) {
    let service = NativeV2Observability::new(ledger);
    let skipped = log_count / 3;
    let after = cursor_for(skipped as u64 + 2);
    let (_, mut logs) = service
        .logs(RunLogsParams {
            no_follow: false,
            tail: None,
            through_cursor: None,
            part_id: None,
            run_id: run_id.clone(),
            from_cursor: Some(after.clone()),
            execution: None,
        })
        .await
        .assert_value();
    let mut index = skipped;
    while let Some(event) = logs.recv().await.assert_value() {
        assert_eq!(event.cursor, cursor_for(index as u64 + 3));
        assert!(
            event
                .record
                .message
                .as_str()
                .starts_with(&format!("{index:08} "))
        );
        assert!(logs.pending.len() <= MAX_REPLAY_EVENTS);
        index += 1;
    }
    assert_eq!(index, log_count);
    let (_, mut watch) = service
        .watch(RunWatchParams {
            part_id: None,
            run_id,
            from_cursor: Some(after),
        })
        .await
        .assert_value();
    let completed = watch.recv().await.assert_value().assert_value();
    assert_eq!(completed.cursor, cursor_for(log_count as u64 + 3));
    let terminal = watch.recv().await.assert_value().assert_value();
    assert_eq!(terminal.cursor, cursor_for(log_count as u64 + 4));
    assert!(matches!(terminal.status, RunStatus::Finished { .. }));
    assert!(watch.recv().await.assert_value().is_none());
}

#[tokio::test]
async fn resumed_terminal_streams_deliver_all_pages_before_done() {
    let ledger = Arc::new(SqliteRunLedger::open_in_memory().assert_value());
    let log_count = MAX_REPLAY_EVENTS * 3 + 7;
    let run_id = seed_replay(ledger.as_ref(), log_count, 16 * 1024).await;
    assert_resumed_streams(ledger, run_id, log_count).await;
}

#[tokio::test]
#[ignore = "one GiB SQLite replay and memory exercise"]
async fn large_sqlite_replay_stays_bounded() {
    let directory =
        openengine_cluster_testkit::TemporaryDirectory::new("large-replay").assert_value();
    let ledger = Arc::new(SqliteRunLedger::open(directory.path("ledger.sqlite")).assert_value());
    let log_count = std::env::var("ZEROSHOT_REPLAY_STRESS_LOGS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(65_536);
    let run_id = seed_replay(ledger.as_ref(), log_count, 16 * 1024).await;
    eprintln!(
        "Seeded {log_count} log records ({} MiB of text)",
        log_count / 64
    );
    assert_resumed_streams(ledger, run_id, log_count).await;
}

#[tokio::test]
async fn read_available_drains_the_buffered_page_before_loading_another() {
    let ledger = Arc::new(SqliteRunLedger::open_in_memory().assert_value());
    let run_id = seed_replay(ledger.as_ref(), MAX_REPLAY_EVENTS * 3, 64).await;
    let service = NativeV2Observability::new(ledger);
    let (_, mut logs) = service
        .logs(RunLogsParams {
            no_follow: false,
            tail: None,
            through_cursor: None,
            part_id: None,
            run_id,
            from_cursor: None,
            execution: None,
        })
        .await
        .assert_value();
    let loaded = logs.pending.len();
    assert!(loaded > 0 && loaded <= MAX_REPLAY_EVENTS);
    let cursor = logs.scanned_through.clone();
    let first = logs.read_available().await.assert_value();
    assert_eq!(first.len(), loaded);
    assert_eq!(logs.scanned_through, cursor);
    assert!(logs.pending.is_empty());
    let second = logs.read_available().await.assert_value();
    assert!(!second.is_empty() && second.len() <= MAX_REPLAY_EVENTS);
    assert_ne!(logs.scanned_through, cursor);
}

#[derive(Clone)]
struct ReplayHandoff {
    root: RunId,
    middle: Option<RunId>,
    child: RunId,
}

#[async_trait]
impl crate::native_v2_platform::CapsuleAllocator for ReplayHandoff {
    async fn claim_controller(
        &self,
        _: &RunId,
    ) -> Result<
        Arc<dyn crate::native_v2_platform::ExclusiveControllerClaim>,
        crate::native_v2_platform::ControllerClaimUnavailable,
    > {
        Err(crate::native_v2_platform::ControllerClaimUnavailable)
    }

    async fn allocate(
        &self,
        _: crate::native_v2_platform::CapsuleAllocationRequest<'_>,
    ) -> Result<
        crate::native_v2_platform::AllocatedCapsule,
        crate::native_v2_platform::CapsuleAllocationUnavailable,
    > {
        Err(crate::native_v2_platform::CapsuleAllocationUnavailable::Runtime)
    }

    async fn destroy_or_confirm_absent(
        &self,
        _: &RunId,
        _: crate::native_v2_supervisor::RunRuntimeExit,
    ) -> Result<
        crate::native_v2_platform::CapsuleDestroyed,
        crate::native_v2_platform::CapsuleCleanupUnavailable,
    > {
        Ok(crate::native_v2_platform::CapsuleDestroyed::confirmed())
    }

    async fn workspace_recovery(
        &self,
        id: &RunId,
    ) -> openengine_cluster_protocol::WorkspaceRecovery {
        let parts: Vec<_> = [Some(&self.root), self.middle.as_ref(), Some(&self.child)]
            .into_iter()
            .flatten()
            .collect();
        let Some(at) = parts.iter().position(|part| *part == id) else {
            return Default::default();
        };
        openengine_cluster_protocol::WorkspaceRecovery {
            resumed_from: at.checked_sub(1).map(|index| parts[index].clone()),
            successor_run_id: parts.get(at + 1).map(|id| (*id).clone()),
            ..Default::default()
        }
    }
}

fn replay_log(message: &str) -> RunEvent {
    RunEvent::SafeLog {
        execution: None,
        timestamp: UnixTimestampMillis::MIN,
        stream: SafeLogStream::Output,
        line: SafeLogLine::new(message).assert_value(),
        diagnostic: None,
    }
}

async fn surviving_replay(
    rewind: bool,
    kept: usize,
) -> (NativeV2Observability, ReplayHandoff, Cursor) {
    let (ledger, root) = ledger_run("replay-root").await;
    let child = RunId::new("replay-child");
    ledger
        .create_or_get(CreateRun {
            run_id: child.clone(),
            submission_key: IdempotencyKey::new("replay-child").assert_value(),
            submission_digest: Sha256Digest::new("b".repeat(64)).assert_value(),
            admitted: admitted_run(),
        })
        .await
        .assert_value();
    let terminal = || RunEvent::Terminal {
        result: TerminalResult::Succeeded {
            output: Value::Null,
        },
    };
    let mut events = vec![RunEvent::RunStarted];
    events.extend((0..kept).map(|_| replay_log("kept")));
    if rewind {
        events.push(replay_log("discarded"));
        events.push(terminal());
    } else {
        events.push(
            serde_json::from_value(serde_json::json!({
                "kind": "suspended", "suspension": {
                    "reason": "command", "node": "worker", "createdAt": 1000
                }
            }))
            .assert_value(),
        );
    }
    ledger.append(&root, events).await.assert_value();
    let through = cursor_for(if rewind { kept + 1 } else { kept + 2 } as u64);
    ledger
        .append(
            &child,
            vec![
                RunEvent::Vector {
                    vector: openengine_cluster_protocol::RunVector {
                        id: openengine_cluster_protocol::VectorId::new("handoff").assert_value(),
                        run_id: child.clone(),
                        created_at: UnixTimestampMillis::new(1000).assert_value(),
                        content: openengine_cluster_protocol::RunVectorContent::Continuation {
                            resumed_from: root.clone(),
                            checkpoint_id: None,
                            history_through: rewind.then(|| lineage::part_cursor(&root, &through)),
                        },
                    },
                },
                RunEvent::RunStarted,
                replay_log("replay"),
                terminal(),
            ],
        )
        .await
        .assert_value();
    let links = ReplayHandoff {
        root,
        middle: None,
        child,
    };
    let service =
        NativeV2Observability::new(ledger).with_workspace_recovery(Arc::new(links.clone()));
    (service, links, through)
}

async fn assert_surviving_logs(
    service: &NativeV2Observability,
    root: RunId,
    through: &Cursor,
    kept: usize,
) {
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
    let first = logs.read_available().await.assert_value();
    assert!(!first.is_empty());
    assert!(
        first
            .iter()
            .all(|event| event.record.message.as_str() == "kept")
    );
    let mut messages: Vec<_> = first
        .into_iter()
        .map(|event| event.record.message)
        .collect();
    loop {
        if logs.run_id == root {
            assert!(
                cursor_sequence(&logs.scanned_through).assert_value()
                    <= cursor_sequence(through).assert_value()
            );
        }
        let event = tokio::time::timeout(Duration::from_secs(2), logs.recv())
            .await
            .expect("logical logs must advance across a handoff")
            .assert_value();
        let Some(event) = event else { break };
        assert_eq!(event.run_id, root);
        messages.push(event.record.message);
    }
    assert_eq!(messages.len(), kept + 1);
    assert!(
        messages[..kept]
            .iter()
            .all(|message| message.as_str() == "kept")
    );
    assert_eq!(messages[kept].as_str(), "replay");
}

async fn assert_surviving_watch(
    service: &NativeV2Observability,
    links: &ReplayHandoff,
    through: &Cursor,
) {
    let (_, mut watch) = service
        .watch(RunWatchParams {
            run_id: links.root.clone(),
            part_id: None,
            from_cursor: None,
        })
        .await
        .assert_value();
    let first = watch.read_available().await.assert_value();
    assert!(!first.is_empty());
    assert!(
        first
            .iter()
            .all(|event| !matches!(event.status, RunStatus::Finished { .. }))
    );
    let mut suspended = first
        .iter()
        .any(|event| matches!(event.status, RunStatus::Suspended { .. }));
    let mut finished = Vec::new();
    loop {
        if watch.run_id == links.root {
            assert!(
                cursor_sequence(&watch.scanned_through).assert_value()
                    <= cursor_sequence(through).assert_value()
            );
        }
        let event = tokio::time::timeout(Duration::from_secs(2), watch.recv())
            .await
            .expect("logical watch must advance across a handoff")
            .assert_value();
        let Some(event) = event else { break };
        assert_eq!(event.run_id, links.root);
        suspended |= matches!(event.status, RunStatus::Suspended { .. });
        if matches!(event.status, RunStatus::Finished { .. }) {
            finished.push(event.part_id);
        }
    }
    assert_eq!(finished, vec![links.child.clone()]);
    assert!(
        !suspended,
        "a committed predecessor cannot suspend the current run watch"
    );
}

#[tokio::test]
async fn logical_subscriptions_replay_only_surviving_ranges_and_drain_suspended_predecessors() {
    for (rewind, kept) in [(true, 1), (true, MAX_REPLAY_EVENTS + 3), (false, 2)] {
        let (service, links, through) = surviving_replay(rewind, kept).await;
        assert_surviving_logs(&service, links.root.clone(), &through, kept).await;
        assert_surviving_watch(&service, &links, &through).await;
        let (_, mut reconnect) = service
            .logs(RunLogsParams {
                no_follow: false,
                tail: None,
                through_cursor: None,
                run_id: links.root.clone(),
                part_id: None,
                from_cursor: Some(lineage::run_position(&links.root, &links.root, &through)),
                execution: None,
            })
            .await
            .assert_value();
        let next = tokio::time::timeout(Duration::from_secs(2), reconnect.recv())
            .await
            .expect("reconnecting at the surviving boundary must reach replay")
            .assert_value()
            .assert_value();
        assert_eq!(next.part_id, links.child);
        assert_eq!(next.record.message.as_str(), "replay");
        if rewind {
            assert!(matches!(
                service
                    .logs(RunLogsParams {
                        no_follow: false,
                        tail: None,
                        through_cursor: None,
                        run_id: links.root.clone(),
                        part_id: None,
                        from_cursor: Some(lineage::part_cursor(
                            &links.root,
                            &cursor_for(kept as u64 + 2)
                        )),
                        execution: None,
                    })
                    .await,
                Err(NativeV2ObservationError::Ledger(
                    RunLedgerError::InvalidCursor
                ))
            ));
        }
    }
}

#[tokio::test]
async fn logical_watch_usage_includes_discarded_suffixes_and_skipped_parts_on_reconnect() {
    let (ledger, root) = ledger_run("usage-root").await;
    let middle = RunId::new("usage-middle");
    let child = RunId::new("usage-child");
    let usage = |tokens| RunEvent::RunTokenUsageObserved {
        usage: Some(TokenUsageDelta {
            input_tokens: TokenCount::new(tokens).assert_value(),
            output_tokens: Default::default(),
            cache_read_input_tokens: None,
            cache_creation_input_tokens: None,
        }),
    };
    let terminal = || RunEvent::Terminal {
        result: TerminalResult::Succeeded {
            output: Value::Null,
        },
    };
    ledger
        .append(&root, vec![RunEvent::RunStarted, usage(10), terminal()])
        .await
        .assert_value();
    for (part, predecessor, tokens) in [(&middle, &root, 3), (&child, &middle, 2)] {
        ledger
            .create_or_get(CreateRun {
                run_id: part.clone(),
                submission_key: IdempotencyKey::new(part.as_str()).assert_value(),
                submission_digest: Sha256Digest::new("b".repeat(64)).assert_value(),
                admitted: admitted_run(),
            })
            .await
            .assert_value();
        ledger.append(part, vec![serde_json::from_value(serde_json::json!({
            "kind": "vector", "vector": {
                "id": "rewind", "runId": part, "createdAt": 1000, "kind": "continuation",
                "resumedFrom": predecessor, "historyThrough": lineage::part_cursor(&root, &cursor_for(1)),
            }
        })).assert_value(), RunEvent::RunStarted, usage(tokens), terminal()]).await.assert_value();
    }
    let service =
        NativeV2Observability::new(ledger).with_workspace_recovery(Arc::new(ReplayHandoff {
            root: root.clone(),
            middle: Some(middle),
            child: child.clone(),
        }));
    for after in [
        None,
        Some(lineage::run_position(&root, &root, &cursor_for(1))),
        Some(lineage::run_position(&root, &child, &cursor_for(0))),
        Some(lineage::run_position(&root, &child, &cursor_for(3))),
    ] {
        let (_, mut stream) = service
            .watch(RunWatchParams {
                run_id: root.clone(),
                part_id: None,
                from_cursor: after,
            })
            .await
            .assert_value();
        let mut finished = 0;
        while let Some(event) = tokio::time::timeout(Duration::from_secs(2), stream.recv())
            .await
            .expect("rewound watch must reach the current terminal")
            .assert_value()
        {
            if let RunStatus::Finished { metadata, .. } = event.status {
                finished += 1;
                assert_eq!(event.part_id, child);
                assert_eq!(metadata.token_usage.assert_value().input_tokens.get(), 15);
            }
        }
        assert_eq!(finished, 1);
    }
}

#[path = "log_selection_tests.rs"]
mod log_selection_tests;
