//! Antigravity's per-turn arguments, session settings and child environment.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value, json};

use super::native_config::{self, MODEL_PROVIDER, SETTINGS, session_settings};
use crate::execution::driver::WorkspaceCapability;
use crate::execution::process::ProcessSessionCommand;
use crate::native_v2_capsule::HarnessProcessEnvironment;
use crate::native_v2_capsule::provider_process::{
    ProviderExecutionFiles, agent_workspace_access, apply_execution_environment, effort_token,
    extend_declared_environment, merge_local_environment, with_driver_detail,
};
use crate::native_v2_contract::NodeRuntimeBinding;
use crate::native_v2_runner::{
    DriverInvocation, NodeRunnerError, ProviderSchemaDialect, ResolvedEnvironment,
};
use crate::worker_catalog::ReasoningEffort;

/// The declared credential. It selects the Gemini API for the turn; without it a local run uses
/// Antigravity as its user has set it up.
pub(super) const GEMINI_KEY: &str = "GEMINI_API_KEY";

pub(super) const LOCAL_ENVIRONMENT: &[&str] = &[
    // Where the saved sign-in lives in the OS credential store, macOS finds it by account name.
    "USER",
    GEMINI_KEY,
    "GOOGLE_GEMINI_BASE_URL",
];

pub(super) struct CommandRequest<'a> {
    pub(super) executable: &'a str,
    pub(super) invocation: &'a DriverInvocation,
    pub(super) files: &'a ProviderExecutionFiles,
    /// Where Antigravity keeps its settings, sign-in and conversations.
    pub(super) home: &'a Path,
    pub(super) base_environment: &'a HarnessProcessEnvironment,
    /// Invoking-shell values of a local run.
    pub(super) local_environment: &'a BTreeMap<String, String>,
    pub(super) conversation: Option<&'a str>,
}

/// One turn's `agy` process.
pub(super) fn command(
    request: CommandRequest<'_>,
) -> Result<ProcessSessionCommand, NodeRunnerError> {
    let CommandRequest {
        executable,
        invocation,
        files,
        home,
        base_environment,
        local_environment,
        conversation,
    } = request;
    let NodeRuntimeBinding::Agent { model, effort, .. } = &invocation.node.binding else {
        return Err(NodeRunnerError::DriverDetail(
            "Antigravity command requires an agent runtime binding".to_owned(),
        ));
    };
    let access = agent_workspace_access(invocation.role).map_err(|error| {
        with_driver_detail(error, "Antigravity workspace policy rejected the node role")
    })?;
    let native = crate::harnesses::native_config::invocation_args(
        invocation,
        "antigravity",
        native_config::validate,
    )?;
    let schema = invocation
        .response
        .provider_schema(ProviderSchemaDialect::Standard)
        .to_string();
    let argv = arguments(
        native_config::long_options(native),
        TurnArguments {
            model: model.as_str(),
            effort: *effort,
            conversation,
            json_schema: &schema,
            api_key: api_key_declared(&invocation.environment),
        },
    )
    .map_err(|detail| {
        crate::harnesses::native_config::failure(invocation, "antigravity", &detail)
    })?;
    let home = home.to_str().ok_or_else(|| {
        NodeRunnerError::DriverDetail("Antigravity home is not a valid platform path".to_owned())
    })?;
    let mut environment = environment(EnvironmentRequest {
        base: base_environment.clone_values(),
        home,
        resolved: &invocation.environment,
        local: local_environment,
    })
    .map_err(|error| {
        with_driver_detail(
            error,
            "Antigravity declared environment conflicts with reserved process configuration",
        )
    })?;
    environment.insert(
        "TMPDIR".to_owned(),
        files
            .scratch_text()
            .map_err(|error| NodeRunnerError::DriverDetail(error.to_string()))?,
    );
    apply_execution_environment(&mut environment, invocation)?;
    Ok(ProcessSessionCommand {
        program: executable.to_owned(),
        argv,
        environment,
        workspace: WorkspaceCapability {
            current_dir: files.workspace.clone(),
            mode: access,
        },
        deadline: None,
    })
}

struct TurnArguments<'a> {
    model: &'a str,
    effort: Option<ReasoningEffort>,
    conversation: Option<&'a str>,
    json_schema: &'a str,
    /// The turn authenticates with a declared Gemini API key.
    api_key: bool,
}

/// The caller's native arguments, then the runtime's own.
fn arguments(mut argv: Vec<String>, turn: TurnArguments<'_>) -> Result<Vec<String>, String> {
    if turn.api_key {
        select_gemini_api(&mut argv)?;
    }
    // Stream-json input keeps stdin open as the channel for user messages sent while the turn
    // runs. Antigravity takes each when the turn in progress has ended and reports that it did,
    // without the text.
    argv.extend(
        [
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--model",
            turn.model,
            "--json-schema",
            turn.json_schema,
        ]
        .map(str::to_owned),
    );
    if let Some(effort) = turn.effort {
        argv.extend(["--effort".to_owned(), effort_token(effort).to_owned()]);
    }
    if let Some(conversation) = turn.conversation {
        argv.extend(["--conversation".to_owned(), conversation.to_owned()]);
    }
    Ok(argv)
}

/// Antigravity reads `GEMINI_API_KEY` only under this setting. It is given for the session, so
/// the user's settings file and saved sign-in stay as they are.
fn select_gemini_api(argv: &mut Vec<String>) -> Result<(), String> {
    let (at, mut settings) = match session_settings(argv)? {
        Some((at, settings)) => (Some(at), settings),
        None => (None, Map::new()),
    };
    settings.insert(MODEL_PROVIDER.to_owned(), json!("gemini"));
    let settings = Value::Object(settings).to_string();
    match at {
        Some(at) if argv[at] == SETTINGS => argv[at + 1] = settings,
        Some(at) => argv[at] = format!("{SETTINGS}={settings}"),
        None => argv.extend([SETTINGS.to_owned(), settings]),
    }
    Ok(())
}

struct EnvironmentRequest<'a> {
    /// The runtime's minimal base: the executable search path and run tool directory.
    base: BTreeMap<String, String>,
    home: &'a str,
    resolved: &'a ResolvedEnvironment,
    /// Invoking-shell values of a local run. They fill only names left unset.
    local: &'a BTreeMap<String, String>,
}

fn environment(
    request: EnvironmentRequest<'_>,
) -> Result<BTreeMap<String, String>, NodeRunnerError> {
    let mut environment = request.base;
    environment.insert("HOME".to_owned(), request.home.to_owned());
    // A run keeps the release its preflight checked: Antigravity would otherwise replace its
    // own executable from a background process of the turn.
    environment.insert("AGY_CLI_DISABLE_AUTO_UPDATE".to_owned(), "true".to_owned());
    extend_declared_environment(&mut environment, request.resolved)?;
    merge_local_environment(
        &mut environment,
        request.resolved,
        request.local,
        &[GEMINI_KEY],
    );
    // An authored empty key fails closed instead of falling back to the saved sign-in.
    if api_key_declared(request.resolved) && environment[GEMINI_KEY].is_empty() {
        return Err(NodeRunnerError::DriverDetail(format!(
            "Antigravity declared {GEMINI_KEY} is empty"
        )));
    }
    Ok(environment)
}

fn api_key_declared(resolved: &ResolvedEnvironment) -> bool {
    resolved.iter().any(|(name, _)| name.as_str() == GEMINI_KEY)
}

/// Antigravity (1.5.20 to 1.5.22 at least) cuts a user message after 192,000 bytes including its
/// own 15-byte `<USER_REQUEST>` framing, and says nothing about it.
pub(super) const MAX_MESSAGE_BYTES: usize = 191_985;

/// Antigravity's stream-json stdin line for one user message: the prompt, then each message sent
/// at a tool call.
pub(super) fn user_message(text: &str) -> Vec<u8> {
    let mut line = json!({"event":"user", "message":{"content":text}})
        .to_string()
        .into_bytes();
    line.push(b'\n');
    line
}

#[cfg(test)]
#[path = "tests/command.rs"]
mod tests;
