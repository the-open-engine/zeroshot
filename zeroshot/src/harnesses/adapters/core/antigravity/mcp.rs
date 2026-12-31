use std::path::Path;
use crate::harnesses::mcp::{Server, document, local, unavailable, write_error};
use crate::native_v2_capsule::provider_process::write_provider_file_below;
use crate::native_v2_runner::{DriverInvocation, NodeRunnerError};

fn render(servers: &[Server]) -> serde_json::Value {
    document(servers, |server| {
        let mut value = server.http();
        value["serverUrl"] = value["url"].take();
        if let Some(fields) = value.as_object_mut() {
            fields.remove("url");
            fields.remove("type");
        }
        if let Some(names) = server.tools.names() {
            value["enabledTools"] = serde_json::json!(names);
        }
        value
    })
}

pub(crate) fn install(invocation: &DriverInvocation, home: &Path) -> Result<(), NodeRunnerError> {
    let servers = &invocation.environment.mcp;
    if servers.is_empty() {
        return Err(unavailable(&invocation.node.binding, "Antigravity"));
    }
    write_provider_file_below(
        home,
        &[".gemini", "config"],
        "mcp_config.json",
        render(servers).to_string().as_bytes(),
    )
    .map_err(write_error)?;
    Ok(())
}

/// Antigravity reads MCP from HOME even with --settings. Keep configuration
/// private and let the native client use its existing account and refresh locks.
pub(crate) fn local_profile(
    invocation: &DriverInvocation,
    home: &Path,
    user: &Path,
) -> Result<Vec<String>, NodeRunnerError> {
    let binding = &invocation.node.binding;
    let error = || unavailable(binding, "Antigravity");
    let gemini = user.join(".gemini");
    let state = gemini.join("antigravity-cli");
    if !invocation.environment.mcp.is_empty() {
        install(invocation, home)?;
        link_account(home, &gemini)?;
        return Ok(Vec::new());
    }
    let current = gemini.join("config/mcp_config.json");
    let source = if current.try_exists().map_err(|_| error())? {
        current
    } else {
        state.join("mcp_config.json")
    };
    let config = if invocation.auxiliary {
        serde_json::json!({"mcpServers":{}})
    } else {
        local::read(&source, true).ok_or_else(error)?
    };
    let selected = local::select(binding, "antigravity", &config, |name, entry, tools| {
        if !local::portable_name(name)
            || (entry.get("url").is_some() && entry.get("serverUrl").is_some())
            || !local::has_transport(
                entry,
                if entry.get("url").is_some() {
                    "url"
                } else {
                    "serverUrl"
                },
            )
            || !local::permitted(entry, "enabledTools", tools)
        {
            return false;
        }
        if entry["command"].is_string() {
            // A local stdio child still needs its own original login directory.
            if entry.get("env").is_none() {
                entry["env"] = serde_json::json!({});
            }
            let Some(env) = entry["env"].as_object_mut() else {
                return false;
            };
            env.entry("HOME").or_insert_with(|| serde_json::json!(user));
            if cfg!(windows) {
                env.entry("USERPROFILE")
                    .or_insert_with(|| serde_json::json!(user));
            }
        }
        if let Some(names) = tools.names() {
            entry["enabledTools"] = serde_json::json!(names);
        }
        true
    })?;
    let redactions = local::redactions(&selected);
    let private = serde_json::json!({"mcpServers":selected});
    let directories = &[".gemini", "config"];
    write_provider_file_below(
        home,
        directories,
        "mcp_config.json",
        private.to_string().as_bytes(),
    )
    .map_err(write_error)?;
    link_account(home, &gemini)?;
    Ok(redactions)
}

fn link_account(home: &Path, gemini: &Path) -> Result<(), NodeRunnerError> {
    let directories = &[".gemini", "config"];
    // Without this marker agy can move the *user's* legacy file onto
    // the filtered one on startup, then replace the original with a link.
    write_provider_file_below(home, directories, ".migrated", b"").map_err(write_error)?;
    local::link_existing(
        &gemini.join("antigravity-cli"),
        &home.join(".gemini/antigravity-cli"),
    )?;
    for name in ["hooks.json", "rules", "skills", "workflows"] {
        local::link_existing(
            &gemini.join("config").join(name),
            &home.join(".gemini/config").join(name),
        )?;
    }
    Ok(())
}
