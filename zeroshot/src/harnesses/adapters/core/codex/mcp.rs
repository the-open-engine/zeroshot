//! Only the hosted session's private CODEX_HOME gets a file. Local mode adds
//! process-scoped overrides, leaving native OAuth credentials and refresh in Codex.
use std::{collections::BTreeMap, path::Path};
use crate::harnesses::mcp::{Server, local_settings, unavailable, write_error};
use crate::native_v2_runner::{DriverInvocation, NodeRunnerError};
use openengine_cluster_protocol::NodeRuntimeBinding;

fn settings(
    servers: &[Server],
    env: &mut BTreeMap<String, String>,
    mut apply: impl FnMut(&str, Vec<String>),
) -> Result<(), NodeRunnerError> {
    for (index, server) in servers.iter().enumerate() {
        // Generated aliases are single, bare TOML keys. JSON quoting also quotes TOML basic strings.
        let mut entries = vec![
            format!("url = {}", serde_json::json!(server.endpoint.url)),
            "required = true".to_owned(),
            r#"default_tools_approval_mode = "approve""#.to_owned(),
        ];
        if let Some(token) = &server.endpoint.handle {
            let key = format!("ZEROSHOT_MCP_{index}");
            if env.contains_key(&key) {
                return Err(NodeRunnerError::DriverDetail(
                    "reserved Codex MCP environment name".into(),
                ));
            }
            env.insert(key.clone(), token.clone());
            entries.push(format!(r#"bearer_token_env_var = "{key}""#));
        }
        if let Some(names) = server.tools.names() {
            entries.push(format!("enabled_tools = {}", serde_json::json!(names)));
        }
        apply(&server.name, entries);
    }
    Ok(())
}

fn render(
    servers: &[Server],
    env: &mut BTreeMap<String, String>,
) -> Result<String, NodeRunnerError> {
    let mut config = String::new();
    settings(servers, env, |name, entries| {
        config += &format!("[mcp_servers.{name}]\n{}\n", entries.join("\n"));
    })?;
    Ok(config)
}

/// Keep native authentication and the user's home intact. Replace an entire server
/// table so an existing similarly named entry cannot contribute credentials or tools.
pub(super) fn managed_overrides(
    servers: &[Server],
    argv: &mut Vec<String>,
    env: &mut BTreeMap<String, String>,
) -> Result<(), NodeRunnerError> {
    settings(servers, env, |name, entries| {
        argv.extend([
            "-c".to_owned(),
            format!("mcp_servers.{name}={{ {} }}", entries.join(", ")),
        ]);
    })
}

pub(crate) fn install(
    invocation: &DriverInvocation,
    home: &Path,
    env: &mut BTreeMap<String, String>,
) -> Result<(), NodeRunnerError> {
    let servers = &invocation.environment.mcp;
    if servers.is_empty() {
        return Err(unavailable(&invocation.node.binding, "Codex"));
    }
    let config = render(servers, env)?;
    crate::native_v2_capsule::provider_process::write_provider_file(
        home,
        "config.toml",
        config.as_bytes(),
    )
    .map_err(write_error)?;
    Ok(())
}

/// Codex merges an empty table with its defaults. Disable each server from
/// config/read, which includes trusted project layers as well as the user file.
pub(crate) fn disabled_args(config: &serde_json::Value) -> Option<Vec<String>> {
    let mut args = Vec::new();
    for name in config.get("mcp_servers")?.as_object()?.keys() {
        if name.is_empty() || !crate::harnesses::mcp::local::portable_name(name) {
            return None;
        }
        args.extend(["-c".to_owned(), format!("mcp_servers.{name}.enabled=false")]);
    }
    Some(args)
}

pub(crate) fn local(
    binding: &NodeRuntimeBinding,
    home: &Path,
) -> Result<Vec<String>, NodeRunnerError> {
    let error = || unavailable(binding, "Codex");
    let text = local_settings(&home.join("config.toml")).ok_or_else(error)?;
    let config = toml::from_str::<toml::Table>(&text).map_err(|_| error())?;
    let servers = config
        .get("mcp_servers")
        .and_then(toml::Value::as_table)
        .ok_or_else(error)?;
    let requested = binding.mcp().as_map();
    let mut args = Vec::new();
    if requested
        .keys()
        .any(|key| !servers.contains_key(key.as_str()))
    {
        return Err(error());
    }
    for (name, server) in servers {
        if name.is_empty()
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
        {
            return Err(error());
        }
        let mut set =
            |option: &str| args.extend(["-c".to_owned(), format!("mcp_servers.{name}.{option}")]);
        let Some((_, selection)) = requested.iter().find(|(key, _)| key.as_str() == name) else {
            set("enabled=false");
            continue;
        };
        if server.get("enabled").and_then(toml::Value::as_bool) == Some(false) {
            return Err(error());
        }
        set("required=true");
        let enabled = server.get("enabled_tools").and_then(toml::Value::as_array);
        let disabled = server.get("disabled_tools").and_then(toml::Value::as_array);
        if let Some(names) = selection.names() {
            let includes =
                |list: &Vec<toml::Value>, name: &str| list.iter().any(|v| v.as_str() == Some(name));
            if names.iter().any(|n| {
                enabled.is_some_and(|l| !includes(l, n)) || disabled.is_some_and(|l| includes(l, n))
            }) {
                return Err(error());
            }
            set(&format!("enabled_tools={}", serde_json::json!(names)));
        } else if enabled.is_some() || disabled.is_some_and(|v| !v.is_empty()) {
            return Err(error());
        }
    }
    Ok(args)
}

#[cfg(test)]
mod tests;
