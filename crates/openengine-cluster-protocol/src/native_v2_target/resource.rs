//! Graph-independent preparation of a forge issue, pull request or tracker issue.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{ConnectionKey, PayloadType, ResolvedSource, SourceBranchId, SourceRevisionId};

/// A read connection is selected by the host before a run or node exists.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ResourceRequest {
    pub url: String,
    /// Freeze this snapshot under the selected authority for submission retries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submission_key: Option<crate::IdempotencyKey>,
    pub input: PayloadType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<ConnectionKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<SourceBranchId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<SourceRevisionId>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    Issue,
    PullRequest,
}

/// Only graph-declared fields are returned. Source is independent of the graph's JSON input.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PreparedResource {
    pub url: String,
    pub kind: ResourceKind,
    pub initial_input: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ResolvedSource>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// The admitted source supplies the base repository and branch and the exact head commit.
/// These extra facts identify the comparison to materialize from that repository.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SourceComparison {
    pub url: String,
    pub base_revision: SourceRevisionId,
    pub head_repository: crate::SourceRepositoryId,
    pub head_branch: SourceBranchId,
}
