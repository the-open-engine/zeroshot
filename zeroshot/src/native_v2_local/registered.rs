//! Advertise configured native access, not every provider a harness could support.
//! The harness still owns authenticating, refreshing and reporting expired sessions.
use std::io::Read;

use super::*;
use crate::harnesses::HarnessRegistry;
use crate::native_v2_target_authority::TargetAuthorityError;

fn native_file(
    environment: &BTreeMap<String, String>,
    override_name: &str,
    directory: &str,
    file: &str,
) -> Option<serde_json::Value> {
    let home = environment
        .get(override_name)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            environment
                .get("HOME")
                .map(|home| Path::new(home).join(directory))
        })?;
    let source = std::fs::File::open(home.join(file)).ok()?;
    if !source.metadata().ok()?.is_file() {
        return None;
    }
    serde_json::from_reader(source.take(1024 * 1024)).ok()
}

fn configured_login(lane: &RuntimeLane, environment: &BTreeMap<String, String>) -> bool {
    let token = |value: &serde_json::Value| value.as_str().is_some_and(|text| !text.is_empty());
    match (lane.harness_name(), lane.provider_name()) {
        ("copilot", "github") => {
            crate::native_v2_copilot::native_login_configured(environment, || {
                native_file(environment, "COPILOT_HOME", ".copilot", "config.json")
            })
        }
        ("codex", "openai") => native_file(environment, "CODEX_HOME", ".codex", "auth.json")
            .is_some_and(|cache| {
                token(&cache["OPENAI_API_KEY"])
                    || (token(&cache["tokens"]["access_token"])
                        && token(&cache["tokens"]["account_id"]))
            }),
        ("claude", "anthropic") => native_file(
            environment,
            "CLAUDE_CONFIG_DIR",
            ".claude",
            ".credentials.json",
        )
        .is_some_and(|cache| token(&cache["claudeAiOauth"]["accessToken"])),
        ("pi", provider) => {
            native_file(environment, "PI_CODING_AGENT_DIR", ".pi/agent", "auth.json").is_some_and(
                |cache| token(&cache[provider]["access"]) || token(&cache[provider]["key"]),
            )
        }
        _ => false,
    }
}

pub(crate) fn registered_providers() -> Vec<String> {
    let Ok(directory) = std::env::current_dir() else {
        return Vec::new();
    };
    let Ok(environment) = capture_local_native_environment(&directory) else {
        return Vec::new();
    };
    let registry = HarnessRegistry::local();
    registry
        .lanes()
        .into_iter()
        .filter_map(|lane| {
            let access = registry.access(&lane).ok()?;
            if !access.native_local {
                return None;
            }
            let executable = registry.descriptor(&lane).ok()?.executable;
            find_local_executable(executable, &environment, &directory)?;
            let available = access.accepted_field_sets.iter().any(|fields| {
                fields.iter().all(|name| {
                    environment
                        .get(*name)
                        .is_some_and(|value| !value.trim().is_empty())
                })
            }) || configured_login(&lane, &environment);
            available.then(|| format!("{}/{}", lane.harness_name(), lane.provider_name()))
        })
        .collect()
}

pub(crate) fn validate_registered_logins(
    runtime: &RuntimePlan,
    policy: &crate::native_v2_cli::RunnerPolicy,
) -> Result<(), TargetAuthorityError> {
    let registry = HarnessRegistry::local();
    let mut available = None;
    for binding in runtime.execution_bindings() {
        let openengine_cluster_protocol::NodeRuntimeBinding::Agent { connections, .. } = binding
        else {
            continue;
        };
        let Some(lane) = runtime.effective_lane(binding) else {
            continue;
        };
        let access = registry
            .access(&lane)
            .map_err(|error| TargetAuthorityError::invalid(error.to_string()))?;
        let explicit = crate::native_v2_candidate::supports_authored_access(connections, access);
        if access.native_local && !explicit {
            let id = format!("{}/{}", lane.harness_name(), lane.provider_name());
            if !policy.provider(&id)
                || !available
                    .get_or_insert_with(registered_providers)
                    .contains(&id)
            {
                return Err(TargetAuthorityError::invalid(format!(
                    "native login unavailable for {id}. Sign in as the runner user and reconnect this target"
                )));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
