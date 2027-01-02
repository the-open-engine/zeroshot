//! Authenticated runner-only recovery. A gateway-assigned successor UUID is the
//! operation key. A query never starts work or needs the original credentials.
use serde::{Deserialize, Serialize};
use crate::{RunId, RunResumeParams, UpstreamProxy};

pub const REGISTERED_RECOVERY_KIND: &str = "openengine.registered-recovery/v1";
pub const REGISTERED_RECOVERY_PATH: &str = "/native-v2/registered-recovery/v1";

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RegisteredRecovery {
    /// Physical cut and full branch frontier, including an empty set after the last hold.
    Workflow {
        run_id: RunId,
        part: RunId,
    },
    /// Idempotently record Platform's DB clock before publishing an occurrence.
    Stamp {
        run_id: RunId,
        part: RunId,
        entry: String,
        entered_at: crate::UnixTimestampMillis,
    },
    Decide {
        run_id: RunId,
        part: RunId,
        decisions: Vec<RegisteredDecision>,
    },
    /// Restore exactly the specified suspension, staging graph execution until Activate.
    Wake {
        previous: RunId,
        successor: RunId,
        params: Box<RunResumeParams>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        upstream_proxy: Option<UpstreamProxy>,
        decisions: Vec<RegisteredDecision>,
    },
    Activate {
        run_id: RunId,
        part: RunId,
    },
    Timeline {
        run_id: RunId,
    },
    Inspect {
        run_id: RunId,
    },
    Resume {
        previous: RunId,
        successor: RunId,
        params: Box<RunResumeParams>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        upstream_proxy: Option<UpstreamProxy>,
    },
    Discard {
        run_id: RunId,
        previous: RunId,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegisteredRecoveryState {
    pub run_id: RunId,
    pub current: RunId,
    pub retained_until_ms: Option<u64>,
    pub recoverable: bool,
    pub pending: Option<RunId>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum RegisteredRecoveryReply {
    Timeline { timeline: serde_json::Value },
    State(RegisteredRecoveryState),
    Workflow(RegisteredWorkflowState),
    WorkspaceGone,
    Accepted { successor: RunId },
    Discarded { discarded: bool },
    Busy,
    Refused,
}

/// One immutable upstream decision. Sequence numbers start at one and follow
/// the public root through all its continuations. The answer provenance here
/// is reserved to the authenticated gateway, never to a public mutation DTO.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegisteredDecision {
    pub sequence: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<crate::RequestResolution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox: Option<serde_json::Value>,
    #[serde(default)]
    pub revoked: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegisteredWorkflowState {
    pub run_id: RunId,
    pub part: RunId,
    pub cursor: crate::Cursor,
    pub holds: Vec<crate::RunSuspension>,
    pub inbox: Option<serde_json::Value>,
    /// True only after the previous execution has surrendered its slot.
    pub parked: bool,
    pub applied: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
}
