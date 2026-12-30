//! Credential-free native history projection over an already-owned ledger.
//! Reading this service never starts, initializes, or recovers a controller.
use std::sync::Arc;

use openengine_cluster_protocol::{is_canonical_uuid_v7, Cursor, GraphSpec, RunId};
use serde_json::{json, Value};

use crate::v2_run_ledger::{cursor_sequence, initial_cursor, RunLedger, RunLedgerError, RunSnapshot};

mod contract;
pub(crate) mod control;
#[cfg(test)]
#[path = "history/legacy_v1_definition.rs"]
pub(crate) mod legacy_v1_definition;
pub mod parts;
pub mod public;
pub(crate) mod status;
pub mod timeline;
mod wire;
pub use control::ControlRecord;
pub use contract::{
    validate_history_page, validate_run_definition, RunHistoryContractError,
    validate_canonical_definition, validate_canonical_page, validate_canonical_timeline,
};
pub use status::RuntimeFailure;
pub use wire::{
    HistoryMetadata, HistoryPage, HistoryProblemCode, Observation, ObservationState, RunDefinition,
    RunHistoryList, RunHistoryPhase, RunHistorySummary, RunHistoryTerminalSynopsis,
    RUN_HISTORY_DEFINITION_MAX_BYTES, RUN_HISTORY_LIST_MAX_BYTES, RUN_HISTORY_LIST_PAGE_SIZE,
    RUN_HISTORY_PAGE_MAX_BYTES, RUN_HISTORY_PROBLEM_MAX_BYTES,
};
use control::ControlCache;
use status::RuntimeStatusReader;

/// Safe HTTP-compatible failure, shared by native and host adapters.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct HistoryError {
    pub status: u16,
    pub code: HistoryProblemCode,
    pub message: String,
}

/// Native projection owned by a host that already owns its ledger and observations.
#[derive(Clone)]
pub struct RunHistoryService {
    ledger: Arc<dyn RunLedger>,
    control: ControlCache,
    status: Option<RuntimeStatusReader>,
}

impl RunHistoryService {
    pub(crate) fn with_sources(
        ledger: Arc<dyn RunLedger>,
        control: ControlCache,
        status: Option<RuntimeStatusReader>,
    ) -> Self {
        Self {
            ledger,
            control,
            status,
        }
    }

    /// Returns the admitted definition and separate observation availability.
    pub async fn definition(&self, id: &RunId) -> Result<RunDefinition, HistoryError> {
        validate_run_id(id)?;
        let stored = self
            .ledger
            .get(id)
            .await
            .map_err(ledger_error)?
            .ok_or_else(not_found)?;
        let runtime = status::runtime_observation(self.status.as_ref(), &stored.snapshot).await;
        let observation = history_observation(&stored.snapshot, runtime.is_ok());
        let runtime_failure = runtime.ok().flatten();
        let graph = GraphSpec {
            networks: stored.admitted.graph.networks,
            profile: stored.admitted.graph.profile,
            initial_input: stored.admitted.graph.initial_input,
            policy: stored.admitted.graph.policy,
            root: stored.admitted.graph.root,
        };
        let mut value = json!({
            "version":1, "projectionVersion":1,
            "runId":id, "title":stored.admitted.title, "createdAt":created_at(id),
            "phase":stored.snapshot.phase,"cursor":stored.snapshot.cursor,
            "suspension":stored.snapshot.suspension.as_ref().map(super::public_suspension),"suspendRequested":stored.snapshot.suspend_requested,
            "terminal":stored.snapshot.terminal,"metadata":super::run_metadata(&stored.snapshot),"historyAvailable":true,
            "graph":graph, "runtime":stored.admitted.runtime,
            "initialInput":stored.admitted.original_input.as_ref().unwrap_or(&stored.admitted.initial_input),"source":stored.admitted.source,
            "observation":observation,
            "history":{
                "initialCursor":initial_cursor(),"cursor":stored.snapshot.cursor,
                "complete":stored.snapshot.terminal.is_some() || stored.snapshot.phase == crate::v2_run_ledger::RunPhase::Suspended,
                "limitations":["control_flow_projected_by_reducer","retained_provider_output_only"]
            }
        });
        if let Some(name) = stored.admitted.profile_name {
            value["profileName"] = json!(name);
        }
        if let Some(name) = stored.admitted.environment_name {
            value["environmentName"] = json!(name);
        }
        if !stored.admitted.context_sources.is_empty() {
            value["contextSources"] = json!(stored.admitted.context_sources);
        }
        if let Some(workspace) = stored.admitted.workspace {
            value["workspace"] = json!(workspace);
        }
        if let Some(reader) = &self.status
            && let Some(status) = reader.status(id).await
            && (status.workspace_recovery.successor_run_id.is_some()
                || status.workspace_recovery.resumed_from.is_some())
        {
            value["workspaceRecovery"] = json!(status.workspace_recovery);
        }
        if let Some(failure) = runtime_failure {
            failure.apply(&mut value);
        }
        serde_json::from_value(value).map_err(|_| unavailable())
    }

    /// Read one authenticated canonical range using the same standalone ledger producer.
    /// The host freezes the timeline and validates the reader's revision before this read;
    /// readers re-open on revision change rather than reusing removed positions.
    pub async fn timeline_page(
        &self,
        timeline: &timeline::RunHistoryTimeline,
        request: timeline::TimelinePageRequest<'_>,
    ) -> Result<Value, HistoryError> {
        if !timeline.validate() {
            return Err(unavailable());
        }
        let range = timeline.range_at(&request).ok_or_else(unavailable)?;
        let page = if request.offset.0 == timeline.ranges.len() {
            // The implicit queued head has no ledger to read yet. This caught-up page lets the
            // viewer finish pagination and subscribe while observation remains collecting.
            HistoryPage {
                events: Vec::new(),
                next_cursor: initial_cursor(),
                head_cursor: initial_cursor(),
                complete: true,
                finished: false,
                observation: Observation {
                    state: ObservationState::Collecting,
                    code: None,
                },
                runtime_failure: None,
                control: Vec::new(),
                control_error: None,
            }
        } else {
            self.page(&range.part_id, Some(request.offset.1.clone()))
                .await?
        };
        timeline.page(request, page).ok_or_else(unavailable)
    }

    /// Returns one bounded native page. Execution cursors never use host status cursors.
    pub async fn page(
        &self,
        id: &RunId,
        after: Option<Cursor>,
    ) -> Result<HistoryPage, HistoryError> {
        validate_run_id(id)?;
        read_page(
            self.ledger.as_ref(),
            id,
            after.unwrap_or_else(initial_cursor),
            self,
        )
        .await
    }
}

fn history_observation(snapshot: &RunSnapshot, runtime_available: bool) -> Observation {
    if snapshot.terminal.is_some() || snapshot.phase == crate::v2_run_ledger::RunPhase::Suspended {
        Observation {
            state: ObservationState::Complete,
            code: None,
        }
    } else if runtime_available {
        Observation {
            state: ObservationState::Active,
            code: None,
        }
    } else {
        Observation {
            state: ObservationState::Incomplete,
            code: Some("runtime_unavailable".into()),
        }
    }
}

pub(crate) fn validate_run_id(id: &RunId) -> Result<(), HistoryError> {
    if is_canonical_uuid_v7(id) {
        Ok(())
    } else {
        Err(not_found())
    }
}

async fn read_page(
    ledger: &dyn RunLedger,
    id: &RunId,
    after: Cursor,
    source: &RunHistoryService,
) -> Result<HistoryPage, HistoryError> {
    let start = cursor_sequence(&after).map_err(ledger_error)?;
    let mut observation = ledger
        .snapshot_and_tail(id, Some(&after))
        .await
        .map_err(ledger_error)?;
    for stored in &mut observation.events {
        if let crate::v2_run_ledger::RunEvent::Vector { vector } = &mut stored.event {
            crate::v2_run_ledger::vectors::project_public_answer(ledger, id, vector).await;
        }
    }
    let head = cursor_sequence(&observation.snapshot.cursor).map_err(ledger_error)?;
    let (events, next, sequence) =
        project_page(observation.events, after, head, &observation.snapshot)?;
    let controls = source.control.project(ledger, id, start..sequence).await;
    let runtime = status::runtime_observation(source.status.as_ref(), &observation.snapshot).await;
    let runtime_available = runtime.is_ok();
    let runtime_failure = runtime.ok().flatten();
    let finished = observation.snapshot.terminal.is_some()
        || observation.snapshot.phase == crate::v2_run_ledger::RunPhase::Suspended
        || runtime_failure.is_some();
    let availability = history_observation(&observation.snapshot, runtime_available);
    Ok(HistoryPage {
        events,
        next_cursor: next,
        head_cursor: observation.snapshot.cursor,
        complete: sequence == head,
        finished,
        runtime_failure,
        observation: availability,
        control: controls.records,
        control_error: controls.error,
    })
}

fn project_page(
    source: Vec<crate::v2_run_ledger::StoredRunEvent>,
    after: Cursor,
    head: u64,
    snapshot: &RunSnapshot,
) -> Result<(Vec<Value>, Cursor, u64), HistoryError> {
    let mut next = after;
    let mut sequence = cursor_sequence(&next).map_err(ledger_error)?;
    let mut events = Vec::with_capacity(source.len());
    for mut stored in source {
        let at = cursor_sequence(&stored.cursor).map_err(ledger_error)?;
        // Snapshot and event reads may race an append. Pin this page to its observed head.
        if at > head {
            break;
        }
        if at != sequence + 1 {
            return Err(history_gap());
        }
        sequence = at;
        next = stored.cursor.clone();
        match &mut stored.event {
            crate::v2_run_ledger::RunEvent::Suspended { suspension } => {
                *suspension = super::public_suspension(suspension);
            }
            crate::v2_run_ledger::RunEvent::Vector { vector } => {
                if let openengine_cluster_protocol::RunVectorContent::Request {
                    artifacts, ..
                } = &mut vector.content
                {
                    artifacts.clear();
                }
            }
            _ => {}
        }
        let mut value = serde_json::to_value(stored).map_err(|_| unavailable())?;
        project_event(&mut value["event"]);
        for key in ["execution", "delivery_execution"] {
            if let Some(id) = value["event"][key]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .and_then(|n| crate::native_v2_contract::ExecutionId::new(n).ok())
                && let Some(node) = snapshot.executions.get(&id)
                && let Ok(execution) = node.reference.public_execution()
            {
                value["event"][key] = json!(execution);
            }
        }
        events.push(value);
    }
    if events.is_empty() && sequence < head {
        return Err(history_gap());
    }
    Ok((events, next, sequence))
}

pub(crate) fn created_at(id: &RunId) -> Option<u64> {
    let (seconds, nanos) = uuid::Uuid::parse_str(id.as_str())
        .ok()?
        .get_timestamp()?
        .to_unix();
    seconds
        .checked_mul(1000)?
        .checked_add(u64::from(nanos / 1_000_000))
}

// Execution identifiers are opaque strings in the browser. Native u64 values must never pass
// through a JavaScript number, even though current short runs usually have small identities.
fn stringify_identifiers(value: &mut Value, keys: &[&str]) {
    for key in keys {
        if let Some(id) = value[key].as_u64() {
            value[key] = Value::String(id.to_string());
        }
    }
}

fn project_event(event: &mut Value) {
    match event["kind"].as_str() {
        Some("vector") if event["vector"]["kind"] == "continuation" => {
            if let Some(fields) = event["vector"].as_object_mut() {
                fields.remove("resumedFrom");
                fields.remove("historyThrough");
            }
        }
        Some(
            "answer_actor_recorded"
            | "inbox_frontier_acknowledged"
            | "inbox_frontier_refresh"
            | "inbox_frontier_retired",
        ) => {
            *event = serde_json::json!({"kind": "private_record"});
        }
        // Keep the cursor position, but never expose an uncommitted request or its selected paths.
        Some("branch_parked") => {
            *event = json!({
                "kind": "branch_parked",
                "execution": event["execution"],
                "node": event["checkpoint"]["suspension"]["node"],
            });
            stringify_identifiers(event, &["execution"]);
        }
        Some("request_prepared") => *event = json!({"kind":"request_prepared"}),
        Some("node_started" | "execution_voided" | "wait_deferred" | "request_deferred") => {
            stringify_identifiers(&mut event["reference"], &["execution", "nodeInstance"]);
        }
        Some("node_completed") => {
            stringify_identifiers(
                &mut event["completion"]["reference"],
                &["execution", "nodeInstance"],
            );
        }
        Some("prior_execution") => {
            // The branch checkpoint belongs to forward recovery and can contain inbox-only
            // attachment references. Ordinary history needs only the imported execution.
            let prior = &mut event["execution"];
            if let Some(fields) = prior.as_object_mut() {
                fields.remove("branch");
            }
            stringify_identifiers(prior, &["execution", "node_instance"]);
        }
        Some("primary_graph_completed") => {
            stringify_identifiers(event, &["delivery_execution"]);
        }
        Some("safe_log" | "token_usage_observed") => {
            stringify_identifiers(event, &["execution"]);
        }
        _ => {}
    }
}

pub(crate) fn ledger_error(error: RunLedgerError) -> HistoryError {
    match error {
        RunLedgerError::RunNotFound => not_found(),
        RunLedgerError::InvalidCursor | RunLedgerError::CursorAhead => invalid_cursor(),
        _ => unavailable(),
    }
}

pub(crate) fn not_found() -> HistoryError {
    HistoryError {
        status: 404,
        code: HistoryProblemCode::RunNotFound,
        message: "This run has no retained history.".into(),
    }
}
pub(crate) fn unavailable() -> HistoryError {
    HistoryError {
        status: 503,
        code: HistoryProblemCode::HistoryUnavailable,
        message: "This run's history is unavailable or uses an unsupported format.".into(),
    }
}
#[cfg(feature = "ui")]
pub(crate) fn runtime_unavailable() -> HistoryError {
    HistoryError {
        status: 503,
        code: HistoryProblemCode::RuntimeUnavailable,
        message:
            "The run controller is unavailable. Retained history is shown; retry to reconnect."
                .into(),
    }
}
fn history_gap() -> HistoryError {
    HistoryError {
        status: 409,
        code: HistoryProblemCode::HistoryGap,
        message: "The retained history has a gap; replay cannot continue.".into(),
    }
}
pub(crate) fn invalid_cursor() -> HistoryError {
    HistoryError {
        status: 400,
        code: HistoryProblemCode::InvalidCursor,
        message: "The history cursor is invalid or ahead of this run.".into(),
    }
}

#[cfg(test)]
mod launch_names_tests;
