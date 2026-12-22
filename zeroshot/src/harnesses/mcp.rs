//! The host authorizes endpoints. Adapters receive only their own transient bindings.
pub(crate) mod local;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use openengine_cluster_protocol::{
    ConnectionKey, DeclaredMcp, McpCapability, McpRequirements, McpTools, NodeName,
    NodeRuntimeBinding, RunId, RuntimePlan, TargetMcpDiscovery, MANAGED_MCP_KIND,
};
use crate::native_v2_runner::NodeRunnerError;
use sha2::{Digest, Sha256};

/// A trusted host supplies a snapshot for this physical task. Repeated lookups must be
/// idempotent. Return None for a stale task, unavailable grant or changed requirements.
/// Implementations must look up already authorized task data, never mint grants from keys.
pub trait McpResolver: Send + Sync {
    fn capability(&self, harness: &str) -> Option<McpCapability>;
    fn resolve(
        &self,
        run: &RunId,
        required: &McpRequirements,
    ) -> Option<BTreeMap<ConnectionKey, McpEndpoint>>;
}

/// Private proxy handle, never an upstream token. Deliberately neither Debug nor Serialize.
#[derive(Clone)]
pub struct McpEndpoint {
    pub(crate) url: String,
    pub(crate) handle: Option<String>,
    available: Arc<BTreeSet<String>>,
}

impl McpEndpoint {
    /// The host supplies tool names from authenticated discovery for this specific grant.
    pub fn new(
        url: String,
        handle: Option<String>,
        available: impl IntoIterator<Item = String>,
    ) -> Result<Self, &'static str> {
        let parsed = url::Url::parse(&url).map_err(|_| "invalid MCP endpoint")?;
        if url.len() > 8192
            || parsed.scheme() != "https"
            || !parsed.has_host()
            || parsed.fragment().is_some()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || url.contains(['\\', '\r', '\n', '\t'])
            || url.contains("${")
        {
            return Err("invalid MCP endpoint");
        }
        if handle.as_ref().is_some_and(|s| {
            s.is_empty()
                || s.len() > 4096
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.~-".contains(&b))
        }) {
            return Err("invalid MCP handle");
        }
        let mut names = BTreeSet::new();
        for name in available {
            if name.is_empty()
                || name.len() > 128
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
                || !names.insert(name)
            {
                return Err("invalid MCP tool catalog");
            }
        }
        if names.is_empty() {
            return Err("empty MCP tool catalog");
        }
        Ok(Self {
            url,
            handle,
            available: Arc::new(names),
        })
    }
}

impl Server {
    pub(crate) fn http(&self) -> serde_json::Value {
        let mut value = serde_json::json!({"type":"http","url":self.endpoint.url});
        if let Some(token) = &self.endpoint.handle {
            value["headers"] = serde_json::json!({"Authorization":format!("Bearer {token}")});
        }
        value
    }
}

pub(crate) fn document(
    servers: &[Server],
    render: fn(&Server) -> serde_json::Value,
) -> serde_json::Value {
    let entries: serde_json::Map<_, _> = servers
        .iter()
        .map(|s| (s.name.clone(), render(s)))
        .collect();
    serde_json::json!({"mcpServers":entries})
}

pub(crate) fn write_error(_: std::io::Error) -> NodeRunnerError {
    NodeRunnerError::DriverDetail("failed to install private MCP configuration".into())
}

pub(crate) fn unavailable(binding: &NodeRuntimeBinding, harness: &str) -> NodeRunnerError {
    let keys = binding
        .mcp()
        .as_map()
        .keys()
        .map(|k| k.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    NodeRunnerError::DriverDetail(format!(
        "{harness}: cannot apply MCP selection for {keys}. Check the target binding or native server configuration and login."
    ))
}

pub(crate) fn local_settings(path: &std::path::Path) -> Option<String> {
    use std::io::Read;
    const LIMIT: u64 = 4 * 1024 * 1024;
    let metadata = path.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > LIMIT {
        return None;
    }
    let mut bytes = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(LIMIT + 1)
        .read_to_string(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= LIMIT).then_some(bytes)
}

pub(crate) struct Server {
    pub name: String,
    pub tools: McpTools,
    pub endpoint: McpEndpoint,
}

#[derive(Default)]
pub(crate) struct Inventory(BTreeMap<NodeName, (DeclaredMcp, Arc<[Server]>)>);

pub(crate) fn discovery(resolver: &dyn McpResolver) -> TargetMcpDiscovery {
    let harnesses = super::HarnessRegistry::core()
        .lanes()
        .into_iter()
        .filter_map(|lane| {
            resolver
                .capability(lane.harness_name())
                .map(|cap| (lane.harness, cap))
        })
        .collect();
    TargetMcpDiscovery {
        kind: MANAGED_MCP_KIND.to_owned(),
        harnesses,
    }
}

pub fn validate_capability(
    runtime: &RuntimePlan,
    catalog: Option<&TargetMcpDiscovery>,
) -> Result<(), String> {
    for (node, binding) in runtime.nodes() {
        if binding.mcp().is_empty() {
            continue;
        }
        let lane = runtime.effective_lane(binding).ok_or("invalid MCP lane")?;
        let support = catalog
            .filter(|c| c.kind == MANAGED_MCP_KIND)
            .and_then(|c| c.harnesses.get(&lane.harness));
        for (key, tools) in binding.mcp().as_map() {
            if !support.is_some_and(|s| s.tool_filtering || tools.names().is_none()) {
                return Err(format!(
                    "node {node}: target does not support the requested MCP selection for {} on {}",
                    key.as_str(),
                    lane.harness_name()
                ));
            }
        }
    }
    Ok(())
}

/// Check a hosted task's discovered tools before provisioning, including wildcard
/// expansion and the selected harnesses' native naming constraints. The host must
/// authorize these endpoints and check target support with [`validate_capability`].
pub fn validate_inventory(
    runtime: &RuntimePlan,
    bindings: &BTreeMap<ConnectionKey, McpEndpoint>,
) -> Result<(), String> {
    Inventory::from_bindings(runtime, runtime.mcp_requirements(), bindings).map(|_| ())
}

impl Inventory {
    pub(crate) fn resolve(
        run: &RunId,
        runtime: &RuntimePlan,
        resolver: Option<&dyn McpResolver>,
    ) -> Result<Self, String> {
        let required = runtime.mcp_requirements();
        if required.is_empty() {
            return Ok(Self::default());
        }
        validate_capability(runtime, resolver.map(discovery).as_ref())?;
        let bindings = resolver
            .and_then(|r| r.resolve(run, &required))
            .ok_or_else(|| {
                let affected = required
                    .iter()
                    .flat_map(|(node, servers)| {
                        servers.as_map().keys().map(move |key| format!("{node}/{}", key.as_str()))
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("MCP bindings unavailable for {affected}. Check the connection and reconnect before launching.")
            })?;
        Self::from_bindings(runtime, required, &bindings)
    }

    fn from_bindings(
        runtime: &RuntimePlan,
        required: McpRequirements,
        bindings: &BTreeMap<ConnectionKey, McpEndpoint>,
    ) -> Result<Self, String> {
        let mut used = BTreeSet::new();
        let mut nodes = BTreeMap::new();
        for (node, selection) in required {
            let binding = runtime.nodes().get(&node).ok_or("missing MCP node")?;
            let lane = runtime.effective_lane(binding).ok_or("missing MCP lane")?;
            let mut native_names = BTreeSet::new();
            let mut servers = Vec::new();
            for (key, tools) in selection.as_map() {
                let endpoint = bindings.get(key).ok_or_else(|| {
                    format!("node {node}: missing MCP binding for {}", key.as_str())
                })?;
                let names = tools.names().unwrap_or(&endpoint.available);
                for name in names {
                    if !endpoint.available.contains(name) {
                        return Err(format!(
                            "node {node}: tool {name} is unavailable on MCP server {}",
                            key.as_str()
                        ));
                    }
                    if !unique_tool(&mut native_names, lane.harness_name(), &alias(key), name) {
                        return Err(format!(
                            "node {node}: {} cannot represent tool {name} unambiguously on MCP server {}",
                            lane.harness_name(),
                            key.as_str()
                        ));
                    }
                }
                used.insert(key.clone());
                servers.push(Server {
                    name: alias(key),
                    tools: tools.clone(),
                    endpoint: endpoint.clone(),
                });
            }
            nodes.insert(node, (selection, Arc::from(servers)));
        }
        if used.len() != bindings.len() {
            return Err("unexpected MCP bindings for this task".into());
        }
        Ok(Self(nodes))
    }

    pub(crate) fn select(
        &self,
        node: &NodeName,
        selection: &DeclaredMcp,
    ) -> Result<Arc<[Server]>, NodeRunnerError> {
        match self.0.get(node) {
            Some((expected, servers)) if selection == expected => Ok(servers.clone()),
            None if selection.is_empty() => Ok(Arc::default()),
            _ => Err(NodeRunnerError::DriverDetail(format!(
                "node {node}: MCP requirements changed after admission"
            ))),
        }
    }
}

pub(crate) fn alias(key: &ConnectionKey) -> String {
    let s = key.as_str();
    if s.len() <= 32
        && !s.contains("__")
        && !s.starts_with("zs_mcp_")
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        return s.to_owned();
    }
    let digest = format!("{:x}", Sha256::digest(s.as_bytes()));
    format!("zs_mcp_{}", &digest[..24])
}

// Several native clients replace punctuation before sending identifiers to a model.
pub(crate) fn native_name(harness: &str, server: &str, tool: &str) -> String {
    match harness {
        "pi" => format!(
            "mcp__{}__{}",
            server.replace('-', "_"),
            tool.replace(['.', '-'], "_")
        ),
        "codex" => format!("mcp__{server}__{}", tool.replace(['.', '-'], "_")),
        "copilot" => format!("{server}-{}", tool.replace('.', "-")),
        "antigravity" => format!("mcp_{server}_{tool}"),
        _ => format!("mcp__{server}__{tool}"),
    }
}

fn unique_tool(names: &mut BTreeSet<String>, harness: &str, server: &str, tool: &str) -> bool {
    let native = native_name(harness, server, tool);
    // RPC v4 truncates qualified names to 64 bytes. Antigravity silently
    // omits dotted tools in its native filter.
    (harness != "copilot" || native.len() <= 64)
        && (harness != "antigravity" || !tool.contains('.'))
        && names.insert(native)
}

pub(super) fn validate_selection(
    binding: &NodeRuntimeBinding,
    harness: &str,
) -> Result<(), String> {
    let mut aliases = BTreeSet::new();
    let mut native_tools = BTreeSet::new();
    for (key, tools) in binding.mcp().as_map() {
        if !aliases.insert(alias(key)) {
            return Err("ambiguous MCP server names".into());
        }
        if let Some(names) = tools.names() {
            for name in names {
                // Copilot's length limit applies to the resolved server name.
                // Local profiles use the original key, hosted runs use the alias.
                // Both resolution paths check the actual length in unique_tool.
                if (harness == "antigravity" && name.contains('.'))
                    || !native_tools.insert(native_name(harness, &alias(key), name))
                {
                    return Err(format!(
                        "{harness} cannot represent MCP tool {name} unambiguously on {}",
                        key.as_str()
                    ));
                }
            }
        }
    }
    if let Some(config) = binding.harness_config() {
        let reserved = [
            "--agent",
            "--agents",
            "--mcp-config",
            "--strict-mcp-config",
            "--no-mcp",
            "--no-extensions",
            "--tools",
            "-t",
            "--exclude-tools",
            "--no-tools",
            "-nt",
            "-xt",
            "-nbt",
            "--no-builtin-tools",
            "--extension",
            "-e",
            "--disallowedTools",
            "--disallowed-tools",
            "--allowedTools",
            "--allowed-tools",
        ];
        if config.args().unwrap_or_default().iter().any(|a| {
            reserved.contains(&a.split('=').next().unwrap_or_default())
                || (harness == "antigravity"
                    && matches!(a.split('=').next(), Some("--server" | "-server")))
                || a.contains("mcp_servers")
                || a.contains("mcpServers")
                || a.contains("mcp_config")
        }) || config.options().is_some_and(|o| {
            o.keys().any(|k| {
                matches!(
                    k.as_str(),
                    "mcpServers"
                        | "availableTools"
                        | "excludedTools"
                        | "mcp_servers"
                        | "customAgents"
                )
            })
        }) {
            return Err("native configuration conflicts with managed MCP selection".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
