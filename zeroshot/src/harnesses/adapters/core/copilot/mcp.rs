use serde_json::{Value, json};
use std::path::Path;
use crate::harnesses::mcp::{Server, document, local, unavailable};
use crate::native_v2_runner::{DriverInvocation, NodeRunnerError};

pub(crate) fn render(servers: &[Server]) -> Value {
    document(servers, |server| {
        let mut value = server.http();
        value["tools"] = server
            .tools
            .names()
            .map_or_else(|| json!(["*"]), |names| json!(names));
        value
    })["mcpServers"]
        .take()
}

pub(crate) fn session(
    invocation: &DriverInvocation,
    user: Option<&Path>,
) -> Result<Value, NodeRunnerError> {
    let binding = &invocation.node.binding;
    let error = || unavailable(binding, "Copilot");
    let managed = &invocation.environment.mcp;
    if binding.mcp().is_empty() || !managed.is_empty() {
        let selected = if managed.is_empty() {
            Value::Null
        } else {
            render(managed)
        };
        if let Some(home) = user.filter(|_| invocation.auxiliary || !managed.is_empty()) {
            let path = home.join("mcp-config.json");
            if path.try_exists().map_err(|_| error())? {
                let config = local::read(&path, true).ok_or_else(error)?;
                return mask_omitted(
                    binding,
                    &config,
                    selected.as_object().cloned().unwrap_or_default(),
                );
            }
        }
        return Ok(selected);
    }
    let home = user.ok_or_else(error)?;
    let config = local::read(&home.join("mcp-config.json"), true).ok_or_else(error)?;
    let path = home.join("settings.json");
    let settings = if path.try_exists().map_err(|_| error())? {
        local::read(&path, true)
            .filter(Value::is_object)
            .ok_or_else(error)?
    } else {
        Value::Null
    };
    let disabled = settings.get("disabledMcpServers");
    let selected = local::select(binding, "copilot", &config, |name, entry, tools| {
        if !local::portable_name(name)
            || disabled.is_some_and(|list| {
                !list.as_array().is_some_and(|items| {
                    items
                        .iter()
                        .all(|v| v.as_str().is_some_and(|s| !s.eq_ignore_ascii_case(name)))
                })
            })
            || !local::permitted(entry, "tools", tools)
            || !local::has_transport(entry, "url")
            || entry.get("type").is_some_and(|kind| match kind.as_str() {
                Some("http" | "sse" | "streamable-http") => !entry["url"].is_string(),
                Some("local" | "stdio") => !entry["command"].is_string(),
                _ => true,
            })
        {
            return false;
        }
        entry["tools"] = tools
            .names()
            .map_or_else(|| json!(["*"]), |names| json!(names));
        true
    })?;
    mask_omitted(binding, &config, selected)
}

fn mask_omitted(
    binding: &openengine_cluster_protocol::NodeRuntimeBinding,
    config: &Value,
    mut selected: serde_json::Map<String, Value>,
) -> Result<Value, NodeRunnerError> {
    let error = || unavailable(binding, "Copilot");
    // Copilot merges user-level entries even with enableConfigDiscovery=false.
    // Mask each omitted name with a valid disabled entry, without its credentials.
    for key in config["mcpServers"].as_object().ok_or_else(error)?.keys() {
        if !selected.contains_key(key) {
            selected.insert(
                key.clone(),
                json!({
                    "type":"http", "url":"https://disabled.invalid", "disabled":true, "tools":[]
                }),
            );
        }
    }
    Ok(Value::Object(selected))
}

/// RPC v4 reports a qualified dispatch name and the unqualified prompt name.
/// Require both identities to agree. Titles and argument text are untrusted.
pub(crate) fn approve(servers: &Value, data: &Value) -> bool {
    let request = &data["permissionRequest"];
    let prompt = &data["promptRequest"];
    let (Some(server), Some(name)) = (prompt["serverName"].as_str(), prompt["toolName"].as_str())
    else {
        return false;
    };
    !name.is_empty()
        && data["approvalPolicy"]["hostAutoApprovalAllowed"] == true
        && [request, prompt].iter().all(|r| {
            r["kind"] == "mcp"
                && r["managedApprovalRequired"] != true
                && r["requestSandboxBypass"] != true
        })
        && request["serverName"] == server
        && request["toolName"] == crate::harnesses::mcp::native_name("copilot", server, name)
        && request["toolCallId"].is_string()
        && request["toolCallId"] == prompt["toolCallId"]
        && servers[server]["disabled"] != true
        && servers[server]["tools"].as_array().is_some_and(|tools| {
            tools.iter().filter_map(Value::as_str).any(|tool| {
                tool == "*"
                    || crate::harnesses::mcp::native_name("copilot", server, tool)
                        == request["toolName"]
            })
        })
}
