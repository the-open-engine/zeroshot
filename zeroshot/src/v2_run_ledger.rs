//! Aggressively lean durable run history for the native-v2 product.
//!
//! This is intentionally a fresh store boundary. It records only the facts needed to identify,
//! observe, reduce, and stop one admitted run. Selected workspace checkpoints import settled
//! prerequisite executions without importing provider sessions or usage. Fencing, proofs, hash
//! chains, and controller takeover do not belong here.

use std::collections::BTreeMap;
use std::fmt;

use async_trait::async_trait;
use openengine_cluster_protocol::{
    Cursor, FailureContext, FailureDiagnosticKind, IdempotencyKey, Phase, PositiveInteger, RunId,
    RunSize, RunTitle, Sha256Digest, ResolvedSource, TerminalResult, TokenUsage,
    UnixTimestampMillis, WorkerOutcome,
};
use serde::de;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::full_v1_reducer::{ExecutionId, ExecutionVoidReason, StructuralOccurrence};
use crate::native_v2_contract::{AdmittedRun, ExecutionRef, NodeCompletion, TokenUsageDelta};

#[path = "v2_run_ledger/fake.rs"]
pub mod fake;
#[path = "v2_run_ledger/sqlite.rs"]
pub mod sqlite;
#[path = "v2_run_ledger/state.rs"]
mod state;
#[path = "v2_run_ledger/storage_failure.rs"]
mod storage_failure;

pub use storage_failure::SqliteStorageError;

pub use state::merge_usage;
pub(crate) use state::validate_admitted_run;
pub(crate) use state::{
    apply_event, apply_stored_event, cursor_for, cursor_sequence, initial_cursor, prepare_event,
    validate_create, validate_event,
};

pub(crate) mod steering;

pub const INITIAL_CURSOR: &str = "v2:0";
pub const MAX_ADMITTED_RUN_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_EVENT_BYTES: usize = 1024 * 1024;
/// A prerequisite combines two independently bounded source events plus a small envelope.
pub const MAX_PRIOR_EXECUTION_BYTES: usize = 2 * MAX_EVENT_BYTES + 1024;
pub const MAX_SAFE_LOG_BYTES: usize = 16 * 1024;
/// Bounds one replay read independently of the size of retained history.
pub const MAX_REPLAY_EVENTS: usize = 256;
// A parked prerequisite can contain both the node's original input and its published request.
pub const MAX_REPLAY_BYTES: usize =
    openengine_cluster_protocol::MAX_REQUEST_DECLARATION_BYTES + 1024 + MAX_EVENT_BYTES + 8192;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CreateRun {
    pub run_id: RunId,
    pub submission_key: IdempotencyKey,
    pub submission_digest: Sha256Digest,
    pub admitted: AdmittedRun,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CreateRunOutcome {
    Created(StoredRun),
    Existing(StoredRun),
}

impl CreateRunOutcome {
    #[must_use]
    pub const fn stored(&self) -> &StoredRun {
        match self {
            Self::Created(run) | Self::Existing(run) => run,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StoredRun {
    pub submission_key: IdempotencyKey,
    pub submission_digest: Sha256Digest,
    pub admitted: AdmittedRun,
    pub snapshot: RunSnapshot,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunPhase {
    Admitted,
    Running,
    Stopping,
    Suspended,
    Finished,
}

impl RunPhase {
    #[must_use]
    pub const fn protocol_phase(&self) -> Phase {
        match self {
            Self::Admitted => Phase::Admitting,
            Self::Running | Self::Stopping => Phase::Running,
            Self::Suspended | Self::Finished => Phase::Finished,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PendingRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<(ExecutionId, crate::full_v1_reducer::ExecutionBoundary)>,
    pub suspension: openengine_cluster_protocol::RunSuspension,
    pub paths: BTreeMap<openengine_cluster_protocol::FieldName, String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunSnapshot {
    /// A registered occurrence awaiting a clock stamp, or its immutable reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registered_entry: Option<(
        String,
        Option<openengine_cluster_protocol::UnixTimestampMillis>,
    )>,
    /// Last authenticated gateway decision in this continuation chain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registered_decision: Option<(u64, String)>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inbox_retired: bool,
    /// Last committed change to the complete inbox frontier, even when it became empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_frontier_cut: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_acknowledged_cut: Option<u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub answer_subjects: BTreeMap<openengine_cluster_protocol::VectorId, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub branches: BTreeMap<ExecutionId, Box<crate::full_v1_reducer::BranchCheckpoint>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub artifacts: openengine_cluster_protocol::PublishedFiles,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_request: Option<PendingRequest>,
    pub run_id: RunId,
    pub title: RunTitle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ResolvedSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<openengine_cluster_protocol::RunWorkspace>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_sources: Vec<ResolvedSource>,
    pub size: RunSize,
    pub cursor: Cursor,
    pub phase: RunPhase,
    pub force_stop_requested: bool,
    #[serde(default)]
    pub suspend_requested: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspension: Option<openengine_cluster_protocol::RunSuspension>,
    pub executions: BTreeMap<ExecutionId, NodeSnapshot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub execution_seed: Vec<crate::full_v1_reducer::DurableExecution>,
    /// Used node instances stay reserved when checkpoint replay drops their executions.
    #[serde(default, skip_serializing_if = "no_reserved_instances")]
    pub node_instance_floor: u64,
    /// The delivery-checked main outcome is durable before optional run-global work starts.
    /// This does not make the run terminal: cleanup and any auxiliary usage still precede that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_graph: Option<PrimaryGraphCompletion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_recorded_at: Option<UnixTimestampMillis>,
    pub terminal: Option<TerminalResult>,
    pub token_usage: Option<TokenUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_context: Option<Box<FailureContext>>,
}

fn no_reserved_instances(value: &u64) -> bool {
    *value == 0
}

impl RunSnapshot {
    pub(crate) fn voided_waits(&self) -> impl Iterator<Item = &crate::full_v1_reducer::VoidedWait> {
        self.branches
            .values()
            .chain(
                self.execution_seed
                    .iter()
                    .filter_map(|prior| prior.branch.as_ref()),
            )
            .filter_map(|checkpoint| checkpoint.voided_wait.as_ref())
    }

    pub(crate) fn reserved_node_instance(&self) -> u64 {
        self.execution_seed
            .iter()
            .map(|prior| prior.node_instance.get())
            .chain(
                self.executions
                    .values()
                    .map(|node| node.reference.node_instance.get()),
            )
            .chain([self.node_instance_floor])
            .max()
            .unwrap_or(0)
    }

    /// Acknowledged delivery facts include interrupted executions, independently of graph replay.
    pub(crate) fn delivery_checkpoint(
        &self,
    ) -> Result<Option<crate::native_v2_contract::DeliveryCheckpoint>, RunLedgerError> {
        let mut latest = None;
        for state in self
            .execution_seed
            .iter()
            .filter_map(|execution| execution.delivery_checkpoint())
            .chain(
                self.executions
                    .values()
                    .filter_map(|node| node.delivery_state.as_ref()),
            )
        {
            latest =
                crate::native_v2_contract::DeliveryCheckpoint::latest(latest, Some(state.clone()))
                    .map_err(RunLedgerError::InvalidEvent)?;
        }
        Ok(latest)
    }

    pub fn admitted(run_id: RunId, admitted: &AdmittedRun) -> Result<Self, RunLedgerError> {
        let size = admitted
            .runtime
            .size()
            .cloned()
            .ok_or(RunLedgerError::Corrupt)?;
        let mut snapshot = Self::empty(
            run_id,
            admitted.title.clone(),
            admitted.source.clone(),
            size,
        );
        snapshot.public_run_id = admitted.public_run_id.clone();
        snapshot.workspace = admitted.workspace.clone();
        snapshot.context_sources = admitted.context_sources.clone();
        Ok(snapshot)
    }

    /// Returns immutable metadata and the empty projection used to replay durable events.
    #[must_use]
    pub fn replay_seed(&self) -> Self {
        let mut snapshot = Self::empty(
            self.run_id.clone(),
            self.title.clone(),
            self.source.clone(),
            self.size.clone(),
        );
        snapshot.public_run_id = self.public_run_id.clone();
        snapshot.workspace = self.workspace.clone();
        snapshot.context_sources = self.context_sources.clone();
        snapshot
    }

    fn empty(
        run_id: RunId,
        title: RunTitle,
        source: Option<ResolvedSource>,
        size: RunSize,
    ) -> Self {
        Self {
            inbox_retired: false,
            registered_entry: None,
            registered_decision: None,
            inbox_frontier_cut: None,
            inbox_acknowledged_cut: None,
            answer_subjects: BTreeMap::new(),
            public_run_id: None,
            run_id,
            title,
            source,
            workspace: None,
            context_sources: Vec::new(),
            size,
            cursor: initial_cursor(),
            phase: RunPhase::Admitted,
            force_stop_requested: false,
            suspend_requested: false,
            suspension: None,
            executions: BTreeMap::new(),
            execution_seed: Vec::new(),
            node_instance_floor: 0,
            primary_graph: None,
            artifacts: BTreeMap::new(),
            branches: BTreeMap::new(),
            pending_request: None,
            terminal: None,
            terminal_recorded_at: None,
            token_usage: None,
            failure_context: None,
        }
    }

    /// Admission excludes overlapping Git deliveries. New dispatches follow all seed IDs, so
    /// the newest delivery visit wins, even when a producer's wall clock moves backwards.
    pub(crate) fn delivery_status(
        &self,
    ) -> Option<Box<openengine_cluster_protocol::DeliveryStatus>> {
        self.executions
            .values()
            .rev()
            .find_map(|node| node.delivery_progress.clone())
            .or_else(|| {
                self.execution_seed
                    .iter()
                    .rev()
                    .find_map(|prior| prior.delivery_progress().cloned().map(Box::new))
            })
    }

    pub(crate) fn delivery_receipt(&self) -> Option<Value> {
        let execution = self.primary_graph.as_ref()?.delivery_execution?;
        self.execution_output(execution).cloned()
    }

    pub(crate) fn execution_output(&self, execution: ExecutionId) -> Option<&Value> {
        let outcome = if let Some(node) = self.executions.get(&execution) {
            let NodeState::Completed { outcome, .. } = &node.state else {
                return None;
            };
            outcome
        } else {
            let prior = self
                .execution_seed
                .iter()
                .find(|prior| prior.execution == execution)?;
            let crate::full_v1_reducer::DurableExecutionState::Settled { outcome, .. } =
                &prior.state
            else {
                return None;
            };
            outcome
        };
        match outcome {
            WorkerOutcome::Verifier { output, .. } => Some(output),
            _ => None,
        }
    }

    pub fn active_executions(&self) -> impl Iterator<Item = &NodeSnapshot> {
        self.executions
            .values()
            .filter(|node| matches!(node.state, NodeState::Active))
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PrimaryGraphCompletion {
    pub result: TerminalResult,
    /// Until terminal finalization, a controller crash may hide unreported auxiliary usage.
    pub auxiliary_pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_execution: Option<ExecutionId>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NodeSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_retry_at: Option<UnixTimestampMillis>,
    /// Recording time of the event at `started_at`, independent of its ordering cursor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_recorded_at: Option<UnixTimestampMillis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_state: Option<crate::native_v2_contract::DeliveryCheckpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_progress: Option<Box<openengine_cluster_protocol::DeliveryStatus>>,
    pub reference: ExecutionRef,
    pub occurrence: StructuralOccurrence,
    pub attempt: PositiveInteger,
    pub input: Value,
    pub started_at: Cursor,
    pub state: NodeState,
    #[serde(default)]
    pub failure_diagnostic: bool,
}

impl NodeSnapshot {
    #[must_use]
    pub const fn outcome(&self) -> Option<&WorkerOutcome> {
        match &self.state {
            NodeState::Completed { outcome, .. } => Some(outcome),
            NodeState::Active
            | NodeState::SuspendedWait { .. }
            | NodeState::SuspendedInbox { .. }
            | NodeState::SuspendedRequest { .. }
            | NodeState::Voided { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeState {
    Active,
    /// No process remains; the continuation may settle this wait only once its due time is reached.
    SuspendedWait {
        at: Cursor,
    },
    SuspendedInbox {
        at: Cursor,
    },
    SuspendedRequest {
        at: Cursor,
    },
    Completed {
        at: Cursor,
        outcome: WorkerOutcome,
    },
    Voided {
        at: Cursor,
        reason: ExecutionVoidReason,
    },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub enum RunEvent {
    RegisteredEntry {
        entry: String,
        entered_at: Option<openengine_cluster_protocol::UnixTimestampMillis>,
    },
    RegisteredDecisionApplied {
        sequence: u64,
        digest: String,
    },
    InboxFrontierRetired,
    /// A host acknowledgment is durable independently of subsequent sibling work.
    InboxFrontierAcknowledged {
        ledger_cut: u64,
    },
    /// A stale reply requires a new committed cut, never a synthetic RPC counter.
    InboxFrontierRefresh,

    /// Private winner correlation, committed in the same transaction as the public answer.
    AnswerActorRecorded {
        request_id: openengine_cluster_protocol::VectorId,
        subject: String,
    },
    BranchParked {
        execution: ExecutionId,
        checkpoint: Box<crate::full_v1_reducer::BranchCheckpoint>,
    },
    RequestPrepared {
        pending: PendingRequest,
    },
    FinalArtifactsPublished {
        artifacts: openengine_cluster_protocol::PublishedFiles,
    },
    /// Used node instances imported independently of checkpoint prerequisites.
    NodeInstancesReserved {
        through: u64,
    },
    /// Public facts from a delivery execution. Never a merge, retry or recovery authority.
    DeliveryProgress {
        execution: ExecutionId,
        status: Box<openengine_cluster_protocol::DeliveryStatus>,
    },
    DeliveryState {
        execution: ExecutionId,
        state: crate::native_v2_contract::DeliveryCheckpoint,
    },
    /// Completed prerequisite work imported before this attempt starts. It contributes no usage.
    PriorExecution {
        execution: crate::full_v1_reducer::DurableExecution,
    },
    RunStarted,
    NodeStarted {
        reference: ExecutionRef,
        occurrence: StructuralOccurrence,
        attempt: PositiveInteger,
        input: Value,
    },
    NodeCompleted {
        completion: NodeCompletion,
    },
    WaitDeferred {
        reference: ExecutionRef,
    },
    RequestDeferred {
        reference: ExecutionRef,
    },
    ExecutionVoided {
        reference: ExecutionRef,
        reason: ExecutionVoidReason,
    },
    SafeLog {
        execution: Option<ExecutionId>,
        timestamp: UnixTimestampMillis,
        stream: SafeLogStream,
        line: SafeLogLine,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diagnostic: Option<FailureDiagnosticKind>,
    },
    TokenUsageObserved {
        execution: ExecutionId,
        usage: Option<TokenUsageDelta>,
    },
    /// Provider usage from a run-global agent, outside reducer execution history.
    RunTokenUsageObserved {
        usage: Option<TokenUsageDelta>,
    },
    /// Irrevocable main outcome, separate from optional global work and runtime cleanup.
    PrimaryGraphCompleted {
        result: TerminalResult,
        auxiliary_pending: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delivery_execution: Option<ExecutionId>,
    },
    SuspendRequested,
    Suspended {
        suspension: openengine_cluster_protocol::RunSuspension,
    },
    Vector {
        #[serde(with = "storage_vector")]
        vector: openengine_cluster_protocol::RunVector,
    },
    ForceStopRequested,
    Terminal {
        result: TerminalResult,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SafeLogStream {
    ProviderRetry(Option<openengine_cluster_protocol::UnixTimestampMillis>),
    Output,
    Error,
    System,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct SafeLogLine(Box<str>);

impl SafeLogLine {
    pub fn new(value: impl Into<String>) -> Result<Self, RunLedgerError> {
        let value = value.into();
        match (value.len() <= MAX_SAFE_LOG_BYTES, value.contains('\0')) {
            (false, _) => Err(RunLedgerError::SafeLogTooLarge),
            (_, true) => Err(RunLedgerError::InvalidSafeLog),
            (true, false) => Ok(Self(value.into_boxed_str())),
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for SafeLogLine {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        match Self::new(value) {
            Ok(line) => Ok(line),
            Err(error) => Err(de::Error::custom(error)),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StoredRunEvent {
    pub cursor: Cursor,
    /// When this ledger durably recorded the event: one value per append transaction from the
    /// ledger's wall clock, never earlier than the run's previous recorded time. Order is still
    /// defined only by `cursor`; this time is informational. Absent for events recorded before
    /// ledgers kept it, which stay unknown rather than estimated. Imported history
    /// (`PriorExecution`, inherited vectors) carries the time it was imported into this run,
    /// because checkpoint snapshots do not retain when the original work happened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_at: Option<UnixTimestampMillis>,
    pub event: RunEvent,
}

/// Wall clock a ledger uses to stamp `StoredRunEvent::recorded_at`.
pub type LedgerClock = std::sync::Arc<dyn Fn() -> UnixTimestampMillis + Send + Sync>;

pub(crate) fn system_clock() -> LedgerClock {
    std::sync::Arc::new(crate::native_v2_runner::current_timestamp)
}

/// One batch time: the clock reading, clamped so a run's recorded times never decrease.
pub(crate) fn batch_recorded_at(
    clock: &LedgerClock,
    previous: Option<UnixTimestampMillis>,
) -> UnixTimestampMillis {
    let now = clock();
    previous.map_or(now, |previous| now.max(previous))
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AppendResult {
    pub snapshot: RunSnapshot,
    pub events: Vec<StoredRunEvent>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SnapshotAndTail {
    /// Current projection and cursor, read atomically with `events`.
    pub snapshot: RunSnapshot,
    /// One bounded page strictly after the requested cursor. Resume after its last event
    /// until that cursor reaches `snapshot.cursor`; a terminal snapshot may precede the last page.
    pub events: Vec<StoredRunEvent>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunSummary {
    pub run_id: RunId,
    pub title: RunTitle,
    /// Ordinary local folders have no repository provenance.
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<ResolvedSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<openengine_cluster_protocol::RunWorkspace>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_sources: Vec<ResolvedSource>,
    pub size: RunSize,
    pub cursor: Cursor,
    pub phase: RunPhase,
    pub force_stop_requested: bool,
    #[serde(default)]
    pub suspend_requested: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspension: Option<openengine_cluster_protocol::RunSuspension>,
    pub active_executions: Vec<ExecutionId>,
}

impl From<&RunSnapshot> for RunSummary {
    fn from(snapshot: &RunSnapshot) -> Self {
        Self {
            run_id: snapshot.run_id.clone(),
            title: snapshot.title.clone(),
            source: snapshot.source.clone(),
            workspace: snapshot.workspace.clone(),
            context_sources: snapshot.context_sources.clone(),
            size: snapshot.size.clone(),
            cursor: snapshot.cursor.clone(),
            phase: snapshot.phase.clone(),
            force_stop_requested: snapshot.force_stop_requested,
            suspend_requested: snapshot.suspend_requested,
            suspension: snapshot.suspension.clone(),
            active_executions: snapshot
                .active_executions()
                .map(|node| node.reference.execution)
                .collect(),
        }
    }
}

#[derive(Clone, Debug, Error, PartialEq)]
pub enum RunLedgerError {
    #[error("run was not found")]
    RunNotFound,
    #[error("vector was not found")]
    VectorNotFound,
    #[error("submission key already identifies a different admitted run")]
    SubmissionConflict { existing_run_id: RunId },
    #[error("run ID already identifies a different submission")]
    RunIdConflict,
    #[error("cursor is not a native-v2 run cursor")]
    InvalidCursor,
    #[error("cursor is ahead of the run")]
    CursorAhead,
    #[error(
        "submission is {submission_bytes} bytes (input: {input_bytes} bytes), exceeding the 2 MiB ({MAX_ADMITTED_RUN_BYTES} bytes) submission limit"
    )]
    AdmittedRunTooLarge {
        submission_bytes: usize,
        input_bytes: usize,
    },
    #[error(
        "node {node} input is {input_bytes} bytes; its start record is {event_bytes} bytes, exceeding the 1 MiB ({MAX_EVENT_BYTES} bytes) limit"
    )]
    NodeInputTooLarge {
        node: openengine_cluster_protocol::NodeName,
        input_bytes: usize,
        event_bytes: usize,
    },
    #[error("event exceeds the storage bound")]
    EventTooLarge,
    #[error("safe log line exceeds the storage bound")]
    SafeLogTooLarge,
    #[error("safe log line contains an invalid NUL byte")]
    InvalidSafeLog,
    #[error("invalid run event: {0}")]
    InvalidEvent(&'static str),
    #[error("run ledger storage is unavailable")]
    Storage,
    #[error("run ledger SQLite storage failed: {0}")]
    SqliteStorage(SqliteStorageError),
    #[error("run ledger storage is corrupt")]
    Corrupt,
}

#[async_trait]
pub trait RunLedger: Send + Sync {
    async fn create_or_get(&self, request: CreateRun) -> Result<CreateRunOutcome, RunLedgerError>;

    async fn get(&self, run_id: &RunId) -> Result<Option<StoredRun>, RunLedgerError>;

    async fn get_by_submission_key(
        &self,
        submission_key: &IdempotencyKey,
    ) -> Result<Option<StoredRun>, RunLedgerError>;

    async fn list(&self) -> Result<Vec<RunSummary>, RunLedgerError>;

    /// Count physical attempts still holding capacity, including unfinished cleanup.
    async fn occupied_slots(&self) -> Result<usize, RunLedgerError> {
        Ok(self
            .list()
            .await?
            .into_iter()
            .filter(|run| !matches!(run.phase, RunPhase::Suspended | RunPhase::Finished))
            .count())
    }

    /// Atomically appends a non-empty batch in its supplied order.
    async fn append(
        &self,
        run_id: &RunId,
        events: Vec<RunEvent>,
    ) -> Result<AppendResult, RunLedgerError>;

    /// Records force-stop intent once. Repeated requests and requests after terminal are no-ops.
    async fn request_force_stop(&self, run_id: &RunId) -> Result<AppendResult, RunLedgerError>;

    /// Records soft-stop intent and its vector atomically; repeating a live request is a no-op.
    async fn request_suspend(&self, run_id: &RunId) -> Result<AppendResult, RunLedgerError>;

    /// Resolves an entry ID to its cursor in this run, including inherited entries.
    async fn vector_cursor(
        &self,
        run_id: &RunId,
        id: &openengine_cluster_protocol::VectorId,
    ) -> Result<Cursor, RunLedgerError>;

    /// The first continuation authored by this part, excluding inherited receipts.
    /// Durable adapters index this immutable receipt independently of vector pagination.
    async fn owned_continuation(
        &self,
        run_id: &RunId,
    ) -> Result<Option<openengine_cluster_protocol::RunVector>, RunLedgerError> {
        vectors::read_owned_continuation(self, run_id).await
    }

    /// Bounded steering-record reads. Storage adapters should seek their steering index;
    /// the default preserves compatibility with existing ledger implementations.
    async fn steering_events(
        &self,
        run_id: &RunId,
        after: Option<&Cursor>,
    ) -> Result<Vec<StoredRunEvent>, RunLedgerError> {
        Ok(self.snapshot_and_tail(run_id, after).await?.events)
    }

    /// Reads the current projection and a bounded reconnect page under the same store snapshot.
    /// Pages contain at most `MAX_REPLAY_EVENTS` events and `MAX_REPLAY_BYTES` encoded event bytes.
    async fn snapshot_and_tail(
        &self,
        run_id: &RunId,
        after: Option<&Cursor>,
    ) -> Result<SnapshotAndTail, RunLedgerError>;
}

impl fmt::Display for RunPhase {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = match self {
            Self::Admitted => "admitted",
            Self::Running => "running",
            Self::Stopping => "stopping",
            Self::Suspended => "suspended",
            Self::Finished => "finished",
        };
        formatter.write_str(value)
    }
}

#[cfg(test)]
#[path = "v2_run_ledger/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/support/sqlite_crash.rs"]
pub(crate) mod sqlite_crash;

fn suspension_request_events(stored: &StoredRun) -> Result<Option<Vec<RunEvent>>, RunLedgerError> {
    if stored.snapshot.phase != RunPhase::Running || !stored.admitted.runtime.workspace_checkpoints
    {
        return Err(RunLedgerError::InvalidEvent(
            "suspend requires a running run with workspace checkpoints",
        ));
    }
    if stored.snapshot.suspend_requested {
        return Ok(None);
    }
    Ok(Some(vec![
        RunEvent::SuspendRequested,
        vector_event(
            &stored.snapshot.run_id,
            openengine_cluster_protocol::RunVectorContent::SuspendRequest {},
        )?,
    ]))
}

pub(crate) fn vector_event(
    run_id: &RunId,
    content: openengine_cluster_protocol::RunVectorContent,
) -> Result<RunEvent, RunLedgerError> {
    let id = openengine_cluster_protocol::VectorId::new(uuid::Uuid::now_v7().to_string())
        .map_err(|_| RunLedgerError::Corrupt)?;
    Ok(vector_event_with_id(run_id, content, id))
}

pub(crate) fn vector_event_with_id(
    run_id: &RunId,
    content: openengine_cluster_protocol::RunVectorContent,
    id: openengine_cluster_protocol::VectorId,
) -> RunEvent {
    RunEvent::Vector {
        vector: openengine_cluster_protocol::RunVector {
            id,
            run_id: run_id.clone(),
            created_at: crate::native_v2_runner::current_timestamp(),
            content,
        },
    }
}

pub mod vectors;

pub mod inbox;

mod storage_vector;
