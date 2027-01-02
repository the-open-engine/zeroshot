//! Services supplied over the authenticated reverse listener.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RegisteredArtifactStorage {
    Runner,
    Platform,
}

impl RegisteredArtifactStorage {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Runner => "runner",
            Self::Platform => "platform",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegisteredWorkflows {
    pub version: u32,
    pub platform_cli: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_storage: Option<RegisteredArtifactStorage>,
    pub request_ask: bool,
    pub request_inbox: bool,
    pub wait: bool,
    pub answer_files: bool,
}
