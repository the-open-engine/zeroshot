//! Only the local adapter can read native server definitions. They never enter
//! the persisted plan, hosted binding inventory, or an agent's command line.
use std::{fs, io, path::Path};
use openengine_cluster_protocol::{McpTools, NodeRuntimeBinding};
use serde_json::{Map, Value};
use crate::native_v2_runner::NodeRunnerError;
use super::{local_settings, unavailable, write_error};

pub(crate) fn read(path: &Path, jsonc: bool) -> Option<Value> {
    let text = local_settings(path)?;
    if !jsonc {
        return serde_json::from_str(&text).ok();
    }
    let options = jsonc_parser::ParseOptions {
        allow_comments: true,
        allow_trailing_commas: true,
        allow_loose_object_property_names: false,
        allow_missing_commas: false,
        allow_single_quoted_strings: false,
        allow_hexadecimal_numbers: false,
        allow_unary_plus_numbers: false,
        allow_bare_decimal_point_numbers: false,
        allow_non_finite_numbers: false,
        allow_extended_string_escapes: false,
    };
    jsonc_parser::parse_to_serde_value(&text, &options).ok()
}

pub(crate) fn portable_name(name: &str) -> bool {
    name.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

pub(crate) fn has_transport(entry: &Value, url: &str) -> bool {
    let defined = |key: &str| entry[key].as_str().is_some_and(|s| !s.trim().is_empty());
    match (entry.get("command"), entry.get(url)) {
        (Some(_), None) => defined("command"),
        (None, Some(_)) => defined(url),
        _ => false,
    }
}

pub(crate) fn select(
    binding: &NodeRuntimeBinding,
    harness: &str,
    source: &Value,
    mut narrow: impl FnMut(&str, &mut Value, &McpTools) -> bool,
) -> Result<Map<String, Value>, NodeRunnerError> {
    let mut selected = Map::new();
    let mut names = std::collections::BTreeSet::new();
    for (key, tools) in binding.mcp().as_map() {
        let name = key.as_str();
        let mut entry = source["mcpServers"][name].clone();
        if tools.names().is_some_and(|tools| {
            tools
                .iter()
                .any(|t| !super::unique_tool(&mut names, harness, name, t))
        }) {
            return Err(NodeRunnerError::DriverDetail(format!(
                "{harness}: ambiguous or unsupported MCP tool name on {name}"
            )));
        }
        if !entry.is_object()
            || entry.get("disabled").is_some_and(|v| v != false)
            || entry.get("enabled").is_some_and(|v| v != true)
            || !narrow(name, &mut entry, tools)
        {
            return Err(unavailable(binding, harness));
        }
        selected.insert(name.to_owned(), entry);
    }
    Ok(selected)
}

/// The user's native restrictions upper-bound the profile. Never replace
/// a finite native allowlist with a wildcard.
pub(crate) fn permitted(entry: &Value, field: &str, tools: &McpTools) -> bool {
    let allow = entry.get(field);
    let deny = entry.get("disabledTools");
    let contains = |list: &Value, name: &str| {
        list.as_array()
            .is_some_and(|items| items.iter().any(|item| item == name))
    };
    if deny.is_some_and(|v| !v.is_array() || (field == "tools" && contains(v, "*"))) {
        return false;
    }
    // Copilot uses ["*"] for all and [] for none. Antigravity uses []
    // for all and treats "*" in a nonempty list as a literal tool name.
    let all = allow.is_none_or(|v| match field {
        "enabledTools" => v.as_array().is_some_and(Vec::is_empty),
        _ => contains(v, "*"),
    });
    match tools.names() {
        None => all && deny.is_none_or(|v| v.as_array().is_some_and(Vec::is_empty)),
        Some(names) => names.iter().all(|name| {
            (all || allow.is_some_and(|v| contains(v, name)))
                && !deny.is_some_and(|v| contains(v, name))
        }),
    }
}

/// Keep native refresh and storage with the CLI. Only link an existing user
/// path into a private directory. A reused destination must be the same link.
pub(crate) fn link_existing(source: &Path, target: &Path) -> Result<(), NodeRunnerError> {
    if !source.try_exists().map_err(write_error)? {
        return Ok(());
    }
    let source = source.canonicalize().map_err(write_error)?;
    match fs::symlink_metadata(target) {
        Ok(_) if fs::read_link(target).ok().as_ref() == Some(&source) => return Ok(()),
        Ok(_) => return Err(write_error(io::ErrorKind::AlreadyExists.into())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(write_error(e)),
    }
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&source, target);
    #[cfg(windows)]
    let linked = if source.is_dir() {
        std::os::windows::fs::symlink_dir(&source, target)
    } else {
        std::os::windows::fs::symlink_file(&source, target)
    };
    linked.map_err(|_| NodeRunnerError::DriverDetail(
        "cannot link the native MCP profile into this session. Check symbolic link permissions.".into()
    ))
}

pub(crate) fn redactions(servers: &Map<String, Value>) -> Vec<String> {
    fn collect(value: &Value, values: &mut Vec<String>) {
        match value {
            Value::String(s) if !s.is_empty() => {
                values.push(s.clone());
                if let Some((_, token)) = s.split_once(' ') {
                    if !token.is_empty() {
                        values.push(token.to_owned());
                    }
                }
            }
            Value::Object(map) => map.values().for_each(|v| collect(v, values)),
            Value::Array(items) => items.iter().for_each(|v| collect(v, values)),
            _ => {}
        }
    }
    let mut values = Vec::new();
    for server in servers.values() {
        if let Some(args) = server["args"].as_array() {
            for arg in args.iter().filter_map(Value::as_str) {
                // Positional tokens may start with '-' or contain base64 padding.
                // Keep the whole argument as well as values passed as --flag=value.
                if !arg.is_empty() {
                    values.push(arg.to_owned());
                    let value = arg
                        .strip_prefix('-')
                        .and_then(|s| s.split_once('='))
                        .map_or(arg, |(_, value)| value);
                    if !value.is_empty() && value != arg {
                        values.push(value.to_owned());
                    }
                    if let Some((_, token)) = value.rsplit_once(' ')
                        && !token.is_empty()
                    {
                        values.push(token.to_owned());
                    }
                }
            }
        }
        for key in ["url", "serverUrl", "headers", "env", "oauth", "auth"] {
            collect(&server[key], &mut values);
        }
    }
    values.sort_by_key(|v| std::cmp::Reverse(v.len()));
    values.dedup();
    values
}
