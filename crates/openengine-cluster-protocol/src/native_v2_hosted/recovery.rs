//! Run-wide hosted recovery. The discovered recovery kind selects these HTTP payloads;
//! v5 writers use one canonical run identity for native and hosted recovery.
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
/// supplied operation key binds the recovery. Receipt lookup precedes current-head and eligibility checks:
/// replaying this exact request after a lost reply must not rewind subsequent progress again.
/// Answers are addressed by request ID and use the host's request-winner transaction.
#[derive(Clone, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HostedRunResumeParams {
    /// Keep the exact current workspace unless explicitly true. Sent only with the
    /// openengine.workspace-preservation/v1 discovery capability.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discard_workspace_changes: Option<bool>,
    pub run_id: RunId,
    #[doc(hidden)]
    #[serde(skip)]
    #[schemars(skip)]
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
    /// Address a hosted recovery or named answer using its public run ID.
    pub fn new(
        run_id: RunId,
        operation_key: Option<RecoveryOperationKey>,
        from: Option<RunResumeFrom>,
    ) -> Self {
        Self {
            run_id,
            operation_key,
            from,
            part_id: None,
            discard_workspace_changes: None,
            runtime: None,
            connections: Default::default(),
            connection_resolver: None,
            github_token: None,
            git_credentials: None,
            commit_identity: None,
            commit_co_author: None,
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.discard_workspace_changes == Some(true)
            && matches!(
                self.from,
                Some(RunResumeFrom::Answer { .. } | RunResumeFrom::Expiry { .. })
            )
        {
            return Err("answers cannot discard workspace files");
        }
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
#[path = "recovery_tests.rs"]
mod tests;
