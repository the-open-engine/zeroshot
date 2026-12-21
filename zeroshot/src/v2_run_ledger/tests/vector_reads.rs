//! Vector reads at their limits: refused page sizes, runs without entries, histories longer
//! than one replay page, an index that contradicts the record, and ledgers without an index.

use openengine_cluster_protocol::{
    RunVector, RunVectorContent, RunVectorParams, RunVectorsParams, VectorId,
};

use super::super::vectors::{FullVectorPage, inherit, list, list_full, show};
use super::super::{
    AppendResult, MAX_REPLAY_EVENTS, RunSummary, SnapshotAndTail, StoredRun, vector_event,
};
use super::*;

/// Replays a real record, optionally with a scripted vector index or a replay that never
/// advances, and answers `owned_continuation` with the trait's replay instead of an index.
struct Scripted {
    record: FakeRunLedger,
    index: Option<&'static str>,
    stalled: bool,
}

impl Scripted {
    fn new() -> Self {
        Self {
            record: FakeRunLedger::new(),
            index: None,
            stalled: false,
        }
    }
}

#[async_trait::async_trait]
impl RunLedger for Scripted {
    async fn create_or_get(&self, _: CreateRun) -> Result<CreateRunOutcome, RunLedgerError> {
        Err(RunLedgerError::Storage)
    }
    async fn get(&self, _: &RunId) -> Result<Option<StoredRun>, RunLedgerError> {
        Err(RunLedgerError::Storage)
    }
    async fn get_by_submission_key(
        &self,
        _: &IdempotencyKey,
    ) -> Result<Option<StoredRun>, RunLedgerError> {
        Err(RunLedgerError::Storage)
    }
    async fn list(&self) -> Result<Vec<RunSummary>, RunLedgerError> {
        Err(RunLedgerError::Storage)
    }
    async fn append(&self, _: &RunId, _: Vec<RunEvent>) -> Result<AppendResult, RunLedgerError> {
        Err(RunLedgerError::Storage)
    }
    async fn request_force_stop(&self, _: &RunId) -> Result<AppendResult, RunLedgerError> {
        Err(RunLedgerError::Storage)
    }
    async fn request_suspend(&self, _: &RunId) -> Result<AppendResult, RunLedgerError> {
        Err(RunLedgerError::Storage)
    }
    async fn vector_cursor(&self, run_id: &RunId, id: &VectorId) -> Result<Cursor, RunLedgerError> {
        match self.index {
            Some(cursor) => Ok(Cursor::new(cursor)),
            None => self.record.vector_cursor(run_id, id).await,
        }
    }
    async fn snapshot_and_tail(
        &self,
        run_id: &RunId,
        after: Option<&Cursor>,
    ) -> Result<SnapshotAndTail, RunLedgerError> {
        let mut tail = self.record.snapshot_and_tail(run_id, after).await?;
        if self.stalled {
            tail.events.clear();
        }
        Ok(tail)
    }
}

fn page_request(run: &RunId, after: Option<VectorId>, limit: Option<u32>) -> RunVectorsParams {
    RunVectorsParams {
        part_id: None,
        run_id: run.clone(),
        after,
        limit,
    }
}

fn entry_request(run: &RunId, id: &VectorId) -> RunVectorParams {
    RunVectorParams {
        part_id: None,
        run_id: run.clone(),
        id: id.clone(),
    }
}

/// An entry that leaves the run's state untouched.
fn entry(author: &RunId) -> RunEvent {
    vector_event(
        author,
        RunVectorContent::Suspension {
            reason: openengine_cluster_protocol::VectorSuspensionReason::Command,
            node: NodeName::new("next").assert_value(),
        },
    )
    .assert_value()
}

fn continuation(author: &RunId, resumed_from: &RunId) -> RunEvent {
    vector_event(
        author,
        RunVectorContent::Continuation {
            checkpoint_id: None,
            history_through: None,
            resumed_from: resumed_from.clone(),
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

async fn append_log_lines(ledger: &dyn RunLedger, run: &RunId, lines: usize) {
    let mut remaining = lines;
    while remaining > 0 {
        let batch = remaining.min(64);
        ledger
            .append(run, (0..batch).map(|_| safe_log(None)).collect())
            .await
            .assert_value();
        remaining -= batch;
    }
}

#[tokio::test]
async fn vector_pages_refuse_limits_outside_one_through_one_hundred() {
    let ledger = FakeRunLedger::new();
    let run = RunId::new("limits");
    ledger
        .create_or_get(create(run.as_str(), "limits", 'a'))
        .await
        .assert_value();
    ledger.append(&run, vec![entry(&run)]).await.assert_value();
    let refused = RunLedgerError::InvalidEvent("vector limit must be 1 through 100");
    for limit in [0, 101] {
        assert_eq!(
            list_full(&ledger, page_request(&run, None, Some(limit))).await,
            Err(refused.clone()),
            "full page of {limit}"
        );
        assert_eq!(
            list(&ledger, page_request(&run, None, Some(limit))).await,
            Err(refused.clone()),
            "summary page of {limit}"
        );
    }
    for limit in [1, 100] {
        assert_eq!(
            list_full(&ledger, page_request(&run, None, Some(limit)))
                .await
                .assert_value()
                .vectors
                .len(),
            1,
            "full page of {limit}"
        );
    }
}

async fn read_a_run_without_entries(ledger: &dyn RunLedger) {
    let run = RunId::new("quiet");
    ledger
        .create_or_get(create(run.as_str(), "quiet", 'a'))
        .await
        .assert_value();
    assert_eq!(
        list_full(ledger, page_request(&run, None, None)).await,
        Ok(FullVectorPage {
            run_id: run.clone(),
            vectors: Vec::new(),
            next_after: None,
        })
    );
    let summary = list(ledger, page_request(&run, None, None))
        .await
        .assert_value();
    assert_eq!(summary.run_id, run);
    assert_eq!(summary.part_id, run);
    assert!(summary.vectors.is_empty());
    assert_eq!(summary.next_after, None);

    let never_recorded = vector_of(&entry(&run)).id;
    assert_eq!(
        list_full(
            ledger,
            page_request(&run, Some(never_recorded.clone()), None)
        )
        .await,
        Err(RunLedgerError::VectorNotFound)
    );
    assert_eq!(
        show(ledger, entry_request(&run, &never_recorded)).await,
        Err(RunLedgerError::VectorNotFound)
    );

    let unknown = RunId::new("unknown");
    assert_eq!(
        list_full(ledger, page_request(&unknown, None, None)).await,
        Err(RunLedgerError::RunNotFound)
    );
    assert_eq!(
        list(ledger, page_request(&unknown, None, None)).await,
        Err(RunLedgerError::RunNotFound)
    );
    assert_eq!(
        show(ledger, entry_request(&unknown, &never_recorded)).await,
        Err(RunLedgerError::RunNotFound)
    );
}

#[tokio::test]
async fn fake_runs_without_entries_read_as_an_empty_page_and_unknown_runs_are_refused() {
    read_a_run_without_entries(&FakeRunLedger::new()).await;
}

#[tokio::test]
async fn sqlite_runs_without_entries_read_as_an_empty_page_and_unknown_runs_are_refused() {
    read_a_run_without_entries(&SqliteRunLedger::open_in_memory().assert_value()).await;
}

async fn read_entries_separated_by_more_than_one_replay_page(ledger: &dyn RunLedger) {
    let run = RunId::new("long");
    ledger
        .create_or_get(create(run.as_str(), "long", 'a'))
        .await
        .assert_value();
    append_log_lines(ledger, &run, MAX_REPLAY_EVENTS + 44).await;
    let first = entry(&run);
    ledger
        .append(&run, vec![first.clone()])
        .await
        .assert_value();
    append_log_lines(ledger, &run, MAX_REPLAY_EVENTS).await;
    let last = entry(&run);
    ledger.append(&run, vec![last.clone()]).await.assert_value();
    let (first, last) = (vector_of(&first), vector_of(&last));

    let page = list_full(ledger, page_request(&run, None, Some(1)))
        .await
        .assert_value();
    assert_eq!(page.vectors, vec![first.clone()]);
    assert_eq!(page.next_after, Some(first.id.clone()));

    let rest = list_full(ledger, page_request(&run, page.next_after, Some(1)))
        .await
        .assert_value();
    assert_eq!(rest.vectors, vec![last.clone()]);
    assert_eq!(rest.next_after, None);

    let both = list_full(ledger, page_request(&run, None, None))
        .await
        .assert_value();
    assert_eq!(both.vectors, vec![first, last]);
    assert_eq!(both.next_after, None);
}

#[tokio::test]
async fn fake_vector_pages_read_past_replay_pages_that_hold_no_entry() {
    read_entries_separated_by_more_than_one_replay_page(&FakeRunLedger::new()).await;
}

#[tokio::test]
async fn sqlite_vector_pages_read_past_replay_pages_that_hold_no_entry() {
    read_entries_separated_by_more_than_one_replay_page(
        &SqliteRunLedger::open_in_memory().assert_value(),
    )
    .await;
}

#[tokio::test]
async fn showing_an_entry_refuses_an_index_that_contradicts_the_record() {
    let mut ledger = Scripted::new();
    let run = RunId::new("indexed");
    ledger
        .record
        .create_or_get(create(run.as_str(), "indexed", 'a'))
        .await
        .assert_value();
    let (wanted, other) = (entry(&run), entry(&run));
    ledger
        .record
        .append(&run, vec![safe_log(None), wanted.clone(), other])
        .await
        .assert_value();
    let wanted = vector_of(&wanted);

    // The record holds a log line at v2:1, the wanted entry at v2:2 and another entry at v2:3.
    for (index, expected) in [
        ("not-a-cursor", RunLedgerError::InvalidCursor),
        ("v2:0", RunLedgerError::Corrupt),
        ("v2:1", RunLedgerError::Corrupt),
        ("v2:3", RunLedgerError::Corrupt),
        ("v2:4", RunLedgerError::Corrupt),
        ("v2:9", RunLedgerError::CursorAhead),
    ] {
        ledger.index = Some(index);
        assert_eq!(
            show(&ledger, entry_request(&run, &wanted.id)).await,
            Err(expected),
            "index answering {index}"
        );
    }
    for index in [Some("v2:2"), None] {
        ledger.index = index;
        assert_eq!(
            show(&ledger, entry_request(&run, &wanted.id)).await,
            Ok(wanted.clone()),
            "index answering {index:?}"
        );
    }
}

#[tokio::test]
async fn ledgers_without_a_continuation_index_replay_the_record_for_their_own_continuation() {
    let mut ledger = Scripted::new();
    let (origin, predecessor, run) = (
        RunId::new("origin"),
        RunId::new("predecessor"),
        RunId::new("successor"),
    );
    assert_eq!(
        ledger.owned_continuation(&run).await,
        Err(RunLedgerError::RunNotFound)
    );
    ledger
        .record
        .create_or_get(create(run.as_str(), "successor", 'a'))
        .await
        .assert_value();
    assert_eq!(ledger.owned_continuation(&run).await, Ok(None));

    // An inherited continuation and an own entry of another kind are not this part's receipt,
    // however many replay pages follow them.
    ledger
        .record
        .append(&run, vec![continuation(&predecessor, &origin), entry(&run)])
        .await
        .assert_value();
    append_log_lines(&ledger.record, &run, MAX_REPLAY_EVENTS + 10).await;
    assert_eq!(ledger.owned_continuation(&run).await, Ok(None));

    let own = continuation(&run, &predecessor);
    ledger
        .record
        .append(&run, vec![own.clone(), continuation(&run, &origin)])
        .await
        .assert_value();
    let own = vector_of(&own);
    assert_eq!(ledger.owned_continuation(&run).await, Ok(Some(own.clone())));
    assert_eq!(ledger.record.owned_continuation(&run).await, Ok(Some(own)));

    // A replay that returns no events before the head cannot make progress.
    ledger.stalled = true;
    assert_eq!(
        ledger.owned_continuation(&run).await,
        Err(RunLedgerError::Corrupt)
    );
}

#[tokio::test]
async fn inheriting_the_record_refuses_a_missing_predecessor_or_successor() {
    let (source, destination, elsewhere) = (
        FakeRunLedger::new(),
        FakeRunLedger::new(),
        FakeRunLedger::new(),
    );
    let (predecessor, successor) = (RunId::new("predecessor"), RunId::new("successor"));
    destination
        .create_or_get(create(successor.as_str(), "successor", 'b'))
        .await
        .assert_value();

    // The predecessor is unknown to the source: nothing reaches the successor.
    assert_eq!(
        inherit(
            &source,
            &destination,
            (&predecessor, &successor),
            (None, None)
        )
        .await,
        Err(RunLedgerError::RunNotFound)
    );
    assert!(
        list_full(&destination, page_request(&successor, None, None))
            .await
            .assert_value()
            .vectors
            .is_empty()
    );

    // The successor is unknown to the destination, with and without entries to copy.
    source
        .create_or_get(create(predecessor.as_str(), "predecessor", 'a'))
        .await
        .assert_value();
    assert_eq!(
        inherit(
            &source,
            &elsewhere,
            (&predecessor, &successor),
            (None, None)
        )
        .await,
        Err(RunLedgerError::RunNotFound)
    );
    let copied = entry(&predecessor);
    source
        .append(&predecessor, vec![copied.clone()])
        .await
        .assert_value();
    assert_eq!(
        inherit(
            &source,
            &elsewhere,
            (&predecessor, &successor),
            (None, None)
        )
        .await,
        Err(RunLedgerError::RunNotFound)
    );

    let boundary = Cursor::new("v2:1");
    inherit(
        &source,
        &destination,
        (&predecessor, &successor),
        (None, Some(boundary.clone())),
    )
    .await
    .assert_value();
    let page = list_full(&destination, page_request(&successor, None, None))
        .await
        .assert_value();
    assert_eq!(page.vectors.len(), 2);
    assert_eq!(page.vectors[0], vector_of(&copied));
    assert_eq!(page.vectors[1].run_id, successor);
    assert_eq!(
        page.vectors[1].content,
        RunVectorContent::Continuation {
            checkpoint_id: None,
            history_through: Some(boundary),
            resumed_from: predecessor,
        }
    );
}
