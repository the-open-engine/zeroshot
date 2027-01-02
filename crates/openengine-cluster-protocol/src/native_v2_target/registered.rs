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
    Accepted { successor: RunId },
    Discarded { discarded: bool },
    Busy,
    Refused,
}
