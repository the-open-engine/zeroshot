use super::*;
use crate::{
    native_v2_request::{self as requests, inbox::InboxWaitSyncResult},
    v2_run_ledger::{NodeState, apply_event, cursor_sequence},
};
use openengine_cluster_protocol::{RequestResolution, RunSuspension};

impl NativeV2PlatformController {
    /// The caller owns the branch turn or an unactivated preparation. A decision
    /// and its evidence share an append. Retries may replay an acknowledged prefix.
    pub(in crate::native_v2_platform) async fn apply_registered_decisions(
        &self,
        stored: &mut StoredRun,
        decisions: Vec<RegisteredDecision>,
        engine: Option<&PortableRunEngine>,
    ) -> Result<(), NativeV2PlatformError> {
        for decision in decisions {
            let sequence = decision.sequence;
            let Some(digest) = next_decision(&stored.snapshot, &decision)? else {
                continue;
            };
            let mut events = Vec::new();
            if stored.snapshot.phase == RunPhase::Admitted {
                let next = cursor_sequence(&stored.snapshot.cursor)?
                    .checked_add(1)
                    .ok_or(RunLedgerError::InvalidCursor)?;
                apply_event(&mut stored.snapshot, &RunEvent::RunStarted, next)?;
                events.push(RunEvent::RunStarted);
            }
            let id = &stored.snapshot.run_id;
            let mut roots = None;
            match (decision.resolution, decision.inbox, decision.revoked) {
                (Some(resolution), None, false)
                    if resolution.request_id().is_some_and(|id| {
                        stored.snapshot.voided_waits().any(|wait| {
                            matches!(wait,
                        crate::full_v1_reducer::VoidedWait::Request(voided) if voided == id)
                        })
                    }) => {} // A parallel winner already retired this exact visit.
                (Some(mut resolution), None, false) => {
                    let request_id = resolution.request_id().ok_or_else(invalid)?;
                    let hold = requests::selected(&stored.snapshot, Some(request_id))
                        .map_err(|_| invalid())?;
                    let RunSuspension::Request { request, .. } = hold else {
                        return Err(invalid());
                    };
                    if let Some(id) = resolution.answer_vector_id() {
                        super::super::wake_answers::ensure_answer_vector_id_available(
                            self.ledger.as_ref(),
                            &stored.snapshot.run_id,
                            id,
                        )
                        .await?;
                    }
                    if let RequestResolution::Answer { answer, .. } = &resolution
                        && crate::native_v2_files::inputs::has_file_inputs(
                            &request.output,
                            &answer.output,
                        )
                    {
                        let admission = RunId::new(format!("answer-{}-{sequence}", id.as_str()));
                        self.accept_request_files(stored, &admission, &mut resolution)
                            .await?;
                        if engine.is_some() {
                            roots = Some(
                                self.allocator
                                    .materialize_answer_files(id)
                                    .await
                                    .map_err(NativeV2PlatformError::InvalidRequest)?,
                            );
                        }
                    }
                    requests::validate_resolution(&stored.snapshot, id, &resolution)
                        .map_err(NativeV2PlatformError::InvalidRequest)?;
                    events.extend(
                        crate::native_v2_supervisor::branch_answer_events(
                            &stored.snapshot,
                            hold,
                            &resolution,
                        )
                        .map_err(NativeV2PlatformError::InvalidRequest)?,
                    );
                }
                (None, Some(value), false) => {
                    events.extend(inbox_events(&stored.snapshot, value)?);
                }
                (None, None, true) => {
                    for node in stored
                        .snapshot
                        .executions
                        .values()
                        .filter(|node| matches!(node.state, NodeState::SuspendedInbox { .. }))
                    {
                        events.push(RunEvent::NodeCompleted {
                            completion: crate::native_v2_contract::NodeCompletion {
                                reference: node.reference.clone(),
                                outcome: WorkerOutcome::declared_failure(WorkerErrorCode::Refusal),
                            },
                        });
                    }
                }
                _ => return Err(invalid()),
            }
            events.push(RunEvent::RegisteredDecisionApplied { sequence, digest });
            stored.snapshot = self.ledger.append(id, events).await?.snapshot;
            if let (Some(engine), Some(roots)) = (engine, roots) {
                engine.replace_file_inputs(roots);
            }
        }
        Ok(())
    }
}

fn invalid() -> NativeV2PlatformError {
    NativeV2PlatformError::InvalidRequest("invalid or obsolete registered decision".into())
}

fn next_decision(
    snapshot: &RunSnapshot,
    decision: &RegisteredDecision,
) -> Result<Option<String>, NativeV2PlatformError> {
    let sequence = decision.sequence;
    let digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(decision).map_err(|_| invalid())?)
    );
    let last = snapshot.registered_decision.as_ref();
    let applied = last.map_or(0, |(seq, _)| *seq);
    if sequence == 0 || (sequence == applied && last.is_some_and(|(_, d)| d != &digest)) {
        return Err(invalid());
    }
    if sequence <= applied {
        return Ok(None);
    }
    if applied.checked_add(1) != Some(sequence) {
        return Err(invalid());
    }
    Ok(Some(digest))
}

fn inbox_events(
    snapshot: &RunSnapshot,
    value: serde_json::Value,
) -> Result<Vec<RunEvent>, NativeV2PlatformError> {
    let reply: InboxWaitSyncResult = serde_json::from_value(value).map_err(|_| invalid())?;
    Ok(crate::native_v2_supervisor::registered_inbox_events(
        snapshot, &reply,
    )?)
}
