//! Run-wide hosted recovery. The discovered recovery kind selects these HTTP payloads;
//! native OECP and hosted v1 retain their existing contracts.
use serde::{Deserialize, Serialize};
use schemars::JsonSchema;

use crate::{CheckpointId, RunCheckpoint, RunId, RunResumeFrom};

/// Recovery selection must precede status lookup and physical-part resolution.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostedRecoveryVersion {
    V1,
    V2,
}

/// A caller-owned idempotency identity. A different key deliberately starts another operation.
pub type RecoveryOperationKey = crate::IdempotencyKey;

/// Omitted `from` delegates failure/pause/due-wait selection to the gateway. Only an explicitly
/// supplied part is a precondition. Receipt lookup precedes current-head and eligibility checks:
/// replaying this exact request after a lost reply must not rewind subsequent progress again.
/// Answers are addressed by request ID and use the host's request-winner transaction.
#[derive(Clone, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HostedRunResumeParams {
    pub run_id: RunId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_key: Option<RecoveryOperationKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<RunResumeFrom>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<crate::RunResumeRuntime>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub connections: crate::RunConnectionValues,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_resolver: Option<crate::TargetConnectionResolver>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_credentials: Option<crate::GitTransportCredentials>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_identity: Option<crate::CommitIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_co_author: Option<crate::CommitIdentity>,
}

impl std::fmt::Debug for HostedRunResumeParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostedRunResumeParams")
            .field("run_id", &self.run_id)
            .field("part_id", &self.part_id)
            .field("operation_key", &self.operation_key)
            .field("from", &self.from)
            .field("runtime", &self.runtime)
            .field(
                "connection_names",
                &self.connections.keys().collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl HostedRunResumeParams {
    pub fn validate(&self) -> Result<(), &'static str> {
        match &self.from {
            Some(
                RunResumeFrom::Answer {
                    request_id: Some(_),
                    ..
                }
                | RunResumeFrom::Expiry {
                    request_id: Some(_),
                },
            ) => {
                if self.operation_key.is_some() {
                    return Err("addressed answers do not accept an operation key");
                }
            }
            Some(RunResumeFrom::Answer { .. } | RunResumeFrom::Expiry { .. }) => {
                return Err("hosted v2 answers require requestId");
            }
            _ if self.operation_key.is_none() => {
                return Err("hosted v2 recovery requires operationKey");
            }
            _ => {}
        }
        Ok(())
    }
}

/// Receipt identity is logical, independent of the execution that accepted the operation.
pub type HostedRunResumeResult = crate::RunResumeResult;

/// Increasing run-scoped inventory of surviving checkpoints; IDs never change or get reused.
/// Removed `after` selections fail explicitly, rather than selecting a nearby checkpoint.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HostedRunCheckpointsResult {
    pub run_id: RunId,
    #[serde(deserialize_with = "crate::native_v2_run::deserialize_checkpoints")]
    #[schemars(length(max = 100))]
    pub checkpoints: Vec<RunCheckpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_after: Option<CheckpointId>,
}

impl HostedRunCheckpointsResult {
    pub fn validate(&self) -> Result<(), &'static str> {
        let mut seen = std::collections::HashSet::new();
        if self
            .checkpoints
            .windows(2)
            .any(|pair| pair[0].sequence >= pair[1].sequence)
            || self
                .checkpoints
                .iter()
                .any(|point| !seen.insert(&point.checkpoint_id))
            || self.next_after.as_ref().is_some_and(|after| {
                self.checkpoints
                    .last()
                    .is_none_or(|point| &point.checkpoint_id != after)
            })
        {
            return Err("hosted v2 checkpoint page is not an ordered surviving inventory");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn generic_and_addressed_requests_have_distinct_v2_identities() {
        let default = json!({"runId":"R","operationKey":"retry"});
        let params: HostedRunResumeParams = serde_json::from_value(default.clone()).unwrap();
        assert!(params.validate().is_ok());
        assert_eq!(serde_json::to_value(params).unwrap(), default);
        for wire in [
            json!({"runId":"R"}),
            json!({"runId":"R","from":{"kind":"answer","signals":{},"output":{}}}),
        ] {
            assert!(
                serde_json::from_value::<HostedRunResumeParams>(wire)
                    .unwrap()
                    .validate()
                    .is_err()
            );
        }
        let answer = json!({"runId":"R","from":{"kind":"answer","requestId":"Q","signals":{"choice":"yes"},"output":{}}});
        assert!(
            serde_json::from_value::<HostedRunResumeParams>(answer.clone())
                .unwrap()
                .validate()
                .is_ok()
        );
        let mut mixed = answer;
        mixed["operationKey"] = json!("wrong-domain");
        assert!(
            serde_json::from_value::<HostedRunResumeParams>(mixed)
                .unwrap()
                .validate()
                .is_err()
        );
        let old = json!({"runId":"R","partId":"P","successorPartId":"N","operationKey":"K"});
        assert!(serde_json::from_value::<HostedRunResumeParams>(old).is_err());
    }
    #[test]
    fn v2_checkpoint_page_has_only_logical_identity_and_remains_bounded() {
        let empty = json!({"runId":"R","checkpoints":[]});
        let page: HostedRunCheckpointsResult = serde_json::from_value(empty.clone()).unwrap();
        assert_eq!(serde_json::to_value(page).unwrap(), empty);
        let mut old = empty;
        old["partId"] = json!("private");
        assert!(serde_json::from_value::<HostedRunCheckpointsResult>(old).is_err());
    }
}
