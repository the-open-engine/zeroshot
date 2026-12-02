use std::sync::Arc;
use openengine_cluster_protocol::{IdempotencyKey, Sha256Digest, UnixTimestampMillis};
use crate::v2_run_ledger::{
    CreateRun, RunEvent, RunLedger, SafeLogLine, SafeLogStream, fake::FakeRunLedger,
};
use super::*;

async fn start_ledger_run(ledger: &FakeRunLedger, id: &RunId) {
    ledger
        .create_or_get(CreateRun {
            run_id: id.clone(),
            submission_key: IdempotencyKey::new(id.as_str()).unwrap(),
            submission_digest: Sha256Digest::new("a".repeat(64)).unwrap(),
            admitted: crate::native_v2_runner::test_support::admitted(),
        })
        .await
        .unwrap();
    ledger.append(id, vec![RunEvent::RunStarted]).await.unwrap();
}

#[tokio::test]
async fn emitted_queued_cursor_is_readable_before_ledger_creation_and_after_admission() {
    let root = RunId::new("0199f33f-3b44-7d21-9000-000000000011");
    let queued = RunId::new("0199f33f-3b44-7d21-9000-000000000033");
    let ledger = Arc::new(FakeRunLedger::new());
    start_ledger_run(&ledger, &root).await;
    ledger
        .append(
            &root,
            ["retained", "discarded"]
                .into_iter()
                .map(|line| RunEvent::SafeLog {
                    execution: None,
                    timestamp: UnixTimestampMillis::new(1).unwrap(),
                    stream: SafeLogStream::Output,
                    line: SafeLogLine::new(line).unwrap(),
                    diagnostic: None,
                })
                .collect(),
        )
        .await
        .unwrap();
    let service = super::super::RunHistoryService::with_sources(
        ledger.clone(),
        super::super::ControlCache::default(),
        None,
    );
    let mut timeline = RunHistoryTimeline {
        revision: PositiveInteger::new(2).unwrap(),
        ranges: vec![SurvivingLedgerRange {
            part_id: root.clone(),
            after_cursor: initial_cursor(),
            through_cursor: Cursor::new("v2:2"),
        }],
    };
    let head: RunHistorySummary = serde_json::from_value(json!({
        "runId":queued, "title":"Queued", "phase":"queued", "cursor":null,
        "terminal":null,"source":null,"createdAt":null,"historyAvailable":true,
    }))
    .unwrap();
    let request = |offset, include_head: bool| TimelinePageRequest {
        run_id: &root,
        current_part: &queued,
        offset,
        head: include_head.then_some(&head),
    };
    let first = service
        .timeline_page(&timeline, request((0, initial_cursor()), true))
        .await
        .unwrap();
    assert_eq!(first["events"].as_array().unwrap().len(), 2);
    assert_eq!(first["events"][1]["event"]["line"], "retained");
    assert_eq!(first["complete"], false);
    let (part, after) =
        super::super::parts::split_cursor(&Cursor::new(first["nextCursor"].as_str().unwrap()))
            .unwrap();
    assert_eq!(part, queued);
    assert!(ledger.get(&queued).await.unwrap().is_none());

    // Follow the producer's actual cursor, including reconnecting with no head summary.
    for include_head in [true, false] {
        let empty = service
            .timeline_page(
                &timeline,
                request((timeline.ranges.len(), after.clone()), include_head),
            )
            .await
            .unwrap();
        assert_eq!(empty["events"], json!([]));
        assert_eq!(empty["complete"], true);
        assert_eq!(empty["finished"], false);
        assert_eq!(empty["observation"]["state"], "collecting");
        assert_eq!(empty["runId"], root.as_str());
        assert_eq!(empty["nextCursor"], first["nextCursor"]);
        assert_eq!(empty["headCursor"], first["nextCursor"]);
        assert_eq!(empty["historyRevision"], first["historyRevision"]);
        assert_eq!(empty["ledgerRanges"], first["ledgerRanges"]);
    }
    for offset in [(1, Cursor::new("v2:1")), (2, initial_cursor())] {
        assert!(
            service
                .timeline_page(&timeline, request(offset, false))
                .await
                .is_err()
        );
    }
    let mut started = head.clone();
    started.phase = RunHistoryPhase::Running;
    let mut invalid = request((1, after.clone()), false);
    invalid.head = Some(&started);
    assert!(service.timeline_page(&timeline, invalid).await.is_err());

    // An explicitly recorded range must still read its ledger, even at the initial cursor.
    timeline.ranges.push(SurvivingLedgerRange {
        part_id: queued.clone(),
        after_cursor: initial_cursor(),
        through_cursor: initial_cursor(),
    });
    assert!(
        service
            .timeline_page(&timeline, request((1, after.clone()), false))
            .await
            .is_err()
    );
    start_ledger_run(&ledger, &queued).await;
    timeline.ranges[1].through_cursor = Cursor::new("v2:1");
    let admitted = service
        .timeline_page(&timeline, request((1, after), false))
        .await
        .unwrap();
    assert_eq!(admitted["events"].as_array().unwrap().len(), 1);
    assert_eq!(admitted["partNextCursor"], "v2:1");
}
#[test]
fn surviving_ranges_clip_discarded_events_and_controls_with_a_queued_head() {
    let root = RunId::new("root");
    let current = RunId::new("queued");
    let timeline = RunHistoryTimeline {
        revision: PositiveInteger::new(2).unwrap(),
        ranges: vec![SurvivingLedgerRange {
            part_id: root.clone(),
            after_cursor: Cursor::new("v2:0"),
            through_cursor: Cursor::new("v2:2"),
        }],
    };
    let page: HistoryPage = serde_json::from_value(json!({
        "events":[{"cursor":"v2:1","event":{"kind":"safe_log","line":"retained"}},
                  {"cursor":"v2:2","event":{"kind":"safe_log","line":"also retained"}},
                  {"cursor":"v2:3","event":{"kind":"terminal","result":{"status":"succeeded","output":null}}}],
        "control":[{"cursor":"v2:3","visitId":"later","node":"later","mapIndices":[],"state":"entered"}],
        "nextCursor":"v2:3","headCursor":"v2:3","complete":true,"finished":true,
        "observation":{"state":"complete"}
    })).unwrap();
    let projected = timeline
        .page(
            TimelinePageRequest {
                run_id: &root,
                current_part: &current,
                offset: (0, Cursor::new("v2:0")),
                head: None,
            },
            page,
        )
        .unwrap();
    assert_eq!(projected["historyRevision"], 2);
    assert_eq!(projected["events"].as_array().unwrap().len(), 2);
    assert!(projected.get("control").is_none());
    assert_eq!(projected["partHeadCursor"], "v2:2");
    assert_eq!(projected["nextCursor"], "queued@v2:0");
    assert_eq!(projected["finished"], false);
    assert_eq!(projected["complete"], false);
    assert_eq!(projected["observation"]["state"], "collecting");
}
#[test]
fn ranges_reject_removed_and_ambiguous_positions() {
    let mut timeline = RunHistoryTimeline {
        revision: PositiveInteger::new(1).unwrap(),
        ranges: vec![SurvivingLedgerRange {
            part_id: RunId::new("a"),
            after_cursor: Cursor::new("v2:2"),
            through_cursor: Cursor::new("v2:1"),
        }],
    };
    assert!(!timeline.validate());
    timeline.ranges[0].through_cursor = Cursor::new("v2:3");
    assert!(timeline.validate());
    timeline.ranges.push(timeline.ranges[0].clone());
    assert!(!timeline.validate());
}
