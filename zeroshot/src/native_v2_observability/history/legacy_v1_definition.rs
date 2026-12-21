//! Frozen closed v1 reader from 6fe6a5b990efdbb864b933abbd100259f026e7d3.
//! Keep this pre-launch-name production record unchanged when extending current history.
#![allow(dead_code)]

use openengine_cluster_protocol::{
    Cursor, GraphSpec, ResolvedSource, RunId, RunTitle, RuntimePlan, TerminalResult,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use super::{HistoryMetadata, Observation, RuntimeFailure};
use crate::v2_run_ledger::RunPhase;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunDefinition {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspension: Option<openengine_cluster_protocol::RunSuspension>,
    #[serde(default)]
    pub suspend_requested: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_recovery: Option<openengine_cluster_protocol::WorkspaceRecovery>,
    pub version: u8,
    pub projection_version: u8,
    pub run_id: RunId,
    pub title: RunTitle,
    pub created_at: Option<u64>,
    pub phase: RunPhase,
    pub cursor: Cursor,
    pub terminal: Option<TerminalResult>,
    #[serde(default)]
    pub metadata: openengine_cluster_protocol::RunMetadata,
    pub history_available: bool,
    pub graph: GraphSpec,
    pub runtime: RuntimePlan,
    pub initial_input: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ResolvedSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<openengine_cluster_protocol::RunWorkspace>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_sources: Vec<ResolvedSource>,
    /// Accepts pre-v1 archives that embedded the unbounded accumulated snapshot. New producers
    /// omit it, and serialization strips it so one large run cannot expand the detail response.
    #[doc(hidden)]
    #[serde(default, rename = "snapshot", skip_serializing)]
    pub legacy_snapshot: Option<Value>,
    pub history: HistoryMetadata,
    pub observation: Observation,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_failure: Option<RuntimeFailure>,
}
