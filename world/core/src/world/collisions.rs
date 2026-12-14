//! Archived snapshot fields and paths extracted from recorded edits.
pub mod paths;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(
    Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema, PartialOrd, Ord,
)]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    File,
    Folder,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CollisionAgent {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub harness: String,
    pub agent_id: Option<String>,
    pub run: Option<String>,
    pub step: Option<String>,
    pub checkout_root: String,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Collision {
    pub id: String,
    pub severity: Severity,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scope: String,
    pub settlement: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = crate::world::schema::non_null)]
    pub repo_id: Option<String>,
    pub repo_root: String,
    pub checkout_root: String,
    pub paths: Vec<String>,
    pub agents: Vec<CollisionAgent>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}
