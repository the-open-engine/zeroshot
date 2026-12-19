use std::collections::BTreeMap;
use std::path::Path;

use crate::native_v2_capsule::{foundry, gateway};
use crate::native_v2_capsule::provider_process::effort_token;
use crate::native_v2_contract::{CodexProvider, NodeRuntimeBinding};
use crate::native_v2_runner::{NodeRunnerError, ResolvedEnvironment};
use crate::worker_catalog::{ModelId, ReasoningEffort};

pub(super) const LOCAL_ENVIRONMENT: &[&str] = &[
    "CODEX_API_KEY",
    "OPENAI_API_KEY",
    "CODEX_BASE_URL",
    "OPENAI_BASE_URL",
    "OPENAI_API_BASE",
];

pub(super) const AWS_BEARER_TOKEN_BEDROCK: &str = "AWS_BEARER_TOKEN_BEDROCK";
pub(super) const AWS_REGION: &str = "AWS_REGION";
const CODEX_HOME: &str = "CODEX_HOME";
const CODEX_API_KEY: &str = "CODEX_API_KEY";
const HOME: &str = "HOME";
const OPENAI_API_KEY: &str = "OPENAI_API_KEY";
const PATH: &str = "PATH";
const OPENROUTER_BASE_URL: &str = "https://openrouter.ai/api/v1";

pub(super) fn process_environment(
    environment: &ResolvedEnvironment,
    home: String,
    codex_home: String,
    search_path: String,
) -> Result<BTreeMap<String, String>, NodeRunnerError> {
    let mut values = environment
        .iter()
        .map(|(name, value)| (name.as_str().to_owned(), value.to_owned()))
        .collect::<BTreeMap<_, _>>();
    if search_path.is_empty() || search_path.contains('\0') {
        return Err(NodeRunnerError::Driver);
    }
    if values.contains_key(CODEX_HOME) || values.contains_key(HOME) || values.contains_key(PATH) {
        return Err(NodeRunnerError::Driver);
    }
    values.insert(CODEX_HOME.to_owned(), codex_home);
    values.insert(HOME.to_owned(), home);
    values.insert(PATH.to_owned(), search_path);
    Ok(values)
}

pub(super) fn configure_provider_auth(
    values: &mut BTreeMap<String, String>,
    provider: CodexProvider,
    has_local_user: bool,
) -> Result<(), NodeRunnerError> {
    match provider {
        CodexProvider::OpenAi => configure_openai_auth(values, has_local_user),
        CodexProvider::Bedrock => configure_bedrock_auth(values),
        CodexProvider::Foundry => {
            if [
                CODEX_API_KEY,
                OPENAI_API_KEY,
                "OPENROUTER_API_KEY",
                AWS_BEARER_TOKEN_BEDROCK,
            ]
            .iter()
            .any(|name| values.contains_key(*name))
            {
                return Err(NodeRunnerError::Driver);
            }
            foundry::connection(values).map(|_| ())
        }
        CodexProvider::Gateway => {
            if [
                CODEX_API_KEY,
                OPENAI_API_KEY,
                "OPENROUTER_API_KEY",
                AWS_BEARER_TOKEN_BEDROCK,
            ]
            .iter()
            .any(|name| values.contains_key(*name))
            {
                return Err(NodeRunnerError::Driver);
            }
            gateway::connection(values).map(|_| ())
        }
        CodexProvider::OpenRouter => values
            .get("OPENROUTER_API_KEY")
            .is_some_and(|value| !value.is_empty())
            .then_some(())
            .ok_or(NodeRunnerError::Driver),
    }
}

fn configure_bedrock_auth(values: &BTreeMap<String, String>) -> Result<(), NodeRunnerError> {
    if [AWS_BEARER_TOKEN_BEDROCK, AWS_REGION]
        .iter()
        .any(|name| !values.get(*name).is_some_and(|value| !value.is_empty()))
        || [CODEX_API_KEY, OPENAI_API_KEY, "OPENROUTER_API_KEY"]
            .iter()
            .any(|name| values.contains_key(*name))
    {
        return Err(NodeRunnerError::Driver);
    }
    Ok(())
}

fn configure_openai_auth(
    values: &mut BTreeMap<String, String>,
    has_local_user: bool,
) -> Result<(), NodeRunnerError> {
    // A local custom provider may use OPENAI_API_KEY as its configured env_key.
    let openai = if has_local_user {
        values.get(OPENAI_API_KEY).cloned()
    } else {
        values.remove(OPENAI_API_KEY)
    };
    if values.contains_key(CODEX_API_KEY) || has_local_user && openai.is_none() {
        return Ok(());
    }
    let value = openai.ok_or(NodeRunnerError::Driver)?;
    values.insert(CODEX_API_KEY.to_owned(), value);
    Ok(())
}

pub(super) fn add_provider_args(
    argv: &mut Vec<String>,
    provider: CodexProvider,
    environment: &BTreeMap<String, String>,
) -> Result<(), NodeRunnerError> {
    argv.extend([
        "--config".to_owned(),
        match provider {
            CodexProvider::OpenAi => "model_provider=\"openai\"".to_owned(),
            CodexProvider::OpenRouter => "model_provider=\"openrouter\"".to_owned(),
            CodexProvider::Bedrock => "model_provider=\"amazon-bedrock\"".to_owned(),
            CodexProvider::Gateway => "model_provider=\"gateway\"".to_owned(),
            CodexProvider::Foundry => "model_provider=\"foundry\"".to_owned(),
        },
    ]);
    if provider == CodexProvider::OpenRouter {
        argv.extend([
            "--config".to_owned(),
            "model_providers.openrouter.name=\"OpenRouter\"".to_owned(),
            "--config".to_owned(),
            format!("model_providers.openrouter.base_url=\"{OPENROUTER_BASE_URL}\""),
            "--config".to_owned(),
            "model_providers.openrouter.env_key=\"OPENROUTER_API_KEY\"".to_owned(),
            "--config".to_owned(),
            "model_providers.openrouter.wire_api=\"responses\"".to_owned(),
        ]);
    }
    if provider == CodexProvider::Gateway {
        let (base_url, _) = gateway::connection(environment)?;
        let base_url = serde_json::to_string(base_url).map_err(|_| NodeRunnerError::Driver)?;
        argv.extend([
            "--config".to_owned(),
            "model_providers.gateway.name=\"Gateway\"".to_owned(),
            "--config".to_owned(),
            format!("model_providers.gateway.base_url={base_url}"),
            "--config".to_owned(),
            "model_providers.gateway.env_key=\"GATEWAY_API_KEY\"".to_owned(),
            "--config".to_owned(),
            "model_providers.gateway.wire_api=\"responses\"".to_owned(),
            "--config".to_owned(),
            "model_providers.gateway.requires_openai_auth=false".to_owned(),
        ]);
    }
    if provider == CodexProvider::Foundry {
        let base_url = match foundry::connection(environment)?.0 {
            foundry::Endpoint::Resource(resource) => {
                format!("https://{resource}.openai.azure.com/openai/v1")
            }
            foundry::Endpoint::BaseUrl(root) => format!("{root}/openai/v1"),
        };
        let base_url = serde_json::to_string(&base_url).map_err(|_| NodeRunnerError::Driver)?;
        // Azure documents the `api-key` header; Codex reads its value from the environment.
        argv.extend([
            "--config".to_owned(),
            "model_providers.foundry.name=\"Microsoft Foundry\"".to_owned(),
            "--config".to_owned(),
            format!("model_providers.foundry.base_url={base_url}"),
            "--config".to_owned(),
            format!(
                "model_providers.foundry.env_http_headers={{\"api-key\"=\"{}\"}}",
                foundry::API_KEY
            ),
            "--config".to_owned(),
            "model_providers.foundry.wire_api=\"responses\"".to_owned(),
            "--config".to_owned(),
            "model_providers.foundry.requires_openai_auth=false".to_owned(),
            // Codex otherwise nests its own request and stream retries inside each turn.
            "--config".to_owned(),
            "model_providers.foundry.request_max_retries=0".to_owned(),
            "--config".to_owned(),
            "model_providers.foundry.stream_max_retries=0".to_owned(),
        ]);
    }
    Ok(())
}

pub(super) fn add_node_args(argv: &mut Vec<String>, model: &str, effort: Option<ReasoningEffort>) {
    argv.extend([
        "--config".to_owned(),
        format!("model={}", serde_json::json!(model)),
    ]);
    if let Some(effort) = effort {
        argv.extend([
            "--config".to_owned(),
            format!("model_reasoning_effort=\"{}\"", effort_token(effort)),
        ]);
    }
}

/// Exec/TUI convenience options are configuration overrides on app-server. Preserve native TOML
/// options verbatim; the selected native configuration stack still resolves profiles and policy.
pub(super) fn app_server_args(args: Vec<String>) -> Vec<String> {
    let mut result = Vec::new();
    let mut auto_review = false;
    let mut sandbox = None;
    let mut bypass = false;
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let (flag, inline) = arg.split_once('=').map_or_else(
            || {
                ["-s", "-a"]
                    .into_iter()
                    .find_map(|short| {
                        arg.strip_prefix(short)
                            .filter(|value| !value.is_empty())
                            .map(|value| (short, Some(value.to_owned())))
                    })
                    .unwrap_or((arg.as_str(), None))
            },
            |(flag, value)| (flag, Some(value.to_owned())),
        );
        let key = match flag {
            "--sandbox" | "-s" => Some("sandbox_mode"),
            "--ask-for-approval" | "-a" => Some("approval_policy"),
            _ => None,
        };
        if let Some(key) = key {
            if let Some(value) = inline.or_else(|| iter.next()) {
                if key == "sandbox_mode" {
                    sandbox = Some(value);
                } else {
                    result.extend([
                        "--config".to_owned(),
                        format!("{key}={}", serde_json::json!(value)),
                    ]);
                }
            }
        } else if matches!(
            flag,
            "--color" | "--add-dir" | "--thread-source" | "--cyber-access-program"
        ) {
            let _ = inline.or_else(|| iter.next()); // conveyed through the native RPC below
        } else if arg == "--skip-git-repo-check" {
            // app-server starts threads in plain folders without an exec-specific trust check.
        } else if matches!(
            arg.as_str(),
            "--dangerously-bypass-approvals-and-sandbox" | "--yolo"
        ) {
            bypass = true;
        } else if matches!(arg.as_str(), "--approve-for-me" | "--not-so-yolo") {
            auto_review = true;
        } else if arg == "--full-auto" {
            result.extend([
                "--config".to_owned(),
                "approval_policy=\"on-request\"".to_owned(),
                "--config".to_owned(),
                "sandbox_mode=\"workspace-write\"".to_owned(),
            ]);
        } else {
            let separate_value =
                matches!(arg.as_str(), "--config" | "-c" | "--enable" | "--disable");
            result.push(arg);
            if separate_value && let Some(value) = iter.next() {
                result.push(value);
            }
        }
    }
    if auto_review {
        // Native exec applies this shorthand after the authored TOML overrides.
        result.extend([
            "--config".to_owned(),
            "approvals_reviewer=\"auto_review\"".to_owned(),
            "--config".to_owned(),
            "approval_policy=\"on-request\"".to_owned(),
            "--config".to_owned(),
            "sandbox_mode=\"workspace-write\"".to_owned(),
        ]);
    }
    // Native dedicated sandbox options override TOML, with bypass taking precedence.
    if bypass {
        result.extend([
            "--config".to_owned(),
            "approval_policy=\"never\"".to_owned(),
        ]);
        sandbox = Some("danger-full-access".to_owned());
    }
    if let Some(sandbox) = sandbox {
        result.extend([
            "--config".to_owned(),
            format!("sandbox_mode={}", serde_json::json!(sandbox)),
        ]);
    }
    result
}

pub(super) fn rpc_options(
    binding: &NodeRuntimeBinding,
    thread: &mut serde_json::Value,
    turn: &mut serde_json::Value,
) -> Result<(), NodeRunnerError> {
    let NodeRuntimeBinding::Agent {
        harness_config: Some(config),
        ..
    } = binding
    else {
        return Ok(());
    };
    let args =
        crate::harnesses::native_config::args(config).map_err(|_| NodeRunnerError::Driver)?;
    let mut iter = args.iter();
    let mut directories = Vec::new();
    while let Some(arg) = iter.next() {
        let (flag, inline) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(flag, value)| (flag, Some(value)));
        if matches!(
            flag,
            "--thread-source" | "--add-dir" | "--cyber-access-program"
        ) && let Some(value) = inline.or_else(|| iter.next().map(String::as_str))
        {
            if flag == "--thread-source" {
                thread["threadSource"] = serde_json::json!(value);
            } else if flag == "--cyber-access-program" {
                turn["cyberAccessProgram"] = serde_json::json!(match value {
                    "daybreak_blue" => "daybreakBlue",
                    "daybreak_red" => "daybreakRed",
                    value => value,
                });
            } else {
                directories.push(value);
            }
        } else if inline.is_none()
            && matches!(
                flag,
                "--config"
                    | "-c"
                    | "--enable"
                    | "--disable"
                    | "--color"
                    | "--sandbox"
                    | "-s"
                    | "--ask-for-approval"
                    | "-a"
            )
        {
            let _ = iter.next();
        }
    }
    if !directories.is_empty() {
        // The protocol appends these to the native thread's resolved roots before turn/start.
        turn["runtimeWorkspaceRoots"] = serde_json::json!(directories);
    }
    Ok(())
}

pub(super) fn path_text(path: &Path) -> Result<String, NodeRunnerError> {
    path.to_str()
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or(NodeRunnerError::Driver)
}

pub(super) fn agent_selection(
    binding: &NodeRuntimeBinding,
) -> Result<(&ModelId, Option<&ReasoningEffort>), NodeRunnerError> {
    let NodeRuntimeBinding::Agent { model, effort, .. } = binding else {
        return Err(NodeRunnerError::Driver);
    };
    Ok((model, effort.as_ref()))
}

#[cfg(test)]
#[path = "command/tests.rs"]
mod tests;
