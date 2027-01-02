use super::*;
use crate::v2_run_ledger::{SafeLogLine, SafeLogStream};
use openengine_cluster_protocol::{NodeName, RunSuspension, TerminalResult};
use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::json;

async fn create(worker: &SqliteRunLedger) -> RunId {
    let run_id = RunId::new(uuid::Uuid::now_v7().to_string());
    worker
        .create_or_get(CreateRun {
            run_id: run_id.clone(),
            submission_key: IdempotencyKey::new("key").assert_value(),
            submission_digest: Sha256Digest::new("a".repeat(64)).assert_value(),
            admitted: crate::native_v2_runner::test_support::admitted(),
        })
        .await
        .assert_value();
    run_id
}

fn log() -> RunEvent {
    RunEvent::SafeLog {
        diagnostic: None,
        execution: None,
        timestamp: UnixTimestampMillis::new(1_725_000_000_123).assert_value(),
        stream: SafeLogStream::System,
        line: SafeLogLine::new("projection check").assert_value(),
    }
}

async fn page(source: &SqliteRunLedger, id: &RunId, after: u64) -> Value {
    source
        .export_page(id, after)
        .await
        .assert_value()
        .assert_value()
}

#[tokio::test]
async fn live_mirror_replays_exact_events_and_survives_reopen_between_pages() {
    let dir = tempfile::tempdir().assert_value();
    let source = dir.path().join("source.db");
    let dest = dir.path().join("mirror.db");
    let worker = SqliteRunLedger::open(&source).assert_value();
    let reader = SqliteRunLedger::open_read_only(&source).assert_value();
    let mirror = SqliteRunLedger::open(&dest).assert_value();
    let id = create(&worker).await;
    assert!(
        reader
            .export_page(&RunId::new("absent"), 0)
            .await
            .assert_value()
            .is_none()
    );
    let initial = page(&reader, &id, 0).await;
    assert_eq!(
        mirror.import_page(&id, 0, initial).await.assert_value(),
        (0, false)
    );
    let mut events = vec![RunEvent::RunStarted];
    events.extend(vec![log(); MAX_REPLAY_EVENTS]);
    events.push(RunEvent::Terminal {
        result: TerminalResult::Succeeded {
            output: json!({"d": 42}),
        },
    });
    worker.append(&id, events).await.assert_value();
    let first = page(&reader, &id, 0).await;
    let (cursor, finished) = mirror.import_page(&id, 0, first).await.assert_value();
    assert_eq!(cursor, MAX_REPLAY_EVENTS as u64);
    assert!(!finished);
    let partial = mirror.snapshot_and_tail(&id, None).await.assert_value();
    assert_eq!(
        partial.events,
        reader
            .snapshot_and_tail(&id, None)
            .await
            .assert_value()
            .events
    );
    assert_eq!(partial.snapshot.phase, RunPhase::Running);
    assert_eq!(partial.snapshot.cursor, cursor_for(cursor));
    drop(mirror);
    let mirror = SqliteRunLedger::open(&dest).assert_value();
    assert_eq!(mirror.mirror_cursor(&id).await.assert_value(), cursor);
    let second = page(&reader, &id, cursor).await;
    assert!(second.get("admitted").is_none());
    let (head, finished) = mirror.import_page(&id, cursor, second).await.assert_value();
    assert!(finished);
    assert_eq!(head, cursor + 2);
    let after = cursor_for(cursor);
    assert_eq!(
        mirror
            .snapshot_and_tail(&id, Some(&after))
            .await
            .assert_value(),
        reader
            .snapshot_and_tail(&id, Some(&after))
            .await
            .assert_value()
    );
    let empty = page(&reader, &id, head).await;
    assert_eq!(
        mirror.import_page(&id, head, empty).await.assert_value(),
        (head, true)
    );
    assert!(reader.export_page(&id, head + 1).await.is_err());
}

#[tokio::test]
async fn mismatched_pages_and_noncontiguous_events_roll_back_including_admission() {
    let worker = SqliteRunLedger::open_in_memory().assert_value();
    let mirror = SqliteRunLedger::open_in_memory().assert_value();
    let id = create(&worker).await;
    worker
        .append(&id, vec![RunEvent::RunStarted, log()])
        .await
        .assert_value();
    let initial = page(&worker, &id, 0).await;
    let mut invalid = initial.clone();
    invalid["events"][1]["cursor"] = json!("v2:3");
    assert!(mirror.import_page(&id, 0, invalid).await.is_err());
    assert!(mirror.get(&id).await.assert_value().is_none());
    assert!(
        mirror
            .import_page(&RunId::new("wrong"), 0, initial.clone())
            .await
            .is_err()
    );
    assert!(mirror.import_page(&id, 1, initial.clone()).await.is_err());
    assert_eq!(
        mirror
            .import_page(&id, 0, initial.clone())
            .await
            .assert_value(),
        (2, false)
    );
    assert!(mirror.import_page(&id, 0, initial).await.is_err());
    let suspension = RunSuspension::Command {
        node: NodeName::new("worker").assert_value(),
        created_at: UnixTimestampMillis::new(1_762_905_600_000).assert_value(),
    };
    worker
        .append(&id, vec![RunEvent::Suspended { suspension }])
        .await
        .assert_value();
    let second = page(&worker, &id, 2).await;
    for (field, bad) in [
        ("submissionKey", json!("changed")),
        ("submissionDigest", json!("b".repeat(64))),
        ("events", json!([])),
        ("head", json!(2)),
        ("after", json!(1)),
    ] {
        let mut invalid = second.clone();
        invalid[field] = bad;
        assert!(
            mirror.import_page(&id, 2, invalid).await.is_err(),
            "{field}"
        );
        assert_eq!(mirror.mirror_cursor(&id).await.assert_value(), 2);
    }
    assert_eq!(
        mirror.import_page(&id, 2, second).await.assert_value(),
        (3, true)
    );
    assert_eq!(
        mirror.get(&id).await.assert_value(),
        worker.get(&id).await.assert_value()
    );
    let other = SqliteRunLedger::open_in_memory().assert_value();
    let another = create(&other).await;
    let duplicate_key = page(&other, &another, 0).await;
    assert!(
        mirror
            .import_page(&another, 0, duplicate_key)
            .await
            .is_err()
    );
}
