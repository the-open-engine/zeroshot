//! Read the immutable owned receipt without replaying inherited vector bodies.
use super::*;

pub(super) const QUERY: &str = "SELECT event_json FROM v2_run_events
    INDEXED BY v2_run_continuations
    WHERE run_id = ?1 AND json_extract(event_json, '$.kind') = 'vector'
        AND json_extract(event_json, '$.vector.kind') = 'continuation'
        AND json_extract(event_json, '$.vector.runId') = run_id
    ORDER BY sequence LIMIT 1";

pub(super) fn read(
    connection: &Connection,
    run: &RunId,
) -> Result<Option<openengine_cluster_protocol::RunVector>, RunLedgerError> {
    let (indexed, vectors): (bool, bool) = connection.query_row(
        "SELECT
            EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'v2_run_continuations' AND type = 'index'),
            EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'v2_run_vector_ids' AND type = 'index')",
        [], |row| Ok((row.get(0)?, row.get(1)?)),
    ).map_err(sqlite_error)?;
    if !indexed && !vectors {
        return Ok(None);
    }
    // Read-only old ledgers retain their schema. Filter their vector index in SQLite;
    // only the owned receipt is decoded, never preceding inherited bodies.
    let legacy = QUERY.replace("v2_run_continuations", "v2_run_vector_ids");
    let query = if indexed { QUERY } else { &legacy };
    let json: Option<String> = connection
        .query_row(query, [run.as_str()], |row| row.get(0))
        .optional()
        .map_err(sqlite_error)?;
    let Some(json) = json else {
        return Ok(None);
    };
    if json.len() > super::super::MAX_EVENT_BYTES {
        return Err(RunLedgerError::Corrupt);
    }
    let event: RunEvent = openengine_cluster_protocol::bounded_json_from_str(&json)
        .map_err(|_| RunLedgerError::Corrupt)?;
    super::super::vectors::owned_continuation(&event, run)
        .cloned()
        .map(Some)
        .ok_or(RunLedgerError::Corrupt)
}
