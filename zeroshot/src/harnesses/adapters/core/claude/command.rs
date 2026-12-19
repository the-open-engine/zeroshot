use std::collections::BTreeMap;

use crate::native_v2_contract::ClaudeProvider;
use crate::native_v2_capsule::{foundry, gateway};
use crate::native_v2_capsule::provider_process::{effort_token, with_driver_detail};
use crate::native_v2_runner::{DriverInvocation, NodeRunnerError, ResponseDelivery};
use crate::worker_catalog::ReasoningEffort;

pub(super) const LOCAL_ENVIRONMENT: &[&str] = &[
    // Claude's macOS Keychain login uses the invoking user's account name.
    "USER",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_FORCE_SANDBOX",
    "CLAUDE_CODE_RESTRICTED",
    "CLAUDE_CODE_AUTO_MODE_EXTERNAL_PERMISSIONS",
    "CLAUDE_BG_SESSION_PERMISSION_RULES",
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_BEDROCK_BASE_URL",
    "ANTHROPIC_BEDROCK_MANTLE_BASE_URL",
    "ANTHROPIC_FOUNDRY_API_KEY",
    "ANTHROPIC_FOUNDRY_BASE_URL",
    "ANTHROPIC_FOUNDRY_RESOURCE",
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_GATEWAY",
    "CLAUDE_CODE_USE_MANTLE",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
];

pub(super) const AWS_BEARER_TOKEN_BEDROCK: &str = "AWS_BEARER_TOKEN_BEDROCK";
pub(super) const AWS_REGION: &str = "AWS_REGION";
pub(super) const OPENROUTER_BASE_URL: &str = "https://openrouter.ai/api";
pub(super) const OPENROUTER_KEY: &str = "OPENROUTER_API_KEY";
const ANTHROPIC_TOKEN: &str = "ANTHROPIC_AUTH_TOKEN";
pub(super) const ANTHROPIC_KEY: &str = "ANTHROPIC_API_KEY";
const ANTHROPIC_BASE_URL: &str = "ANTHROPIC_BASE_URL";
const CLAUDE_CODE_OAUTH_REFRESH_TOKEN: &str = "CLAUDE_CODE_OAUTH_REFRESH_TOKEN";
const CLAUDE_CODE_OAUTH_TOKEN: &str = "CLAUDE_CODE_OAUTH_TOKEN";
const ANTHROPIC_FOUNDRY_API_KEY: &str = "ANTHROPIC_FOUNDRY_API_KEY";
const ANTHROPIC_FOUNDRY_BASE_URL: &str = "ANTHROPIC_FOUNDRY_BASE_URL";
const ANTHROPIC_FOUNDRY_RESOURCE: &str = "ANTHROPIC_FOUNDRY_RESOURCE";

pub(super) fn allows_subscription(environment: &BTreeMap<String, String>) -> bool {
    !environment.keys().any(|key| {
        matches!(
            key.as_str(),
            ANTHROPIC_KEY | ANTHROPIC_TOKEN | ANTHROPIC_BASE_URL
        ) || key.starts_with("CLAUDE_CODE_USE_")
    })
}

/// Claude Code's stream-json stdin line for one user message: the prompt, then steers. Claude
/// Code takes a steer into the node's own conversation right after the tool call in progress,
/// whatever its size and also while a subagent works, and replays its text on stdout.
pub(super) fn user_message(text: &str) -> Vec<u8> {
    let mut line = serde_json::json!({
        "type":"user", "message":{"role":"user", "content":[{"type":"text", "text":text}]},
    })
    .to_string()
    .into_bytes();
    line.push(b'\n');
    line
}

pub(super) struct ClaudeTurnArguments<'a> {
    pub(super) model: &'a str,
    pub(super) effort: Option<ReasoningEffort>,
    pub(super) resume_id: Option<&'a str>,
    pub(super) json_schema: String,
}

pub(super) fn claude_arguments(
    mut argv: Vec<String>,
    turn: ClaudeTurnArguments<'_>,
) -> Vec<String> {
    // Stream-json input keeps stdin open as the channel for user messages sent while the turn
    // runs, and the replay flag makes Claude Code report each one when it enters the conversation.
    argv.extend([
        "--print".to_owned(),
        "--input-format".to_owned(),
        "stream-json".to_owned(),
        "--replay-user-messages".to_owned(),
        "--output-format".to_owned(),
        "stream-json".to_owned(),
        "--verbose".to_owned(),
        "--include-partial-messages".to_owned(),
        "--include-hook-events".to_owned(),
        "--model".to_owned(),
        turn.model.to_owned(),
        "--json-schema".to_owned(),
        turn.json_schema,
    ]);
    if let Some(effort) = turn.effort {
        argv.extend(["--effort".to_owned(), effort_token(effort).to_owned()]);
    }
    if let Some(resume_id) = turn.resume_id {
        argv.extend(["--resume".to_owned(), resume_id.to_owned()]);
    }
    argv
}

pub(super) fn configure_bedrock(
    environment: &mut BTreeMap<String, String>,
) -> Result<(), NodeRunnerError> {
    if [AWS_BEARER_TOKEN_BEDROCK, AWS_REGION].iter().any(|name| {
        !environment
            .get(*name)
            .is_some_and(|value| !value.is_empty())
    }) || [
        ANTHROPIC_TOKEN,
        ANTHROPIC_KEY,
        CLAUDE_CODE_OAUTH_REFRESH_TOKEN,
        CLAUDE_CODE_OAUTH_TOKEN,
        OPENROUTER_KEY,
    ]
    .iter()
    .any(|name| environment.contains_key(*name))
    {
        return Err(NodeRunnerError::Driver);
    }
    environment.insert("CLAUDE_CODE_USE_BEDROCK".to_owned(), "1".to_owned());
    Ok(())
}

/// Translates the shared Foundry connection into Claude Code's native Foundry settings.
pub(super) fn configure_foundry(
    environment: &mut BTreeMap<String, String>,
) -> Result<(), NodeRunnerError> {
    if [
        ANTHROPIC_TOKEN,
        ANTHROPIC_KEY,
        CLAUDE_CODE_OAUTH_REFRESH_TOKEN,
        CLAUDE_CODE_OAUTH_TOKEN,
        OPENROUTER_KEY,
        AWS_BEARER_TOKEN_BEDROCK,
        ANTHROPIC_FOUNDRY_API_KEY,
        ANTHROPIC_FOUNDRY_BASE_URL,
        ANTHROPIC_FOUNDRY_RESOURCE,
    ]
    .iter()
    .any(|name| environment.contains_key(*name))
    {
        return Err(NodeRunnerError::Driver);
    }
    let (endpoint, api_key) = foundry::connection(environment)?;
    let endpoint = match endpoint {
        foundry::Endpoint::Resource(resource) => (ANTHROPIC_FOUNDRY_RESOURCE, resource.to_owned()),
        foundry::Endpoint::BaseUrl(root) => {
            (ANTHROPIC_FOUNDRY_BASE_URL, format!("{root}/anthropic"))
        }
    };
    let api_key = api_key.to_owned();
    for name in foundry::FIELDS {
        environment.remove(name);
    }
    environment.insert(endpoint.0.to_owned(), endpoint.1);
    environment.insert(ANTHROPIC_FOUNDRY_API_KEY.to_owned(), api_key);
    environment.insert("CLAUDE_CODE_USE_FOUNDRY".to_owned(), "1".to_owned());
    Ok(())
}

pub(super) fn configure_gateway(
    environment: &mut BTreeMap<String, String>,
) -> Result<(), NodeRunnerError> {
    if [
        ANTHROPIC_TOKEN,
        ANTHROPIC_KEY,
        CLAUDE_CODE_OAUTH_REFRESH_TOKEN,
        CLAUDE_CODE_OAUTH_TOKEN,
        OPENROUTER_KEY,
        AWS_BEARER_TOKEN_BEDROCK,
    ]
    .iter()
    .any(|name| environment.contains_key(*name))
    {
        return Err(NodeRunnerError::Driver);
    }
    let (base_url, api_key) = gateway::connection(environment)?;
    let (base_url, api_key) = (base_url.to_owned(), api_key.to_owned());
    environment.insert(ANTHROPIC_BASE_URL.to_owned(), base_url);
    environment.insert(ANTHROPIC_KEY.to_owned(), api_key);
    Ok(())
}

pub(super) fn configure_openrouter(
    environment: &mut BTreeMap<String, String>,
) -> Result<(), NodeRunnerError> {
    let token = environment
        .get(OPENROUTER_KEY)
        .filter(|value| !value.is_empty())
        .cloned()
        .ok_or(NodeRunnerError::Driver)?;
    if [ANTHROPIC_TOKEN, ANTHROPIC_KEY]
        .iter()
        .any(|name| environment.contains_key(*name))
    {
        return Err(NodeRunnerError::Driver);
    }
    environment.insert(ANTHROPIC_TOKEN.to_owned(), token);
    environment.insert(ANTHROPIC_KEY.to_owned(), String::new());
    environment
        .entry(ANTHROPIC_BASE_URL.to_owned())
        .or_insert_with(|| OPENROUTER_BASE_URL.to_owned());
    Ok(())
}

pub(super) fn prompt(invocation: &DriverInvocation) -> Result<String, NodeRunnerError> {
    invocation
        .agent_prompt_with_delivery(ResponseDelivery::StructuredOutput)
        .map_err(|error| with_driver_detail(error, "Claude prompt could not be serialized"))
}

pub(super) fn configure_provider(
    environment: &mut BTreeMap<String, String>,
    provider: ClaudeProvider,
) -> Result<(), NodeRunnerError> {
    validate_provider_selection(environment, provider)?;
    match provider {
        ClaudeProvider::Anthropic => {}
        ClaudeProvider::Gateway => {
            configure_gateway(environment).map_err(|error| {
                with_driver_detail(
                    error,
                    "Claude gateway credentials are missing or conflict with other credentials",
                )
            })?;
        }
        ClaudeProvider::OpenRouter => {
            configure_openrouter(environment).map_err(|error| {
                    with_driver_detail(
                        error,
                        "Claude OpenRouter credentials are missing or conflict with Anthropic credentials",
                    )
                })?;
        }
        ClaudeProvider::Bedrock => {
            configure_bedrock(environment).map_err(|error| {
                    with_driver_detail(
                        error,
                        "Claude Bedrock credentials are missing or conflict with other provider credentials",
                    )
                })?;
        }
        ClaudeProvider::Foundry => {
            configure_foundry(environment).map_err(|error| {
                    with_driver_detail(
                        error,
                        "Claude Foundry credentials are missing or conflict with other provider credentials",
                    )
                })?;
        }
    }
    Ok(())
}

// Endpoint settings are caller-owned. Active transport selectors must still agree with an
// explicitly selected provider; otherwise Claude can silently send gateway credentials elsewhere.
fn validate_provider_selection(
    environment: &BTreeMap<String, String>,
    provider: ClaudeProvider,
) -> Result<(), NodeRunnerError> {
    if provider == ClaudeProvider::Anthropic {
        return Ok(());
    }
    for name in [
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_MANTLE",
        "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY",
        "CLAUDE_CODE_USE_ANTHROPIC_AWS",
        "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
        "CLAUDE_CODE_USE_GATEWAY",
    ] {
        let compatible = provider == ClaudeProvider::Bedrock
            && matches!(name, "CLAUDE_CODE_USE_BEDROCK" | "CLAUDE_CODE_USE_MANTLE")
            || provider == ClaudeProvider::Foundry && name == "CLAUDE_CODE_USE_FOUNDRY";
        let active = environment.get(name).is_some_and(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        });
        if active && !compatible {
            return Err(NodeRunnerError::DriverDetail(format!(
                "Claude {name} conflicts with the selected provider"
            )));
        }
    }
    Ok(())
}
