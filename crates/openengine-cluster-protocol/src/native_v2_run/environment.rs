//! Secret-free preparation shared by every node in one run attempt.
use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{DeclaredConnections, EnvironmentVariableName, NativeV2RunValueError};

mod context;
pub use context::{ContextRepository, validate_context_sources};

pub const MAX_RUNTIME_SCRIPT_BYTES: usize = 64 * 1024;
pub const MAX_RUNTIME_VARIABLE_BYTES: usize = 256 * 1024;

/// Setup and startup prepare each attempt before graph execution; teardown runs during its orderly
/// cleanup. Values here are public run configuration, never secrets.
#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RuntimeEnvironment {
    /// Target-owned machine size, used when the runtime omits its override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<super::RunSize>,
    /// Read-only repositories pinned by the submitting client, in checkout order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 16))]
    pub context_repositories: Vec<ContextRepository>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup: Option<String>,
    /// Cleanup script, run once preparation begins, before services stop, even if the attempt fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub teardown: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub variables: BTreeMap<EnvironmentVariableName, String>,
    /// Exact connection fields available to environment scripts, separate from node credentials.
    #[serde(default, skip_serializing_if = "DeclaredConnections::is_empty")]
    pub connections: DeclaredConnections,
}

impl RuntimeEnvironment {
    pub fn validate(&self) -> Result<(), NativeV2RunValueError> {
        context::validate_repositories(&self.context_repositories)?;
        for script in [&self.setup, &self.startup, &self.teardown]
            .into_iter()
            .flatten()
        {
            if script.len() > MAX_RUNTIME_SCRIPT_BYTES || script.contains('\0') {
                return Err(NativeV2RunValueError(
                    "environment scripts must be at most 65536 bytes and contain no NUL",
                ));
            }
        }
        if self.variables.len() > 64
            || self
                .variables
                .iter()
                .map(|(name, value)| name.as_str().len() + value.len())
                .sum::<usize>()
                > MAX_RUNTIME_VARIABLE_BYTES
            || self.variables.values().any(|value| value.contains('\0'))
        {
            return Err(NativeV2RunValueError(
                "environment variables exceed 64 names or 256 KiB, or contain NUL",
            ));
        }
        for name in self
            .variables
            .keys()
            .chain(self.connections.environment_names())
        {
            if reserved_variable(name.as_str()) {
                return Err(NativeV2RunValueError(
                    "environment variable name is reserved by the target",
                ));
            }
        }
        self.validate_context_git_environment(
            self.variables
                .keys()
                .chain(self.connections.environment_names()),
        )?;
        if self
            .connections
            .environment_names()
            .any(|name| self.variables.contains_key(name))
        {
            return Err(NativeV2RunValueError(
                "environment variables and connections must have distinct names",
            ));
        }
        Ok(())
    }

    /// Context checkouts require the target's exact-path Git trust configuration.
    /// Higher-precedence caller settings could replace it or reset `safe.directory`.
    pub fn validate_context_git_environment<'a>(
        &self,
        names: impl IntoIterator<Item = &'a EnvironmentVariableName>,
    ) -> Result<(), NativeV2RunValueError> {
        if !self.context_repositories.is_empty()
            && names.into_iter().any(|name| {
                [
                    "GIT_CONFIG_GLOBAL",
                    "GIT_CONFIG_PARAMETERS",
                    "GIT_CONFIG_COUNT",
                ]
                .iter()
                .any(|reserved| name.as_str().eq_ignore_ascii_case(reserved))
            })
        {
            return Err(NativeV2RunValueError(
                "context repositories require target-owned Git trust; remove GIT_CONFIG_GLOBAL, GIT_CONFIG_PARAMETERS and GIT_CONFIG_COUNT overrides",
            ));
        }
        Ok(())
    }
}

fn reserved_variable(name: &str) -> bool {
    matches!(
        name,
        "HOME"
            | "PATH"
            | "TMPDIR"
            | "ZEROSHOT_TOOLS"
            | "ZEROSHOT_CONTEXT"
            | "CODEX_HOME"
            | "CLAUDE_CONFIG_DIR"
            | "COPILOT_HOME"
    )
}

#[cfg(test)]
mod tests;
