use super::*;

pub(super) fn status_result(
    snapshot: &RunSnapshot,
) -> Result<RunStatusResult, NativeV2ObservationError> {
    Ok(RunStatusResult {
        steering: Default::default(),
        delivery_status: snapshot.delivery_status(),
        part_id: snapshot.run_id.clone(),
        current_part_id: snapshot.run_id.clone(),
        run_id: snapshot.run_id.clone(),
        title: snapshot.title.clone(),
        source: snapshot.source.clone(),
        workspace: snapshot.workspace.clone(),
        context_sources: snapshot.context_sources.clone(),
        size: snapshot.size.clone(),
        at_cursor: snapshot.cursor.clone(),
        status: status_from_snapshot(snapshot)?,
        controller: None,
        workspace_recovery: Default::default(),
    })
}

pub(super) fn status_from_snapshot(
    snapshot: &RunSnapshot,
) -> Result<RunStatus, NativeV2ObservationError> {
    let active_executions = || {
        snapshot
            .active_executions()
            .map(|node| {
                Ok(ActiveExecution {
                    provider_retry_at: node.provider_retry_at,
                    started_at: node.started_recorded_at,
                    execution: opaque_execution(&node.reference)?,
                    node: node.reference.node.clone(),
                    map_indices: node.occurrence.map_indices.clone(),
                })
            })
            .collect::<Result<Vec<_>, NativeV2ObservationError>>()
    };
    match snapshot.phase {
        RunPhase::Admitted => Ok(RunStatus::Admitted {}),
        RunPhase::Running => Ok(RunStatus::Running {
            suspend_requested: snapshot.suspend_requested,
            active_executions: active_executions()?,
            graph_result: snapshot
                .primary_graph
                .as_ref()
                .map(|primary| primary.result.clone()),
        }),
        RunPhase::Stopping => Ok(RunStatus::Stopping {
            active_executions: active_executions()?,
            graph_result: snapshot
                .primary_graph
                .as_ref()
                .map(|primary| primary.result.clone()),
        }),
        RunPhase::Suspended => Ok(RunStatus::Suspended {
            suspension: suspended_frontier(snapshot)?,
            metadata: run_metadata(snapshot),
        }),
        RunPhase::Finished => Ok(RunStatus::Finished {
            terminal_result: snapshot
                .terminal
                .clone()
                .ok_or(NativeV2ObservationError::InvalidState)?,
            metadata: run_metadata(snapshot),
        }),
    }
}

/// Ordinary run observation never grants request-read authority.
fn suspended_frontier(
    snapshot: &RunSnapshot,
) -> Result<openengine_cluster_protocol::RunSuspension, NativeV2ObservationError> {
    use openengine_cluster_protocol::RunSuspension;
    let mut hold = public_suspension(
        snapshot
            .suspension
            .as_ref()
            .ok_or(NativeV2ObservationError::InvalidState)?,
    );
    if let RunSuspension::Handoff {
        child_run_id,
        handoff_children,
        ..
    } = &mut hold
    {
        *handoff_children = snapshot
            .branches
            .values()
            .filter_map(|b| match b.suspension.as_ref()? {
                RunSuspension::Handoff {
                    child_run_id: id, ..
                } if id != child_run_id => Some(id.clone()),
                _ => None,
            })
            .collect();
    }
    Ok(hold)
}

pub(crate) fn public_suspension(
    suspension: &openengine_cluster_protocol::RunSuspension,
) -> openengine_cluster_protocol::RunSuspension {
    let mut suspension = suspension.clone();
    if let openengine_cluster_protocol::RunSuspension::Request { request, .. } = &mut suspension {
        request.artifacts.clear();
    }
    suspension
}

pub(super) fn run_metadata(snapshot: &RunSnapshot) -> RunMetadata {
    RunMetadata {
        artifacts: if snapshot.primary_graph.as_ref().is_some_and(|primary| {
            matches!(
                primary.result,
                openengine_cluster_protocol::TerminalResult::Succeeded { .. }
            )
        }) {
            snapshot.artifacts.clone()
        } else {
            Default::default()
        },
        token_usage: snapshot.token_usage.clone(),
        delivery_receipt: snapshot.delivery_receipt(),
    }
}

pub(super) fn changes_public_status(event: &RunEvent) -> bool {
    if let RunEvent::SafeLog { stream, .. } = event {
        return matches!(stream, SafeLogStream::ProviderRetry(_));
    }
    !matches!(
        event,
        RunEvent::FinalArtifactsPublished { .. }
            | RunEvent::AnswerActorRecorded { .. }
            | RunEvent::RequestPrepared { .. }
            | RunEvent::Vector { .. }
            | RunEvent::DeliveryState { .. }
            | RunEvent::TokenUsageObserved { .. }
            | RunEvent::RunTokenUsageObserved { .. }
    )
}

pub(super) fn log_notification(
    subscription_id: &SubscriptionId,
    snapshot: &RunSnapshot,
    filter: Option<ExecutionId>,
    stored: &StoredRunEvent,
) -> Result<Option<RunLogEventNotification>, NativeV2ObservationError> {
    let RunEvent::SafeLog {
        execution,
        timestamp,
        stream,
        line,
        ..
    } = &stored.event
    else {
        return Ok(None);
    };
    if filter.is_some() && filter != *execution {
        return Ok(None);
    }
    let public_execution = execution
        .map(|execution| {
            snapshot
                .executions
                .get(&execution)
                .ok_or(NativeV2ObservationError::InvalidState)
                .and_then(|node| opaque_execution(&node.reference))
        })
        .transpose()?;
    Ok(Some(RunLogEventNotification {
        map_indices: execution
            .and_then(|id| snapshot.executions.get(&id))
            .map_or_else(Vec::new, |node| node.occurrence.map_indices.clone()),
        subscription_id: subscription_id.clone(),
        part_id: snapshot.run_id.clone(),
        run_id: snapshot.run_id.clone(),
        cursor: stored.cursor.clone(),
        timestamp: *timestamp,
        execution: public_execution,
        record: log_record(*stream, line.as_str())?,
    }))
}

fn log_record(stream: SafeLogStream, line: &str) -> Result<LogRecord, NativeV2ObservationError> {
    let level = match stream {
        SafeLogStream::Output => LogLevel::Info,
        SafeLogStream::Error => LogLevel::Error,
        SafeLogStream::System | SafeLogStream::ProviderRetry(_) => LogLevel::Debug,
    };
    Ok(LogRecord {
        level,
        target: BoundedLogTarget::new(LOG_TARGET)
            .map_err(|_| NativeV2ObservationError::InvalidState)?,
        message: BoundedLogMessage::new(crate::native_v2_runner::bounded_log_text(
            visible_text(line),
            openengine_cluster_protocol::MAX_LOG_MESSAGE_BYTES,
        ))
        .unwrap_or_else(|_| BoundedLogMessage::redacted()),
    })
}

pub(super) fn bounded_attach_output(text: &str) -> BoundedAssistantOutput {
    BoundedAssistantOutput::new(visible_text(text))
        .unwrap_or_else(|_| BoundedAssistantOutput::redacted())
}

pub(super) fn require_active_reference(
    snapshot: &RunSnapshot,
    reference: &ExecutionRef,
) -> Result<(), NativeV2ObservationError> {
    let node = snapshot
        .executions
        .get(&reference.execution)
        .ok_or(NativeV2ObservationError::ExecutionNotFound)?;
    if node.reference != *reference {
        return Err(NativeV2ObservationError::ExecutionNotFound);
    }
    if !matches!(node.state, NodeState::Active) {
        return Err(NativeV2ObservationError::ExecutionNotActive);
    }
    Ok(())
}

pub(super) fn resolve_public_execution(
    snapshot: &RunSnapshot,
    public: &PublicExecutionRef,
) -> Result<ExecutionId, NativeV2ObservationError> {
    for node in snapshot.executions.values() {
        if opaque_execution(&node.reference)? == *public {
            return Ok(node.reference.execution);
        }
    }
    Err(NativeV2ObservationError::ExecutionNotFound)
}

pub(super) fn opaque_execution(
    reference: &ExecutionRef,
) -> Result<PublicExecutionRef, NativeV2ObservationError> {
    reference
        .public_execution()
        .map_err(|_| NativeV2ObservationError::InvalidState)
}

#[cfg(test)]
#[path = "projection/tests.rs"]
mod tests;
