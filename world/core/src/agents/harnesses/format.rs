//! Stable selectors for the Rust transcript parsers, independent of a tool's identity.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum Format {
    #[serde(rename = "none")]
    #[default]
    None,
    #[serde(rename = "claude")]
    Messages,
    #[serde(rename = "codex")]
    Threads,
    #[serde(rename = "antigravity")]
    Planner,
    #[serde(rename = "pi")]
    BranchMessages,
    #[serde(rename = "copilot")]
    Events,
    #[serde(rename = "opencode")]
    Parts,
    #[serde(rename = "hermes")]
    FunctionCalls,
}

impl Format {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Messages => "claude",
            Self::Threads => "codex",
            Self::Planner => "antigravity",
            Self::BranchMessages => "pi",
            Self::Events => "copilot",
            Self::Parts => "opencode",
            Self::FunctionCalls => "hermes",
        }
    }
    pub fn shared_store(self) -> bool {
        matches!(self, Self::Parts | Self::FunctionCalls)
    }
}
