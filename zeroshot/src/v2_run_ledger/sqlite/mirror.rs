//! Incremental, read-only observation of a private worker. The coordinator
//! derives its snapshot from the same validated events as the source ledger.
//! Each page advances the snapshot and durable replay cursor atomically.

use super::*;
use crate::native_v2_contract::AdmittedRun;
use crate::v2_run_ledger::RunPhase;
use openengine_cluster_protocol::Sha256Digest;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Page {
    run_id: RunId,
    submission_key: IdempotencyKey,
    submission_digest: Sha256Digest,
    after: u64,
    head: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    admitted: Option<AdmittedRun>,
    events: Vec<StoredRunEvent>,
}

impl SqliteRunLedger {
    pub(crate) async fn mirror_cursor(&self, id: &RunId) -> Result<u64, RunLedgerError> {
        let id = id.clone();
        self.with_connection(move |connection| {
            let cursor = connection
                .query_row(
                    "SELECT cursor FROM v2_runs WHERE run_id = ?1",
                    [id.as_str()],
                    |row| row.get::<_, u64>(0),
                )
                .optional()
                .map_err(sqlite_error)?;
            Ok(cursor.unwrap_or(0))
        })
        .await
    }

    pub(crate) async fn export_page(
        &self,
        id: &RunId,
        after: u64,
    ) -> Result<Option<Value>, RunLedgerError> {
        let run_id = id.clone();
        let recorded_at = self.recorded_at;
        self.with_connection(move |connection| {
            // Pin the high-water mark and replay to one read snapshot without
            // deserializing the entire admission on every live poll.
            let tx = connection.transaction().map_err(sqlite_error)?;
            let header = tx
                .query_row(
                    "SELECT submission_key, submission_digest, cursor FROM v2_runs WHERE run_id = ?1",
                    [run_id.as_str()],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, u64>(2)?,
                        ))
                    },
                )
                .optional()
                .map_err(sqlite_error)?;
            let Some((key, digest, head)) = header else {
                return Ok(None);
            };
            if after > head {
                return Err(RunLedgerError::CursorAhead);
            }
            let admitted = if after == 0 {
                let run = load_by_id(&tx, &run_id)?.ok_or(RunLedgerError::Corrupt)?;
                if run.submission_key.as_str() != key || run.submission_digest.as_str() != digest {
                    return Err(RunLedgerError::Corrupt);
                }
                Some(run.admitted)
            } else {
                None
            };
            let events = event_page(&tx, recorded_at, &run_id, after)?;
            tx.commit().map_err(sqlite_error)?;
            let page = Page {
                run_id,
                submission_key: IdempotencyKey::new(key).map_err(|_| RunLedgerError::Corrupt)?,
                submission_digest: Sha256Digest::new(digest).map_err(|_| RunLedgerError::Corrupt)?,
                after,
                head,
                admitted,
                events,
            };
            serde_json::to_value(page).map(Some).map_err(|_| RunLedgerError::Corrupt)
        }).await
    }

    pub(crate) async fn import_page(
        &self,
        id: &RunId,
        after: u64,
        page: Value,
    ) -> Result<(u64, bool), RunLedgerError> {
        let id = id.clone();
        self.with_transaction(move |tx| {
            if page["events"]
                .as_array()
                .is_none_or(|events| events.len() > MAX_REPLAY_EVENTS)
            {
                return Err(RunLedgerError::Corrupt);
            }
            let mut page: Page =
                serde_json::from_value(page).map_err(|_| RunLedgerError::Corrupt)?;
            if page.run_id != id || page.after != after || page.admitted.is_some() != (after == 0) {
                return Err(RunLedgerError::Corrupt);
            }
            if i64::try_from(page.head).is_err() || (page.events.is_empty() && page.head != after) {
                return Err(RunLedgerError::Corrupt);
            }
            let mut stored = page.load_or_create(tx)?;
            if cursor_sequence(&stored.snapshot.cursor)? != after {
                return Err(RunLedgerError::InvalidCursor);
            }
            let mut sequence = after;
            let mut bytes = 0;
            let mut previous = previous_recorded_at(tx, &id)?;
            for event in page.events {
                sequence = next_sequence(sequence)?;
                if sequence > page.head || event.cursor != cursor_for(sequence) {
                    return Err(RunLedgerError::InvalidCursor);
                }
                if let Some(time) = event.recorded_at {
                    if previous.is_some_and(|last| last.get() > time.get()) {
                        return Err(RunLedgerError::Corrupt);
                    }
                    previous = Some(time);
                }
                apply_stored_event(&mut stored.snapshot, &event)?;
                bytes += insert_event(tx, &id, sequence, &event)?;
                if bytes > MAX_REPLAY_BYTES {
                    return Err(RunLedgerError::EventTooLarge);
                }
            }
            if stored.snapshot.terminal.is_some() && sequence < page.head {
                return Err(RunLedgerError::Corrupt);
            }
            if sequence != after {
                update_stored_run(tx, &id, sequence, &stored)?;
            }
            let finished =
                stored.snapshot.terminal.is_some() || stored.snapshot.phase == RunPhase::Suspended;
            Ok((sequence, sequence == page.head && finished))
        })
        .await
    }
}

impl Page {
    fn load_or_create(&mut self, tx: &Transaction<'_>) -> Result<StoredRun, RunLedgerError> {
        if let Some(stored) = load_by_id(tx, &self.run_id)? {
            if stored.submission_key != self.submission_key
                || stored.submission_digest != self.submission_digest
                || self
                    .admitted
                    .as_ref()
                    .is_some_and(|a| a != &stored.admitted)
            {
                return Err(RunLedgerError::RunIdConflict);
            }
            return Ok(stored);
        }
        let request = CreateRun {
            run_id: self.run_id.clone(),
            submission_key: self.submission_key.clone(),
            submission_digest: self.submission_digest.clone(),
            admitted: self.admitted.take().ok_or(RunLedgerError::RunNotFound)?,
        };
        validate_create(&request)?;
        if let Some(other) = existing_submission(tx, &request)? {
            return Err(RunLedgerError::SubmissionConflict {
                existing_run_id: other.snapshot.run_id,
            });
        }
        insert_new_run(tx, request)
    }
}

#[cfg(test)]
#[path = "mirror_tests.rs"]
mod tests;
