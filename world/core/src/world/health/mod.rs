//! Bounded, read-free operational health shared by snapshots.
mod evidence;
mod executions;
pub use evidence::{event_action, log_action, permission_mode, recovered};
pub use executions::{compact, execution_activity};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum HealthKind {
    RateLimited,
    RetryLooping,
    ContextPressure,
    QuietStall,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HealthSignal {
    pub kind: HealthKind,
    pub severity: String,
    pub label: String,
    pub detail: String,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

fn rows(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
