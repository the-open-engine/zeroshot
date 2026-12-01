use openengine_cluster_protocol::HarnessConfiguration;
use serde_json::{Map, Value};

use crate::harnesses::native_config::{self, ArgumentValues, ShortOptionStyle};

pub(super) const SETTINGS: &str = "--settings";
pub(super) const MODEL_PROVIDER: &str = "modelProvider";

/// Transport, response contract, model, agent definition, and workspace and conversation
/// identity stay with the runtime. An added directory can become the working directory of
/// Antigravity's commands and contributes its own hooks.
const RESERVED: &[&str] = &[
    "--print",
    "--p",
    "--prompt",
    "--prompt-interactive",
    "--i",
    "--print-timeout",
    "--input-format",
    "--output-format",
    "--json-schema",
    "--model",
    "--effort",
    "--agent",
    "--add-dir",
    "--conversation",
    "--resume",
    "--r",
    "--continue",
    "--c",
    "--project",
    "--new-project",
    "--remote-agent",
    "--remote-control",
    "--help",
    "--h",
    "--version",
];

/// The caller-owned options whose value is the next argument.
fn takes_value(option: &str) -> bool {
    matches!(option, "--log-file" | "--mode" | SETTINGS)
}

/// Antigravity reads `-name` and `--name` alike. One spelling lets every check, and the
/// runtime's own settings, find a caller's option. An option's separate value stays as written.
pub(super) fn long_options(args: Vec<String>) -> Vec<String> {
    let mut value = false;
    args.into_iter()
        .map(|arg| {
            if std::mem::take(&mut value) {
                return arg;
            }
            let option = match arg.strip_prefix('-') {
                Some(name) if !name.starts_with('-') && !name.is_empty() => format!("--{name}"),
                _ => arg,
            };
            value = takes_value(&option);
            option
        })
        .collect()
}

/// A caller's inline `--settings` object and its position among the arguments.
pub(super) type SessionSettings = (usize, Map<String, Value>);

/// The caller's session settings, if any. Only an inline object can be joined with the
/// runtime's own setting, and which API a turn uses is not the caller's.
pub(super) fn session_settings(args: &[String]) -> Result<Option<SessionSettings>, String> {
    let mut found = None;
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        let (option, joined) = match arg.split_once('=') {
            Some((option, value)) => (option, Some(value)),
            None => (arg.as_str(), None),
        };
        let next = at
            + if joined.is_none() && takes_value(option) {
                2
            } else {
                1
            };
        if option == SETTINGS {
            let inline = joined.or_else(|| args.get(at + 1).map(String::as_str));
            let Some(Ok(Value::Object(settings))) = inline.map(serde_json::from_str) else {
                return Err(format!("{SETTINGS} must be one inline JSON object"));
            };
            if found.is_some() {
                return Err(format!("{SETTINGS} may be given once"));
            }
            if settings.contains_key(MODEL_PROVIDER) {
                return Err(format!("{SETTINGS} {MODEL_PROVIDER} is owned by Zeroshot"));
            }
            found = Some((at, settings));
        }
        at = next;
    }
    Ok(found)
}

pub(crate) fn validate(config: &HarnessConfiguration) -> Result<(), String> {
    let args = long_options(native_config::args(config)?);
    native_config::reserved_args(&args, RESERVED, ShortOptionStyle::Exact)?;
    native_config::option_args(&args, ShortOptionStyle::Exact, |option| {
        takes_value(option).then_some(ArgumentValues::One)
    })?;
    session_settings(&args)
        .map(drop)
        .map_err(|detail| format!("harnessConfig.args: {detail}"))
}

#[cfg(test)]
#[path = "tests/native_config.rs"]
mod tests;
