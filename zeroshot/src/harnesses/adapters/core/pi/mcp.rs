use std::path::Path;
use serde_json::{Value, json};
use openengine_cluster_protocol::McpTools;
use crate::harnesses::mcp::local;
use crate::harnesses::mcp::{Server, document, native_name, unavailable, write_error};
use crate::native_v2_runner::{DriverInvocation, NodeRunnerError};

fn render(servers: &[Server]) -> (serde_json::Value, String) {
    let mut tools = "read,bash,edit,write".to_owned();
    let config = document(servers, |s| {
        let mut config = s.http();
        if let Some(names) = s.tools.names() {
            config["exposure"] = "hidden".into();
            for name in names {
                config["toolExposure"][name] = "direct".into();
            }
        } else {
            config["exposure"] = "direct".into();
        }
        config
    });
    for server in servers {
        if let Some(names) = server.tools.names() {
            for name in names {
                tools.push(',');
                tools += &native_name("pi", &server.name, name);
            }
        } else {
            tools += &format!(",mcp__{}__*", server.name)
        }
    }
    (config, tools)
}

pub(crate) fn install(
    invocation: &DriverInvocation,
    dir: &Path,
    argv: &mut Vec<String>,
    contained: bool,
) -> Result<(), NodeRunnerError> {
    if invocation.auxiliary {
        argv.push("--no-mcp".to_owned());
        return Ok(());
    }
    let servers = &invocation.environment.mcp;
    let error = || unavailable(&invocation.node.binding, "Pi");
    if !contained || servers.is_empty() {
        return Err(error());
    }
    let (config, tools) = render(servers);
    let index = argv.iter().position(|s| s == "--tools").ok_or_else(error)?;
    argv[index + 1] = tools;
    argv.extend(["--extension".into(), "builtin:mcp".into()]);
    crate::native_v2_capsule::provider_process::write_provider_file(
        dir,
        "mcp.json",
        config.to_string().as_bytes(),
    )
    .map_err(write_error)?;
    Ok(())
}

/// Pi treats '*' as the only wildcard in toolExposure. An exact override
/// wins over patterns. Refuse any ambiguous native hidden policy.
fn hidden(overrides: &Value, default_hidden: bool, name: &str) -> bool {
    if let Some(value) = overrides.get(name) {
        return value == "hidden";
    }
    let mut matched = false;
    for (pattern, exposure) in overrides.as_object().into_iter().flatten() {
        if !pattern.contains('*') || !matches_pattern(pattern, name) {
            continue;
        }
        if exposure == "hidden" {
            return true;
        }
        matched = true;
    }
    !matched && default_hidden
}

fn matches_pattern(pattern: &str, name: &str) -> bool {
    let mut segments = pattern.split('*');
    let Some(mut remaining) = name.strip_prefix(segments.next().unwrap_or_default()) else {
        return false;
    };
    let Some(middle) = remaining.strip_suffix(segments.next_back().unwrap_or_default()) else {
        return false;
    };
    remaining = middle;
    for segment in segments {
        let Some((_, rest)) = remaining.split_once(segment) else {
            return false;
        };
        remaining = rest;
    }
    true
}

fn narrow(entry: &mut Value, tools: &McpTools) -> bool {
    let default_hidden = entry["exposure"] == "hidden";
    let overrides = &entry["toolExposure"];
    let valid = |v: &Value| {
        matches!(
            v.as_str(),
            Some("direct" | "codemode" | "codemode-deferred" | "deferred" | "hidden")
        )
    };
    if entry.get("exposure").is_some_and(|v| !valid(v))
        || entry
            .get("toolExposure")
            .is_some_and(|v| !v.as_object().is_some_and(|o| o.values().all(valid)))
    {
        return false;
    }
    if let Some(names) = tools.names() {
        if names
            .iter()
            .any(|name| hidden(overrides, default_hidden, name))
        {
            return false;
        }
        entry["exposure"] = "hidden".into();
        entry["toolExposure"] = Value::Object(
            names
                .iter()
                .map(|name| (name.clone(), json!("direct")))
                .collect(),
        );
    } else {
        if default_hidden
            || overrides
                .as_object()
                .is_some_and(|o| o.values().any(|v| v == "hidden"))
        {
            return false;
        }
        entry["exposure"] = "direct".into();
        entry["toolExposure"] = json!({});
    }
    true
}

fn allows_mcp(dir: &Path) -> bool {
    let path = dir.join("settings.json");
    match path.try_exists() {
        Ok(false) => true,
        Ok(true) => local::read(&path, false).is_some_and(|settings| {
            settings.is_object()
                && settings.get("extensions").is_none_or(|entries| {
                    entries
                        .as_array()
                        .is_some_and(|items| items.iter().all(|v| v != "-builtin:mcp"))
                })
        }),
        Err(_) => false,
    }
}

/// Never substitute a user account when the project changes or disables
/// the same server. Unrelated project registrations remain out of scope.
pub(crate) fn check_project(
    invocation: &DriverInvocation,
    workspace: &Path,
) -> Result<(), NodeRunnerError> {
    let project = workspace.join(".pi");
    let file = project.join("mcp.json");
    let conflict = || {
        NodeRunnerError::DriverDetail(
        "Pi project settings conflict with the selected user MCP servers. Check .pi/mcp.json and .pi/settings.json or omit mcp.".into()
    )
    };
    if !allows_mcp(&project) {
        return Err(conflict());
    }
    if file.try_exists().map_err(|_| conflict())? {
        let config = local::read(&file, false)
            .filter(Value::is_object)
            .ok_or_else(conflict)?;
        if let Some(servers) = config.get("mcpServers") {
            let mcp = invocation.node.binding.mcp();
            if servers
                .as_object()
                .ok_or_else(conflict)?
                .keys()
                .any(|name| {
                    mcp.as_map()
                        .keys()
                        .any(|key| key.as_str().replace('-', "_") == name.replace('-', "_"))
                })
            {
                return Err(conflict());
            }
        }
    }
    Ok(())
}

fn local_selection(
    binding: &openengine_cluster_protocol::NodeRuntimeBinding,
    user: &Path,
    native_model: bool,
) -> Result<serde_json::Map<String, Value>, NodeRunnerError> {
    let error = || unavailable(binding, "Pi");
    let config = local::read(&user.join("mcp.json"), false).ok_or_else(error)?;
    if !allows_mcp(user) {
        return Err(error());
    }
    let mut native_names = std::collections::BTreeSet::new();
    local::select(binding, "pi", &config, |name, entry, tools| {
        local::portable_name(name)
            && native_names.insert(name.replace('-', "_"))
            && local::has_transport(entry, "url")
            && entry.get("type").is_none_or(|kind| match kind.as_str() {
                Some("http" | "streamable-http") => entry["url"].is_string(),
                Some("stdio") => entry["command"].is_string(),
                _ => false,
            })
            && (native_model || entry.get("auth").is_none())
            && narrow(entry, tools)
    })
}

pub(crate) fn local_profile(
    invocation: &DriverInvocation,
    user: &Path,
    dir: &Path,
    native_model: bool,
) -> Result<Vec<String>, NodeRunnerError> {
    let binding = &invocation.node.binding;
    let error = || unavailable(binding, "Pi");
    let managed = &invocation.environment.mcp;
    let selected = if managed.is_empty() {
        local_selection(binding, user, native_model)?
    } else {
        render(managed).0["mcpServers"]
            .as_object()
            .ok_or_else(error)?
            .clone()
    };
    let redactions = local::redactions(&selected);
    use crate::native_v2_capsule::provider_process::write_provider_file;
    write_provider_file(
        dir,
        "selected-mcp.json",
        json!({"mcpServers":selected}).to_string().as_bytes(),
    )
    .map_err(write_error)?;
    write_provider_file(dir, "selected-mcp.ts", EXTENSION.as_bytes()).map_err(write_error)?;
    if !native_model && managed.is_empty() {
        // A declared model credential keeps its private agent directory. Only
        // Pi's MCP-specific login file is shared, never its model auth.json.
        local::link_existing(&user.join("mcp-auth.json"), &dir.join("mcp-auth.json"))?;
    }
    Ok(redactions)
}

pub(crate) fn arguments(dir: &Path) -> Result<Vec<String>, NodeRunnerError> {
    let path = dir.join("selected-mcp.ts");
    Ok(vec![
        "--no-mcp".into(),
        "--extension".into(),
        path.to_str()
            .ok_or_else(|| {
                NodeRunnerError::DriverDetail("Pi MCP extension needs a UTF-8 session path".into())
            })?
            .to_owned(),
    ])
}

// Disable automatic MCP loading, then use Pi's own extension with just this
// node's registrations. Native validation, transport, OAuth and refresh locks
// stay in Pi. No fallback to the full catalog if the extension fails to load.
const EXTENSION: &str = r#"import { createMcpExtension } from '@earendil-works/pi-coding-agent';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

export default function (pi) {
  const source = fileURLToPath(import.meta.url);
  const path = new URL('./selected-mcp.json', import.meta.url);
  const selected = JSON.parse(readFileSync(path, 'utf8')).mcpServers;
  for (const [name, config] of Object.entries(selected)) {
    pi.registerMcpServer(name, config);
  }
  const scoped = Object.create(pi);
  scoped.getMcpServers = () => pi.getMcpServers().filter(
    server => server.extensionPath === source && Object.hasOwn(selected, server.name)
  );
  return createMcpExtension({ loadConfig: () => ({ servers: [], errors: [] }) })(scoped);
}
"#;
