//! Canonical projections are rebuilt and checked before a host forwards them. Every rejected
//! case starts from a projection the timeline itself produced and changes one thing.
use openengine_cluster_protocol::PositiveInteger;
use serde_json::Value;

use super::*;
use crate::native_v2_observability::history::timeline::{
    RunHistoryTimeline, SurvivingLedgerRange, TimelinePageRequest,
};
use crate::v2_run_ledger::RunEvent;

const ROOT: &str = "0199f33f-3b44-7d21-9000-000000000011";
const RETAINED: &str = "01a23a5b-0c6c-7243-95c4-7ef84f987e93";
const CURRENT: &str = "01a23a5c-1a57-7fb1-be3e-66d605a08ff0";

/// One change to a projection: a value to put at a JSON pointer, or `None` to remove the field.
type Edit = (&'static str, Option<Value>);

fn set(pointer: &'static str, value: impl Into<Value>) -> Edit {
    (pointer, Some(value.into()))
}

fn unset(pointer: &'static str) -> Edit {
    (pointer, None)
}

fn edited(base: &Value, edits: &[Edit]) -> Value {
    let mut value = base.clone();
    for (pointer, replacement) in edits {
        let (parent, key) = pointer.rsplit_once('/').assert_value();
        match replacement {
            // An existing field or list item is replaced; a field that is absent is added.
            Some(replacement) => match value.pointer_mut(pointer) {
                Some(field) => *field = replacement.clone(),
                None => {
                    value
                        .pointer_mut(parent)
                        .and_then(Value::as_object_mut)
                        .assert_value()
                        .insert(key.to_owned(), replacement.clone());
                }
            },
            None => {
                value
                    .pointer_mut(parent)
                    .and_then(Value::as_object_mut)
                    .assert_value()
                    .remove(key)
                    .assert_value();
            }
        }
    }
    value
}

fn id(value: &str) -> RunId {
    RunId::new(value)
}

/// A position in one part, spelled as the public cursor a reader holds.
fn at(part: &str, sequence: u64) -> String {
    format!("{part}@v2:{sequence}")
}

fn range(part: &str, after: u64, through: u64) -> SurvivingLedgerRange {
    SurvivingLedgerRange {
        part_id: id(part),
        after_cursor: cursor_for(after),
        through_cursor: cursor_for(through),
    }
}

fn timeline(revision: u64, ranges: Vec<SurvivingLedgerRange>) -> RunHistoryTimeline {
    RunHistoryTimeline {
        revision: PositiveInteger::new(revision).assert_value(),
        ranges,
    }
}

/// The definition one execution's own ledger serves, before or after its first event.
async fn part_definition(part: &str, started: bool) -> Value {
    let run_id = id(part);
    let ledger = Arc::new(FakeRunLedger::new());
    ledger
        .create_or_get(CreateRun {
            run_id: run_id.clone(),
            submission_key: IdempotencyKey::new("canonical-history-test").assert_value(),
            submission_digest: Sha256Digest::new("a".repeat(64)).assert_value(),
            admitted: crate::native_v2_runner::test_support::admitted(),
        })
        .await
        .assert_value();
    if started {
        ledger
            .append(&run_id, vec![RunEvent::RunStarted])
            .await
            .assert_value();
    }
    let definition = super::super::super::RunHistoryService::with_sources(
        ledger,
        super::super::super::ControlCache::default(),
        None,
    )
    .definition(&run_id)
    .await
    .assert_value();
    serde_json::to_value(definition).assert_value()
}

/// A run that was never continued: its only part is also its head.
async fn single_part_definition() -> Value {
    timeline(1, vec![range(ROOT, 0, 0)])
        .definition(&id(ROOT), &id(ROOT), part_definition(ROOT, false).await)
        .assert_value()
}

/// A rewound run whose current part has started and is a surviving range of its own.
async fn resumed_definition() -> Value {
    timeline(2, vec![range(RETAINED, 2, 4), range(CURRENT, 0, 1)])
        .definition(
            &id(ROOT),
            &id(CURRENT),
            part_definition(CURRENT, true).await,
        )
        .assert_value()
}

/// A rewound run whose next execution is still queued, so it has no surviving range yet.
async fn queued_head_definition() -> Value {
    let mut definition = timeline(2, vec![range(RETAINED, 2, 4)])
        .definition(
            &id(ROOT),
            &id(CURRENT),
            part_definition(CURRENT, false).await,
        )
        .assert_value();
    definition["phase"] = json!("queued");
    definition
}

/// A run its runtime reported lost at `v2:1`, with the same evidence on both failure records.
async fn failed_definition(context: Value) -> Value {
    let mut body = part_definition(ROOT, true).await;
    body["phase"] = json!("finished");
    body["history"]["complete"] = json!(false);
    body["terminal"] = json!({"status": "failed", "reason": "runtime_failed", "context": context});
    body["runtimeFailure"] =
        json!({"atCursor": "v2:1", "reason": "runtime_failed", "context": context});
    timeline(1, vec![range(ROOT, 0, 1)])
        .definition(&id(ROOT), &id(ROOT), body)
        .assert_value()
}

fn failure_evidence() -> Value {
    json!({
        "primary": {"message": "checkpoint failed", "cursor": "v2:1"},
        "recorded": [
            {"message": "worker failed", "cursor": "v2:0"},
            {"message": "no retained position"}
        ],
        "verifiers": [{"message": "review rejected", "cursor": "v2:1"}],
        "incomplete": true
    })
}

#[track_caller]
fn assert_definition_rejects(base: &Value, cases: Vec<(&str, Vec<Edit>)>) {
    validate_canonical_definition(base).assert_value();
    for (case, edits) in cases {
        assert!(
            validate_canonical_definition(&edited(base, &edits)).is_err(),
            "accepted a definition with {case}"
        );
    }
}

/// A ledger page read after `after`: one log line and one control record per position.
fn physical(after: u64, next: u64, head: u64) -> HistoryPage {
    serde_json::from_value(json!({
        "events": (after + 1..=next).map(|position| json!({
            "cursor": cursor_for(position),
            "event": {"kind": "safe_log", "line": position.to_string()}
        })).collect::<Vec<_>>(),
        "control": (after + 1..=next).map(|position| json!({
            "cursor": cursor_for(position), "visitId": format!("visit-{position}"),
            "node": "work", "mapIndices": [], "state": "entered"
        })).collect::<Vec<_>>(),
        "nextCursor": cursor_for(next),
        "headCursor": cursor_for(head),
        "complete": next == head,
        "finished": false,
        "observation": {"state": "active"}
    }))
    .assert_value()
}

/// Project `page`, read from range `index` after position `after`, as the host would serve it.
fn projected(
    timeline: &RunHistoryTimeline,
    (run, current): (&str, &str),
    (index, after): (usize, u64),
    page: HistoryPage,
) -> Value {
    timeline
        .page(
            TimelinePageRequest {
                run_id: &id(run),
                current_part: &id(current),
                offset: (index, cursor_for(after)),
                head: None,
            },
            page,
        )
        .assert_value()
}

/// The whole history of a run that was never continued, read in one page.
fn single_part_page() -> Value {
    projected(
        &timeline(1, vec![range(ROOT, 0, 2)]),
        (ROOT, ROOT),
        (0, 0),
        physical(0, 2, 2),
    )
}

/// The first of two surviving ranges, read up to the cut that discarded its later events.
fn retained_page() -> Value {
    projected(
        &timeline(2, vec![range(RETAINED, 2, 4), range(CURRENT, 0, 3)]),
        (ROOT, CURRENT),
        (0, 2),
        physical(2, 6, 6),
    )
}

/// The only surviving range of a run whose next execution is still queued.
fn page_before_a_queued_head() -> Value {
    projected(
        &timeline(2, vec![range(RETAINED, 0, 2)]),
        (ROOT, CURRENT),
        (0, 0),
        physical(0, 3, 3),
    )
}

/// The empty, caught-up position of that queued execution, which has no ledger yet.
fn queued_head_page() -> Value {
    projected(
        &timeline(2, vec![range(RETAINED, 0, 2)]),
        (ROOT, CURRENT),
        (1, 0),
        physical(0, 0, 0),
    )
}

/// The first half of a part: its ledger holds four events and the page stops after two.
fn partial_page() -> Value {
    projected(
        &timeline(1, vec![range(ROOT, 0, 4)]),
        (ROOT, ROOT),
        (0, 0),
        physical(0, 2, 4),
    )
}

/// A continuation's page: position 1 replays imported state and position 2 is a vector copied
/// from the predecessor, so the viewer receives both outside the part's own events.
fn page_with_imported_records() -> Value {
    let mut page = physical(0, 4, 4);
    page.events[0]["event"] = json!({"kind": "prior_execution"});
    page.events[1]["event"] = json!({"kind": "vector", "vector": {"runId": RETAINED}});
    projected(
        &timeline(2, vec![range(RETAINED, 0, 2), range(CURRENT, 0, 4)]),
        (ROOT, CURRENT),
        (1, 0),
        page,
    )
}

/// The last page of a run whose runtime was lost, with evidence at both of its positions.
fn failed_page() -> Value {
    let mut page = physical(0, 2, 2);
    page.finished = true;
    page.observation =
        serde_json::from_value(json!({"state": "incomplete", "code": "runtime_unavailable"}))
            .assert_value();
    page.runtime_failure = Some(
        serde_json::from_value(json!({
            "atCursor": "v2:2", "reason": "runtime_lost",
            "context": {
                "primary": {"message": "controller lost", "cursor": "v2:2"},
                "recorded": [{"message": "worker failed", "cursor": "v2:1"}]
            }
        }))
        .assert_value(),
    );
    projected(
        &timeline(1, vec![range(ROOT, 0, 2)]),
        (ROOT, ROOT),
        (0, 0),
        page,
    )
}

/// Check `page` as the answer to a reader that addressed `run` and resumed after `after`.
fn check_page(
    page: &Value,
    (run, after): (&str, Option<&str>),
) -> Result<(), RunHistoryContractError> {
    let after = after.map(Cursor::new);
    validate_canonical_page(page, (&id(run), after.as_ref()))
}

#[track_caller]
fn assert_page_rejects(base: &Value, asked: (&str, Option<&str>), cases: Vec<(&str, Vec<Edit>)>) {
    check_page(base, asked).assert_value();
    for (case, edits) in cases {
        assert!(
            check_page(&edited(base, &edits), asked).is_err(),
            "accepted a page with {case}"
        );
    }
}

#[test]
fn canonical_timelines_return_the_stamped_selection_and_reject_malformed_stamps() {
    let stamped = timeline(3, vec![range(RETAINED, 2, 4), range(CURRENT, 0, 1)]);
    let mut row = json!({"runId": ROOT, "partId": CURRENT, "currentPartId": CURRENT});
    stamped.stamp(&mut row).assert_value();
    let accepted = validate_canonical_timeline(&row).assert_value();
    assert_eq!(accepted.revision, stamped.revision);
    assert_eq!(json!(accepted.ranges), json!(stamped.ranges));

    let cases = vec![
        ("no revision", vec![unset("/historyRevision")]),
        ("revision zero", vec![set("/historyRevision", 0)]),
        ("no ranges", vec![unset("/ledgerRanges")]),
        (
            "an unknown range field",
            vec![set("/ledgerRanges/0/nearestCursor", "v2:3")],
        ),
        ("an empty selection", vec![set("/ledgerRanges", json!([]))]),
        (
            "one part selected twice",
            vec![set("/ledgerRanges/1/partId", RETAINED)],
        ),
        (
            "a range that ends before it starts",
            vec![set("/ledgerRanges/0/throughCursor", "v2:1")],
        ),
        (
            "a run ID that is not a UUIDv7",
            vec![set("/runId", "run-1")],
        ),
        ("no part ID", vec![unset("/partId")]),
        (
            "a current part that is not a UUIDv7",
            vec![set("/currentPartId", "current")],
        ),
        (
            "a range part that is not a UUIDv7",
            vec![set("/ledgerRanges/0/partId", "retained")],
        ),
        (
            "a range start with a leading zero",
            vec![set("/ledgerRanges/0/afterCursor", "v2:02")],
        ),
        (
            "a range end with a leading zero",
            vec![set("/ledgerRanges/0/throughCursor", "v2:04")],
        ),
    ];
    for (case, edits) in cases {
        assert!(
            validate_canonical_timeline(&edited(&row, &edits)).is_err(),
            "accepted a timeline with {case}"
        );
    }
}

#[tokio::test]
async fn canonical_definitions_accept_single_resumed_and_queued_heads() {
    let single = single_part_definition().await;
    assert_eq!(single["parts"], json!([ROOT]));
    assert_eq!(single["cursor"], at(ROOT, 0));
    validate_canonical_definition(&single).assert_value();

    let resumed = resumed_definition().await;
    assert_eq!(resumed["parts"], json!([RETAINED, CURRENT]));
    assert_eq!(resumed["history"]["initialCursor"], at(RETAINED, 2));
    assert_eq!(resumed["cursor"], at(CURRENT, 1));
    validate_canonical_definition(&resumed).assert_value();

    // The queued execution is listed as the head although no range selects it yet.
    let queued = queued_head_definition().await;
    assert_eq!(queued["parts"], json!([RETAINED, CURRENT]));
    assert_eq!(queued["ledgerRanges"], json!([range(RETAINED, 2, 4)]));
    assert_eq!(queued["cursor"], at(CURRENT, 0));
    validate_canonical_definition(&queued).assert_value();
    // Once admitted it is still at its initial position until its first event is recorded.
    validate_canonical_definition(&edited(&queued, &[set("/phase", "admitted")])).assert_value();
}

#[tokio::test]
async fn canonical_definitions_reject_each_identity_and_cursor_violation() {
    assert_definition_rejects(
        &single_part_definition().await,
        vec![
            ("no surviving range", vec![set("/ledgerRanges", json!([]))]),
            ("no title", vec![unset("/title")]),
            ("a runtime without a size", vec![unset("/runtime/size")]),
            ("a part other than the head", vec![set("/partId", RETAINED)]),
            ("no part list", vec![unset("/parts")]),
            (
                "a part list that differs from the ranges",
                vec![set("/parts", json!([RETAINED, ROOT]))],
            ),
            (
                "a start that is not the first range's start",
                vec![set("/history/initialCursor", at(ROOT, 1))],
            ),
            ("a cursor without its part", vec![set("/cursor", "v2:0")]),
            (
                "a cursor in another part",
                vec![set("/cursor", at(RETAINED, 0))],
            ),
            (
                "a cursor with a leading zero",
                vec![set("/cursor", format!("{ROOT}@v2:00"))],
            ),
            (
                "a history cursor without its part",
                vec![set("/history/cursor", "v2:0")],
            ),
            (
                "a cursor beyond the head's surviving range",
                vec![set("/cursor", at(ROOT, 3))],
            ),
            (
                "a history cursor that differs from the cursor",
                vec![set("/history/cursor", at(ROOT, 1))],
            ),
            (
                "complete history before the run finished",
                vec![set("/history/complete", true)],
            ),
            ("another definition version", vec![set("/version", 2)]),
            ("unavailable history", vec![set("/historyAvailable", false)]),
        ],
    );
}

#[tokio::test]
async fn canonical_definitions_reject_queued_heads_that_already_ran() {
    // A head that has recorded an event is no longer queued.
    assert_definition_rejects(
        &resumed_definition().await,
        vec![("a queued head at v2:1", vec![set("/phase", "queued")])],
    );
    assert_definition_rejects(
        &queued_head_definition().await,
        vec![
            (
                "a queued head with a result",
                vec![set(
                    "/terminal",
                    json!({"status": "succeeded", "output": null}),
                )],
            ),
            (
                "a head beyond its initial position without a range",
                vec![
                    set("/cursor", at(CURRENT, 1)),
                    set("/history/cursor", at(CURRENT, 1)),
                ],
            ),
            (
                "a part list without the queued head",
                vec![set("/parts", json!([RETAINED]))],
            ),
        ],
    );
}

#[tokio::test]
async fn canonical_definitions_check_failure_evidence_against_the_head_part() {
    let failed = failed_definition(failure_evidence()).await;
    let primary = &failed["terminal"]["context"]["primary"];
    assert_eq!(primary["runCursor"], at(ROOT, 1));
    assert_eq!(primary["partId"], ROOT);
    assert!(
        failed["terminal"]["context"]["recorded"][1]
            .get("runCursor")
            .is_none()
    );
    assert_definition_rejects(
        &failed,
        vec![
            (
                "an evidence cursor that is not text",
                vec![set("/terminal/context/primary/cursor", 5)],
            ),
            (
                "an evidence cursor with a leading zero",
                vec![set("/terminal/context/primary/cursor", "v2:01")],
            ),
            (
                "an evidence link to another position",
                vec![set("/terminal/context/primary/runCursor", at(ROOT, 0))],
            ),
            (
                "recorded evidence owned by another part",
                vec![set("/terminal/context/recorded/0/partId", RETAINED)],
            ),
            (
                "verifier evidence linked into another part",
                vec![set(
                    "/runtimeFailure/context/verifiers/0/runCursor",
                    at(RETAINED, 1),
                )],
            ),
            (
                "a link on evidence that has no position",
                vec![set("/terminal/context/recorded/1/runCursor", at(ROOT, 0))],
            ),
            (
                "evidence beyond the head",
                vec![
                    set("/terminal/context/primary/cursor", "v2:9"),
                    set("/terminal/context/primary/runCursor", at(ROOT, 9)),
                ],
            ),
        ],
    );
    // Evidence without a primary cause or verifier results is checked the same way.
    let recorded_only = json!({"recorded": [{"message": "worker failed", "cursor": "v2:0"}]});
    assert_definition_rejects(
        &failed_definition(recorded_only).await,
        vec![(
            "recorded evidence linked to another position",
            vec![set(
                "/runtimeFailure/context/recorded/0/runCursor",
                at(ROOT, 1),
            )],
        )],
    );
}

#[test]
fn canonical_pages_accept_every_position_of_a_surviving_history() {
    let single = single_part_page();
    assert_eq!(single["nextCursor"], at(ROOT, 2));
    assert_eq!(single["complete"], true);
    // A first read, a reconnect with the public cursor and one with the part's own cursor.
    for after in [None, Some(at(ROOT, 0)), Some("v2:0".to_owned())] {
        check_page(&single, (ROOT, after.as_deref())).assert_value();
    }

    // A range that was cut hands the reader to the start of the next surviving range.
    let retained = retained_page();
    assert_eq!(retained["partHeadCursor"], "v2:4");
    assert_eq!(retained["nextCursor"], at(CURRENT, 0));
    assert_eq!(retained["headCursor"], at(CURRENT, 3));
    assert_eq!(retained["complete"], false);
    check_page(&retained, (ROOT, None)).assert_value();

    // Without a range for the queued execution the reader moves to its initial position.
    let before_queued = page_before_a_queued_head();
    assert_eq!(before_queued["nextCursor"], at(CURRENT, 0));
    assert_eq!(before_queued["headCursor"], at(CURRENT, 0));
    check_page(&before_queued, (ROOT, None)).assert_value();
    let queued = queued_head_page();
    assert_eq!(queued["partId"], CURRENT);
    assert_eq!(queued["events"], json!([]));
    assert_eq!(queued["complete"], true);
    check_page(&queued, (ROOT, Some(at(CURRENT, 0).as_str()))).assert_value();

    // A page that stops before its part's head continues inside the same part.
    let partial = partial_page();
    assert_eq!(partial["nextCursor"], at(ROOT, 2));
    assert_eq!(partial["headCursor"], at(ROOT, 4));
    assert_eq!(partial["complete"], false);
    check_page(&partial, (ROOT, None)).assert_value();
    let rest = projected(
        &timeline(1, vec![range(ROOT, 0, 4)]),
        (ROOT, ROOT),
        (0, 2),
        physical(2, 4, 4),
    );
    for after in [at(ROOT, 2), "v2:2".to_owned()] {
        check_page(&rest, (ROOT, Some(after.as_str()))).assert_value();
    }
}

#[test]
fn canonical_pages_reject_windows_outside_the_surviving_ranges() {
    assert_page_rejects(
        &single_part_page(),
        (ROOT, None),
        vec![
            ("no history revision", vec![unset("/historyRevision")]),
            (
                "no next position in the part",
                vec![unset("/partNextCursor")],
            ),
            ("a head without its part", vec![set("/headCursor", "v2:2")]),
            (
                "a head in another part",
                vec![set("/headCursor", at(RETAINED, 2))],
            ),
            (
                "a head behind the current part's range",
                vec![set("/headCursor", at(ROOT, 1))],
            ),
            (
                "a next position with a leading zero",
                vec![set("/partNextCursor", "v2:02")],
            ),
            (
                "a part head with a leading zero",
                vec![set("/partHeadCursor", "v2:02")],
            ),
            (
                "a next position beyond the part's head",
                vec![set("/partNextCursor", "v2:3")],
            ),
            (
                "a part head beyond the surviving range",
                vec![set("/partHeadCursor", "v2:3")],
            ),
            (
                "a next cursor that differs from the part's next position",
                vec![set("/nextCursor", at(ROOT, 1))],
            ),
            (
                "an incomplete flag at the run's head",
                vec![set("/complete", false)],
            ),
            ("an unknown page field", vec![set("/nearestCursor", "v2:1")]),
            (
                "more events than one replay page holds",
                vec![
                    set("/ledgerRanges/0/throughCursor", "v2:300"),
                    set("/partHeadCursor", "v2:300"),
                    set("/partNextCursor", "v2:300"),
                    set("/headCursor", at(ROOT, 300)),
                    set("/nextCursor", at(ROOT, 300)),
                ],
            ),
        ],
    );
    assert_page_rejects(
        &retained_page(),
        (ROOT, None),
        vec![
            (
                "a finished flag before the current part",
                vec![set("/finished", true)],
            ),
            (
                "a next cursor that stays in the exhausted range",
                vec![set("/nextCursor", at(RETAINED, 4))],
            ),
        ],
    );
    assert_page_rejects(
        &page_before_a_queued_head(),
        (ROOT, None),
        vec![(
            "a next cursor that stays behind the queued head",
            vec![set("/nextCursor", at(RETAINED, 2))],
        )],
    );
    assert_page_rejects(
        &partial_page(),
        (ROOT, None),
        vec![
            (
                "a next cursor at the head of an unfinished page",
                vec![set("/nextCursor", at(ROOT, 4))],
            ),
            (
                "a complete flag before the part's head",
                vec![set("/complete", true)],
            ),
        ],
    );
    assert_page_rejects(
        &queued_head_page(),
        (ROOT, Some(at(CURRENT, 0).as_str())),
        vec![(
            "events in a part that has no surviving range",
            vec![set("/partHeadCursor", "v2:1")],
        )],
    );
}

#[test]
fn canonical_pages_reject_answers_to_a_different_request() {
    let single = single_part_page();
    for (case, run, after) in [
        ("a later position", ROOT, at(ROOT, 1)),
        ("another part's ledger", CURRENT, "v2:0".to_owned()),
    ] {
        assert!(
            check_page(&single, (run, Some(after.as_str()))).is_err(),
            "accepted the first page for {case}"
        );
    }
    // A first read starts at the first surviving range, never at the queued head.
    assert!(check_page(&queued_head_page(), (ROOT, None)).is_err());

    // The remaining cases echo the requested position, so only the window itself is wrong.
    let cases = [
        (
            "a requested position with a leading zero",
            format!("{ROOT}@v2:00"),
            edited(&single, &[set("/partAfterCursor", "v2:00")]),
        ),
        (
            "a next position behind the requested one",
            at(ROOT, 2),
            edited(
                &single,
                &[
                    set("/partAfterCursor", "v2:2"),
                    set("/partNextCursor", "v2:1"),
                ],
            ),
        ),
        (
            "a part that is neither surviving nor current",
            at(CURRENT, 0),
            edited(&single, &[set("/partId", CURRENT)]),
        ),
        (
            "a position the rewind discarded",
            at(RETAINED, 1),
            edited(&retained_page(), &[set("/partAfterCursor", "v2:1")]),
        ),
    ];
    for (case, after, page) in cases {
        assert!(
            check_page(&page, (ROOT, Some(after.as_str()))).is_err(),
            "accepted a page with {case}"
        );
    }
}

#[test]
fn canonical_pages_reject_records_that_do_not_belong_to_the_part() {
    let single = single_part_page();
    let events = single["events"].as_array().assert_value().clone();
    let control = single["control"].as_array().assert_value().clone();
    assert_eq!(events.len(), 2);
    assert_eq!(control[1]["runCursor"], at(ROOT, 2));
    assert_page_rejects(
        &single,
        (ROOT, None),
        vec![
            ("an event without a cursor", vec![unset("/events/0/cursor")]),
            (
                "an event cursor with a leading zero",
                vec![set("/events/0/cursor", "v2:01")],
            ),
            (
                "one position recorded twice",
                vec![
                    set("/events/1/cursor", "v2:1"),
                    set("/events/1/runCursor", at(ROOT, 1)),
                ],
            ),
            ("an event without a part", vec![unset("/events/0/partId")]),
            (
                "an event of another part",
                vec![set("/events/0/partId", RETAINED)],
            ),
            (
                "an event without a public cursor",
                vec![unset("/events/0/runCursor")],
            ),
            (
                "an event linked to another position",
                vec![set("/events/0/runCursor", at(ROOT, 2))],
            ),
            (
                "a position without its event",
                vec![set("/events", vec![events[0].clone()])],
            ),
            (
                "a control cursor with a leading zero",
                vec![set("/control/0/cursor", "v2:01")],
            ),
            (
                "control records out of order",
                vec![set(
                    "/control",
                    vec![control[1].clone(), control[0].clone()],
                )],
            ),
            (
                "a control record without a part",
                vec![unset("/control/0/partId")],
            ),
            (
                "a control record of another part",
                vec![set("/control/0/partId", RETAINED)],
            ),
            (
                "a control record without a public cursor",
                vec![unset("/control/0/runCursor")],
            ),
            (
                "a control record linked to another position",
                vec![set("/control/0/runCursor", at(ROOT, 2))],
            ),
            (
                "a control record at a position without an event",
                vec![
                    set("/control/1/cursor", "v2:9"),
                    set("/control/1/runCursor", at(ROOT, 9)),
                ],
            ),
        ],
    );
}

#[test]
fn canonical_pages_restore_imported_and_omitted_records_before_checking_the_sequence() {
    let imported = page_with_imported_records();
    assert_eq!(imported["imports"][0]["runCursor"], at(CURRENT, 1));
    assert_eq!(imported["omittedCursors"], json!(["v2:2"]));
    assert_eq!(imported["events"][0]["cursor"], "v2:3");
    assert_eq!(imported["importedControl"][1]["cursor"], "v2:2");
    assert_eq!(imported["control"][0]["cursor"], "v2:3");
    assert_page_rejects(
        &imported,
        (ROOT, Some(at(CURRENT, 0).as_str())),
        vec![
            (
                "imports that are not a list",
                vec![set("/imports", json!({}))],
            ),
            (
                "an import of another part",
                vec![set("/imports/0/partId", RETAINED)],
            ),
            (
                "omitted positions that are not a list",
                vec![set("/omittedCursors", "v2:2")],
            ),
            (
                "an omitted position with a leading zero",
                vec![set("/omittedCursors/0", "v2:02")],
            ),
            // Without it position 2 is a gap between the import and the part's own events.
            (
                "an unlisted omitted position",
                vec![unset("/omittedCursors")],
            ),
            (
                "imported control that is not a list",
                vec![set("/importedControl", 7)],
            ),
            (
                "imported control without a cursor",
                vec![unset("/importedControl/0/cursor")],
            ),
            (
                "an imported control cursor with a leading zero",
                vec![set("/importedControl/0/cursor", "v2:01")],
            ),
            (
                "imported control of another part",
                vec![set("/importedControl/0/partId", RETAINED)],
            ),
            (
                "imported control that names no node",
                vec![unset("/importedControl/0/node")],
            ),
        ],
    );
}

#[test]
fn canonical_pages_check_runtime_failure_evidence_against_the_part() {
    let failed = failed_page();
    assert_eq!(failed["runtimeFailure"]["runCursor"], at(ROOT, 2));
    assert_eq!(
        failed["runtimeFailure"]["context"]["recorded"][0]["runCursor"],
        at(ROOT, 1)
    );
    assert_page_rejects(
        &failed,
        (ROOT, None),
        vec![
            (
                "evidence linked to another position",
                vec![set(
                    "/runtimeFailure/context/primary/runCursor",
                    at(ROOT, 1),
                )],
            ),
            (
                "evidence beyond the part's head",
                vec![
                    set("/runtimeFailure/context/recorded/0/cursor", "v2:9"),
                    set("/runtimeFailure/context/recorded/0/runCursor", at(ROOT, 9)),
                ],
            ),
            (
                "a runtime failure on an unfinished run",
                vec![set("/finished", false)],
            ),
        ],
    );
}
