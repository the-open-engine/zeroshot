//! The import endpoint contract, generated with the other Rust wire schemas.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ImportKind {
    Runtime,
    TypeOnly,
    Structural,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct ImportEdge {
    pub source: String,
    pub target: String,
    pub kind: ImportKind,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct ImportGraph {
    pub commit: String,
    /// opcore's analyzed nodes, including files with no edges.
    pub files: Vec<String>,
    pub edges: Vec<ImportEdge>,
    /// Preserve opcore's coverage counters and future coverage details verbatim.
    pub coverage: Map<String, Value>,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum ImportResponse {
    Ready(ImportGraph),
    Unavailable { unavailable: String },
    Loading { loading: bool },
}

impl ImportResponse {
    pub(super) fn unavailable(reason: impl Into<String>) -> Self {
        Self::Unavailable {
            unavailable: reason.into(),
        }
    }

    pub(crate) fn bytes(&self) -> axum::body::Bytes {
        serde_json::to_vec(self).unwrap_or_default().into()
    }
}
