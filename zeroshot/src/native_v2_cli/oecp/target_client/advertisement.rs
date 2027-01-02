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
    pub run_launches: bool,
    #[serde(default)]
    pub run_handoffs: bool,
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
