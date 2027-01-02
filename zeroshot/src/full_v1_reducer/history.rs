use openengine_cluster_protocol::{NodeName, PositiveInteger, WorkerOutcome};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

pub use crate::native_v2_contract as identity_contract;
pub type ExecutionId = identity_contract::ExecutionId;
pub type NodeInstanceId = identity_contract::NodeInstanceId;

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum HistoryPositionError {
    #[error("history position is outside the supported range")]
    OutOfRange,
}

/// Ordering token for facts in the history consumed by the reducer.
///
/// Its numeric representation is deliberately local to the reduction boundary. A ledger or
/// event store may translate its own cursor into this type without becoming part of graph
/// semantics.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct HistoryPosition(u64);

impl HistoryPosition {
    pub const ZERO: Self = Self(0);
    pub const MAX: Self = Self(i64::MAX as u64);

    pub fn new(value: u64) -> Result<Self, HistoryPositionError> {
        if value > Self::MAX.0 {
            return Err(HistoryPositionError::OutOfRange);
        }
        Ok(Self(value))
    }

    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl<'de> Deserialize<'de> for HistoryPosition {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Self::new(u64::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StructuralOccurrence {
    pub node: NodeName,
    pub map_indices: Vec<u64>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionVoidReason {
    ParallelJoin,
    MapTerminal,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum DurableExecutionState {
    Active,
    Settled {
        position: HistoryPosition,
        outcome: WorkerOutcome,
    },
    Voided {
        position: HistoryPosition,
        reason: ExecutionVoidReason,
    },
}

/// Delivery history follows its execution through checkpoint rewinds. Only the private
/// checkpoint can authorize recovery. The original checkpoint-only wire shape remains valid.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum DeliveryHistory {
    Acknowledged(identity_contract::DeliveryCheckpoint),
    Observed {
        checkpoint: Option<identity_contract::DeliveryCheckpoint>,
        status: Box<openengine_cluster_protocol::DeliveryStatus>,
    },
}

impl DurableExecution {
    pub(crate) fn delivery_checkpoint(&self) -> Option<&identity_contract::DeliveryCheckpoint> {
        match self.delivery_state.as_ref()? {
            DeliveryHistory::Acknowledged(state) => Some(state),
            DeliveryHistory::Observed { checkpoint, .. } => checkpoint.as_ref(),
        }
    }

    pub(crate) fn delivery_progress(&self) -> Option<&openengine_cluster_protocol::DeliveryStatus> {
        match self.delivery_state.as_ref()? {
            DeliveryHistory::Acknowledged(_) => None,
            DeliveryHistory::Observed { status, .. } => Some(status),
        }
    }
}

/// One normalized execution fact supplied by the supervisor.
///
/// Run ownership and storage details are outside this value: a reducer instance evaluates exactly
/// one verified graph and one run-local history.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct DurableExecution {
    /// Private identity of the original dispatch, retained across checkpoint imports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_run_id: Option<openengine_cluster_protocol::RunId>,
    /// Forward continuation of a host wait inside its atomic group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<Box<BranchCheckpoint>>,
    /// Host-owned checkpoint and observation, independent of graph state and worker output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_state: Option<DeliveryHistory>,
    pub dispatch_position: HistoryPosition,
    pub node_instance: NodeInstanceId,
    pub execution: ExecutionId,
    pub occurrence: StructuralOccurrence,
    pub attempt: PositiveInteger,
    pub input: Value,
    pub state: DurableExecutionState,
}

/// Only the identity survives when a parallel join voids an outstanding wait.
/// A late upstream decision still needs its position in the ordered journal.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum VoidedWait {
    Request(openengine_cluster_protocol::VectorId),
    Inbox(openengine_cluster_protocol::IdempotencyKey),
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct BranchCheckpoint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voided_wait: Option<VoidedWait>,
    pub boundary: super::ExecutionBoundary,
    /// A resolved file answer adds input bytes to the next workspace checkpoint.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub received_files: bool,
    /// Cleared when this execution settles. The boundary still identifies a partial group.
    pub suspension: Option<openengine_cluster_protocol::RunSuspension>,
}
