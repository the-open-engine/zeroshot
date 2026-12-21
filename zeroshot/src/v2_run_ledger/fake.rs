//! Deterministic in-memory implementation of the native-v2 run ledger port.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use openengine_cluster_protocol::{Cursor, IdempotencyKey, RunId};

use super::{
    AppendResult, CreateRun, CreateRunOutcome, LedgerClock, RunEvent, RunLedger, RunLedgerError,
    RunSummary, SnapshotAndTail, StoredRun, StoredRunEvent, apply_stored_event, batch_recorded_at,
    cursor_for, cursor_sequence, prepare_event, system_clock, validate_create, MAX_REPLAY_BYTES,
    MAX_REPLAY_EVENTS,
};

#[derive(Clone)]
pub struct FakeRunLedger {
    inner: Arc<Mutex<State>>,
    clock: LedgerClock,
}

impl Default for FakeRunLedger {
    fn default() -> Self {
        Self {
            inner: Arc::default(),
            clock: system_clock(),
        }
    }
}

#[derive(Default)]
struct State {
    runs: BTreeMap<RunId, FakeRun>,
    submissions: BTreeMap<IdempotencyKey, RunId>,
}

struct FakeRun {
    stored: StoredRun,
    events: Vec<StoredRunEvent>,
    vector_cursors: BTreeMap<openengine_cluster_protocol::VectorId, Cursor>,
    steering_indices: Vec<usize>,
    continuation: Option<openengine_cluster_protocol::RunVector>,
}

impl FakeRunLedger {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Stamps recorded events from `clock` instead of the system wall clock.
    #[must_use]
    pub fn with_wall_clock(mut self, clock: LedgerClock) -> Self {
        self.clock = clock;
        self
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[async_trait]
impl RunLedger for FakeRunLedger {
    async fn create_or_get(&self, request: CreateRun) -> Result<CreateRunOutcome, RunLedgerError> {
        validate_create(&request)?;
        let mut state = self.state();
        if let Some(existing_id) = state.submissions.get(&request.submission_key) {
            let existing = &state
                .runs
                .get(existing_id)
                .ok_or(RunLedgerError::Corrupt)?
                .stored;
            if existing.submission_digest == request.submission_digest
                && existing.admitted.same_submission(&request.admitted)
            {
                return Ok(CreateRunOutcome::Existing(existing.clone()));
            }
            return Err(RunLedgerError::SubmissionConflict {
                existing_run_id: existing_id.clone(),
            });
        }
        if state.runs.contains_key(&request.run_id) {
            return Err(RunLedgerError::RunIdConflict);
        }
        let snapshot = super::RunSnapshot::admitted(request.run_id.clone(), &request.admitted)?;
        let stored = StoredRun {
            submission_key: request.submission_key.clone(),
            submission_digest: request.submission_digest,
            admitted: request.admitted,
            snapshot,
        };
        state
            .submissions
            .insert(request.submission_key, request.run_id.clone());
        state.runs.insert(
            request.run_id,
            FakeRun {
                stored: stored.clone(),
                events: Vec::new(),
                vector_cursors: BTreeMap::new(),
                steering_indices: Vec::new(),
                continuation: None,
            },
        );
        Ok(CreateRunOutcome::Created(stored))
    }

    async fn get(&self, run_id: &RunId) -> Result<Option<StoredRun>, RunLedgerError> {
        Ok(self.state().runs.get(run_id).map(|run| run.stored.clone()))
    }

    async fn get_by_submission_key(
        &self,
        submission_key: &openengine_cluster_protocol::IdempotencyKey,
    ) -> Result<Option<StoredRun>, RunLedgerError> {
        let state = self.state();
        Ok(state
            .submissions
            .get(submission_key)
            .and_then(|run_id| state.runs.get(run_id))
            .map(|run| run.stored.clone()))
    }

    async fn list(&self) -> Result<Vec<RunSummary>, RunLedgerError> {
        Ok(self
            .state()
            .runs
            .values()
            .map(|run| RunSummary::from(&run.stored.snapshot))
            .collect())
    }

    async fn append(
        &self,
        run_id: &RunId,
        events: Vec<RunEvent>,
    ) -> Result<AppendResult, RunLedgerError> {
        let mut state = self.state();
        let run = state
            .runs
            .get_mut(run_id)
            .ok_or(RunLedgerError::RunNotFound)?;
        append_locked(run, &self.clock, events)
    }

    async fn request_force_stop(&self, run_id: &RunId) -> Result<AppendResult, RunLedgerError> {
        let mut state = self.state();
        let run = state
            .runs
            .get_mut(run_id)
            .ok_or(RunLedgerError::RunNotFound)?;
        if run.stored.snapshot.force_stop_requested || run.stored.snapshot.terminal.is_some() {
            return Ok(AppendResult {
                snapshot: run.stored.snapshot.clone(),
                events: Vec::new(),
            });
        }
        append_locked(run, &self.clock, vec![RunEvent::ForceStopRequested])
    }

    async fn request_suspend(&self, run_id: &RunId) -> Result<AppendResult, RunLedgerError> {
        let mut state = self.state();
        let run = state
            .runs
            .get_mut(run_id)
            .ok_or(RunLedgerError::RunNotFound)?;
        match super::suspension_request_events(&run.stored)? {
            Some(events) => append_locked(run, &self.clock, events),
            None => Ok(AppendResult {
                snapshot: run.stored.snapshot.clone(),
                events: Vec::new(),
            }),
        }
    }

    async fn vector_cursor(
        &self,
        run_id: &RunId,
        id: &openengine_cluster_protocol::VectorId,
    ) -> Result<Cursor, RunLedgerError> {
        let state = self.state();
        let run = state.runs.get(run_id).ok_or(RunLedgerError::RunNotFound)?;
        run.vector_cursors
            .get(id)
            .cloned()
            .ok_or(RunLedgerError::VectorNotFound)
    }

    async fn owned_continuation(
        &self,
        run_id: &RunId,
    ) -> Result<Option<openengine_cluster_protocol::RunVector>, RunLedgerError> {
        let state = self.state();
        let run = state.runs.get(run_id).ok_or(RunLedgerError::RunNotFound)?;
        Ok(run.continuation.clone())
    }

    async fn steering_events(
        &self,
        run_id: &RunId,
        after: Option<&Cursor>,
    ) -> Result<Vec<StoredRunEvent>, RunLedgerError> {
        let state = self.state();
        let run = state.runs.get(run_id).ok_or(RunLedgerError::RunNotFound)?;
        let after = after.map_or(Ok(0), cursor_sequence)?;
        if after > cursor_sequence(&run.stored.snapshot.cursor)? {
            return Err(RunLedgerError::CursorAhead);
        }
        let first = run
            .steering_indices
            .partition_point(|index| (*index as u64) < after);
        let mut result = Vec::new();
        let mut bytes = 0;
        for index in run.steering_indices[first..].iter().take(MAX_REPLAY_EVENTS) {
            let event = &run.events[*index];
            let size = serde_json::to_vec(&event.event)
                .map_err(|_| RunLedgerError::Corrupt)?
                .len();
            if bytes + size > MAX_REPLAY_BYTES {
                break;
            }
            bytes += size;
            result.push(event.clone());
        }
        Ok(result)
    }

    async fn snapshot_and_tail(
        &self,
        run_id: &RunId,
        after: Option<&Cursor>,
    ) -> Result<SnapshotAndTail, RunLedgerError> {
        let state = self.state();
        let run = state.runs.get(run_id).ok_or(RunLedgerError::RunNotFound)?;
        let after = after.map_or(Ok(0), cursor_sequence)?;
        let current = cursor_sequence(&run.stored.snapshot.cursor)?;
        if after > current {
            return Err(RunLedgerError::CursorAhead);
        }
        Ok(SnapshotAndTail {
            snapshot: run.stored.snapshot.clone(),
            events: replay_page(&run.events, after)?,
        })
    }
}

fn replay_page(
    events: &[StoredRunEvent],
    after: u64,
) -> Result<Vec<StoredRunEvent>, RunLedgerError> {
    let after = usize::try_from(after).map_err(|_| RunLedgerError::CursorAhead)?;
    let mut page = Vec::new();
    let mut raw_bytes = 0;
    for stored in events.iter().skip(after).take(MAX_REPLAY_EVENTS) {
        let bytes = serde_json::to_vec(&stored.event)
            .map_err(|_| RunLedgerError::Corrupt)?
            .len();
        if raw_bytes + bytes > MAX_REPLAY_BYTES {
            break;
        }
        raw_bytes += bytes;
        page.push(stored.clone());
    }
    Ok(page)
}

fn append_locked(
    run: &mut FakeRun,
    clock: &LedgerClock,
    events: Vec<RunEvent>,
) -> Result<AppendResult, RunLedgerError> {
    if events.is_empty() {
        return Err(RunLedgerError::InvalidEvent("event batch is empty"));
    }
    let previous = run.events.last().and_then(|stored| stored.recorded_at);
    let recorded_at = Some(batch_recorded_at(clock, previous));
    let mut snapshot = run.stored.snapshot.clone();
    let mut sequence = cursor_sequence(&snapshot.cursor)?;
    let mut stored_events = Vec::with_capacity(events.len());
    for event in events {
        let event = prepare_event(&snapshot, event);
        sequence = sequence.checked_add(1).ok_or(RunLedgerError::Storage)?;
        let stored = StoredRunEvent {
            cursor: cursor_for(sequence),
            recorded_at,
            event,
        };
        apply_stored_event(&mut snapshot, &stored)?;
        stored_events.push(stored);
    }
    // The fake commits only after the whole batch validates, matching the durable adapter.
    for (offset, stored) in stored_events.iter().enumerate() {
        if run.continuation.is_none() {
            run.continuation =
                super::vectors::owned_continuation(&stored.event, &run.stored.snapshot.run_id)
                    .cloned();
        }
        if let RunEvent::Vector { vector } = &stored.event {
            if matches!(
                vector.content,
                openengine_cluster_protocol::RunVectorContent::Steer { .. }
                    | openengine_cluster_protocol::RunVectorContent::SteerReceipt { .. }
            ) {
                run.steering_indices.push(run.events.len() + offset);
            }
            run.vector_cursors
                .entry(vector.id.clone())
                .or_insert_with(|| stored.cursor.clone());
        }
    }
    run.events.extend(stored_events.iter().cloned());
    run.stored.snapshot = snapshot.clone();
    Ok(AppendResult {
        snapshot,
        events: stored_events,
    })
}
