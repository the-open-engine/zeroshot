use std::collections::BTreeSet;

use openengine_cluster_protocol::{RequestResolution, RunSuspension, RunVector, RunVectorContent};

use super::*;
use super::preparation::WakePreparation;
use crate::native_v2_hosting::{HostedRequestContinuation, HostedWakeAnswers};
use crate::v2_run_ledger::{RunPhase, RunSnapshot, apply_event, cursor_sequence};

pub(super) fn has_restored_workspace(run_id: &RunId, vectors: &[RunVector]) -> bool {
    vectors.iter().any(|vector| {
        &vector.run_id == run_id && matches!(vector.content, RunVectorContent::Continuation { .. })
    })
}

impl NativeV2PlatformController {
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
            if prepared.extend(stored, answers)? {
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
    seen: BTreeSet<openengine_cluster_protocol::VectorId>,
}

impl WakeStartup {
    fn extend(
        &mut self,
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
            let (events, files) = Self::answer_events(started, &mut self.seen, receipt)?;
            self.events.extend(events);
            has_files |= files;
        }
        self.answers = answers;
        Ok(has_files)
    }

    fn answer_events(
        started: &RunSnapshot,
        seen: &mut BTreeSet<openengine_cluster_protocol::VectorId>,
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
            || !seen.insert(id.clone())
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
