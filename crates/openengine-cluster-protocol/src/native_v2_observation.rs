//! Additive, run-centric observation and force-stop wire contracts for native v2.
//!
//! These types deliberately do not change the legacy Cluster Protocol v1 methods. Native-v2
//! adapters bind them to status, watch, logs, attach, and force operations while sharing one
//! public [`RunId`]. [`ExecutionRef`] remains an opaque protocol-owned selector: status pairs it
//! with a graph node name so clients can distinguish simultaneous verifier executions without
//! learning product-local execution, capsule, harness, provider, or session identities.

use std::borrow::Cow;
use std::collections::BTreeMap;

use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};

use crate::{
    AgentAttachEvent, Cursor, ExecutionRef, LogRecord, NodeName, RunConnectionRequirements, RunId,
    RunSize, RunTitle, SubscriptionId, ResolvedSource, TerminalResult, MAX_SAFE_GENERATION,
};

mod debug;
mod delivery;
pub use delivery::*;
#[path = "native_v2_observation/failure.rs"]
mod failure;
mod publications;
pub use failure::*;

/// Non-negative token counter that remains exact in JavaScript clients.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct TokenCount(u64);

impl TokenCount {
    pub fn new(value: u64) -> Result<Self, TokenCountOutOfRange> {
        if value <= MAX_SAFE_GENERATION {
            Ok(Self(value))
        } else {
            Err(TokenCountOutOfRange(value))
        }
    }

    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    #[must_use]
    pub fn checked_add(self, other: Self) -> Option<Self> {
        self.0
            .checked_add(other.0)
            .and_then(|value| Self::new(value).ok())
    }
}

impl<'de> Deserialize<'de> for TokenCount {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = crate::value::deserialize_javascript_safe_u64(deserializer, 0)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

impl JsonSchema for TokenCount {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "TokenCount".into()
    }

    fn json_schema(_generator: &mut SchemaGenerator) -> Schema {
        crate::value::javascript_safe_integer_schema(0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("token count {0} exceeds the JavaScript-safe integer maximum {MAX_SAFE_GENERATION}")]
pub struct TokenCountOutOfRange(pub u64);

/// Milliseconds since the Unix epoch for one observation.
///
/// Timestamps are positive and bounded to integers JavaScript represents exactly. Unix
/// milliseconds remain within that range for hundreds of thousands of years.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct UnixTimestampMillis(crate::PositiveInteger);

impl UnixTimestampMillis {
    /// Earliest timestamp admitted by the wire contract.
    pub const MIN: Self = Self(crate::PositiveInteger::ONE);

    pub fn new(value: u64) -> Result<Self, crate::ContractValueError> {
        crate::PositiveInteger::new(value).map(Self)
    }

    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

impl JsonSchema for UnixTimestampMillis {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "UnixTimestampMillis".into()
    }

    fn json_schema(_generator: &mut SchemaGenerator) -> Schema {
        crate::value::javascript_safe_integer_schema(1)
    }
}

/// Run-wide sum of provider-reported usage for every launched agent invocation.
///
/// `complete` is false when at least one invocation did not report usable counters. Cache
/// counters are omitted when the provider does not expose them consistently.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TokenUsage {
    pub input_tokens: TokenCount,
    pub output_tokens: TokenCount,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_input_tokens: Option<TokenCount>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_creation_input_tokens: Option<TokenCount>,
    pub complete: bool,
}

/// Runtime-owned metadata accompanying terminal status and retained run history.
#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunMetadata {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub artifacts: crate::PublishedFiles,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_usage: Option<TokenUsage>,
    /// Confirmed native delivery evidence, independent of the graph's terminal output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_receipt: Option<serde_json::Value>,
}

/// One currently active graph-leaf execution.
///
/// `execution` is the stable selector used by logs and attach. `node` is the graph-visible
/// identity that makes multiple simultaneous verifier executions obvious to a client.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ActiveExecution {
    /// Scheduled end of an in-place provider wait in Unix milliseconds. Omitted outside a wait.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_retry_at: Option<UnixTimestampMillis>,
    /// Ledger recording time of this execution's `NodeStarted`, in Unix milliseconds.
    /// Omitted when unknown; not a precise provider start measurement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<UnixTimestampMillis>,
    /// Zero-based map indices, outermost first; empty outside maps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub map_indices: Vec<u64>,
    pub execution: ExecutionRef,
    pub node: NodeName,
}

/// Public run state. The closed phase variants make impossible combinations unrepresentable:
/// admitted runs have no execution, stopping means force was requested, and finished runs have
/// exactly one terminal result and no active execution. Running/stopping report every active
/// execution rather than a single "current worker" slot.
#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, tag = "phase", rename_all = "snake_case")]
pub enum RunStatus {
    Admitted {},
    Running {
        #[serde(
            default,
            rename = "suspendRequested",
            skip_serializing_if = "std::ops::Not::not"
        )]
        suspend_requested: bool,
        #[serde(rename = "activeExecutions")]
        active_executions: Vec<ActiveExecution>,
        /// Recorded graph outcome while postmortem and finalization are still pending.
        /// Only `Finished.terminalResult` determines the final run outcome.
        #[serde(
            default,
            rename = "graphResult",
            skip_serializing_if = "Option::is_none"
        )]
        graph_result: Option<TerminalResult>,
    },
    Stopping {
        #[serde(rename = "activeExecutions")]
        active_executions: Vec<ActiveExecution>,
        /// Recorded graph outcome retained while stopping finalization.
        #[serde(
            default,
            rename = "graphResult",
            skip_serializing_if = "Option::is_none"
        )]
        graph_result: Option<TerminalResult>,
    },
    Suspended {
        #[serde(flatten)]
        suspension: RunSuspension,
        #[serde(default)]
        metadata: RunMetadata,
    },
    Finished {
        #[serde(rename = "terminalResult")]
        terminal_result: TerminalResult,
        #[serde(default)]
        metadata: RunMetadata,
    },
}

impl RunStatus {
    /// Preserve the response shape for strict readers that did not request retry times.
    pub fn omit_provider_retries(&mut self) {
        if let Self::Running {
            active_executions, ..
        }
        | Self::Stopping {
            active_executions, ..
        } = self
        {
            for execution in active_executions {
                execution.provider_retry_at = None;
            }
        }
    }
}

#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunStatusParams {
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip)]
    #[schemars(skip)]
    pub part_id: Option<RunId>,
}

impl RunStatusParams {
    /// Address a run by its public ID.
    pub fn new(run_id: RunId) -> Self {
        Self {
            run_id,
            part_id: None,
        }
    }
}

/// Availability observed by a reader, separate from the run's durable status.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ControllerObservation {
    pub state: ControllerState,
    /// Time of this check, not the time the controller stopped.
    pub observed_at: UnixTimestampMillis,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ControllerState {
    Lost,
    Unknown,
}

macro_rules! define_run_status_projection {
    (
        $(#[$attribute:meta])*
        $name:ident
        $(
            {
                run_id: #[$run_id_attribute:meta],
                title: #[$title_attribute:meta],
                source: #[$source_attribute:meta],
                size: #[$size_attribute:meta],
                at_cursor: #[$cursor_attribute:meta],
                status: #[$status_attribute:meta],
            }
        )?
    ) => {
        $(#[$attribute])*
        #[derive(Clone, Deserialize, JsonSchema, PartialEq, Serialize)]
        #[serde(deny_unknown_fields, rename_all = "camelCase")]
        pub struct $name {
            $(#[$run_id_attribute])?
            pub run_id: RunId,
            /// Host-only execution routing; never part of the public run contract.
            #[doc(hidden)]
            #[serde(skip, default = "crate::private_run_id")]
            #[schemars(skip)]
            pub part_id: RunId,
            /// Host-only execution routing; never part of the public run contract.
            #[doc(hidden)]
            #[serde(skip, default = "crate::private_run_id")]
            #[schemars(skip)]
            pub current_part_id: RunId,
            $(#[$title_attribute])?
            pub title: RunTitle,
            $(#[$source_attribute])?
            #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ResolvedSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<crate::RunWorkspace>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_sources: Vec<ResolvedSource>,
            $(#[$size_attribute])?
            pub size: RunSize,
            $(#[$cursor_attribute])?
            pub at_cursor: Cursor,
            $(#[$status_attribute])?
            pub status: RunStatus,
            /// Last confirmed delivery observation as of this cursor.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub delivery_status: Option<Box<DeliveryStatus>>,
            /// Omitted for responding controllers and finished runs. Never durable run state.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub controller: Option<ControllerObservation>,
            #[serde(default, skip_serializing_if = "WorkspaceRecovery::is_empty")]
            pub workspace_recovery: WorkspaceRecovery,
            #[serde(default, flatten)]
            pub steering: crate::RunSteeringStatus,
        }
    };
}

define_run_status_projection!(RunStatusResult);

/// Public recovery state. It never contains credentials, workspace paths, or checkpoint bytes.
#[derive(Clone, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WorkspaceRecovery {
    /// Whether this run can admit a successor from retained workspace state.
    pub recoverable: bool,
    /// Exact connection fields that the successor must resolve again.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub connection_requirements: RunConnectionRequirements,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip)]
    #[schemars(skip)]
    pub resumed_from: Option<RunId>,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip)]
    #[schemars(skip)]
    pub successor_run_id: Option<RunId>,
}

impl WorkspaceRecovery {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.recoverable
            && self.connection_requirements.is_empty()
            && self.resumed_from.is_none()
            && self.successor_run_id.is_none()
    }
}

/// Establishes a durable run watch.
///
/// `fromCursor` is exclusive. Reconnecting with the last delivered cursor therefore returns each
/// later watch record once, with no replayed boundary record and no skipped later record.
#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunWatchParams {
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip)]
    #[schemars(skip)]
    pub part_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_cursor: Option<Cursor>,
}

impl RunWatchParams {
    /// Watch a run from its beginning.
    pub fn new(run_id: RunId) -> Self {
        Self {
            run_id,
            part_id: None,
            from_cursor: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunWatchResult {
    pub subscription_id: SubscriptionId,
    pub run_id: RunId,
    pub at_cursor: Cursor,
}

/// One durable public status projection. `cursor` is stable run history, not a connection-local
/// sequence; clients resume strictly after it.
#[derive(Clone, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunWatchEventNotification {
    /// Ledger recording time of the event producing this projection, in Unix milliseconds.
    /// Cursor alone defines ordering. Imported history carries its import time; old times
    /// remain unknown rather than estimated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_at: Option<UnixTimestampMillis>,
    pub subscription_id: SubscriptionId,
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip, default = "crate::private_run_id")]
    #[schemars(skip)]
    pub part_id: RunId,
    pub title: RunTitle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ResolvedSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<crate::RunWorkspace>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_sources: Vec<ResolvedSource>,
    pub size: RunSize,
    pub cursor: Cursor,
    pub status: RunStatus,
    /// Last confirmed delivery observation as of this cursor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_status: Option<Box<DeliveryStatus>>,
}

/// Establishes durable run log replay followed by live delivery.
///
/// An optional execution filter selects one active or settled execution using the exact opaque
/// reference advertised by status. `fromCursor` is exclusive, with the same reconnect semantics
/// as [`RunWatchParams`]. Omitting both fields after `runId` replays the run's complete retained
/// safe log history. Source-side selection requires `openengine.log-selection/v1` on direct
/// target discovery. `noFollow` captures a fixed retained boundary and closes with `done`, even
/// when no logs match. `tail` selects the latest 1..=10000 matching retained records after both
/// filters, in chronological order, then follows unless `noFollow` is true. Reconnect with the
/// result's `atCursor` (or last delivered cursor), omit `tail`, and preserve `throughCursor` for
/// finite reads. Unselected requests and notifications retain their original wire shape.
#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunLogsParams {
    /// Stop at the captured retained head instead of following new records.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_follow: bool,
    /// Latest matching retained records, from 1 through 10000, before live delivery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 10000))]
    pub tail: Option<u32>,
    /// Inclusive fixed boundary returned by a finite read; preserve on reconnect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub through_cursor: Option<Cursor>,
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip)]
    #[schemars(skip)]
    pub part_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_cursor: Option<Cursor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<ExecutionRef>,
}

impl RunLogsParams {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.tail.is_some_and(|n| !(1..=10000).contains(&n)) {
            return Err("--tail must be between 1 and 10000");
        }
        if self.through_cursor.is_some() && !self.no_follow {
            return Err("throughCursor requires noFollow");
        }
        Ok(())
    }

    #[must_use]
    pub fn selects_history(&self) -> bool {
        self.no_follow || self.tail.is_some() || self.through_cursor.is_some()
    }
    /// Read logs for every execution of a run.
    pub fn new(run_id: RunId) -> Self {
        Self {
            no_follow: false,
            tail: None,
            through_cursor: None,
            run_id,
            part_id: None,
            from_cursor: None,
            execution: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunLogsResult {
    /// Fixed finite replay boundary, present only for selected finite requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub through_cursor: Option<Cursor>,
    pub subscription_id: SubscriptionId,
    pub run_id: RunId,
    pub at_cursor: Cursor,
}

/// One durable, reconnectable safe log record. Run-wide system records have no execution;
/// execution output carries the stable opaque selector used by status and attach.
#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunLogEventNotification {
    /// Zero-based map indices of the associated execution; empty outside maps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub map_indices: Vec<u64>,
    pub subscription_id: SubscriptionId,
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip, default = "crate::private_run_id")]
    #[schemars(skip)]
    pub part_id: RunId,
    pub cursor: Cursor,
    /// Producer-captured Unix epoch milliseconds, preserved unchanged by durable replay.
    pub timestamp: UnixTimestampMillis,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<ExecutionRef>,
    pub record: LogRecord,
}

/// Establishes a live, read-only view of exactly one execution.
///
/// Attach has no cursor and no replay. Historical output is available through [`RunLogsParams`].
/// No client-to-execution input message exists in this contract.
#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunAttachParams {
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip)]
    #[schemars(skip)]
    pub part_id: Option<RunId>,
    pub execution: ExecutionRef,
}

impl RunAttachParams {
    /// Attach to an execution in a run.
    pub fn new(run_id: RunId, execution: ExecutionRef) -> Self {
        Self {
            run_id,
            part_id: None,
            execution,
        }
    }
}

#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunAttachResult {
    pub subscription_id: SubscriptionId,
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip, default = "crate::private_run_id")]
    #[schemars(skip)]
    pub part_id: RunId,
    pub execution: ExecutionRef,
}

/// One live read-only attach event. Carrying both identities prevents events from simultaneous
/// verifier attachments being confused on a multiplexed transport.
#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunAttachEventNotification {
    pub subscription_id: SubscriptionId,
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip, default = "crate::private_run_id")]
    #[schemars(skip)]
    pub part_id: RunId,
    pub execution: ExecutionRef,
    pub event: AgentAttachEvent,
}

/// Requests the MVP's only stop mode: force. Repeated requests are idempotent at the run ledger.
#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunForceParams {
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip)]
    #[schemars(skip)]
    pub part_id: Option<RunId>,
}

impl RunForceParams {
    /// Address a run by its public ID.
    pub fn new(run_id: RunId) -> Self {
        Self {
            run_id,
            part_id: None,
        }
    }
}

define_run_status_projection!(
    /// The durable run status after recording the force request.
    RunForceResult {
run_id: #[doc = "Public identity of the run whose force request was recorded."],
        title: #[doc = "Immutable title captured when the run was admitted."],
        source: #[doc = "Immutable repository snapshot captured when the run was admitted."],
        size: #[doc = "Immutable execution size selected for the run."],
        at_cursor: #[doc = "Durable cursor after the force request was recorded."],
        status: #[doc = "Public phase projected after the force request was recorded."],
    }
);

/// Durable end of an attempt whose graph can continue in a successor.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, tag = "reason", rename_all = "snake_case")]
pub enum RunSuspension {
    Handoff {
        node: NodeName,
        #[serde(rename = "createdAt")]
        created_at: UnixTimestampMillis,
        #[serde(rename = "childRunId")]
        child_run_id: RunId,
        /// Other active branches at the same durable suspension frontier.
        #[serde(
            default,
            rename = "handoffChildren",
            skip_serializing_if = "Vec::is_empty"
        )]
        handoff_children: Vec<RunId>,
    },
    Inbox {
        node: NodeName,
        #[serde(rename = "createdAt")]
        created_at: UnixTimestampMillis,
        inbox: Box<RunInboxWait>,
    },
    Request {
        node: NodeName,
        #[serde(rename = "createdAt")]
        created_at: UnixTimestampMillis,
        request: Box<crate::RunRequest>,
    },
    Command {
        node: NodeName,
        #[serde(rename = "createdAt")]
        created_at: UnixTimestampMillis,
    },
    Wait {
        node: NodeName,
        #[serde(rename = "createdAt")]
        created_at: UnixTimestampMillis,
        wait: RunWait,
    },
}

impl RunSuspension {
    #[must_use]
    pub const fn node(&self) -> &NodeName {
        match self {
            Self::Handoff { node, .. }
            | Self::Command { node, .. }
            | Self::Wait { node, .. }
            | Self::Request { node, .. }
            | Self::Inbox { node, .. } => node,
        }
    }
    #[must_use]
    pub const fn due_at(&self) -> Option<UnixTimestampMillis> {
        match self {
            Self::Handoff { .. } | Self::Command { .. } | Self::Request { .. } => None,
            Self::Wait { wait, .. } => Some(wait.due_at),
            Self::Inbox { inbox, .. } => Some(inbox.due_at),
        }
    }
}

/// Absolute wall-clock deadline of a wait.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunWait {
    pub due_at: UnixTimestampMillis,
}

/// A host-owned inbox occurrence. Restore preserves its identity and original absolute dates.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunInboxWait {
    pub occurrence_id: crate::IdempotencyKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_run_id: Option<RunId>,
    pub warm_until: UnixTimestampMillis,
    pub due_at: UnixTimestampMillis,
}

/// Requests a soft stop at the next checkpoint without interrupting executing workers.
pub type RunSuspendParams = RunStatusParams;
pub type RunSuspendResult = RunStatusResult;

// Deserialize the flat suspended shape explicitly: serde's flattened internally tagged enums
// cannot be combined with deny_unknown_fields. Keep strict admission for every phase.
impl<'de> Deserialize<'de> for RunStatus {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields, tag = "phase", rename_all = "snake_case")]
        enum Wire {
            Admitted {},
            Running {
                #[serde(default, rename = "suspendRequested")]
                suspend_requested: bool,
                #[serde(rename = "activeExecutions")]
                active_executions: Vec<ActiveExecution>,
                #[serde(default, rename = "graphResult")]
                graph_result: Option<TerminalResult>,
            },
            Stopping {
                #[serde(rename = "activeExecutions")]
                active_executions: Vec<ActiveExecution>,
                #[serde(default, rename = "graphResult")]
                graph_result: Option<TerminalResult>,
            },
            Suspended {
                reason: crate::VectorSuspensionReason,
                node: NodeName,
                #[serde(rename = "createdAt")]
                created_at: UnixTimestampMillis,
                #[serde(default)]
                wait: Option<RunWait>,
                #[serde(default)]
                request: Option<Box<crate::RunRequest>>,
                #[serde(default)]
                inbox: Option<Box<RunInboxWait>>,
                #[serde(default, rename = "childRunId")]
                child_run_id: Option<RunId>,
                #[serde(default, rename = "handoffChildren")]
                handoff_children: Option<Vec<RunId>>,
                #[serde(default)]
                metadata: RunMetadata,
            },
            Finished {
                #[serde(rename = "terminalResult")]
                terminal_result: TerminalResult,
                #[serde(default)]
                metadata: RunMetadata,
            },
        }
        Ok(match Wire::deserialize(deserializer)? {
            Wire::Admitted {} => Self::Admitted {},
            Wire::Running {
                suspend_requested,
                active_executions,
                graph_result,
            } => Self::Running {
                suspend_requested,
                active_executions,
                graph_result,
            },
            Wire::Stopping {
                active_executions,
                graph_result,
            } => Self::Stopping {
                active_executions,
                graph_result,
            },
            Wire::Finished {
                terminal_result,
                metadata,
            } => Self::Finished {
                terminal_result,
                metadata,
            },
            Wire::Suspended {
                reason,
                node,
                created_at,
                wait,
                request,
                inbox,
                child_run_id,
                handoff_children,
                metadata,
            } => {
                if handoff_children.is_some() && child_run_id.is_none() {
                    return Err(serde::de::Error::custom(
                        "handoffChildren requires a handoff",
                    ));
                }
                let suspension = match (reason, wait, request, inbox, child_run_id) {
                    (
                        crate::VectorSuspensionReason::Handoff,
                        None,
                        None,
                        None,
                        Some(child_run_id),
                    ) => RunSuspension::Handoff {
                        node,
                        created_at,
                        child_run_id,
                        handoff_children: handoff_children.unwrap_or_default(),
                    },
                    (crate::VectorSuspensionReason::Command, None, None, None, None) => {
                        RunSuspension::Command { node, created_at }
                    }
                    (crate::VectorSuspensionReason::Wait, Some(wait), None, None, None) => {
                        RunSuspension::Wait {
                            node,
                            created_at,
                            wait,
                        }
                    }
                    (crate::VectorSuspensionReason::Request, None, Some(request), None, None) => {
                        RunSuspension::Request {
                            node,
                            created_at,
                            request,
                        }
                    }
                    (crate::VectorSuspensionReason::Inbox, None, None, Some(inbox), None) => {
                        RunSuspension::Inbox {
                            node,
                            created_at,
                            inbox,
                        }
                    }
                    _ => {
                        return Err(serde::de::Error::custom(
                            "suspension reason requires its matching wait, request, inbox or childRunId member",
                        ));
                    }
                };
                Self::Suspended {
                    suspension,
                    metadata,
                }
            }
        })
    }
}
