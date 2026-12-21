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
    page.events[0]["event"] = json!({"kind": "prior_execution", "execution": {
        "origin_run_id":RETAINED, "occurrence":{"node":"work"}, "node_instance":1, "execution":1, "state":"Active"
    }});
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
fn canonical_timeline_exposes_only_the_revision() {
    let selection = timeline(3, vec![range(RETAINED, 2, 4), range(CURRENT, 0, 1)]);
    let mut row = json!({"runId": ROOT});
    selection.stamp(&mut row).assert_value();
    assert_eq!(
        validate_canonical_timeline(&row).assert_value(),
        selection.revision
    );
    assert!(row.get("ledgerRanges").is_none());
    for forbidden in ["partId", "currentPartId", "parts", "ledgerRanges"] {
        let mut invalid = row.clone();
        invalid[forbidden] = json!(CURRENT);
        assert!(validate_canonical_timeline(&invalid).is_err());
    }
}

#[tokio::test]
async fn v5_definitions_retain_state_and_hide_physical_identity() {
    for definition in [
        single_part_definition().await,
        resumed_definition().await,
        queued_head_definition().await,
        failed_definition(failure_evidence()).await,
    ] {
        validate_canonical_definition(&definition).assert_value();
        assert_eq!(definition["runId"], ROOT);
        assert_eq!(definition["version"], 2);
        let encoded = definition.to_string();
        assert!(!encoded.contains(CURRENT));
        assert!(!encoded.contains(RETAINED));
        assert_definition_rejects(
            &definition,
            vec![
                ("old version", vec![set("/version", 1)]),
                ("physical cursor", vec![set("/cursor", "v2:1")]),
                ("no revision", vec![unset("/historyRevision")]),
                ("a physical selector", vec![set("/partId", CURRENT)]),
                ("no definition position", vec![unset("/definitionPosition")]),
            ],
        );
    }
}

#[test]
fn v5_pages_validate_actual_timeline_projections() {
    for page in [
        single_part_page(),
        retained_page(),
        page_before_a_queued_head(),
        queued_head_page(),
        partial_page(),
        page_with_imported_records(),
        failed_page(),
    ] {
        assert!(
            check_page(&page, (ROOT, None)).is_ok(),
            "invalid projected page: {page}"
        );
        let encoded = page.to_string();
        assert!(!encoded.contains(CURRENT));
        assert!(!encoded.contains(RETAINED));
        let after = page["afterCursor"].as_str().assert_value();
        assert_page_rejects(
            &page,
            (ROOT, Some(after)),
            vec![
                ("old version", vec![set("/version", 1)]),
                ("foreign run", vec![set("/runId", CURRENT)]),
                ("raw next position", vec![set("/nextCursor", "v2:4")]),
                ("a physical range", vec![set("/ledgerRanges", json!([]))]),
            ],
        );
    }
}

#[test]
fn positions_remain_bound_to_the_run_and_surviving_prefix() {
    use crate::native_v2_observability::lineage::run_position;
    let selection = timeline(2, vec![range(RETAINED, 2, 4), range(CURRENT, 0, 3)]);
    let valid = run_position(&id(ROOT), &id(RETAINED), &cursor_for(3));
    assert!(selection.position(&id(ROOT), Some(valid)).is_some());
    for position in [
        run_position(&id(ROOT), &id(RETAINED), &cursor_for(5)),
        run_position(&id(CURRENT), &id(RETAINED), &cursor_for(3)),
        Cursor::new(at(RETAINED, 3)),
    ] {
        assert!(selection.position(&id(ROOT), Some(position)).is_none());
    }
}

#[tokio::test]
async fn public_projection_preserves_authored_json_even_with_private_field_names() {
    let authored = json!({"partId":CURRENT, "nested":{"currentPartId":RETAINED}, "empty":[], "null":null, "false":false});
    let mut private = part_definition(CURRENT, false).await;
    private["initialInput"] = authored.clone();
    let public = timeline(2, vec![range(CURRENT, 0, 0)])
        .definition(&id(ROOT), &id(CURRENT), private)
        .assert_value();
    assert_eq!(public["initialInput"], authored);
    validate_canonical_definition(&public).assert_value();
}
