//! Public placement facts for one target. This inventory grants no management or read access.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{ConnectionKey, EnvironmentVariableName, RuntimeLane};

pub const TARGET_EXECUTION_CAPABILITIES_KIND: &str = "openengine.execution-capabilities/v1";

/// Resources describe one attempt. Slots are the configured total, omitted where no
/// limit is configured. Only the execution authority can reserve a slot.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TargetExecutionCapabilities {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slots: Option<u16>,
    pub cpu: u32,
    #[serde(rename = "memoryMiB", skip_serializing_if = "Option::is_none")]
    pub memory_mib: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_count: Option<u16>,
    pub os: String,
    pub architecture: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    pub contained: bool,
    pub native_login: bool,
    pub native_providers: Vec<String>,
    pub connections: Vec<String>,
    pub connection_fields: BTreeMap<String, Vec<EnvironmentVariableName>>,
    pub history: bool,
    pub checkpoints: bool,
    pub memory: bool,
    pub upstream_proxy: bool,
    pub enforced_egress: bool,
    pub managed_mcp: bool,
    pub run_workspaces: bool,
    pub file_inputs: bool,
    pub files: bool,
}

/// A legacy direct target offers no implicit credentials.
impl Default for TargetExecutionCapabilities {
    fn default() -> Self {
        Self {
            kind: TARGET_EXECUTION_CAPABILITIES_KIND.into(),
            os: "unknown".into(),
            architecture: "unknown".into(),
            cpu: 1,
            memory_mib: None,
            gpu_count: None,
            labels: BTreeMap::new(),
            slots: None,
            contained: true,
            native_login: false,
            native_providers: Vec::new(),
            connections: Vec::new(),
            connection_fields: BTreeMap::new(),
            history: false,
            checkpoints: false,
            memory: false,
            upstream_proxy: false,
            enforced_egress: false,
            managed_mcp: false,
            run_workspaces: false,
            file_inputs: false,
            files: false,
        }
    }
}

impl TargetExecutionCapabilities {
    /// A key without field metadata cannot satisfy a credential requirement.
    #[must_use]
    pub fn supplies(
        &self,
        key: &ConnectionKey,
        fields: &BTreeSet<EnvironmentVariableName>,
    ) -> bool {
        self.connections.iter().any(|k| k == key.as_str())
            && self
                .connection_fields
                .get(key.as_str())
                .is_some_and(|provided| fields.iter().all(|field| provided.contains(field)))
    }

    #[must_use]
    pub fn supports_login(&self, lane: &RuntimeLane) -> bool {
        self.native_login
            && self.native_providers.iter().any(|name| {
                name.split_once('/') == Some((lane.harness_name(), lane.provider_name()))
            })
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.kind != TARGET_EXECUTION_CAPABILITIES_KIND {
            return Err("unknown execution capabilities version");
        }
        if self.cpu == 0
            || self.slots.is_some_and(|n| !(1..=32767).contains(&n))
            || self
                .memory_mib
                .is_some_and(|n| !(1..=9_007_199_254_740_991).contains(&n))
            || self
                .labels
                .keys()
                .chain(self.labels.values())
                .any(|s| !Self::valid_label(s))
            || [&self.os, &self.architecture]
                .into_iter()
                .chain(self.native_providers.iter())
                .chain(self.connections.iter())
                .any(|s| s.is_empty() || s.len() > 128 || s.chars().any(char::is_control))
        {
            return Err("invalid execution resources");
        }
        // The v1 inventory accepts opaque names and may list more available
        // fields than a single request can consume. The typed request bounds
        // and exact lane matching apply when selecting credentials.
        let keys: BTreeSet<_> = self.connections.iter().collect();
        if self.connection_fields.keys().any(|key| !keys.contains(key)) {
            return Err("invalid target credential inventory");
        }
        Ok(())
    }

    #[must_use]
    pub fn valid_label(value: &str) -> bool {
        (1..=64).contains(&value.len())
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    }
}

// Missing extensions identify legacy targets. A corrupt inventory cannot silently
// turn a target-owned credential into a request for a local secret.
pub(super) fn deserialize_capability<'de, D: serde::Deserializer<'de>>(
    decoder: D,
) -> Result<Option<TargetExecutionCapabilities>, D::Error> {
    let capabilities = TargetExecutionCapabilities::deserialize(decoder)?;
    capabilities.validate().map_err(serde::de::Error::custom)?;
    Ok(Some(capabilities))
}
