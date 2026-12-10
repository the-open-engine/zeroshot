//! Durable private recovery identity and interrupted workspace restoration.
use super::*;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct LocalRecoveryDocument {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) original_input: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) delivery_receipt: Option<serde_json::Value>,
    pub(super) submission: RunSubmission,
    // Recovery policy must not change the admitted submission's replay identity.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) workspace_checkpoints_discarded: bool,
    pub(super) workspace: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) local_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) invoking_workspace: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) request_digest: Option<Sha256Digest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) workspace_revision: Option<openengine_cluster_protocol::SourceRevisionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) resumed_from: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) delivery_run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) successor_run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pending_restore: Option<PendingRestore>,
}

/// A checkpoint restore recorded before its successor launched. It stays until a successor
/// becomes ready, because a controller stopped during replacement can leave a partial checkout
/// that only a complete restore repairs. `attempt` owns the private stage beside the workspace.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct PendingRestore {
    pub(super) selection: crate::native_v2_supervisor::checkpoints::CheckpointRestoreSelection,
    pub(super) snapshot: crate::native_v2_supervisor::checkpoints::filesystem::SnapshotId,
    pub(super) attempt: RunId,
}
