//! V5 canonical history validation. Positions are compared for equality only; physical ranges
//! remain inside the authenticated authority and never participate in client-side validation.
use super::*;
use openengine_cluster_protocol::{PositiveInteger, is_canonical_uuid_v7};
use serde_json::Value;
use std::collections::HashSet;

fn field<T: serde::de::DeserializeOwned>(
    value: &Value,
    key: &str,
) -> Result<T, RunHistoryContractError> {
    serde_json::from_value(value.get(key).ok_or_else(contract_error)?.clone())
        .map_err(|_| contract_error())
}

fn position(value: &Value) -> Result<&str, RunHistoryContractError> {
    let text = value.as_str().ok_or_else(contract_error)?;
    if !crate::native_v2_observability::lineage::valid_run_position(text) {
        return invalid();
    }
    Ok(text)
}

pub fn validate_canonical_timeline(
    value: &Value,
) -> Result<PositiveInteger, RunHistoryContractError> {
    let id: RunId = field(value, "runId")?;
    if !is_canonical_uuid_v7(&id) {
        return invalid();
    }
    for key in [
        "partId",
        "currentPartId",
        "parts",
        "partCount",
        "ledgerRanges",
        "resumedFromPartId",
        "successorPartId",
    ] {
        if value.get(key).is_some() {
            return invalid();
        }
    }
    if let Some(cursor) = value.get("cursor") {
        position(cursor)?;
    }
    field(value, "historyRevision")
}

fn header(value: &Value) -> Result<(), RunHistoryContractError> {
    validate_canonical_timeline(value)?;
    if value["version"] != 2 || value["projectionVersion"] != 2 {
        return invalid();
    }
    position(&value["definitionPosition"])?;
    Ok(())
}

pub fn validate_canonical_definition(value: &Value) -> Result<(), RunHistoryContractError> {
    header(value)?;
    let _: openengine_cluster_protocol::RunTitle = field(value, "title")?;
    let runtime = value
        .get("runtime")
        .filter(|runtime| runtime.is_object())
        .ok_or_else(contract_error)?;
    let _: openengine_cluster_protocol::RunSize = field(runtime, "size")?;
    let _: super::super::Observation = field(value, "observation")?;
    if !value["graph"].is_object() || value["historyAvailable"] != true {
        return invalid();
    }
    let cursor = position(&value["cursor"])?;
    if cursor != position(&value["history"]["cursor"])? {
        return invalid();
    }
    position(&value["history"]["initialCursor"])?;
    if value["history"]["complete"].as_bool().is_none() {
        return invalid();
    }
    for pointer in [
        "/runtimeFailure/atCursor",
        "/terminal/context/primary/cursor",
    ] {
        if let Some(value) = value.pointer(pointer) {
            position(value)?;
        }
    }
    Ok(())
}

pub fn validate_canonical_page(
    value: &Value,
    requested: (&RunId, Option<&Cursor>),
) -> Result<(), RunHistoryContractError> {
    header(value)?;
    if value["runId"] != requested.0.as_str() {
        return invalid();
    }
    let after = position(&value["afterCursor"])?;
    if requested
        .1
        .is_some_and(|expected| expected.as_str() != after)
    {
        return invalid();
    }
    let next = position(&value["nextCursor"])?;
    let head = position(&value["headCursor"])?;
    let _: super::super::Observation = field(value, "observation")?;
    let events = value["events"].as_array().ok_or_else(contract_error)?;
    if events.len() > MAX_REPLAY_EVENTS
        || value["complete"].as_bool().is_none()
        || value["finished"].as_bool().is_none()
    {
        return invalid();
    }
    if (value["complete"] == true) != (next == head) {
        return invalid();
    }
    let mut seen = HashSet::new();
    let mut latest = None;
    for record in events {
        validate_record(record, after, requested.0, &mut seen)?;
        latest = validate_recorded_at(record.get("recordedAt"), latest)?;
    }
    if next == after && !events.is_empty() {
        return invalid();
    }
    let empty = Vec::new();
    let controls = match value.get("control") {
        Some(value) => value.as_array().ok_or_else(contract_error)?,
        None => &empty,
    };
    for control in controls {
        if !seen.contains(position(&control["cursor"])?) {
            return invalid();
        }
    }
    Ok(())
}

fn validate_record<'a>(
    record: &'a Value,
    after: &str,
    root: &RunId,
    seen: &mut HashSet<&'a str>,
) -> Result<(), RunHistoryContractError> {
    let cursor = position(&record["cursor"])?;
    if cursor == after
        || !seen.insert(cursor)
        || !record["event"].is_object()
        || record.get("partId").is_some()
        || record.get("runCursor").is_some()
    {
        return invalid();
    }
    position(&record["definitionPosition"])?;
    validate_public_event(&record["event"], root)
}

/// Validate only owned envelopes. Authored JSON, output and diagnostic text retain their values.
fn validate_public_event(event: &Value, root: &RunId) -> Result<(), RunHistoryContractError> {
    let reference = match event["kind"].as_str() {
        Some(
            "node_started" | "execution_voided" | "wait_deferred" | "request_deferred"
            | "execution_restored",
        ) => event.get("reference"),
        Some("node_completed") => event.pointer("/completion/reference"),
        Some("vector") => {
            if event["vector"]["runId"] != root.as_str() {
                return invalid();
            }
            let vector: openengine_cluster_protocol::RunVector =
                serde_json::from_value(event["vector"].clone()).map_err(|_| contract_error())?;
            vector
                .content
                .validate_receipt()
                .map_err(|_| contract_error())?;
            return Ok(());
        }
        _ => return Ok(()),
    }
    .ok_or_else(contract_error)?;
    let execution = reference["execution"].as_str().ok_or_else(contract_error)?;
    if reference["runId"] != root.as_str()
        || reference.get("originRunId").is_some()
        || reference.get("publicRunId").is_some()
        || !execution.strip_prefix("nv2-").is_some_and(|hash| {
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
    {
        return invalid();
    }
    Ok(())
}
