//! Ephemeral tool bindings authenticated by the same attempt grant as the CONNECT bridge.
use std::collections::BTreeMap;

use openengine_cluster_protocol::{
    ConnectionKey, McpCapability, McpRequirements, RunId, RuntimePlan, UpstreamProxy,
};
use serde::Deserialize;

use crate::harnesses::mcp::{self, McpEndpoint, McpResolver};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Document {
    task_id: RunId,
    requirements: McpRequirements,
    servers: BTreeMap<ConnectionKey, Server>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Server {
    url: String,
    handle: String,
    tools: Vec<String>,
}

pub(crate) struct Bindings {
    task: RunId,
    requirements: McpRequirements,
    endpoints: BTreeMap<ConnectionKey, McpEndpoint>,
}

impl Bindings {
    pub(super) fn for_attempt(mut self, run: &RunId) -> Self {
        self.task = run.clone();
        self
    }

    fn resolve(
        &self,
        run: &RunId,
        required: &McpRequirements,
    ) -> Option<BTreeMap<ConnectionKey, McpEndpoint>> {
        (&self.task == run && required == &self.requirements).then(|| self.endpoints.clone())
    }
}

pub(crate) struct Registered;

impl McpResolver for Registered {
    fn capability(&self, harness: &str) -> Option<McpCapability> {
        matches!(
            harness,
            "codex" | "claude" | "copilot" | "pi" | "antigravity"
        )
        .then_some(McpCapability {
            tool_filtering: true,
        })
    }

    fn resolve(
        &self,
        run: &RunId,
        required: &McpRequirements,
    ) -> Option<BTreeMap<ConnectionKey, McpEndpoint>> {
        let guard = super::ACTIVE.lock().ok()?;
        let active = guard.as_ref().filter(|attempt| &attempt.run == run)?;
        active.mcp.as_ref()?.resolve(run, required)
    }
}

fn authorized(server: &Server, hosts: &[String]) -> bool {
    let Ok(url) = url::Url::parse(&server.url) else {
        return false;
    };
    url.port_or_known_default() == Some(443)
        && url
            .host_str()
            .is_some_and(|host| hosts.iter().any(|h| h.eq_ignore_ascii_case(host)))
        && server
            .handle
            .strip_prefix("zs_credential_")
            .is_some_and(|opaque| {
                opaque.len() == 43
                    && opaque
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            })
}

pub(crate) fn bind(
    run: &RunId,
    runtime: &RuntimePlan,
    scope: Option<&mut UpstreamProxy>,
) -> Result<Option<Bindings>, String> {
    let required = runtime.mcp_requirements();
    let Some(scope) = scope.filter(|s| s.mcp.is_some()) else {
        return required
            .is_empty()
            .then_some(None)
            .ok_or_else(|| "missing attempt MCP bindings".into());
    };
    let invalid = "invalid attempt MCP bindings";
    let document: Document =
        serde_json::from_value(scope.mcp.take().ok_or(invalid)?).map_err(|_| invalid)?;
    if required.is_empty() || &document.task_id != run || document.requirements != required {
        return Err(invalid.into());
    }
    mcp::validate_capability(runtime, Some(&mcp::discovery(&Registered)))?;
    let mut endpoints = BTreeMap::new();
    for (key, server) in document.servers {
        if !authorized(&server, &scope.hosts) {
            return Err(invalid.into());
        }
        let endpoint = McpEndpoint::new(server.url, Some(server.handle), server.tools)?;
        endpoints.insert(key, endpoint);
    }
    mcp::validate_inventory(runtime, &endpoints)?;
    Ok(Some(Bindings {
        task: document.task_id,
        requirements: required,
        endpoints,
    }))
}

#[cfg(test)]
mod tests;
