//! Host-owned durable workspace storage at the native allocation boundary.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use openengine_cluster_protocol::{NodeName, RunId};

use crate::full_v1_reducer::DurableExecution;

pub use crate::native_v2_runner::conversations::ConversationFiles;
use crate::native_v2_supervisor::checkpoints::{CheckpointError, RunCheckpointStore};

/// Trusted allocation facts. Called after exact source checkout, before any worker starts.
pub struct HostedWorkspaceRequest<'a> {
    pub run_id: &'a RunId,
    pub workspace: &'a Path,
    pub checkpoint_directory: &'a Path,
    /// Run-owned mutable input roots outside the checkout. Capture and restore these alongside
    /// workspace bytes, including Git mode; they never belong to Git staging or publication.
    pub file_inputs: &'a [std::path::PathBuf],
    /// Admitted per-run policy. False skips workspace and conversation snapshots, never durable
    /// run history, final output, comment publications or delivery receipts.
    pub workspace_checkpoints: bool,
    pub writers: BTreeSet<NodeName>,
}

/// Restored execution authority and the store that owns subsequent engine barriers.
pub struct HostedWorkspace {
    /// The host retained or restored prepared workspace AND mutable-input bytes. Skip original
    /// input materialization and the prepared-root capture; startup still runs on every attempt.
    /// The host must admit the original graph/input for root restart. False preserves fresh
    /// allocation and checkpoint-opt-out behavior.
    pub workspace_prepared: bool,
    /// Authenticated immediate predecessor, when the host restores a successor.
    /// The runtime appends its continuation after taking over the supplied vector record.
    pub resumed_from: Option<RunId>,
    /// Exact accepted scoped ledger cut for a rewind; None means ordinary append. The host
    /// persists it with its successful handoff, independently of workspace retention.
    pub history_through: Option<openengine_cluster_protocol::Cursor>,
    pub vector_seed: Vec<openengine_cluster_protocol::RunVector>,
    /// Durable comment effects, independent of restored workspace bytes.
    pub comment_publications:
        Option<Arc<dyn crate::native_v2_comment_delivery::CommentPublicationStore>>,
    pub checkpoints: Arc<dyn RunCheckpointStore>,
    pub execution_seed: Vec<DurableExecution>,
    /// Validated answer or explicit expiry for the pending execution restored by the host.
    pub request_continuation: Option<HostedRequestContinuation>,
    /// The original delivery identity, when restoring a successor in an existing lineage.
    /// External storage binds file inputs to the physical capsule in `HostedWorkspaceRequest::run_id`.
    pub delivery_run_id: Option<RunId>,
}

/// An installed host may replace local checkpoint storage with its durable backend.
///
/// The returned `RunCheckpointStore` optionally receives `ConversationFiles` through
/// `retain_conversations` before each checkpoint. Store the complete files outside the workspace
/// tree served by export-workspace, and return the selected files through `restored_conversations`
/// on restore, including continuations that retain their workspace. Default methods keep older
/// hosts working: their successors start new conversations with a system log explanation.
///
/// The host resolves its own authenticated restore selection; callers never supply filesystem
/// paths or execution history. Restore must preserve the workspace root, finish before returning,
/// and leave no unowned background process writing into the workspace on cancellation.
/// Hosts enabling checkpoint opt-out must inspect `HostedWorkspaceRequest::workspace_checkpoints`
/// and return a metadata-only checkpoint store when false. Such runs cannot suspend or recover;
/// history and final output storage must remain independent of workspace snapshot storage.
#[async_trait]
pub trait HostedWorkspaceStorage: Send + Sync {
    fn git_launch_port(
        &self,
        _run: &RunId,
    ) -> Option<Arc<dyn crate::native_v2_request::handoff::hosted::GitLaunchPort>> {
        None
    }

    fn launch_controller(
        &self,
        _run: &RunId,
    ) -> Option<Arc<dyn crate::native_v2_request::launch::RunLaunchController>> {
        None
    }

    /// Enable only after authenticated routing, matching, fencing and continuation are available.
    fn supports_request_inbox(&self) -> bool {
        false
    }

    /// Publish a complete frontier and read immutable selections under current run authority.
    /// Implementations must fence obsolete writers, retain consumed pairs, and never disclose
    /// IDs after definitive revocation. Unavailability is distinct from revocation.
    async fn sync_inbox_waits(
        &self,
        _run_id: &RunId,
        _frontier: &crate::native_v2_request::inbox::InboxWaitSync,
    ) -> Result<
        crate::native_v2_request::inbox::InboxWaitSyncResult,
        crate::native_v2_request::inbox::InboxWaitSyncError,
    > {
        Err(crate::native_v2_request::inbox::InboxWaitSyncError::Unsupported)
    }

    /// Close intake only when `expected_count` matches the restored part's accepted answers.
    /// Serialize with admission and return the full ordered batch if more answers were admitted.
    /// After sealing, replay must still return the batch to a caller with an older count.
    async fn try_seal_request_answers(
        &self,
        _run_id: &RunId,
        _expected_count: usize,
    ) -> Result<HostedWakeAnswers, CheckpointError> {
        Ok(HostedWakeAnswers::Sealed)
    }

    /// Opt in only when confirmed issue effects survive every continuation and rollback.
    fn supports_issue_delivery(&self) -> bool {
        false
    }
    /// Hosts bind this handle to the original delivery lineage, independently of workspace bytes.
    async fn issue_publications(
        &self,
        _lineage: &RunId,
    ) -> Result<
        Option<Arc<dyn crate::native_v2_issue_delivery::IssuePublicationStore>>,
        CheckpointError,
    > {
        Ok(None)
    }

    /// Retain acknowledged predecessor receipts before the runtime claims its successor.
    /// Use the same lineage backend returned by `prepare`, with monotonic generation checks.
    async fn retain_delivery_state(
        &self,
        run_id: &RunId,
        state: &crate::native_v2_contract::DeliveryCheckpoint,
    ) -> Result<(), CheckpointError>;

    /// Prepare the selected graph seed independently of workspace bytes. Recovery keeps the exact
    /// current remote workspace unless file replacement was explicitly authorized by the host.
    /// Return workspace_prepared for retained files so inputs are not materialized again.
    async fn prepare(
        &self,
        request: HostedWorkspaceRequest<'_>,
    ) -> Result<HostedWorkspace, CheckpointError>;

    /// Reopen a quiesced part to finish a checkpoint barrier after controller loss. Preserve its
    /// existing workspace bytes. The controller supplies the frozen ledger history and vectors;
    /// it uses only the returned checkpoint store. Override this if preparation restores bytes.
    async fn reopen(
        &self,
        _request: HostedWorkspaceRequest<'_>,
    ) -> Result<HostedWorkspace, CheckpointError> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "host does not support reopening the retained current workspace",
        )
        .into())
    }
}

/// The result of attempting to seal waking answer intake at the prepared count.
#[derive(Debug)]
pub enum HostedWakeAnswers {
    Sealed,
    /// The full, append-only batch in acceptance order, with file answers projected to frozen paths.
    Pending(Vec<HostedRequestContinuation>),
}

/// Host-accepted resolution paired with the request checkpoint's pending history.
/// Validate on the owning host's clock before allocation; restoration never rechecks expiry.
#[derive(Clone, Debug, PartialEq)]
pub struct HostedRequestContinuation {
    pub(crate) suspension: openengine_cluster_protocol::RunSuspension,
    pub(crate) resolution: openengine_cluster_protocol::RequestResolution,
}

impl HostedRequestContinuation {
    /// Preserve the controlling host's record identity when settling the saved answer.
    pub fn with_answer_vector_id(
        mut self,
        id: Option<openengine_cluster_protocol::VectorId>,
    ) -> Self {
        self.resolution = self.resolution.with_answer_vector_id(id);
        self
    }

    /// Validate an addressed answer admitted while the restored part was preparing.
    pub fn validate_answer(
        suspension: openengine_cluster_protocol::RunSuspension,
        from: openengine_cluster_protocol::RunResumeFrom,
        accepted_at: openengine_cluster_protocol::UnixTimestampMillis,
    ) -> Result<Self, String> {
        if !matches!(
            from,
            openengine_cluster_protocol::RunResumeFrom::Answer {
                request_id: Some(_),
                ..
            }
        ) {
            return Err("a wake answer requires an addressed request".into());
        }
        Self::validate(suspension, from, accepted_at)
    }

    /// Validate shape, deadline and durable event bounds before successor admission.
    pub fn validate(
        suspension: openengine_cluster_protocol::RunSuspension,
        from: openengine_cluster_protocol::RunResumeFrom,
        now: openengine_cluster_protocol::UnixTimestampMillis,
    ) -> Result<Self, String> {
        Self::validate_inner(suspension, from, now, (None, None))
    }

    /// Validate a gateway-attested answer separately from its worker materialization.
    /// The host authenticates the actor and freezes the original selectors under that actor's
    /// file authority before calling this Rust-only API. `from` carries the runtime value and
    /// the same request/signals; `now` is the host's acceptance time, retained across restoration.
    /// Neither the actor nor the original answer may come from public override fields.
    pub fn validate_attested(
        suspension: openengine_cluster_protocol::RunSuspension,
        from: openengine_cluster_protocol::RunResumeFrom,
        (original, actor): (
            openengine_cluster_protocol::RequestAnswer,
            openengine_cluster_protocol::VerifiedAnswerActor,
        ),
        now: openengine_cluster_protocol::UnixTimestampMillis,
    ) -> Result<Self, String> {
        if !matches!(
            from,
            openengine_cluster_protocol::RunResumeFrom::Answer { .. }
        ) {
            return Err("attested answer requires an answer selection".into());
        }
        Self::validate_inner(suspension, from, now, (Some(&original), Some(&actor)))
    }

    fn validate_inner(
        suspension: openengine_cluster_protocol::RunSuspension,
        from: openengine_cluster_protocol::RunResumeFrom,
        now: openengine_cluster_protocol::UnixTimestampMillis,
        acceptance: (
            Option<&openengine_cluster_protocol::RequestAnswer>,
            Option<&openengine_cluster_protocol::VerifiedAnswerActor>,
        ),
    ) -> Result<Self, String> {
        use crate::native_v2_contract::{ExecutionId, ExecutionRef, NodeCompletion, NodeInstanceId};
        use crate::native_v2_request::RequestOutcome;
        use crate::v2_run_ledger::{RunEvent, validate_event};
        use openengine_cluster_protocol::{RunSuspension, RunVector, UnixTimestampMillis, VectorId};

        let resolution =
            crate::native_v2_request::resolve_attested(&suspension, Some(&from), now, acceptance)?;
        if matches!(
            from,
            openengine_cluster_protocol::RunResumeFrom::Answer { .. }
        ) && matches!(
            resolution,
            openengine_cluster_protocol::RequestResolution::Expiry { .. }
        ) {
            return Err("request expired; select expiry explicitly".to_owned());
        }
        let RunSuspension::Request { node, request, .. } = &suspension else {
            return Err("request suspension required".to_owned());
        };
        // Allocation assigns the successor and execution identities later. Reserve their maximum
        // wire widths, including the vector timestamp, so an accepted answer always fits there.
        let identity = VectorId::new("x".repeat(64)).map_err(|error| error.to_string())?;
        let run_id = RunId::new(identity.as_str());
        validate_event(&RunEvent::NodeCompleted {
            completion: NodeCompletion {
                reference: ExecutionRef {
                    origin_run_id: None,
                    public_run_id: None,
                    run_id: run_id.clone(),
                    node: node.clone(),
                    node_instance: NodeInstanceId::new(u64::MAX)
                        .map_err(|error| error.to_string())?,
                    execution: ExecutionId::new(u64::MAX).map_err(|error| error.to_string())?,
                },
                outcome: resolution.outcome(),
            },
        })
        .map_err(|error| format!("$.output: {error}"))?;
        validate_event(&RunEvent::Vector {
            vector: RunVector {
                id: identity,
                run_id,
                created_at: UnixTimestampMillis::new(
                    openengine_cluster_protocol::MAX_SAFE_GENERATION,
                )
                .map_err(|error| error.to_string())?,
                content: crate::native_v2_request::resolution_vector(request, &resolution),
            },
        })
        .map_err(|error| format!("$.output: {error}"))?;
        Ok(Self {
            suspension,
            resolution,
        })
    }
}

impl HostedWorkspace {
    pub(crate) fn settle_request(&mut self, run_id: &RunId) -> Result<(), String> {
        use crate::full_v1_reducer::{DurableExecutionState, HistoryPosition};
        use crate::native_v2_request::RequestOutcome;
        let Some(continuation) = self.request_continuation.take() else {
            return Ok(());
        };
        if self.resumed_from.is_none() {
            return Err("request continuation requires its predecessor".to_owned());
        }
        let resolution = continuation.resolution;
        if let Some(id) = resolution.answer_vector_id()
            && self.vector_seed.iter().any(|vector| &vector.id == id)
        {
            return Err("answer vector ID is already in use".into());
        }
        let openengine_cluster_protocol::RunSuspension::Request { node, request, .. } =
            continuation.suspension
        else {
            return Err("request suspension required".to_owned());
        };
        let position = self
            .execution_seed
            .iter()
            .map(|execution| match &execution.state {
                DurableExecutionState::Settled { position, .. }
                | DurableExecutionState::Voided { position, .. } => {
                    position.get().max(execution.dispatch_position.get())
                }
                DurableExecutionState::Active => execution.dispatch_position.get(),
            })
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or("history position overflow")?;
        let mut pending = self.execution_seed.iter_mut().filter(|execution| {
            if !matches!(execution.state, DurableExecutionState::Active) {
                return false;
            }
            execution
                .branch
                .as_ref()
                .is_none_or(|branch| match &branch.suspension {
                    Some(openengine_cluster_protocol::RunSuspension::Request {
                        request: held,
                        ..
                    }) => held.id == request.id,
                    _ => false,
                })
        });
        let execution = pending
            .next()
            .filter(|execution| execution.occurrence.node == node)
            .ok_or("request checkpoint must contain its one pending execution")?;
        if pending.next().is_some() {
            return Err("request checkpoint must contain its one pending execution".into());
        }
        crate::v2_run_ledger::validate_event(&crate::v2_run_ledger::RunEvent::NodeCompleted {
            completion: crate::native_v2_contract::NodeCompletion {
                reference: crate::native_v2_contract::ExecutionRef {
                    origin_run_id: None,
                    public_run_id: None,
                    run_id: run_id.clone(),
                    node: node.clone(),
                    node_instance: execution.node_instance,
                    execution: execution.execution,
                },
                outcome: resolution.outcome(),
            },
        })
        .map_err(|error| format!("$.output: {error}"))?;
        let mut events = crate::native_v2_request::acceptance_events(run_id, &request, &resolution)
            .map_err(|error| error.to_string())?;
        for event in &events {
            crate::v2_run_ledger::validate_event(event)
                .map_err(|error| format!("$.output: {error}"))?;
        }
        let vector = events.remove(0);
        if let Some(branch) = &mut execution.branch {
            crate::native_v2_request::settle_branch(branch, Some(&resolution.outcome()));
        }
        execution.state = DurableExecutionState::Settled {
            position: HistoryPosition::new(position).map_err(|error| error.to_string())?,
            outcome: resolution.outcome(),
        };
        if let crate::v2_run_ledger::RunEvent::Vector { vector } = vector {
            self.vector_seed.push(vector);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
