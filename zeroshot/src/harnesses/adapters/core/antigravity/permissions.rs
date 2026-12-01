//! Whether a local turn may run with every tool permission granted.
//!
//! Antigravity has no command that prints its effective settings, and `--settings` and
//! `--dangerously-skip-permissions` both outrank what the user saved. So the adapter reads the
//! user's settings file itself and grants everything only where it sets nothing the grant
//! would override: a tool permission, an agent mode or an ask rule. Deny rules and the terminal
//! sandbox keep applying under the grant.

use std::io::Read;
use std::path::Path;

use serde_json::{Map, Value};

use super::{AntigravityAdapter, AntigravityTurn};
use crate::harnesses::native_config::has_overrides;
use crate::native_v2_capsule::provider_process::{
    ProviderExecutionFiles, report_unavailable_inspection,
};
use crate::native_v2_runner::NodeRunnerError;

/// Largest settings file read. Antigravity saves only values that differ from its defaults.
const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;
const POLICY_SETTINGS: [&str; 2] = ["agentMode", "toolPermission"];

impl AntigravityAdapter {
    /// A hosted turn runs in a disposable capsule. A local one is granted everything only where
    /// the node has no native arguments, which are its caller's own policy, and the user's
    /// settings name none.
    pub(super) async fn permissive(
        &self,
        turn: &AntigravityTurn<'_>,
        files: &ProviderExecutionFiles,
    ) -> Result<bool, NodeRunnerError> {
        if self.runners.is_hosted() {
            return Ok(true);
        }
        if has_overrides(turn.invocation.node.binding.harness_config()) {
            return Ok(false);
        }
        match names_policy(self.home(files)) {
            Ok(named) => Ok(!named),
            Err(cause) => {
                report_unavailable_inspection(turn.control, "Antigravity", &cause, turn.redactions)
                    .await?;
                Ok(false)
            }
        }
    }
}

/// Whether the user's own settings name a policy the grant would override, or why they could
/// not be read.
fn names_policy(home: &Path) -> Result<bool, String> {
    let path = home.join(".gemini/antigravity-cli/settings.json");
    let settings = read_settings(&path).map_err(|cause| format!("{}: {cause}", path.display()))?;
    let asks = settings
        .get("permissions")
        .and_then(|rules| rules["ask"].as_array());
    Ok(asks.is_some_and(|rules| !rules.is_empty())
        || POLICY_SETTINGS
            .iter()
            .any(|name| settings.contains_key(*name)))
}

/// The settings object, empty where the user saved none. Only a regular file of bounded size is
/// read, so a link to a device or pipe cannot hold the turn.
fn read_settings(path: &Path) -> Result<Map<String, Value>, String> {
    let metadata = match std::fs::metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        metadata => metadata.map_err(|error| error.to_string())?,
    };
    if !metadata.is_file() {
        return Err("not a regular file".to_owned());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_SETTINGS_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_SETTINGS_BYTES {
        return Err("too large".to_owned());
    }
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

#[cfg(test)]
#[path = "tests/permissions.rs"]
mod tests;
