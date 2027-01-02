use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Version and transport bound for the initial reverse-connection message.
pub const RUNNER_ADVERTISEMENT_VERSION: u8 = 1;
/// Capacity of the built-in runner and the original v1 greeting.
pub const DEFAULT_RUNNER_STREAMS: usize = 32;
pub const RUNNER_FRAME_BYTES: usize = 64 * 1024 + 5;

/// Public metadata only. The controller validates eligibility and resource claims.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunnerAdvertisement {
    pub version: u8,
    #[serde(default)]
    pub transport: RunnerTransport,
    pub capabilities: RunnerCapabilities,
}

/// Connection limits apply only to this reverse socket, independently of execution slots.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunnerTransport {
    /// Upper bound on simultaneously open native streams. The peer may use fewer.
    pub max_streams: usize,
    /// Initial DATA credits per inbound stream. A written chunk returns one credit.
    /// Absent on peers using the original OPEN/DATA/CLOSE transport.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receive_window: Option<std::num::NonZeroUsize>,
}

impl Default for RunnerTransport {
    fn default() -> Self {
        Self {
            max_streams: DEFAULT_RUNNER_STREAMS,
            receive_window: None,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunnerCapabilities {
    pub runner_version: String,
    pub os: String,
    pub architecture: String,
    pub cpu: u32,
    #[serde(rename = "memoryMiB", skip_serializing_if = "Option::is_none")]
    pub memory_mib: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_count: Option<u16>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    pub slots: i16,
    pub execution: bool,
    #[serde(default)]
    pub run_workspaces: bool,
    #[serde(default)]
    pub file_inputs: bool,
    #[serde(default)]
    pub files: bool,
    #[serde(default)]
    pub contained: bool,
    pub native_login: bool,
    pub native_providers: Vec<String>,
    pub connections: Vec<String>,
    #[serde(default)]
    pub connection_fields: std::collections::BTreeMap<
        String,
        Vec<openengine_cluster_protocol::EnvironmentVariableName>,
    >,
    pub history: bool,
    pub checkpoints: bool,
    pub memory: bool,
    pub upstream_proxy: bool,
    #[serde(default)]
    pub managed_mcp: bool,
    pub enforced_egress: bool,
}

use openengine_cluster_protocol::{TargetExecutionCapabilities, TARGET_EXECUTION_CAPABILITIES_KIND};

// Only the envelope fields differ. Keep the wire defaults explicit on each type.
macro_rules! project_execution {
    ($source:ident, $($key:ident: $value:expr),+ $(,)?) => {
        Self {
            $($key: $value,)+
            os: $source.os,
            architecture: $source.architecture,
            cpu: $source.cpu,
            memory_mib: $source.memory_mib,
            gpu_count: $source.gpu_count,
            labels: $source.labels,
            contained: $source.contained,
            native_login: $source.native_login,
            native_providers: $source.native_providers,
            connections: $source.connections,
            connection_fields: $source.connection_fields,
            history: $source.history,
            checkpoints: $source.checkpoints,
            memory: $source.memory,
            upstream_proxy: $source.upstream_proxy,
            enforced_egress: $source.enforced_egress,
            managed_mcp: $source.managed_mcp,
            run_workspaces: $source.run_workspaces,
            file_inputs: $source.file_inputs,
            files: $source.files,
        }
    };
}

impl TryFrom<TargetExecutionCapabilities> for RunnerCapabilities {
    type Error = &'static str;

    fn try_from(c: TargetExecutionCapabilities) -> Result<Self, Self::Error> {
        c.validate()?;
        let slots = c.slots.ok_or("registered targets require a slot limit")?;
        Ok(project_execution!(c,
            runner_version: env!("CARGO_PKG_VERSION").into(),
            execution: true,
            slots: slots as i16,
        ))
    }
}

impl TryFrom<RunnerCapabilities> for TargetExecutionCapabilities {
    type Error = &'static str;

    fn try_from(c: RunnerCapabilities) -> Result<Self, Self::Error> {
        if c.runner_version.is_empty()
            || c.runner_version.len() > 128
            || c.runner_version.chars().any(char::is_control)
        {
            return Err("invalid runner version");
        }
        if !c.execution || c.slots <= 0 {
            return Err("invalid registered execution capacity");
        }
        let result = project_execution!(c,
            kind: TARGET_EXECUTION_CAPABILITIES_KIND.into(),
            slots: Some(c.slots as u16),
        );
        result.validate()?;
        Ok(result)
    }
}
