//! Opt-out memory settings and the built-in run-global postmortem configuration.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};

use crate::NodeName;
use super::{NativeV2RunValueError, NodeRuntimeBinding, SessionScope};

/// Hard safety bound for either approximate-token injection limit.
pub const MAX_ACTIVE_MEMORY_INJECTION_TOKENS: u32 = 64_000;

/// Independent per-injection limits; approximate tokens are UTF-8 bytes divided by four.
/// Repository hook recall and graph node guidance never share cumulative session spend.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct ActiveMemoryConfig {
    pub repository: bool,
    pub graph: bool,
    #[serde(deserialize_with = "deserialize_injection_tokens")]
    #[schemars(range(min = 1, max = 64000))]
    pub node_injection_tokens: u32,
    #[serde(deserialize_with = "deserialize_injection_tokens")]
    #[schemars(range(min = 1, max = 64000))]
    pub hook_injection_tokens: u32,
}

impl Default for ActiveMemoryConfig {
    fn default() -> Self {
        Self {
            repository: true,
            graph: true,
            node_injection_tokens: 16_000,
            hook_injection_tokens: 8_000,
        }
    }
}

impl ActiveMemoryConfig {
    #[must_use]
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    #[must_use]
    pub const fn enabled(&self) -> bool {
        self.repository || self.graph
    }

    pub fn validate(&self) -> Result<(), NativeV2RunValueError> {
        if [self.node_injection_tokens, self.hook_injection_tokens]
            .iter()
            .any(|limit| !(1..=MAX_ACTIVE_MEMORY_INJECTION_TOKENS).contains(limit))
        {
            return Err(NativeV2RunValueError(
                "memory injection token limits must be in 1..=64000",
            ));
        }
        Ok(())
    }
}

/// Only product-owned global agents can be configured. Additional keys are rejected.
#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct GlobalAgentsConfig {
    pub postmortem: PostmortemConfig,
    #[serde(skip_serializing_if = "HandoffReconciliationConfig::is_default")]
    pub handoff_reconciliation: HandoffReconciliationConfig,
}

impl GlobalAgentsConfig {
    #[must_use]
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// Parent-owned conflict repair, independent of Active Memory.
#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
#[schemars(transform = global_agent_schema)]
pub struct HandoffReconciliationConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_node: Option<NodeName>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime: Option<Box<NodeRuntimeBinding>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<crate::NodeInstructions>,
}

impl HandoffReconciliationConfig {
    #[must_use]
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    pub fn validate(&self) -> Result<(), NativeV2RunValueError> {
        validate_global_agent(self.runtime.as_deref(), self.source_node.as_ref(), true)
    }
}

/// Use an independent agent or inherit from a named node. With neither specified,
/// select the first agent worker in graph order, then the first agent verifier.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
#[schemars(transform = global_agent_schema)]
pub struct PostmortemConfig {
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_node: Option<NodeName>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime: Option<Box<NodeRuntimeBinding>>,
    #[serde(deserialize_with = "deserialize_timeout")]
    #[schemars(range(min = 1, max = 600000))]
    pub timeout_ms: u32,
}

impl Default for PostmortemConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            source_node: None,
            runtime: None,
            timeout_ms: 600_000,
        }
    }
}

impl PostmortemConfig {
    pub fn validate(&self) -> Result<(), NativeV2RunValueError> {
        validate_global_agent(self.runtime.as_deref(), self.source_node.as_ref(), false)?;
        if !(1..=600_000).contains(&self.timeout_ms) {
            return Err(NativeV2RunValueError(
                "postmortem timeoutMs must be in 1..=600000",
            ));
        }
        Ok(())
    }
}

fn validate_global_agent(
    binding: Option<&NodeRuntimeBinding>,
    source_node: Option<&NodeName>,
    reconciliation: bool,
) -> Result<(), NativeV2RunValueError> {
    let Some(binding) = binding else {
        return Ok(());
    };
    if source_node.is_some() {
        return Err(NativeV2RunValueError(if reconciliation {
            "handoffReconciliation runtime and sourceNode are mutually exclusive"
        } else {
            "postmortem runtime and sourceNode are mutually exclusive"
        }));
    }
    binding.validate_model_limits()?;
    if !binding.mcp().is_empty() {
        return Err(NativeV2RunValueError(if reconciliation {
            "handoffReconciliation runtime cannot declare MCP servers"
        } else {
            "postmortem runtime cannot declare MCP servers"
        }));
    }
    if !matches!(
        binding,
        NodeRuntimeBinding::Agent {
            session_scope: SessionScope::Execution,
            ..
        }
    ) {
        return Err(NativeV2RunValueError(if reconciliation {
            "handoffReconciliation runtime requires an agent with execution session scope"
        } else {
            "postmortem runtime requires an agent with execution session scope"
        }));
    }
    Ok(())
}

// Reuse the agent wire schema, including future harness options, without
// advertising other node kinds or persistent sessions to profile authors.
fn global_agent_schema(schema: &mut schemars::Schema) {
    schema.insert(
        "not".into(),
        serde_json::json!({
            "required": ["runtime", "sourceNode"],
            "properties": {"runtime": {"type":"object"}, "sourceNode": {"type":"string"}}
        }),
    );
    if let Some(properties) = schema.get_mut("properties") {
        properties["runtime"]["properties"] = serde_json::json!({
            "kind": {"const":"agent"}, "sessionScope": {"const":"execution"},
            "mcp": {"maxProperties":0}
        });
    }
}

fn deserialize_injection_tokens<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<u32, D::Error> {
    bounded_u32(
        deserializer,
        MAX_ACTIVE_MEMORY_INJECTION_TOKENS,
        "memory injection token limits must be in 1..=64000",
    )
}

fn deserialize_timeout<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    bounded_u32(
        deserializer,
        600_000,
        "postmortem timeoutMs must be in 1..=600000",
    )
}

fn bounded_u32<'de, D: Deserializer<'de>>(
    deserializer: D,
    maximum: u32,
    message: &str,
) -> Result<u32, D::Error> {
    let value = u32::deserialize(deserializer)?;
    if value == 0 || value > maximum {
        return Err(de::Error::custom(message));
    }
    Ok(value)
}

#[cfg(test)]
#[path = "active_memory/tests.rs"]
mod tests;
