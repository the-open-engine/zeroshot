//! Opt-in routing of an ordinary hosted child's requests to its authenticated invoker.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunRequests {
    Invoker,
}

/// Omission preserves ordinary routing; an explicit null is never a routing choice.
pub(crate) fn deserialize_requests<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<RunRequests>, D::Error> {
    RunRequests::deserialize(deserializer).map(Some)
}

pub const REQUEST_INBOX_KIND: &str = "openengine.request-inbox/v1";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetRequestInboxDiscovery {
    pub kind: String,
}

/// An unusable optional extension disables only this operation.
pub(crate) fn deserialize_capability<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<TargetRequestInboxDiscovery>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value::<TargetRequestInboxDiscovery>(value)
        .ok()
        .filter(|marker| marker.kind == REQUEST_INBOX_KIND))
}

#[cfg(test)]
mod tests;
