use std::collections::BTreeSet;

use openengine_cluster_protocol::{
    RequestResolution, RunSuspension, RunVector, RunVectorContent, VectorId,
};

use super::*;
use super::preparation::WakePreparation;
use crate::native_v2_hosting::{HostedRequestContinuation, HostedWakeAnswers};
use crate::v2_run_ledger::{RunPhase, RunSnapshot, apply_event, cursor_sequence};

pub(super) fn has_restored_workspace(run_id: &RunId, vectors: &[RunVector]) -> bool {
    vectors.iter().any(|vector| {
        &vector.run_id == run_id && matches!(vector.content, RunVectorContent::Continuation { .. })
    })
}

pub(super) async fn ensure_answer_vector_id_available(
    ledger: &dyn RunLedger,
    run_id: &RunId,
    id: &VectorId,
) -> Result<(), NativeV2PlatformError> {
    match ledger.vector_cursor(run_id, id).await {
        Err(RunLedgerError::VectorNotFound) => Ok(()),
        Ok(_) => Err(NativeV2PlatformError::InvalidRequest(
            "answer vector ID is already in use".into(),
        )),
        Err(error) => Err(error.into()),
    }
}

impl NativeV2PlatformController {
    pub(super) async fn initialize_allocated(
        &self,
        stored: &mut StoredRun,
        execution_seed: Vec<crate::full_v1_reducer::DurableExecution>,
        (vector_seed, mut continuation): (Vec<RunVector>, Option<HostedRequestContinuation>),
    ) -> Result<(), NativeV2PlatformError> {
        let run_id = stored.snapshot.run_id.clone();
        let expiry = vector_seed.iter().find_map(|vector| match &vector.content {
            openengine_cluster_protocol::RunVectorContent::Expiry { request_id }
                if vector.run_id == run_id =>
            {
                Some(request_id)
            }
            _ => None,
        });
        let node = expiry.and_then(|id| {
            vector_seed.iter().find_map(|vector| match &vector.content {
                openengine_cluster_protocol::RunVectorContent::Request { node, .. }
                    if &vector.id == id =>
                {
                    Some(node)
                }
                _ => None,
            })
        });
        let mut log =
            crate::native_v2_supervisor::logging::request_expiry_log(&execution_seed, node)?;
        let expected = continuation.as_ref().and_then(|receipt| {
            let RunSuspension::Request { request, .. } = &receipt.suspension else {
                return None;
            };
            Some(crate::native_v2_request::resolution_vector(
                request,
                &receipt.resolution,
            ))
        });
        for vector in vector_seed {
            let mut events = Vec::new();
            if let Some(receipt) = &continuation
                && let RunSuspension::Request { request, .. } = &receipt.suspension
                && vector.run_id == run_id
                && expected.as_ref() == Some(&vector.content)
            {
                events = crate::native_v2_request::acceptance_events(
                    &run_id,
                    request,
                    &receipt.resolution,
                )?;
                continuation = None;
            }
            // Preserve the host's vector identity and timestamp. Commit its public value and
            // private actor correlation together, just as for live and waking answers.
            let event = RunEvent::Vector { vector };
            if events.is_empty() {
                events.push(event);
            } else {
                events[0] = event;
            }
            stored.snapshot = self
                .ledger
                .append(&stored.snapshot.run_id, events)
                .await?
                .snapshot;
        }
        if continuation.is_some() {
            return Err(invalid_receipt());
        }
        if !execution_seed.is_empty() {
            let mut events = Vec::new();
            for execution in execution_seed {
                if matches!(&log, Some((id, _)) if *id == execution.execution) {
                    events.extend(log.take().map(|(_, event)| event));
                }
                events.push(RunEvent::PriorExecution { execution });
            }
            stored.snapshot = self
                .ledger
                .append(&stored.snapshot.run_id, events)
                .await?
                .snapshot;
        }
        self.observability
            .track_runtime(&stored.snapshot, Some(&stored.admitted))?;
        Ok(())
    }

    pub(super) async fn finish_wake_preparation(
        &self,
        stored: &mut StoredRun,
        runner: &dyn NodeRunner,
        mut wake: WakePreparation,
    ) -> Result<(), NativeV2PlatformError> {
        // RunStarted and its answers are one append. A replay after that append already owns them.
        if stored.snapshot.phase != RunPhase::Admitted {
            return Ok(());
        }
        let events = tokio::select! {
            biased;
            _ = wake.cancellation.wait_for(|value| *value) => {
                return Err(NativeV2PlatformError::InvalidRequest(
                    "run force-stopped during wake".into()
                ));
            }
            _ = tokio::time::sleep_until(wake.deadline) => {
                return Err(NativeV2PlatformError::PreparationTimeout);
            }
            events = self.prepare_wake_answers(stored, runner) => events?,
        };
        if !events.is_empty() {
            stored.snapshot = self
                .ledger
                .append(&stored.snapshot.run_id, events)
                .await?
                .snapshot;
        }
        Ok(())
    }

    async fn prepare_wake_answers(
        &self,
        stored: &StoredRun,
        runner: &dyn NodeRunner,
    ) -> Result<Vec<RunEvent>, NativeV2PlatformError> {
        let run_id = &stored.snapshot.run_id;
        let mut prepared = WakeStartup::default();
        while let HostedWakeAnswers::Pending(answers) = self
            .allocator
            .try_seal_request_answers(run_id, prepared.answers.len())
            .await?
        {
            if prepared
                .extend(self.ledger.as_ref(), stored, answers)
                .await?
            {
                self.prepare_wake_file_inputs(run_id, runner).await?;
            }
        }
        Ok(prepared.events)
    }

    async fn prepare_wake_file_inputs(
        &self,
        run_id: &RunId,
        runner: &dyn NodeRunner,
    ) -> Result<(), NativeV2PlatformError> {
        let prepared = self
            .allocator
            .materialize_answer_files(run_id)
            .await
            .map_err(NativeV2PlatformError::InvalidRequest)?;
        let mut roots = runner.file_inputs();
        for root in prepared {
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
        runner.replace_file_inputs(roots);
        Ok(())
    }
}

#[derive(Default)]
struct WakeStartup {
    answers: Vec<HostedRequestContinuation>,
    events: Vec<RunEvent>,
    started: Option<RunSnapshot>,
    seen_requests: BTreeSet<VectorId>,
    seen_answers: BTreeSet<VectorId>,
}

impl WakeStartup {
    async fn extend(
        &mut self,
        ledger: &dyn RunLedger,
        stored: &StoredRun,
        answers: Vec<HostedRequestContinuation>,
    ) -> Result<bool, NativeV2PlatformError> {
        if answers.len() <= self.answers.len() || !answers.starts_with(&self.answers) {
            return Err(invalid_receipt());
        }
        let started = match &mut self.started {
            Some(started) => started,
            None => {
                let mut started = stored.snapshot.clone();
                let sequence = cursor_sequence(&started.cursor)?
                    .checked_add(1)
                    .ok_or(RunLedgerError::InvalidCursor)?;
                // Use the ordinary running settlement events without starting the reducer.
                let event = RunEvent::RunStarted;
                apply_event(&mut started, &event, sequence)?;
                self.events.push(event);
                self.started.insert(started)
            }
        };
        let mut has_files = false;
        for receipt in &answers[self.answers.len()..] {
            if let Some(id) = receipt.resolution.answer_vector_id() {
                if !self.seen_answers.insert(id.clone()) {
                    return Err(invalid_receipt());
                }
                ensure_answer_vector_id_available(ledger, &started.run_id, id).await?;
            }
            let (events, files) = Self::answer_events(started, &mut self.seen_requests, receipt)?;
            self.events.extend(events);
            has_files |= files;
        }
        self.answers = answers;
        Ok(has_files)
    }

    fn answer_events(
        started: &RunSnapshot,
        seen_requests: &mut BTreeSet<VectorId>,
        receipt: &HostedRequestContinuation,
    ) -> Result<(Vec<RunEvent>, bool), NativeV2PlatformError> {
        let RequestResolution::Answer {
            request_id: Some(id),
            answer,
            ..
        } = &receipt.resolution
        else {
            return Err(invalid_receipt());
        };
        let hold = crate::native_v2_request::selected(started, Some(id))
            .map_err(NativeV2PlatformError::InvalidRequest)?;
        let (
            RunSuspension::Request { request, node, .. },
            RunSuspension::Request {
                request: admitted,
                node: admitted_node,
                ..
            },
        ) = (hold, &receipt.suspension)
        else {
            return Err(invalid_receipt());
        };
        if node != admitted_node
            || request.id != admitted.id
            || request.expires_at != admitted.expires_at
            || request.signals != admitted.signals
            || request.output != admitted.output
            || !seen_requests.insert(id.clone())
        {
            return Err(invalid_receipt());
        }
        let has_files =
            crate::native_v2_files::inputs::has_file_inputs(&request.output, &answer.output);
        let events =
            crate::native_v2_supervisor::branch_answer_events(started, hold, &receipt.resolution)
                .map_err(NativeV2PlatformError::InvalidRequest)?;
        Ok((events, has_files))
    }
}

fn invalid_receipt() -> NativeV2PlatformError {
    NativeV2PlatformError::InvalidRequest("invalid wake answer receipt".into())
}
