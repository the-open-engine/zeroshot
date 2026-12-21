//! Feature-neutral semantic checks for history records received across a host boundary.
//! Wire decoding rejects unknown fields; these checks reject internally inconsistent values.

use std::collections::BTreeMap;

use openengine_cluster_protocol::{Cursor, FailureContext, RunId, TerminalResult, UnixTimestampMillis};
use serde::Deserialize;

use super::{HistoryPage, HistoryMetadata, RunDefinition, RuntimeFailure};
mod canonical;
pub use canonical::{
    validate_canonical_definition, validate_canonical_page, validate_canonical_timeline,
};
use crate::v2_run_ledger::{cursor_for, cursor_sequence, RunPhase, MAX_REPLAY_EVENTS};

const DEFINITION_VERSION: u8 = 1;
const PROJECTION_VERSION: u8 = 1;
const RUNTIME_FAILURE_REASONS: [&str; 2] = ["runtime_failed", "runtime_lost"];

/// An intentionally opaque semantic contract failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("run history violates the shared wire contract")]
pub struct RunHistoryContractError(());

/// Validates a decoded definition against the requested run and the shared v1 projection.
pub fn validate_run_definition(
    definition: &RunDefinition,
    expected_run_id: &RunId,
) -> Result<(), RunHistoryContractError> {
    if definition.runtime.size().is_none() {
        return invalid();
    }
    validate_definition_header(
        (definition.version, definition.projection_version),
        (&definition.run_id, expected_run_id),
        definition.history_available,
    )?;
    let cursor = validate_definition_cursors(&definition.cursor, &definition.history)?;
    validate_definition_terminal(definition.terminal.as_ref(), cursor)?;
    validate_definition_runtime_failure(
        (
            definition.phase == RunPhase::Finished,
            definition.history.complete,
        ),
        definition.terminal.as_ref(),
        definition.runtime_failure.as_ref(),
        cursor,
    )
}

fn validate_definition_header(
    versions: (u8, u8),
    identities: (&RunId, &RunId),
    available: bool,
) -> Result<(), RunHistoryContractError> {
    if versions != (DEFINITION_VERSION, PROJECTION_VERSION)
        || identities.0 != identities.1
        || !available
    {
        return invalid();
    }
    Ok(())
}

fn validate_definition_cursors(
    cursor: &Cursor,
    history: &HistoryMetadata,
) -> Result<u64, RunHistoryContractError> {
    let cursor = canonical_sequence(cursor)?;
    if canonical_sequence(&history.initial_cursor)? != 0
        || cursor != canonical_sequence(&history.cursor)?
    {
        return invalid();
    }
    Ok(cursor)
}

fn validate_definition_terminal(
    terminal: Option<&TerminalResult>,
    cursor: u64,
) -> Result<(), RunHistoryContractError> {
    if let Some(TerminalResult::Failed {
        context: Some(context),
        ..
    }) = terminal
    {
        validate_failure_context(context, cursor)?;
    }
    Ok(())
}

fn validate_definition_runtime_failure(
    (finished, complete): (bool, bool),
    terminal: Option<&TerminalResult>,
    failure: Option<&RuntimeFailure>,
    cursor: u64,
) -> Result<(), RunHistoryContractError> {
    let Some(failure) = failure else {
        return Ok(());
    };
    validate_runtime_failure(failure, cursor)?;
    let coherent_terminal = matches!(terminal,
        Some(TerminalResult::Failed { reason, context }) if reason.as_str() == failure.reason && context == &failure.context);
    if !finished || !coherent_terminal || complete {
        return invalid();
    }
    Ok(())
}

/// Validates a decoded page against the exact cursor used to request it.
pub fn validate_history_page(
    page: &HistoryPage,
    after: &Cursor,
) -> Result<(), RunHistoryContractError> {
    let (requested, next, head) = validate_page_cursors(page, after)?;
    let event_positions = validate_events(&page.events, requested, next)?;
    if event_positions.is_empty() && next < head {
        return invalid();
    }
    validate_control(page, &event_positions)?;
    validate_page_runtime_failure(page, head)
}

fn validate_page_cursors(
    page: &HistoryPage,
    after: &Cursor,
) -> Result<(u64, u64, u64), RunHistoryContractError> {
    let requested = canonical_sequence(after)?;
    let next = canonical_sequence(&page.next_cursor)?;
    let head = canonical_sequence(&page.head_cursor)?;
    if page.events.len() > MAX_REPLAY_EVENTS
        || next < requested
        || next > head
        || page.complete != (next == head)
    {
        return invalid();
    }
    Ok((requested, next, head))
}

fn validate_page_runtime_failure(
    page: &HistoryPage,
    head: u64,
) -> Result<(), RunHistoryContractError> {
    let Some(failure) = &page.runtime_failure else {
        return Ok(());
    };
    validate_runtime_failure(failure, head)?;
    if !page.finished {
        return invalid();
    }
    Ok(())
}

fn validate_events(
    events: &[serde_json::Value],
    requested: u64,
    next: u64,
) -> Result<BTreeMap<u64, usize>, RunHistoryContractError> {
    let mut sequence = requested;
    let mut positions = BTreeMap::new();
    let mut latest_recorded_at = None;
    for (position, event) in events.iter().enumerate() {
        sequence = sequence.checked_add(1).ok_or_else(contract_error)?;
        let cursor = event
            .get("cursor")
            .and_then(serde_json::Value::as_str)
            .map(Cursor::new)
            .ok_or_else(contract_error)?;
        if canonical_sequence(&cursor)? != sequence {
            return invalid();
        }
        latest_recorded_at = validate_recorded_at(event.get("recordedAt"), latest_recorded_at)?;
        positions.insert(sequence, position);
    }
    if sequence != next {
        return invalid();
    }
    Ok(positions)
}

/// A ledger-recorded time is optional; when present it is positive safe Unix milliseconds, the
/// same values the ledger writes and browsers accept, and never earlier than a previous one.
/// Returns the latest recorded time seen so far.
fn validate_recorded_at(
    value: Option<&serde_json::Value>,
    latest: Option<UnixTimestampMillis>,
) -> Result<Option<UnixTimestampMillis>, RunHistoryContractError> {
    let Some(value) = value else {
        return Ok(latest);
    };
    let time = UnixTimestampMillis::deserialize(value).map_err(|_| contract_error())?;
    if latest.is_some_and(|latest| time < latest) {
        return invalid();
    }
    Ok(Some(time))
}

fn validate_control(
    page: &HistoryPage,
    event_positions: &BTreeMap<u64, usize>,
) -> Result<(), RunHistoryContractError> {
    let mut previous = None;
    for record in &page.control {
        let sequence = canonical_sequence(&record.cursor)?;
        let position = event_positions
            .get(&sequence)
            .copied()
            .ok_or_else(contract_error)?;
        if previous.is_some_and(|previous| position < previous) {
            return invalid();
        }
        previous = Some(position);
    }
    Ok(())
}

fn validate_runtime_failure(
    failure: &RuntimeFailure,
    head: u64,
) -> Result<(), RunHistoryContractError> {
    if !RUNTIME_FAILURE_REASONS.contains(&failure.reason.as_str())
        || canonical_sequence(&failure.at_cursor)? > head
    {
        return invalid();
    }
    if let Some(context) = &failure.context {
        validate_failure_context(context, head)?;
    }
    Ok(())
}

fn validate_failure_context(
    context: &FailureContext,
    head: u64,
) -> Result<(), RunHistoryContractError> {
    for diagnostic in context
        .primary
        .iter()
        .chain(&context.recorded)
        .chain(&context.verifiers)
    {
        if let Some(cursor) = &diagnostic.cursor
            && canonical_sequence(cursor)? > head
        {
            return invalid();
        }
    }
    Ok(())
}

fn canonical_sequence(cursor: &Cursor) -> Result<u64, RunHistoryContractError> {
    let sequence = cursor_sequence(cursor).map_err(|_| contract_error())?;
    if sequence > i64::MAX as u64 || cursor_for(sequence) != *cursor {
        return invalid();
    }
    Ok(sequence)
}

const fn contract_error() -> RunHistoryContractError {
    RunHistoryContractError(())
}

fn invalid<T>() -> Result<T, RunHistoryContractError> {
    Err(contract_error())
}

#[cfg(test)]
#[path = "contract/tests.rs"]
mod tests;
