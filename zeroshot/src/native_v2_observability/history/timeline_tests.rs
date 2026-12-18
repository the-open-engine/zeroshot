use std::sync::Arc;
use openengine_cluster_protocol::{IdempotencyKey, Sha256Digest, UnixTimestampMillis};
use crate::v2_run_ledger::{
    CreateRun, RunEvent, RunLedger, SafeLogLine, SafeLogStream, fake::FakeRunLedger,
};
use super::*;
use crate::native_v2_observability::lineage::{run_position, resolve_position};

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
    assert_eq!(first["complete"], true);
    let (part, after) = resolve_position(
        &root,
        &[root.clone(), queued.clone()],
        &Cursor::new(first["nextCursor"].as_str().unwrap()),
    )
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
        assert!(empty.get("ledgerRanges").is_none());
        assert!(first.get("ledgerRanges").is_none());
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
    assert_eq!(
        admitted["nextCursor"],
        json!(run_position(&root, &queued, &Cursor::new("v2:1")))
    );
    assert!(admitted.get("partNextCursor").is_none());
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
    assert!(projected.get("partHeadCursor").is_none());
    assert_eq!(
        projected["nextCursor"],
        json!(run_position(&root, &current, &initial_cursor()))
    );
    assert_eq!(projected["finished"], false);
    assert_eq!(projected["complete"], true);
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

#[tokio::test]
async fn definitions_keep_the_selected_start_and_recorded_launch_names_across_handoffs() {
    let [public, retained, current] = [
        "0199f33f-3b44-7d21-9000-000000000011",
        "01a23a5b-0c6c-7243-95c4-7ef84f987e93",
        "01a23a5c-1a57-7fb1-be3e-66d605a08ff0",
    ]
    .map(RunId::new);
    let ledger = Arc::new(FakeRunLedger::new());
    start_ledger_run(&ledger, &current).await;
    let service = super::super::RunHistoryService::with_sources(
        ledger,
        super::super::ControlCache::default(),
        None,
    );
    let mut body = serde_json::to_value(service.definition(&current).await.unwrap()).unwrap();
    body["profileName"] = json!("recorded profile");
    body["environmentName"] = json!("recorded environment");
    let mut timeline = RunHistoryTimeline {
        revision: PositiveInteger::new(3).unwrap(),
        ranges: vec![SurvivingLedgerRange {
            part_id: retained.clone(),
            after_cursor: Cursor::new("v2:2"),
            through_cursor: Cursor::new("v2:4"),
        }],
    };

    // The head may be implicit or explicitly selected. Both forms must list it exactly
    // once, without changing the public replay origin.
    for admitted in [false, true] {
        if admitted {
            timeline.ranges.push(SurvivingLedgerRange {
                part_id: current.clone(),
                after_cursor: initial_cursor(),
                through_cursor: initial_cursor(),
            });
        }
        let projected = timeline
            .definition(&public, &current, body.clone())
            .unwrap();
        assert_eq!(projected["runId"], public.as_str());
        assert_eq!(projected["createdAt"], 1_760_722_631_492_u64);
        assert!(projected.get("parts").is_none());
        assert_eq!(
            projected["definitionPosition"],
            json!(run_position(&public, &current, &initial_cursor()))
        );
        assert_eq!(
            projected["history"]["initialCursor"],
            json!(run_position(&public, &retained, &Cursor::new("v2:2")))
        );
        assert_eq!(
            projected["history"]["cursor"],
            json!(run_position(&public, &current, &Cursor::new("v2:1")))
        );
        assert_eq!(projected["historyRevision"], 3);
        assert!(projected.get("ledgerRanges").is_none());
        let text = projected.to_string();
        for private in [&retained, &current] {
            assert!(!text.contains(private.as_str()));
        }
        super::super::validate_canonical_definition(&projected).unwrap();
        for field in [
            "graph",
            "runtime",
            "initialInput",
            "profileName",
            "environmentName",
        ] {
            assert_eq!(projected[field], body[field], "{field}");
        }
    }
    // An authenticated body for a different head cannot be relabelled as this run's head.
    body["runId"] = json!(retained);
    assert!(timeline.definition(&public, &current, body).is_none());
}

fn selected_timeline() -> RunHistoryTimeline {
    RunHistoryTimeline {
        revision: PositiveInteger::new(2).unwrap(),
        ranges: vec![SurvivingLedgerRange {
            part_id: RunId::new("retained"),
            after_cursor: Cursor::new("v2:2"),
            through_cursor: Cursor::new("v2:4"),
        }],
    }
}

fn physical_page() -> HistoryPage {
    serde_json::from_value(json!({
        "events": (1..=6).map(|at| json!({
            "cursor":format!("v2:{at}"), "event":{"kind":"safe_log","line":at.to_string()}
        })).collect::<Vec<_>>(),
        "control": (1..=6).map(|at| json!({
            "cursor":format!("v2:{at}"), "visitId":format!("visit-{at}"),
            "node":"work", "mapIndices":[], "state":"entered"
        })).collect::<Vec<_>>(),
        "nextCursor":"v2:6", "headCursor":"v2:6", "complete":true, "finished":true,
        "observation":{"state":"incomplete","code":"runtime_unavailable"},
        "runtimeFailure":{"atCursor":"v2:6","reason":"runtime_lost"}
    }))
    .unwrap()
}

#[test]
fn invalid_selections_cannot_stamp_or_project_a_history() {
    let valid = selected_timeline();
    let mut invalid = vec![RunHistoryTimeline {
        ranges: Vec::new(),
        ..valid.clone()
    }];
    for (after, through) in [("invalid", "v2:4"), ("v2:2", "invalid"), ("v2:5", "v2:4")] {
        let mut timeline = valid.clone();
        timeline.ranges[0].after_cursor = Cursor::new(after);
        timeline.ranges[0].through_cursor = Cursor::new(through);
        invalid.push(timeline);
    }
    invalid.push(RunHistoryTimeline {
        ranges: vec![valid.ranges[0].clone(); 65_537],
        ..valid
    });
    for timeline in invalid {
        let mut body = json!({"historyRevision":1,"ledgerRanges":[]});
        let original = body.clone();
        assert!(timeline.stamp(&mut body).is_none());
        assert_eq!(body, original);
        let run = RunId::new("retained");
        assert!(timeline.definition(&run, &run, json!({})).is_none());
        assert!(
            timeline
                .page(
                    TimelinePageRequest {
                        run_id: &run,
                        current_part: &run,
                        offset: (0, initial_cursor()),
                        head: None,
                    },
                    physical_page()
                )
                .is_none()
        );
    }
}

#[test]
fn pages_follow_selected_range_boundaries_and_preserve_only_current_terminal_state() {
    let mut timeline = selected_timeline();
    let public = RunId::new("public");
    let current = RunId::new("current");
    timeline.ranges.push(SurvivingLedgerRange {
        part_id: current.clone(),
        after_cursor: Cursor::new("v2:2"),
        through_cursor: Cursor::new("v2:6"),
    });
    let request = |index, after| TimelinePageRequest {
        run_id: &public,
        current_part: &current,
        offset: (index, Cursor::new(after)),
        head: None,
    };
    let retained = timeline.page(request(0, "v2:2"), physical_page()).unwrap();
    assert_eq!(
        retained["nextCursor"],
        json!(run_position(&public, &current, &Cursor::new("v2:2")))
    );
    assert_eq!(
        retained["headCursor"],
        json!(run_position(&public, &current, &Cursor::new("v2:6")))
    );
    assert_eq!(retained["finished"], false);
    assert_eq!(retained["complete"], false);
    assert!(retained.get("runtimeFailure").is_none());
    assert_eq!(retained["observation"], json!({"state":"collecting"}));
    for field in ["events", "control"] {
        assert_eq!(
            retained[field]
                .as_array()
                .unwrap()
                .iter()
                .map(|record| record["cursor"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>(),
            [3, 4].map(|at| run_position(
                &public,
                &RunId::new("retained"),
                &Cursor::new(format!("v2:{at}"))
            )
            .as_str()
            .to_owned())
        );
    }

    let mut partial = physical_page();
    partial.next_cursor = Cursor::new("v2:4");
    partial.finished = false;
    partial.runtime_failure = None;
    partial.observation.state = ObservationState::Complete;
    partial.observation.code = None;
    let partial = timeline.page(request(1, "v2:2"), partial).unwrap();
    assert_eq!(
        partial["nextCursor"],
        json!(run_position(&public, &current, &Cursor::new("v2:4")))
    );
    assert_eq!(partial["complete"], false);
    assert_eq!(partial["observation"]["state"], "collecting");

    let terminal = timeline.page(request(1, "v2:4"), physical_page()).unwrap();
    assert_eq!(terminal["runId"], "public");
    assert_eq!(
        terminal["nextCursor"],
        json!(run_position(&public, &current, &Cursor::new("v2:6")))
    );
    assert_eq!(terminal["complete"], true);
    assert_eq!(terminal["finished"], true);
    assert_eq!(
        terminal["runtimeFailure"]["atCursor"],
        json!(run_position(&public, &current, &Cursor::new("v2:6")))
    );
    assert!(terminal["runtimeFailure"].get("runCursor").is_none());
    assert_eq!(terminal["observation"]["code"], "runtime_unavailable");
}

#[test]
fn pages_refuse_removed_positions_and_ledgers_shorter_than_the_selected_boundary() {
    let timeline = selected_timeline();
    let run = RunId::new("retained");
    let request = |index, after| TimelinePageRequest {
        run_id: &run,
        current_part: &run,
        offset: (index, Cursor::new(after)),
        head: None,
    };
    for (index, after) in [(0, "v2:1"), (0, "v2:5"), (0, "invalid"), (1, "v2:2")] {
        assert!(
            timeline
                .page(request(index, after), physical_page())
                .is_none()
        );
    }
    for (next, head) in [
        ("invalid", "v2:6"),
        ("v2:1", "v2:6"),
        ("v2:4", "invalid"),
        ("v2:4", "v2:3"),
    ] {
        let mut page = physical_page();
        page.next_cursor = Cursor::new(next);
        page.head_cursor = Cursor::new(head);
        assert!(timeline.page(request(0, "v2:2"), page).is_none());
    }
}

#[path = "rounds_tests.rs"]
mod rounds;
