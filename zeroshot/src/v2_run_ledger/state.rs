use openengine_cluster_protocol::{
    ActiveExecution, BoundedLogMessage, Cursor, FailureDiagnostic, FailureDiagnosticKind,
    PositiveInteger, TerminalResult, TokenCount, TokenUsage,
};
use serde::Serialize;
use serde_json::Value;

use crate::full_v1_reducer::StructuralOccurrence;

use super::{
    CreateRun, ExecutionId, ExecutionRef, ExecutionVoidReason, MAX_ADMITTED_RUN_BYTES,
    MAX_EVENT_BYTES, MAX_PRIOR_EXECUTION_BYTES, NodeCompletion, NodeSnapshot, NodeState, RunEvent,
    PrimaryGraphCompletion, RunLedgerError, RunPhase, RunSnapshot, TokenUsageDelta, INITIAL_CURSOR,
};

pub(crate) fn initial_cursor() -> Cursor {
    Cursor::new(INITIAL_CURSOR)
}

pub(crate) fn cursor_for(sequence: u64) -> Cursor {
    Cursor::new(format!("v2:{sequence}"))
}

pub(crate) fn cursor_sequence(cursor: &Cursor) -> Result<u64, RunLedgerError> {
    cursor
        .as_str()
        .strip_prefix("v2:")
        .and_then(|value| value.parse().ok())
        .ok_or(RunLedgerError::InvalidCursor)
}

pub(crate) fn validate_create(request: &CreateRun) -> Result<(), RunLedgerError> {
    validate_admitted_run(&request.admitted)
}

/// The same storage bound applies before a local controller or run directory is created.
pub(crate) fn validate_admitted_run(
    admitted: &crate::native_v2_contract::AdmittedRun,
) -> Result<(), RunLedgerError> {
    let submission_bytes = json_size(admitted)?;
    if submission_bytes > MAX_ADMITTED_RUN_BYTES {
        return Err(RunLedgerError::AdmittedRunTooLarge {
            submission_bytes,
            input_bytes: json_size(&admitted.initial_input)?,
        });
    }
    Ok(())
}

pub(crate) fn validate_event(event: &RunEvent) -> Result<(), RunLedgerError> {
    if let RunEvent::Vector { vector } = event {
        vector
            .validate()
            .map_err(|_| RunLedgerError::InvalidEvent("vector record identity is out of bounds"))?;
    }
    // Internally constructed events must round-trip through strict durable decoding too.
    let progress = match event {
        RunEvent::DeliveryProgress { status, .. } => Some(status.as_ref()),
        RunEvent::PriorExecution { execution } => execution.delivery_progress(),
        _ => None,
    };
    if progress.is_some_and(|status| !status.is_valid()) {
        return Err(RunLedgerError::InvalidEvent("invalid delivery observation"));
    }
    let maximum = match event {
        RunEvent::PriorExecution { execution } if execution.branch.is_some() => {
            super::MAX_REPLAY_BYTES - 1024
        }
        RunEvent::PriorExecution { .. } => MAX_PRIOR_EXECUTION_BYTES,
        RunEvent::Vector {
            vector:
                openengine_cluster_protocol::RunVector {
                    content: openengine_cluster_protocol::RunVectorContent::Request { .. },
                    ..
                },
        }
        | RunEvent::BranchParked { .. }
        | RunEvent::RequestPrepared { .. }
        | RunEvent::Suspended {
            suspension: openengine_cluster_protocol::RunSuspension::Request { .. },
        } => openengine_cluster_protocol::MAX_REQUEST_DECLARATION_BYTES,
        _ => MAX_EVENT_BYTES,
    };
    let event_bytes = json_size(event)?;
    if event_bytes > maximum {
        return Err(match event {
            RunEvent::NodeStarted {
                reference, input, ..
            } => RunLedgerError::NodeInputTooLarge {
                node: reference.node.clone(),
                input_bytes: json_size(input)?,
                event_bytes,
            },
            _ => RunLedgerError::EventTooLarge,
        });
    }
    Ok(())
}

fn json_size(value: &impl Serialize) -> Result<usize, RunLedgerError> {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .map_err(|_| RunLedgerError::Corrupt)
}

/// Freeze diagnostics with the primary outcome and include them in terminal events.
/// Earlier records in the same append are already projected, so event and status agree.
pub(crate) fn prepare_event(snapshot: &RunSnapshot, mut event: RunEvent) -> RunEvent {
    if let RunEvent::Terminal {
        result: TerminalResult::Failed { reason, context },
    }
    | RunEvent::PrimaryGraphCompleted {
        result: TerminalResult::Failed { reason, context },
        ..
    } = &mut event
        && (context.is_none()
            || (snapshot.primary_graph.is_none()
                && context.as_ref().is_some_and(|evidence| {
                    evidence.recorded.is_empty() && evidence.verifiers.is_empty()
                })))
        && reason.as_str() != "force_stopped"
    {
        let mut evidence = snapshot.failure_context.clone().unwrap_or_default();
        if let Some(reducer) = context.take() {
            evidence.primary = reducer.primary.or(evidence.primary);
            for visit in reducer.exhausted_loops {
                evidence.record_exhausted_loop(visit);
            }
            evidence.incomplete |= reducer.incomplete;
        }
        if *evidence != Default::default() {
            *context = Some(evidence);
        }
    }
    event
}

/// Project envelope timing without changing event validation or reducer semantics.
pub(crate) fn apply_stored_event(
    snapshot: &mut RunSnapshot,
    stored: &super::StoredRunEvent,
) -> Result<(), RunLedgerError> {
    apply_event(snapshot, &stored.event, cursor_sequence(&stored.cursor)?)?;
    if matches!(stored.event, RunEvent::Terminal { .. }) {
        snapshot.terminal_recorded_at = stored.recorded_at;
    }
    if let RunEvent::NodeStarted { reference, .. } = &stored.event {
        snapshot
            .executions
            .get_mut(&reference.execution)
            .ok_or(RunLedgerError::Corrupt)?
            .started_recorded_at = stored.recorded_at;
    }
    Ok(())
}

pub(crate) fn apply_event(
    snapshot: &mut RunSnapshot,
    event: &RunEvent,
    sequence: u64,
) -> Result<(), RunLedgerError> {
    if snapshot.terminal.is_some() {
        return Err(RunLedgerError::InvalidEvent("run is already terminal"));
    }
    if snapshot.phase == RunPhase::Suspended
        && !matches!(
            event,
            RunEvent::ForceStopRequested
                | RunEvent::Vector {
                    vector: openengine_cluster_protocol::RunVector {
                        content: openengine_cluster_protocol::RunVectorContent::Steer { .. }
                            | openengine_cluster_protocol::RunVectorContent::SteerReceipt { .. },
                        ..
                    }
                }
        )
    {
        return Err(RunLedgerError::InvalidEvent("run is suspended"));
    }
    validate_event(event)?;
    let before = crate::native_v2_request::inbox::active_holds(snapshot);
    apply_event_kind(snapshot, event, sequence)?;
    if before != crate::native_v2_request::inbox::active_holds(snapshot)
        || matches!(event, RunEvent::InboxFrontierRefresh)
    {
        snapshot.inbox_frontier_cut = Some(sequence);
    }
    snapshot.cursor = cursor_for(sequence);
    Ok(())
}

fn apply_inbox_frontier(
    snapshot: &mut RunSnapshot,
    event: &RunEvent,
) -> Result<(), RunLedgerError> {
    match event {
        RunEvent::InboxFrontierRetired => {
            snapshot.inbox_retired = true;
            Ok(())
        }
        RunEvent::InboxFrontierAcknowledged { ledger_cut } => {
            if Some(*ledger_cut) != snapshot.inbox_frontier_cut {
                return Err(RunLedgerError::InvalidEvent(
                    "inbox acknowledgment has a stale cut",
                ));
            }
            snapshot.inbox_acknowledged_cut = Some(*ledger_cut);
            Ok(())
        }
        RunEvent::InboxFrontierRefresh => Ok(()),
        _ => Err(RunLedgerError::InvalidEvent("expected inbox event")),
    }
}

fn apply_registered_event(
    snapshot: &mut RunSnapshot,
    event: &RunEvent,
) -> Result<(), RunLedgerError> {
    match event {
        RunEvent::RegisteredEntry { entry, entered_at } => {
            let pending = snapshot
                .registered_entry
                .as_ref()
                .filter(|(_, stamp)| stamp.is_none());
            if pending.map(|(id, _)| id) != entered_at.as_ref().map(|_| entry)
                || snapshot.phase != RunPhase::Running
            {
                return Err(RunLedgerError::InvalidEvent(
                    "unexpected registered clock stamp",
                ));
            }
            snapshot.registered_entry = Some((entry.clone(), *entered_at));
            Ok(())
        }
        RunEvent::RegisteredDecisionApplied { sequence, digest } => {
            if *sequence == 0
                || snapshot
                    .registered_decision
                    .as_ref()
                    .is_some_and(|(last, _)| last.checked_add(1) != Some(*sequence))
            {
                return Err(RunLedgerError::InvalidEvent(
                    "registered decision out of sequence",
                ));
            }
            snapshot.registered_decision = Some((*sequence, digest.clone()));
            Ok(())
        }
        _ => Err(RunLedgerError::InvalidEvent("expected registered event")),
    }
}

fn apply_event_kind(
    snapshot: &mut RunSnapshot,
    event: &RunEvent,
    sequence: u64,
) -> Result<(), RunLedgerError> {
    match event {
        RunEvent::RegisteredEntry { .. } | RunEvent::RegisteredDecisionApplied { .. } => {
            apply_registered_event(snapshot, event)
        }
        RunEvent::InboxFrontierRetired
        | RunEvent::InboxFrontierAcknowledged { .. }
        | RunEvent::InboxFrontierRefresh => apply_inbox_frontier(snapshot, event),
        RunEvent::RequestPrepared { .. } | RunEvent::FinalArtifactsPublished { .. } => {
            apply_publication_event(snapshot, event)
        }
        RunEvent::NodeInstancesReserved { through } => {
            apply_node_instances_reserved(snapshot, *through)
        }
        RunEvent::PriorExecution { execution } => apply_prior_execution(snapshot, execution),
        RunEvent::RunStarted => apply_run_started(snapshot, sequence),
        RunEvent::NodeStarted {
            reference,
            occurrence,
            attempt,
            input,
        } => apply_node_started(
            snapshot,
            NodeStart {
                reference,
                occurrence,
                attempt: *attempt,
                input,
            },
            sequence,
        ),
        RunEvent::DeliveryProgress { execution, status } => {
            require_active_execution(snapshot, *execution)?;
            let node = snapshot
                .executions
                .get_mut(execution)
                .ok_or(RunLedgerError::InvalidEvent("missing delivery execution"))?;
            node.delivery_progress = Some(status.clone());
            Ok(())
        }
        RunEvent::DeliveryState { execution, state } => {
            require_active_execution(snapshot, *execution)?;
            let node = snapshot
                .executions
                .get_mut(execution)
                .ok_or(RunLedgerError::InvalidEvent("unknown delivery execution"))?;
            node.delivery_state = Some(state.clone());
            Ok(())
        }
        RunEvent::NodeCompleted { completion } => {
            apply_node_completed(snapshot, completion, sequence)
        }
        RunEvent::BranchParked {
            execution,
            checkpoint,
        } => apply_branch_parked(snapshot, *execution, checkpoint, sequence),
        RunEvent::RequestDeferred { reference } => {
            active_node_mut(snapshot, reference)?.state = NodeState::SuspendedRequest {
                at: cursor_for(sequence),
            };
            Ok(())
        }
        RunEvent::WaitDeferred { reference } => {
            active_node_mut(snapshot, reference)?.state = NodeState::SuspendedWait {
                at: cursor_for(sequence),
            };
            Ok(())
        }
        RunEvent::ExecutionVoided { reference, reason } => {
            apply_execution_voided(snapshot, reference, *reason, sequence)
        }
        RunEvent::SafeLog { .. }
        | RunEvent::TokenUsageObserved { .. }
        | RunEvent::RunTokenUsageObserved { .. } => {
            apply_observation_event(snapshot, event, sequence)
        }
        RunEvent::PrimaryGraphCompleted {
            result,
            auxiliary_pending,
            delivery_execution,
        } => {
            apply_primary_graph_completed(snapshot, result, *auxiliary_pending, delivery_execution)
        }
        RunEvent::SuspendRequested => apply_suspend_requested(snapshot),
        RunEvent::Suspended { suspension } => apply_suspension(snapshot, suspension),
        RunEvent::Vector { vector } => apply_vector_event(snapshot, vector),
        RunEvent::AnswerActorRecorded {
            request_id,
            subject,
        } => {
            if snapshot
                .answer_subjects
                .insert(request_id.clone(), subject.clone())
                .is_some()
            {
                return Err(RunLedgerError::InvalidEvent(
                    "answer actor already recorded",
                ));
            }
            Ok(())
        }
        RunEvent::ForceStopRequested => apply_force_stop(snapshot),
        RunEvent::Terminal { result } => apply_terminal(snapshot, result),
    }
}

fn apply_suspend_requested(snapshot: &mut RunSnapshot) -> Result<(), RunLedgerError> {
    require_running(snapshot)?;
    if snapshot.suspend_requested {
        return Err(RunLedgerError::InvalidEvent(
            "suspension was already requested",
        ));
    }
    snapshot.suspend_requested = true;
    Ok(())
}

fn apply_vector_event(
    snapshot: &mut RunSnapshot,
    vector: &openengine_cluster_protocol::RunVector,
) -> Result<(), RunLedgerError> {
    if vector.run_id == snapshot.run_id
        && snapshot.force_stop_requested
        && matches!(
            vector.content,
            openengine_cluster_protocol::RunVectorContent::Answer { .. }
                | openengine_cluster_protocol::RunVectorContent::Expiry { .. }
        )
    {
        return Err(RunLedgerError::InvalidEvent(
            "run cannot accept an answer after force-stop",
        ));
    }
    if vector.run_id == snapshot.run_id
        && matches!(
            vector.content,
            openengine_cluster_protocol::RunVectorContent::Steer { .. }
        )
        && (!matches!(
            snapshot.phase,
            RunPhase::Admitted | RunPhase::Running | RunPhase::Suspended
        ) || snapshot.primary_graph.is_some())
    {
        return Err(RunLedgerError::InvalidEvent(
            "steer requires an admitted, running or suspended run before its graph ends",
        ));
    }
    reserve_vector_instance(snapshot, vector);
    Ok(())
}

fn apply_suspension(
    snapshot: &mut RunSnapshot,
    suspension: &openengine_cluster_protocol::RunSuspension,
) -> Result<(), RunLedgerError> {
    snapshot.pending_request = None;
    require_running(snapshot)?;
    if snapshot.active_executions().next().is_some() {
        return Err(RunLedgerError::InvalidEvent(
            "cannot suspend active executions",
        ));
    }
    snapshot.suspension = Some(suspension.clone());
    snapshot.phase = RunPhase::Suspended;
    Ok(())
}

fn apply_publication_event(
    snapshot: &mut RunSnapshot,
    event: &RunEvent,
) -> Result<(), RunLedgerError> {
    require_running(snapshot)?;
    match event {
        RunEvent::RequestPrepared { pending } => {
            if snapshot.pending_request.is_some()
                || !matches!(
                    pending.suspension,
                    openengine_cluster_protocol::RunSuspension::Request { .. }
                )
            {
                return Err(RunLedgerError::InvalidEvent(
                    "request already prepared or invalid",
                ));
            }
            snapshot.pending_request = Some(pending.clone());
            Ok(())
        }
        RunEvent::FinalArtifactsPublished { artifacts } => {
            if snapshot.primary_graph.is_some() || !snapshot.artifacts.is_empty() {
                return Err(RunLedgerError::InvalidEvent(
                    "final artifacts already published",
                ));
            }
            snapshot.artifacts = artifacts.clone();
            Ok(())
        }
        _ => Err(RunLedgerError::InvalidEvent("invalid publication event")),
    }
}

fn apply_observation_event(
    snapshot: &mut RunSnapshot,
    event: &RunEvent,
    sequence: u64,
) -> Result<(), RunLedgerError> {
    match event {
        RunEvent::SafeLog { .. } => apply_safe_log(snapshot, event, sequence),
        RunEvent::TokenUsageObserved { execution, usage } => {
            apply_token_usage(snapshot, *execution, usage.as_ref())
        }
        RunEvent::RunTokenUsageObserved { usage } => add_usage(snapshot, usage.as_ref()),
        _ => Err(RunLedgerError::InvalidEvent("invalid observation event")),
    }
}

fn apply_node_instances_reserved(
    snapshot: &mut RunSnapshot,
    through: u64,
) -> Result<(), RunLedgerError> {
    if snapshot.phase != RunPhase::Admitted || through < snapshot.node_instance_floor {
        return Err(RunLedgerError::InvalidEvent(
            "invalid node instance reservation",
        ));
    }
    snapshot.node_instance_floor = through;
    Ok(())
}

fn reserve_vector_instance(
    snapshot: &mut RunSnapshot,
    vector: &openengine_cluster_protocol::RunVector,
) {
    use openengine_cluster_protocol::RunVectorContent;
    let instance = match &vector.content {
        RunVectorContent::Steer {
            network: Some(network),
            ..
        } => network.origin.node_instance,
        RunVectorContent::SteerReceipt { node_instance, .. } => *node_instance,
        _ => return,
    };
    snapshot.node_instance_floor = snapshot.node_instance_floor.max(instance);
}

fn apply_prior_execution(
    snapshot: &mut RunSnapshot,
    execution: &crate::full_v1_reducer::DurableExecution,
) -> Result<(), RunLedgerError> {
    use crate::full_v1_reducer::DurableExecutionState;
    if snapshot.phase != RunPhase::Admitted
        || (matches!(execution.state, DurableExecutionState::Active)
            != execution
                .branch
                .as_ref()
                .is_some_and(|branch| branch.suspension.is_some()))
        || snapshot.execution_seed.last().is_some_and(|previous| {
            previous.execution >= execution.execution
                || previous.dispatch_position >= execution.dispatch_position
        })
    {
        return Err(RunLedgerError::InvalidEvent(
            "invalid prerequisite execution",
        ));
    }
    snapshot.execution_seed.push(execution.clone());
    Ok(())
}

fn apply_run_started(snapshot: &mut RunSnapshot, sequence: u64) -> Result<(), RunLedgerError> {
    if snapshot.phase != RunPhase::Admitted {
        return Err(RunLedgerError::InvalidEvent("run already started"));
    }
    for prior in &snapshot.execution_seed {
        let Some(branch) = &prior.branch else {
            continue;
        };
        let Some(hold) = &branch.suspension else {
            continue;
        };
        let at = cursor_for(sequence);
        let state = match hold {
            openengine_cluster_protocol::RunSuspension::Request { .. } => {
                NodeState::SuspendedRequest { at: at.clone() }
            }
            openengine_cluster_protocol::RunSuspension::Inbox { .. } => {
                NodeState::SuspendedInbox { at: at.clone() }
            }
            openengine_cluster_protocol::RunSuspension::Wait { .. } => {
                NodeState::SuspendedWait { at: at.clone() }
            }
            _ => return Err(RunLedgerError::InvalidEvent("invalid branch continuation")),
        };
        let reference = ExecutionRef {
            origin_run_id: prior.origin_run_id.clone(),
            public_run_id: snapshot.public_run_id.clone(),
            run_id: snapshot.run_id.clone(),
            node: prior.occurrence.node.clone(),
            node_instance: prior.node_instance,
            execution: prior.execution,
        };
        snapshot.executions.insert(
            prior.execution,
            NodeSnapshot {
                reference,
                occurrence: prior.occurrence.clone(),
                attempt: prior.attempt,
                input: prior.input.clone(),
                started_at: at,
                started_recorded_at: None,
                state,
                delivery_state: None,
                provider_retry_at: None,
                delivery_progress: prior.delivery_progress().cloned().map(Box::new),
                failure_diagnostic: false,
            },
        );
        snapshot.branches.insert(prior.execution, branch.clone());
    }
    snapshot.phase = RunPhase::Running;
    Ok(())
}

struct NodeStart<'a> {
    reference: &'a ExecutionRef,
    occurrence: &'a StructuralOccurrence,
    attempt: PositiveInteger,
    input: &'a Value,
}

fn apply_node_started(
    snapshot: &mut RunSnapshot,
    start: NodeStart<'_>,
    sequence: u64,
) -> Result<(), RunLedgerError> {
    let NodeStart {
        reference,
        occurrence,
        attempt,
        input,
    } = start;
    require_running(snapshot)?;
    require_run(snapshot, reference)?;
    require_new_dispatch(snapshot, reference)?;
    snapshot.executions.insert(
        reference.execution,
        NodeSnapshot {
            started_recorded_at: None,
            delivery_state: None,
            provider_retry_at: None,
            delivery_progress: None,
            reference: reference.clone(),
            occurrence: occurrence.clone(),
            attempt,
            input: input.clone(),
            started_at: cursor_for(sequence),
            state: NodeState::Active,
            failure_diagnostic: false,
        },
    );
    Ok(())
}

fn require_new_dispatch(
    snapshot: &RunSnapshot,
    reference: &ExecutionRef,
) -> Result<(), RunLedgerError> {
    if snapshot.force_stop_requested {
        return Err(RunLedgerError::InvalidEvent(
            "cannot dispatch after force-stop",
        ));
    }
    if snapshot.executions.contains_key(&reference.execution)
        || snapshot
            .execution_seed
            .iter()
            .any(|prior| prior.execution == reference.execution)
    {
        return Err(RunLedgerError::InvalidEvent(
            "execution was already dispatched",
        ));
    }
    Ok(())
}

fn apply_node_completed(
    snapshot: &mut RunSnapshot,
    completion: &NodeCompletion,
    sequence: u64,
) -> Result<(), RunLedgerError> {
    require_run(snapshot, &completion.reference)?;
    if matches!(
        &completion.outcome,
        openengine_cluster_protocol::WorkerOutcome::Verified { artifacts, .. }
            | openengine_cluster_protocol::WorkerOutcome::Verifier { artifacts, .. }
            if !artifacts.is_empty()
    ) {
        return Err(RunLedgerError::InvalidEvent(
            "native-v2 node outcomes cannot contain artifact references",
        ));
    }
    completion
        .outcome
        .validate()
        .map_err(|_| RunLedgerError::InvalidEvent("invalid worker outcome"))?;
    settle_branch(snapshot, &completion.reference, Some(&completion.outcome))?;
    active_node_mut(snapshot, &completion.reference)?.state = NodeState::Completed {
        at: cursor_for(sequence),
        outcome: completion.outcome.clone(),
    };
    Ok(())
}

fn settle_branch(
    snapshot: &mut RunSnapshot,
    reference: &ExecutionRef,
    outcome: Option<&openengine_cluster_protocol::WorkerOutcome>,
) -> Result<(), RunLedgerError> {
    if let Some(checkpoint) = snapshot.branches.get_mut(&reference.execution)
        && checkpoint.suspension.is_some()
    {
        crate::native_v2_request::settle_branch(checkpoint, outcome);
        let node = snapshot
            .executions
            .get_mut(&reference.execution)
            .ok_or(RunLedgerError::InvalidEvent("unknown parked execution"))?;
        node.state = NodeState::Active;
    }
    Ok(())
}

fn apply_branch_parked(
    snapshot: &mut RunSnapshot,
    execution: ExecutionId,
    checkpoint: &crate::full_v1_reducer::BranchCheckpoint,
    sequence: u64,
) -> Result<(), RunLedgerError> {
    require_running(snapshot)?;
    let hold = checkpoint
        .suspension
        .as_ref()
        .ok_or(RunLedgerError::InvalidEvent("missing branch suspension"))?;
    let node = snapshot
        .executions
        .get_mut(&execution)
        .ok_or(RunLedgerError::InvalidEvent("unknown branch execution"))?;
    if node.reference.node != *hold.node() || snapshot.branches.contains_key(&execution) {
        return Err(RunLedgerError::InvalidEvent("invalid branch suspension"));
    }
    match (hold, &node.state) {
        (openengine_cluster_protocol::RunSuspension::Inbox { .. }, NodeState::Active) => {
            node.state = NodeState::SuspendedInbox {
                at: cursor_for(sequence),
            };
        }
        (openengine_cluster_protocol::RunSuspension::Wait { .. }, NodeState::Active) => {
            node.state = NodeState::SuspendedWait {
                at: cursor_for(sequence),
            };
        }
        (
            openengine_cluster_protocol::RunSuspension::Request { .. },
            NodeState::SuspendedRequest { .. },
        ) if snapshot
            .pending_request
            .as_ref()
            .and_then(|p| p.branch.as_ref())
            .is_some_and(|(id, _)| *id == execution) =>
        {
            snapshot.pending_request = None;
        }
        _ => return Err(RunLedgerError::InvalidEvent("invalid parked execution")),
    }
    snapshot
        .branches
        .insert(execution, Box::new(checkpoint.clone()));
    Ok(())
}

fn apply_execution_voided(
    snapshot: &mut RunSnapshot,
    reference: &ExecutionRef,
    reason: ExecutionVoidReason,
    sequence: u64,
) -> Result<(), RunLedgerError> {
    require_run(snapshot, reference)?;
    settle_branch(snapshot, reference, None)?;
    active_node_mut(snapshot, reference)?.state = NodeState::Voided {
        at: cursor_for(sequence),
        reason,
    };
    Ok(())
}

fn apply_safe_log(
    snapshot: &mut RunSnapshot,
    event: &RunEvent,
    sequence: u64,
) -> Result<(), RunLedgerError> {
    if let RunEvent::SafeLog {
        execution: Some(id),
        stream,
        ..
    } = event
    {
        let node = snapshot
            .executions
            .get_mut(id)
            .ok_or(RunLedgerError::InvalidEvent(
                "log references an unknown execution",
            ))?;
        if let super::SafeLogStream::ProviderRetry(at) = stream {
            node.provider_retry_at = *at;
        }
    }
    apply_failure_diagnostic(snapshot, event, sequence)
}

fn apply_failure_diagnostic(
    snapshot: &mut RunSnapshot,
    event: &RunEvent,
    sequence: u64,
) -> Result<(), RunLedgerError> {
    let RunEvent::SafeLog {
        execution,
        stream,
        line,
        diagnostic: Some(kind),
        ..
    } = event
    else {
        return Ok(());
    };
    if match kind {
        FailureDiagnosticKind::Verifier => {
            *stream != super::SafeLogStream::System || execution.is_none()
        }
        FailureDiagnosticKind::Failure | FailureDiagnosticKind::Incomplete => {
            *stream != super::SafeLogStream::Error
        }
    } {
        return Err(RunLedgerError::InvalidEvent(
            "failure diagnostic must use the error stream",
        ));
    }
    if *kind == FailureDiagnosticKind::Incomplete {
        snapshot.failure_context.get_or_insert_default().incomplete = true;
        return Ok(());
    }
    let public_execution = diagnostic_execution(snapshot, *execution, *kind)?;
    let message = BoundedLogMessage::new(crate::native_v2_runner::bounded_log_text(
        crate::native_v2_contract::visible_text(line.as_str()),
        openengine_cluster_protocol::MAX_LOG_MESSAGE_BYTES,
    ))
    .unwrap_or_else(|_| BoundedLogMessage::redacted());
    let diagnostic = FailureDiagnostic {
        message,
        execution: public_execution,
        cursor: Some(cursor_for(sequence)),
    };
    let context = snapshot.failure_context.get_or_insert_default();
    if *kind == FailureDiagnosticKind::Verifier {
        context.record_verifier(diagnostic);
    } else if execution.is_none() && context.primary.is_none() {
        context.primary = Some(diagnostic);
    } else {
        context.record(diagnostic);
    }
    Ok(())
}

fn diagnostic_execution(
    snapshot: &mut RunSnapshot,
    execution: Option<ExecutionId>,
    kind: FailureDiagnosticKind,
) -> Result<Option<ActiveExecution>, RunLedgerError> {
    match execution {
        Some(id) => {
            let node = snapshot
                .executions
                .get_mut(&id)
                .ok_or(RunLedgerError::InvalidEvent(
                    "diagnostic execution was not dispatched",
                ))?;
            node.failure_diagnostic |= kind == FailureDiagnosticKind::Failure;
            Ok(Some(ActiveExecution {
                provider_retry_at: None,
                started_at: None,
                execution: node
                    .reference
                    .public_execution()
                    .map_err(|_| RunLedgerError::Corrupt)?,
                node: node.reference.node.clone(),
                map_indices: node.occurrence.map_indices.clone(),
            }))
        }
        None => Ok(None),
    }
}

fn apply_token_usage(
    snapshot: &mut RunSnapshot,
    execution: ExecutionId,
    usage: Option<&TokenUsageDelta>,
) -> Result<(), RunLedgerError> {
    require_active_execution(snapshot, execution)?;
    add_usage(snapshot, usage)
}

fn add_usage(
    snapshot: &mut RunSnapshot,
    usage: Option<&TokenUsageDelta>,
) -> Result<(), RunLedgerError> {
    let part = usage.map(|usage| TokenUsage {
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        cache_read_input_tokens: usage.cache_read_input_tokens,
        cache_creation_input_tokens: usage.cache_creation_input_tokens,
        complete: true,
    });
    if let Some(part) = &part {
        return merge_usage(&mut snapshot.token_usage, Some(part));
    }
    snapshot
        .token_usage
        .get_or_insert_with(|| TokenUsage {
            input_tokens: TokenCount::default(),
            output_tokens: TokenCount::default(),
            cache_read_input_tokens: None,
            cache_creation_input_tokens: None,
            complete: false,
        })
        .complete = false;
    Ok(())
}

/// A part without model work contributes zero; an unreported invocation is
/// already represented by a present, incomplete total.
pub fn merge_usage(
    total: &mut Option<TokenUsage>,
    part: Option<&TokenUsage>,
) -> Result<(), RunLedgerError> {
    let Some(part) = part else { return Ok(()) };
    let Some(total) = total else {
        *total = Some(part.clone());
        return Ok(());
    };
    total.input_tokens = add_tokens(total.input_tokens, part.input_tokens)?;
    total.output_tokens = add_tokens(total.output_tokens, part.output_tokens)?;
    total.cache_read_input_tokens =
        add_optional_tokens(total.cache_read_input_tokens, part.cache_read_input_tokens)?;
    total.cache_creation_input_tokens = add_optional_tokens(
        total.cache_creation_input_tokens,
        part.cache_creation_input_tokens,
    )?;
    total.complete &= part.complete;
    Ok(())
}

fn require_active_execution(
    snapshot: &RunSnapshot,
    execution: ExecutionId,
) -> Result<(), RunLedgerError> {
    match snapshot.executions.get(&execution) {
        Some(node) if matches!(node.state, NodeState::Active) => Ok(()),
        Some(_) => Err(RunLedgerError::InvalidEvent(
            "token usage references a settled execution",
        )),
        None => Err(RunLedgerError::InvalidEvent(
            "token usage references an unknown execution",
        )),
    }
}

fn add_tokens(left: TokenCount, right: TokenCount) -> Result<TokenCount, RunLedgerError> {
    left.checked_add(right)
        .ok_or(RunLedgerError::InvalidEvent("token usage overflow"))
}

fn add_optional_tokens(
    left: Option<TokenCount>,
    right: Option<TokenCount>,
) -> Result<Option<TokenCount>, RunLedgerError> {
    match (left, right) {
        (Some(left), Some(right)) => add_tokens(left, right).map(Some),
        _ => Ok(None),
    }
}

fn apply_primary_graph_completed(
    snapshot: &mut RunSnapshot,
    result: &TerminalResult,
    auxiliary_pending: bool,
    delivery_execution: &Option<ExecutionId>,
) -> Result<(), RunLedgerError> {
    if !matches!(snapshot.phase, RunPhase::Running | RunPhase::Stopping) {
        return Err(RunLedgerError::InvalidEvent(
            "primary graph has not started",
        ));
    }
    if snapshot.primary_graph.is_some() {
        return Err(RunLedgerError::InvalidEvent(
            "primary graph already completed",
        ));
    }
    if snapshot.active_executions().next().is_some() {
        return Err(RunLedgerError::InvalidEvent(
            "primary graph still has active executions",
        ));
    }
    if delivery_execution.is_some_and(|execution| snapshot.execution_output(execution).is_none()) {
        return Err(RunLedgerError::InvalidEvent(
            "delivery evidence references no completed verifier",
        ));
    }
    snapshot.primary_graph = Some(PrimaryGraphCompletion {
        result: result.clone(),
        auxiliary_pending,
        delivery_execution: *delivery_execution,
    });
    Ok(())
}

fn apply_force_stop(snapshot: &mut RunSnapshot) -> Result<(), RunLedgerError> {
    if snapshot.force_stop_requested {
        return Err(RunLedgerError::InvalidEvent(
            "force-stop was already requested",
        ));
    }
    snapshot.force_stop_requested = true;
    snapshot.phase = RunPhase::Stopping;
    Ok(())
}

fn apply_terminal(
    snapshot: &mut RunSnapshot,
    result: &TerminalResult,
) -> Result<(), RunLedgerError> {
    if snapshot.active_executions().next().is_some() {
        return Err(RunLedgerError::InvalidEvent(
            "cannot finish with active executions",
        ));
    }
    if let Some(primary) = &mut snapshot.primary_graph {
        primary.auxiliary_pending = false;
    }
    snapshot.terminal = Some(result.clone());
    snapshot.phase = RunPhase::Finished;
    Ok(())
}

fn require_running(snapshot: &RunSnapshot) -> Result<(), RunLedgerError> {
    (snapshot.phase == RunPhase::Running && snapshot.primary_graph.is_none())
        .then_some(())
        .ok_or(RunLedgerError::InvalidEvent("run is not dispatchable"))
}

fn require_run(snapshot: &RunSnapshot, reference: &ExecutionRef) -> Result<(), RunLedgerError> {
    (snapshot.run_id == reference.run_id)
        .then_some(())
        .ok_or(RunLedgerError::InvalidEvent(
            "execution belongs to another run",
        ))
}

fn active_node_mut<'a>(
    snapshot: &'a mut RunSnapshot,
    reference: &ExecutionRef,
) -> Result<&'a mut NodeSnapshot, RunLedgerError> {
    let node = snapshot
        .executions
        .get_mut(&reference.execution)
        .ok_or(RunLedgerError::InvalidEvent("execution was not dispatched"))?;
    if node.reference != *reference {
        return Err(RunLedgerError::InvalidEvent(
            "execution reference does not match dispatch",
        ));
    }
    if !matches!(node.state, NodeState::Active) {
        return Err(RunLedgerError::InvalidEvent("execution is already settled"));
    }
    Ok(node)
}
