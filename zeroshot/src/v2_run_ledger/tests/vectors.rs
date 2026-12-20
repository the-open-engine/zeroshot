use super::*;
use openengine_cluster_protocol::{RunVectorContent, RunVectorsParams, RunVectorParams};

async fn exercise(ledger: &dyn RunLedger) {
    let source = RunId::new("source");
    let successor = RunId::new("successor");
    ledger
        .create_or_get(create(source.as_str(), "source", 'a'))
        .await
        .assert_value();
    ledger
        .append(&source, vec![RunEvent::RunStarted])
        .await
        .assert_value();
    ledger.request_suspend(&source).await.assert_value();
    let before = ledger
        .get(&source)
        .await
        .assert_value()
        .assert_value()
        .snapshot
        .cursor;
    ledger.request_suspend(&source).await.assert_value();
    assert_eq!(
        ledger
            .get(&source)
            .await
            .assert_value()
            .assert_value()
            .snapshot
            .cursor,
        before
    );
    let suspension = openengine_cluster_protocol::RunSuspension::Command {
        node: NodeName::new("next").assert_value(),
        created_at: UnixTimestampMillis::new(1_762_905_600_000).assert_value(),
    };
    ledger
        .append(
            &source,
            vec![
                super::super::vector_event(
                    &source,
                    RunVectorContent::Suspension {
                        reason: openengine_cluster_protocol::VectorSuspensionReason::Command,
                        node: suspension.node().clone(),
                    },
                )
                .assert_value(),
                RunEvent::Suspended { suspension },
            ],
        )
        .await
        .assert_value();
    assert!(ledger.request_suspend(&source).await.is_err());
    ledger
        .create_or_get(create(successor.as_str(), "successor", 'b'))
        .await
        .assert_value();
    super::super::vectors::inherit(ledger, ledger, (&source, &successor), (None, None))
        .await
        .assert_value();
    let original = super::super::vectors::list_full(
        ledger,
        RunVectorsParams {
            part_id: None,
            run_id: source.clone(),
            after: None,
            limit: None,
        },
    )
    .await
    .assert_value();
    let page = super::super::vectors::list_full(
        ledger,
        RunVectorsParams {
            part_id: None,
            run_id: successor.clone(),
            after: None,
            limit: Some(2),
        },
    )
    .await
    .assert_value();
    assert_eq!(page.vectors, original.vectors);
    let tail = super::super::vectors::list_full(
        ledger,
        RunVectorsParams {
            part_id: None,
            run_id: successor.clone(),
            after: page.next_after,
            limit: Some(2),
        },
    )
    .await
    .assert_value();
    assert_eq!(tail.vectors.len(), 1);
    assert!(
        matches!(&tail.vectors[0].content,RunVectorContent::Continuation{resumed_from, ..} if resumed_from==&source)
    );
    assert!(tail.next_after.is_none());
    assert_eq!(
        ledger.owned_continuation(&source).await.assert_value(),
        None
    );
    assert_eq!(
        ledger.owned_continuation(&successor).await.assert_value(),
        Some(tail.vectors[0].clone())
    );
    let entry = page.vectors[0].clone();
    assert_eq!(
        super::super::vectors::show(
            ledger,
            RunVectorParams {
                part_id: None,
                run_id: successor,
                id: entry.id.clone()
            }
        )
        .await
        .assert_value(),
        entry
    );
}

#[tokio::test]
async fn fake_record_retains_order_and_identity_across_successors() {
    exercise(&FakeRunLedger::new()).await;
}
#[tokio::test]
async fn sqlite_record_retains_order_and_identity_across_successors() {
    let root = tempfile::tempdir().assert_value();
    let ledger = SqliteRunLedger::open(root.path().join("ledger.sqlite3")).assert_value();
    exercise(&ledger).await;
}

#[tokio::test]
async fn released_continuation_and_new_rewind_keep_their_physical_history() {
    let root = tempfile::tempdir().assert_value();
    let path = root.path().join("runs.sqlite3");
    let previous = RunId::new("previous");
    let next = RunId::new("next");
    let ledger = SqliteRunLedger::open(&path).assert_value();
    for (id, digest) in [(&previous, 'a'), (&next, 'b')] {
        ledger
            .create_or_get(create(id.as_str(), id.as_str(), digest))
            .await
            .assert_value();
    }
    drop(ledger);

    // Persist the released row directly so this fixture never passes through today's serializer.
    let db = rusqlite::Connection::open(&path).assert_value();
    db.execute_batch(r#"
        ALTER TABLE v2_run_events DROP COLUMN recorded_at_ms;
        INSERT INTO v2_run_events (run_id, sequence, event_json) VALUES ('previous', 1,
          '{"kind":"vector","vector":{"createdAt":1795560570748,"id":"old-continuation",
            "kind":"continuation","resumedFrom":"source","runId":"previous"}}');
        UPDATE v2_runs SET cursor = 1, stored_json = json_set(stored_json, '$.snapshot.cursor', 'v2:1')
          WHERE run_id = 'previous';
    "#).assert_value();
    drop(db);

    let reader = SqliteRunLedger::open_read_only(&path).assert_value();
    let old = reader
        .snapshot_and_tail(&previous, None)
        .await
        .assert_value();
    assert_eq!(old.snapshot.run_id, previous);
    let [entry] = old.events.as_slice() else {
        panic!("expected one historical row")
    };
    assert_eq!(entry.cursor.as_str(), "v2:1");
    assert!(entry.recorded_at.is_none());
    let RunEvent::Vector { vector } = &entry.event else {
        panic!("expected a continuation")
    };
    assert_eq!(vector.run_id, previous);
    assert_eq!(
        vector.content,
        RunVectorContent::Continuation {
            history_through: None,
            resumed_from: RunId::new("source"),
            checkpoint_id: None,
        }
    );

    let checkpoint = openengine_cluster_protocol::CheckpointId::new("entry").assert_value();
    let writer = SqliteRunLedger::open(&path).assert_value();
    super::super::vectors::inherit(
        &reader,
        &writer,
        (&previous, &next),
        (Some(checkpoint.clone()), Some(Cursor::new("source@v2:0"))),
    )
    .await
    .assert_value();
    drop(writer);
    let upgraded = SqliteRunLedger::open_read_only(&path).assert_value();
    let page = upgraded.snapshot_and_tail(&next, None).await.assert_value();
    assert_eq!(page.snapshot.run_id, next);
    let [inherited, rewind] = page.events.as_slice() else {
        panic!("expected inherited history and a rewind")
    };
    assert_eq!(inherited.event, entry.event);
    assert_eq!(inherited.cursor, entry.cursor);
    assert_eq!(rewind.cursor.as_str(), "v2:2");
    let RunEvent::Vector { vector } = &rewind.event else {
        panic!("expected a rewind")
    };
    assert_eq!(vector.run_id, next);
    assert_eq!(
        vector.content,
        RunVectorContent::Continuation {
            history_through: Some(Cursor::new("source@v2:0")),
            resumed_from: previous,
            checkpoint_id: Some(checkpoint),
        }
    );
}

async fn exercise_long_record(ledger: &dyn RunLedger) {
    let source = RunId::new("long-source");
    let successor = RunId::new("long-successor");
    for (run, digest) in [(&source, 'c'), (&successor, 'd')] {
        ledger
            .create_or_get(create(run.as_str(), run.as_str(), digest))
            .await
            .assert_value();
    }
    let mut expected = Vec::new();
    let mut events = Vec::new();
    for index in 0..305 {
        let RunEvent::Vector { mut vector } =
            super::super::vector_event(&source, RunVectorContent::SuspendRequest {}).assert_value()
        else {
            unreachable!()
        };
        // IDs are opaque and need not sort in event order, particularly after inheritance.
        vector.id = openengine_cluster_protocol::VectorId::new(format!("entry-{}", 305 - index))
            .assert_value();
        expected.push(vector.clone());
        events.push(RunEvent::Vector { vector });
        events.push(RunEvent::SafeLog {
            execution: None,
            timestamp: UnixTimestampMillis::new(1).assert_value(),
            stream: SafeLogStream::Output,
            line: SafeLogLine::new("between entries").assert_value(),
            diagnostic: None,
        });
    }
    ledger.append(&source, events).await.assert_value();
    super::super::vectors::inherit(ledger, ledger, (&source, &successor), (None, None))
        .await
        .assert_value();
    let mut inherited = Vec::new();
    let mut after = None;
    loop {
        let page = super::super::vectors::list_full(
            ledger,
            RunVectorsParams {
                part_id: None,
                run_id: successor.clone(),
                after,
                limit: Some(100),
            },
        )
        .await
        .assert_value();
        inherited.extend(page.vectors);
        after = page.next_after;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(&inherited[..305], expected);
    assert_eq!(inherited.len(), 306);
    assert!(
        matches!(&inherited[305].content, RunVectorContent::Continuation { resumed_from, .. } if resumed_from == &source)
    );
    for (run_id, error) in [
        (source, RunLedgerError::VectorNotFound),
        (RunId::new("missing"), RunLedgerError::RunNotFound),
    ] {
        assert_eq!(
            super::super::vectors::list_full(
                ledger,
                RunVectorsParams {
                    part_id: None,
                    run_id,
                    after: Some(inherited[305].id.clone()),
                    limit: None,
                }
            )
            .await,
            Err(error)
        );
    }
}

#[tokio::test]
async fn fake_pages_and_inherits_long_interleaved_records() {
    exercise_long_record(&FakeRunLedger::new()).await;
}

#[tokio::test]
async fn sqlite_pages_and_inherits_long_interleaved_records() {
    let ledger = SqliteRunLedger::open_in_memory().assert_value();
    exercise_long_record(&ledger).await;
}

#[tokio::test]
async fn sqlite_read_only_pagination_seeks_past_earlier_events() {
    let root = tempfile::tempdir().assert_value();
    let path = root.path().join("ledger.sqlite3");
    let ledger = SqliteRunLedger::open(&path).assert_value();
    let run = RunId::new("source");
    ledger
        .create_or_get(create(run.as_str(), run.as_str(), 'e'))
        .await
        .assert_value();
    let first =
        super::super::vector_event(&run, RunVectorContent::SuspendRequest {}).assert_value();
    let second =
        super::super::vector_event(&run, RunVectorContent::SuspendRequest {}).assert_value();
    let RunEvent::Vector {
        vector: first_vector,
    } = &first
    else {
        unreachable!()
    };
    let RunEvent::Vector {
        vector: second_vector,
    } = &second
    else {
        unreachable!()
    };
    let first_id = first_vector.id.clone();
    let expected = second_vector.clone();
    ledger
        .append(&run, vec![RunEvent::RunStarted, first, second])
        .await
        .assert_value();
    drop(ledger);
    let connection = rusqlite::Connection::open(&path).assert_value();
    // A page after the first vector must never decode earlier non-vector events.
    connection.execute(
        "UPDATE v2_run_events SET event_json = '{\"kind\":\"unreadable_old_event\"}' WHERE sequence = 1",
        [],
    ).assert_value();
    drop(connection);
    let ledger = SqliteRunLedger::open_read_only(&path).assert_value();
    let page = super::super::vectors::list_full(
        &ledger,
        RunVectorsParams {
            part_id: None,
            run_id: run,
            after: Some(first_id),
            limit: None,
        },
    )
    .await
    .assert_value();
    assert_eq!(page.vectors, vec![expected]);
    assert!(page.next_after.is_none());
}

async fn exercise_large_request(ledger: &dyn RunLedger) {
    let run = RunId::new("large-request");
    ledger
        .create_or_get(create(run.as_str(), run.as_str(), 'f'))
        .await
        .assert_value();
    let labels: Vec<_> = (0..4096).map(|index| format!("a{index:0127}")).collect();
    let field = json!({"required":false,"type":{"kind":"enum","values":labels}});
    let output = serde_json::from_value(json!({"kind":"record","fields":{
        "first":field,"second":field,"third":field
    }}))
    .assert_value();
    let event = super::super::vector_event(
        &run,
        RunVectorContent::Request {
            artifacts: Default::default(),
            values: Default::default(),
            node: NodeName::new("approval").assert_value(),
            text: "x".repeat(super::super::MAX_EVENT_BYTES - 4096),
            signals: Default::default(),
            output,
            expires_at: UnixTimestampMillis::new(1000).assert_value(),
        },
    )
    .assert_value();
    assert!(
        serde_json::to_vec(&event).assert_value().len() > super::super::MAX_PRIOR_EXECUTION_BYTES
    );
    let RunEvent::Vector { vector } = &event else {
        unreachable!()
    };
    let expected_vector = vector.clone();
    let RunVectorContent::Request {
        node,
        text,
        signals,
        output,
        expires_at,
        artifacts,
        ..
    } = &vector.content
    else {
        unreachable!()
    };
    let suspension = openengine_cluster_protocol::RunSuspension::Request {
        node: node.clone(),
        created_at: vector.created_at,
        request: Box::new(openengine_cluster_protocol::RunRequest {
            artifacts: artifacts.clone(),
            values: Default::default(),
            id: vector.id.clone(),
            text: text.clone(),
            signals: signals.clone(),
            output: output.clone(),
            expires_at: *expires_at,
        }),
    };
    let expected = ledger
        .append(
            &run,
            vec![
                RunEvent::RunStarted,
                event,
                RunEvent::Suspended { suspension },
            ],
        )
        .await
        .assert_value()
        .snapshot;
    let mut replay = expected.replay_seed();
    while replay.cursor != expected.cursor {
        let page = ledger
            .snapshot_and_tail(&run, Some(&replay.cursor))
            .await
            .assert_value();
        assert!(
            !page.events.is_empty(),
            "an accepted request must fit in a replay page"
        );
        for stored in page.events {
            apply_event(
                &mut replay,
                &stored.event,
                cursor_sequence(&stored.cursor).assert_value(),
            )
            .assert_value();
        }
    }
    assert_eq!(replay, expected);
    assert_eq!(
        super::super::vectors::show(
            ledger,
            RunVectorParams {
                part_id: None,
                run_id: run,
                id: expected_vector.id.clone()
            }
        )
        .await
        .assert_value(),
        expected_vector
    );
}

#[tokio::test]
async fn fake_replays_requests_with_large_text_and_contract() {
    exercise_large_request(&FakeRunLedger::new()).await;
}

#[tokio::test]
async fn sqlite_replays_requests_with_large_text_and_contract() {
    exercise_large_request(&SqliteRunLedger::open_in_memory().assert_value()).await;
}

async fn exercise_steer(ledger: &dyn RunLedger) {
    use openengine_cluster_protocol::{RunSteerParams, MAX_NODE_INSTRUCTIONS_BYTES};
    use super::super::steering;
    let run = RunId::new("steer-source");
    ledger
        .create_or_get(create(run.as_str(), "steer-source", 'a'))
        .await
        .assert_value();
    let text = "é".repeat(MAX_NODE_INSTRUCTIONS_BYTES / 2);
    let receipt = steering::record(
        ledger,
        RunSteerParams {
            node: None,
            mode: Default::default(),
            part_id: None,
            run_id: run.clone(),
            text: text.clone(),
        },
    )
    .await
    .assert_value();
    assert_eq!(receipt.steer.text_bytes, MAX_NODE_INSTRUCTIONS_BYTES);
    assert_eq!(receipt.steer.excerpt.len(), 1024);
    assert!(receipt.steer.executions.is_empty());
    let vector = super::super::vectors::show(
        ledger,
        RunVectorParams {
            part_id: None,
            run_id: run.clone(),
            id: receipt.steer.id.clone(),
        },
    )
    .await
    .assert_value();
    assert!(matches!(vector.content,
        RunVectorContent::Steer { node: None, text: actual, mode: openengine_cluster_protocol::SteeringMode::Standing,
            network: None } if actual == text));
    let execution = reference(&run, 1).public_execution().assert_value();
    ledger
        .append(
            &run,
            vec![
                super::super::vector_event(
                    &run,
                    RunVectorContent::SteerReceipt {
                        steer_id: receipt.steer.id.clone(),
                        conversation: "steer-source/node-instance/1".into(),
                        execution: execution.clone(),
                        node_instance: 1,
                    },
                )
                .assert_value(),
            ],
        )
        .await
        .assert_value();
    let next = RunId::new("steer-next");
    ledger
        .create_or_get(create(next.as_str(), "steer-next", 'b'))
        .await
        .assert_value();
    super::super::vectors::inherit(ledger, ledger, (&run, &next), (None, None))
        .await
        .assert_value();
    let status = steering::status(ledger, &next).await.assert_value();
    assert_eq!(status.steers[0].executions, vec![execution]);
    assert_eq!(status.steers[0].received_executions, 1);
    assert!(steering::all(ledger, &next).await.assert_value().iter().any(|vector| {
        matches!(&vector.content, RunVectorContent::SteerReceipt { steer_id, conversation, .. }
            if steer_id == &receipt.steer.id && conversation == "steer-source/node-instance/1")
    }));
    ledger.request_force_stop(&run).await.assert_value();
    assert!(
        steering::record(
            ledger,
            RunSteerParams {
                part_id: None,
                node: None,
                mode: Default::default(),
                run_id: run.clone(),
                text: "late".into()
            }
        )
        .await
        .is_err()
    );
    for invalid in [" ", "bad\0text", "bad\u{1b}text"] {
        assert!(
            steering::record(
                ledger,
                RunSteerParams {
                    part_id: None,
                    node: None,
                    mode: Default::default(),
                    run_id: next.clone(),
                    text: invalid.into()
                }
            )
            .await
            .is_err()
        );
    }
    assert_eq!(steering::all(ledger, &next).await.assert_value().len(), 2);
}

#[tokio::test]
async fn steer_vector_preserves_full_text_receipts_and_successor_on_fake_ledger() {
    exercise_steer(&FakeRunLedger::new()).await;
}
#[tokio::test]
async fn steer_vector_preserves_full_text_receipts_and_successor_on_sqlite() {
    exercise_steer(&SqliteRunLedger::open_in_memory().assert_value()).await;
}

#[tokio::test]
async fn steer_status_bounds_listing_and_receipts_without_limiting_publication() {
    use super::super::steering;
    use openengine_cluster_protocol::RunSteerParams;
    let ledger = FakeRunLedger::new();
    let run = RunId::new("steer-bounds");
    ledger
        .create_or_get(create(run.as_str(), "steer-bounds", 'a'))
        .await
        .assert_value();
    for _ in 0..70 {
        steering::record(
            &ledger,
            RunSteerParams {
                node: None,
                mode: Default::default(),
                part_id: None,
                run_id: run.clone(),
                text: "a".repeat(1023) + "é",
            },
        )
        .await
        .assert_value();
    }
    let status = steering::status(&ledger, &run).await.assert_value();
    assert_eq!(status.steers.len(), 64);
    assert_eq!(status.omitted_steers, 6);
    assert_eq!(status.steers[0].excerpt.len(), 1023);
    let id = status.steers[0].id.clone();
    for index in 1..=70 {
        ledger
            .append(
                &run,
                vec![
                    super::super::vector_event(
                        &run,
                        RunVectorContent::SteerReceipt {
                            steer_id: id.clone(),
                            conversation: format!("execution/{index}"),
                            execution: reference(&run, index).public_execution().assert_value(),
                            node_instance: index,
                        },
                    )
                    .assert_value(),
                ],
            )
            .await
            .assert_value();
    }
    let status = steering::status(&ledger, &run).await.assert_value();
    assert_eq!(status.steers[0].received_executions, 70);
    assert_eq!(status.steers[0].executions.len(), 64);
    assert!(status.steers[0].executions_omitted);
    assert!(serde_json::to_vec(&status).assert_value().len() < 1024 * 1024);
}
