//! Logical vector reads over a surviving timeline: history the ledger cannot back, entries of
//! another kind, and requests that lie beyond the first page of entries.

use std::sync::Arc;

use openengine_cluster_protocol::{
    IdempotencyKey, NodeName, PositiveInteger, RunId, RunVector, RunVectorContent, RunVectorParams,
    RunVectorsParams, Sha256Digest, UnixTimestampMillis, VectorId, VectorSuspensionReason,
};
use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::json;

use crate::native_v2_observability::history::timeline::{RunHistoryTimeline, SurvivingLedgerRange};
use crate::native_v2_observability::lineage::vectors::{list, select_request, show};
use crate::v2_run_ledger::fake::FakeRunLedger;
use crate::v2_run_ledger::{CreateRun, RunEvent, RunLedger, RunLedgerError, cursor_for, vector_event};

/// One surviving range per `(part, after, through)`.
fn timeline(ranges: &[(&RunId, u64, u64)]) -> RunHistoryTimeline {
    RunHistoryTimeline {
        revision: PositiveInteger::new(1).assert_value(),
        ranges: ranges
            .iter()
            .map(|(part, after, through)| SurvivingLedgerRange {
                part_id: (*part).clone(),
                after_cursor: cursor_for(*after),
                through_cursor: cursor_for(*through),
            })
            .collect(),
    }
}

async fn ledger_with(part: &RunId) -> Arc<FakeRunLedger> {
    let ledger = Arc::new(FakeRunLedger::new());
    ledger
        .create_or_get(CreateRun {
            run_id: part.clone(),
            submission_key: IdempotencyKey::new(part.as_str()).assert_value(),
            submission_digest: Sha256Digest::new("a".repeat(64)).assert_value(),
            admitted: crate::native_v2_runner::test_support::admitted(),
        })
        .await
        .assert_value();
    ledger
}

/// Every part of the timeline is read from the same ledger.
fn reader(
    ledger: &Arc<FakeRunLedger>,
) -> impl Fn(&RunId) -> Result<Arc<dyn RunLedger>, RunLedgerError> + '_ {
    move |_| Ok(ledger.clone() as Arc<dyn RunLedger>)
}

/// An entry that is not a request and leaves the run's state untouched.
fn note(part: &RunId) -> RunEvent {
    vector_event(
        part,
        RunVectorContent::Suspension {
            reason: VectorSuspensionReason::Command,
            node: NodeName::new("next").assert_value(),
        },
    )
    .assert_value()
}

fn request(part: &RunId) -> RunEvent {
    vector_event(
        part,
        RunVectorContent::Request {
            artifacts: Default::default(),
            values: Default::default(),
            node: NodeName::new("approval").assert_value(),
            text: "Approve the change?".to_owned(),
            signals: Default::default(),
            output: serde_json::from_value(json!({"kind": "record", "fields": {}})).assert_value(),
            expires_at: UnixTimestampMillis::new(1000).assert_value(),
        },
    )
    .assert_value()
}

fn vector_of(event: &RunEvent) -> RunVector {
    let RunEvent::Vector { vector } = event else {
        unreachable!()
    };
    vector.clone()
}

fn page_request(part: &RunId) -> RunVectorsParams {
    RunVectorsParams {
        run_id: part.clone(),
        part_id: None,
        after: None,
        limit: None,
    }
}

fn entry_request(part: &RunId, id: &VectorId) -> RunVectorParams {
    RunVectorParams {
        run_id: part.clone(),
        part_id: None,
        id: id.clone(),
    }
}

#[tokio::test]
async fn listing_refuses_a_timeline_that_claims_more_history_than_the_ledger_holds() {
    let part = RunId::new("part");
    let ledger = ledger_with(&part).await;
    let recorded = note(&part);
    ledger
        .append(&part, vec![recorded.clone()])
        .await
        .assert_value();

    let listed = list(
        &timeline(&[(&part, 0, 1)]),
        page_request(&part),
        reader(&ledger),
    )
    .await
    .assert_value();
    assert_eq!(
        listed
            .vectors
            .iter()
            .map(|vector| &vector.id)
            .collect::<Vec<_>>(),
        [&vector_of(&recorded).id]
    );
    assert_eq!(listed.next_after, None);

    // The ledger ends at v2:1; a range through v2:5 can never be read to its end.
    assert_eq!(
        list(
            &timeline(&[(&part, 0, 5)]),
            page_request(&part),
            reader(&ledger)
        )
        .await,
        Err(RunLedgerError::Corrupt)
    );
}

#[tokio::test]
async fn showing_an_entry_hides_discarded_records_and_fails_when_a_surviving_part_is_missing() {
    let [kept, lost] = ["kept", "lost"].map(RunId::new);
    let ledger = ledger_with(&kept).await;
    let (surviving, discarded) = (note(&kept), note(&kept));
    ledger
        .append(&kept, vec![surviving.clone(), discarded.clone()])
        .await
        .assert_value();
    let (surviving, discarded) = (vector_of(&surviving), vector_of(&discarded));

    // The timeline keeps the part through v2:1 only.
    let rewound = timeline(&[(&kept, 0, 1)]);
    assert_eq!(
        show(
            &rewound,
            entry_request(&kept, &surviving.id),
            reader(&ledger)
        )
        .await,
        Ok(surviving.clone())
    );
    assert_eq!(
        show(
            &rewound,
            entry_request(&kept, &discarded.id),
            reader(&ledger)
        )
        .await,
        Err(RunLedgerError::VectorNotFound)
    );

    // A surviving part without a ledger is an error, not an entry that was not found.
    assert_eq!(
        show(
            &timeline(&[(&lost, 0, 1), (&kept, 0, 1)]),
            entry_request(&kept, &surviving.id),
            reader(&ledger)
        )
        .await,
        Err(RunLedgerError::RunNotFound)
    );
}

#[tokio::test]
async fn selecting_a_request_by_id_refuses_an_entry_of_another_kind() {
    let part = RunId::new("part");
    let ledger = ledger_with(&part).await;
    let (other, question) = (note(&part), request(&part));
    ledger
        .append(&part, vec![other.clone(), question.clone()])
        .await
        .assert_value();
    let (other, question) = (vector_of(&other).id, vector_of(&question).id);
    let surviving = timeline(&[(&part, 0, 2)]);

    assert_eq!(
        select_request(&surviving, Some(other), reader(&ledger)).await,
        Err(RunLedgerError::VectorNotFound)
    );
    assert_eq!(
        select_request(&surviving, Some(question.clone()), reader(&ledger)).await,
        Ok((part, question))
    );
}

#[tokio::test]
async fn the_latest_request_is_found_beyond_the_first_page_of_entries() {
    let part = RunId::new("part");
    let ledger = ledger_with(&part).await;
    ledger
        .append(&part, (0..100).map(|_| note(&part)).collect())
        .await
        .assert_value();
    let question = request(&part);
    ledger
        .append(&part, vec![question.clone()])
        .await
        .assert_value();
    let question = vector_of(&question).id;

    // One page holds 100 entries; the request is the 101st.
    assert_eq!(
        select_request(&timeline(&[(&part, 0, 101)]), None, reader(&ledger)).await,
        Ok((part.clone(), question))
    );
    // A rewind to v2:100 discards the request: nothing is left to answer.
    assert_eq!(
        select_request(&timeline(&[(&part, 0, 100)]), None, reader(&ledger)).await,
        Err(RunLedgerError::VectorNotFound)
    );
}
