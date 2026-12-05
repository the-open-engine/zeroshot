//! Validate canonical projections by reconstructing their physical observation window.
//! Saved graph/runtime documents remain worker-owned; observation never readmits them.
use super::*;
use serde_json::{Value, json};
use super::super::{HistoryMetadata, Observation, RunHistoryPhase};
use super::super::timeline::RunHistoryTimeline;
use super::super::parts::{part_cursor, split_cursor};
use openengine_cluster_protocol::{is_canonical_uuid_v7, RunTitle};

fn field<T: serde::de::DeserializeOwned>(
    value: &Value,
    key: &str,
) -> Result<T, RunHistoryContractError> {
    serde_json::from_value(value.get(key).ok_or_else(contract_error)?.clone())
        .map_err(|_| contract_error())
}

pub fn validate_canonical_timeline(
    value: &Value,
) -> Result<RunHistoryTimeline, RunHistoryContractError> {
    let timeline = RunHistoryTimeline {
        revision: field(value, "historyRevision")?,
        ranges: field(value, "ledgerRanges")?,
    };
    if !timeline.validate() {
        return invalid();
    }
    for key in ["runId", "partId", "currentPartId"] {
        identity(value, key)?;
    }
    for range in &timeline.ranges {
        validate_range(range)?;
    }
    Ok(timeline)
}

fn validate_range(
    range: &super::super::timeline::SurvivingLedgerRange,
) -> Result<(), RunHistoryContractError> {
    if !is_canonical_uuid_v7(&range.part_id)
        || canonical_sequence(&range.after_cursor)? > canonical_sequence(&range.through_cursor)?
    {
        return invalid();
    }
    Ok(())
}

fn identity(value: &Value, key: &str) -> Result<RunId, RunHistoryContractError> {
    let id: RunId = field(value, key)?;
    if !is_canonical_uuid_v7(&id) {
        return invalid();
    }
    Ok(id)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Definition {
    version: u8,
    projection_version: u8,
    run_id: RunId,
    title: RunTitle,
    phase: RunHistoryPhase,
    cursor: Cursor,
    terminal: Option<TerminalResult>,
    history_available: bool,
    history: HistoryMetadata,
    observation: Observation,
    graph: serde_json::Map<String, Value>,
    runtime: serde_json::Map<String, Value>,
    runtime_failure: Option<RuntimeFailure>,
}

pub fn validate_canonical_definition(value: &Value) -> Result<(), RunHistoryContractError> {
    let timeline = validate_canonical_timeline(value)?;
    let current = identity(value, "currentPartId")?;
    let body = definition(value, &timeline, &current)?;
    validate_definition_header(
        (body.version, body.projection_version),
        (&body.run_id, &body.run_id),
        body.history_available,
    )?;
    let cursor = validate_definition_cursors(&body.cursor, &body.history)?;
    validate_definition_terminal(body.terminal.as_ref(), cursor)?;
    validate_definition_runtime_failure(
        (
            body.phase == RunHistoryPhase::Finished,
            body.history.complete,
        ),
        body.terminal.as_ref(),
        body.runtime_failure.as_ref(),
        cursor,
    )
}

fn definition(
    value: &Value,
    timeline: &RunHistoryTimeline,
    current: &RunId,
) -> Result<Definition, RunHistoryContractError> {
    let mut native = value.clone();
    normalize_state(&mut native, current)?;
    let mut body: Definition = serde_json::from_value(native).map_err(|_| contract_error())?;
    validate_definition_identity(value, timeline, current, &body)?;
    body.cursor = local(&body.cursor, current)?;
    body.history.cursor = local(&body.history.cursor, current)?;
    body.history.initial_cursor = crate::v2_run_ledger::initial_cursor();
    validate_current_head(timeline, current, &body.cursor)?;
    validate_definition_phase(&body)?;
    Ok(body)
}

fn validate_definition_identity(
    value: &Value,
    timeline: &RunHistoryTimeline,
    current: &RunId,
    body: &Definition,
) -> Result<(), RunHistoryContractError> {
    let _ = (&body.title, &body.observation, &body.graph);
    if !body.runtime.contains_key("size") || identity(value, "partId")? != *current {
        return invalid();
    }
    let mut parts = timeline
        .ranges
        .iter()
        .map(|r| r.part_id.clone())
        .collect::<Vec<_>>();
    if parts.last() != Some(current) {
        parts.push(current.clone());
    }
    if field::<Vec<RunId>>(value, "parts")? != parts {
        return invalid();
    }
    let first = &timeline.ranges[0];
    if body.history.initial_cursor != part_cursor(&first.part_id, &first.after_cursor) {
        return invalid();
    }
    Ok(())
}

fn validate_definition_phase(body: &Definition) -> Result<(), RunHistoryContractError> {
    if (body.phase == RunHistoryPhase::Queued
        && (canonical_sequence(&body.cursor)? != 0 || body.terminal.is_some()))
        || (body.phase != RunHistoryPhase::Finished && body.history.complete)
    {
        return invalid();
    }
    Ok(())
}

fn local(cursor: &Cursor, part: &RunId) -> Result<Cursor, RunHistoryContractError> {
    let (owner, native) = split_cursor(cursor).ok_or_else(contract_error)?;
    if &owner != part {
        return invalid();
    }
    canonical_sequence(&native)?;
    Ok(native)
}

/// Validate both logical navigation and the complete physical interval, including hidden imports.
pub fn validate_canonical_page(
    value: &Value,
    requested: (&RunId, Option<&Cursor>),
) -> Result<(), RunHistoryContractError> {
    let timeline = validate_canonical_timeline(value)?;
    let window: PageWindow = serde_json::from_value(value.clone()).map_err(|_| contract_error())?;
    validate_window(&window, &timeline, requested)?;
    let mut page = physical_page(value, &window)?;
    restore_events(value, &mut page, &window.part_id)?;
    restore_controls(value, &mut page, &window.part_id)?;
    validate_history_page(&page, &window.part_after_cursor)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageWindow {
    part_id: RunId,
    current_part_id: RunId,
    part_after_cursor: Cursor,
    part_next_cursor: Cursor,
    part_head_cursor: Cursor,
    next_cursor: Cursor,
    head_cursor: Cursor,
    complete: bool,
    finished: bool,
}

fn physical_page(
    value: &Value,
    window: &PageWindow,
) -> Result<HistoryPage, RunHistoryContractError> {
    let mut native = value.clone();
    normalize_state(&mut native, &window.part_id)?;
    let fields = native.as_object_mut().ok_or_else(contract_error)?;
    for key in [
        "runId",
        "currentPartId",
        "partId",
        "partAfterCursor",
        "partNextCursor",
        "partHeadCursor",
        "historyRevision",
        "ledgerRanges",
        "imports",
        "omittedCursors",
        "importedControl",
    ] {
        fields.remove(key);
    }
    fields.insert("nextCursor".into(), json!(window.part_next_cursor));
    fields.insert("headCursor".into(), json!(window.part_head_cursor));
    fields.insert(
        "complete".into(),
        json!(window.part_next_cursor == window.part_head_cursor),
    );
    serde_json::from_value(native).map_err(|_| contract_error())
}

fn restore_events(
    value: &Value,
    page: &mut HistoryPage,
    part: &RunId,
) -> Result<(), RunHistoryContractError> {
    validate_records(&page.events, part)?;
    let imports: Vec<Value> = optional(value, "imports")?;
    validate_records(&imports, part)?;
    page.events.extend(imports);
    let omitted: Vec<Cursor> = optional(value, "omittedCursors")?;
    for cursor in omitted {
        canonical_sequence(&cursor)?;
        page.events.push(json!({"cursor":cursor}));
    }
    page.events.sort_by_key(|event| {
        event["cursor"]
            .as_str()
            .and_then(|s| canonical_sequence(&Cursor::new(s)).ok())
    });
    Ok(())
}

fn restore_controls(
    value: &Value,
    page: &mut HistoryPage,
    part: &RunId,
) -> Result<(), RunHistoryContractError> {
    validate_controls(value, "control", part)?;
    validate_controls(value, "importedControl", part)?;
    page.control
        .extend(optional::<Vec<super::super::ControlRecord>>(
            value,
            "importedControl",
        )?);
    page.control
        .sort_by_key(|record| canonical_sequence(&record.cursor).ok());
    Ok(())
}

fn optional<T: serde::de::DeserializeOwned + Default>(
    value: &Value,
    key: &str,
) -> Result<T, RunHistoryContractError> {
    match value.get(key) {
        Some(_) => field(value, key),
        None => Ok(T::default()),
    }
}

fn validate_records(records: &[Value], part: &RunId) -> Result<(), RunHistoryContractError> {
    let mut previous = None;
    for record in records {
        let cursor: Cursor = field(record, "cursor")?;
        let at = canonical_sequence(&cursor)?;
        if previous.is_some_and(|prior| prior >= at)
            || identity(record, "partId")? != *part
            || field::<Cursor>(record, "runCursor")? != part_cursor(part, &cursor)
        {
            return invalid();
        }
        previous = Some(at);
    }
    Ok(())
}

fn validate_controls(
    value: &Value,
    key: &str,
    part: &RunId,
) -> Result<(), RunHistoryContractError> {
    let records: Vec<Value> = optional(value, key)?;
    let mut previous = None;
    for record in records {
        let cursor: Cursor = field(&record, "cursor")?;
        let at = canonical_sequence(&cursor)?;
        if previous.is_some_and(|prior| prior > at)
            || identity(&record, "partId")? != *part
            || field::<Cursor>(&record, "runCursor")? != part_cursor(part, &cursor)
        {
            return invalid();
        }
        previous = Some(at);
    }
    Ok(())
}

fn validate_window(
    window: &PageWindow,
    timeline: &RunHistoryTimeline,
    requested: (&RunId, Option<&Cursor>),
) -> Result<(), RunHistoryContractError> {
    validate_request(window, timeline, requested)?;
    validate_current_head(
        timeline,
        &window.current_part_id,
        &local(&window.head_cursor, &window.current_part_id)?,
    )?;
    let boundary = next_boundary(window, timeline)?;
    let expected = if window.part_next_cursor == window.part_head_cursor {
        boundary.unwrap_or_else(|| {
            if window.part_id != window.current_part_id {
                part_cursor(
                    &window.current_part_id,
                    &crate::v2_run_ledger::initial_cursor(),
                )
            } else {
                part_cursor(&window.part_id, &window.part_next_cursor)
            }
        })
    } else {
        part_cursor(&window.part_id, &window.part_next_cursor)
    };
    if window.next_cursor != expected {
        return invalid();
    }
    validate_completion(window)
}

fn validate_request(
    window: &PageWindow,
    timeline: &RunHistoryTimeline,
    (addressed, requested): (&RunId, Option<&Cursor>),
) -> Result<(), RunHistoryContractError> {
    let start = match requested {
        Some(cursor) => split_cursor(cursor).unwrap_or((addressed.clone(), cursor.clone())),
        None => (
            timeline.ranges[0].part_id.clone(),
            timeline.ranges[0].after_cursor.clone(),
        ),
    };
    if start != (window.part_id.clone(), window.part_after_cursor.clone()) {
        return invalid();
    }
    Ok(())
}

fn native_bounds(window: &PageWindow) -> Result<(u64, u64), RunHistoryContractError> {
    let lower = canonical_sequence(&window.part_after_cursor)?;
    let upper = canonical_sequence(&window.part_next_cursor)?;
    let end = canonical_sequence(&window.part_head_cursor)?;
    if upper < lower || upper > end || upper - lower > MAX_REPLAY_EVENTS as u64 {
        return invalid();
    }
    Ok((lower, end))
}

fn next_boundary(
    window: &PageWindow,
    timeline: &RunHistoryTimeline,
) -> Result<Option<Cursor>, RunHistoryContractError> {
    let (lower, end) = native_bounds(window)?;
    match timeline
        .ranges
        .iter()
        .position(|r| r.part_id == window.part_id)
    {
        Some(index) => {
            let range = &timeline.ranges[index];
            if lower < canonical_sequence(&range.after_cursor)?
                || window.part_head_cursor != range.through_cursor
            {
                return invalid();
            }
            Ok(timeline
                .ranges
                .get(index + 1)
                .map(|r| part_cursor(&r.part_id, &r.after_cursor)))
        }
        None if window.part_id == window.current_part_id && end == 0 => Ok(None),
        _ => invalid(),
    }
}

fn validate_current_head(
    timeline: &RunHistoryTimeline,
    current: &RunId,
    cursor: &Cursor,
) -> Result<(), RunHistoryContractError> {
    let expected = timeline
        .ranges
        .iter()
        .find(|r| &r.part_id == current)
        .map(|r| r.through_cursor.clone())
        .unwrap_or_else(crate::v2_run_ledger::initial_cursor);
    if *cursor != expected {
        return invalid();
    }
    Ok(())
}

fn validate_completion(window: &PageWindow) -> Result<(), RunHistoryContractError> {
    if window.complete
        != (window.part_id == window.current_part_id
            && window.part_next_cursor == window.part_head_cursor)
        || (window.finished && window.part_id != window.current_part_id)
    {
        return invalid();
    }
    Ok(())
}

fn normalize_state(value: &mut Value, part: &RunId) -> Result<(), RunHistoryContractError> {
    for path in ["/terminal/context", "/runtimeFailure/context"] {
        let Some(context) = value.pointer_mut(path) else {
            continue;
        };
        if let Some(record) = context.get_mut("primary") {
            normalize_diagnostic(record, part)?;
        }
        for name in ["recorded", "verifiers"] {
            if let Some(records) = context.get_mut(name).and_then(Value::as_array_mut) {
                for record in records {
                    normalize_diagnostic(record, part)?;
                }
            }
        }
    }
    Ok(())
}

fn normalize_diagnostic(record: &mut Value, part: &RunId) -> Result<(), RunHistoryContractError> {
    let Some(cursor) = record.get("cursor") else {
        return Ok(());
    };
    let cursor: Cursor = serde_json::from_value(cursor.clone()).map_err(|_| contract_error())?;
    canonical_sequence(&cursor)?;
    if record
        .get("runCursor")
        .is_some_and(|value| value != &json!(part_cursor(part, &cursor)))
        || record
            .get("partId")
            .is_some_and(|value| value != &json!(part))
    {
        return invalid();
    }
    let fields = record.as_object_mut().ok_or_else(contract_error)?;
    fields.remove("runCursor");
    fields.remove("partId");
    Ok(())
}
