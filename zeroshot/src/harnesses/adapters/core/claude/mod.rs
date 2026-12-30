//! Claude CLI adapter for native-v2 graph nodes.
//!
//! One adapter serves one Anthropic, OpenRouter, gateway, Amazon Bedrock, or Microsoft Foundry
//! lane.
//! Admission has already selected the model, effort, session scope, and declared environment for
//! each node. Only the local adapter inherits the current user's harness configuration environment.

#[path = "command.rs"]
mod command;
mod conversation;
pub(crate) mod mcp;
pub(crate) mod memory;
mod native_config;
#[path = "permissions.rs"]
mod permissions;
#[path = "session.rs"]
mod session;
#[path = "transcript.rs"]
mod transcript;
mod version;
use crate::harnesses::adapters::core::stdin_messages;
use crate::native_v2_capsule::provider_process::turn as turn_process;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::execution::process::{HostedProcessPool, ProcessSessionCommand};
use crate::native_v2_capsule::provider_process::{
    ClosedSessionFailure, ProviderExecution, ProviderExecutionFiles, ProviderProcessRunners,
    LocalHarnessEnvironment, agent_workspace_access, provider_redactions, with_driver_detail,
    merge_local_environment, extend_declared_environment,
};
use crate::native_v2_contract::{ClaudeProvider, NodeRuntimeBinding};
use crate::native_v2_runner::{
    AgentResponse, resolve_agent_response_with_delivery, DriverControl, DriverInvocation,
    LiveOutput, LiveOutputStream, NodeRunnerError, ProviderSchemaDialect, ResolvedEnvironment,
    ResponseDelivery,
};
use command::{LOCAL_ENVIRONMENT, ClaudeTurnArguments, claude_arguments, configure_provider, prompt};
use session::{ClaudeRunState, ClaudeSession, attempt_session_id, observe_session};
use transcript::{ClaudeAttempt, ClaudeFailure, ClaudeTranscript};
use turn_process::ProviderProcessStart as ClaudeProcessStart;

pub use crate::native_v2_capsule::HarnessProcessEnvironment as ClaudeProcessEnvironment;

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ClaudeAdapterConfigError {
    #[error("Claude executable must not be empty")]
    EmptyExecutable,
}

/// Claude adapter for one provider lane.
pub struct ClaudeAdapter {
    provider: ClaudeProvider,
    executable: String,
    prefix_arguments: Vec<String>,
    workspace: PathBuf,
    runtime_home: PathBuf,
    local_user_home: Option<PathBuf>,
    base_environment: ClaudeProcessEnvironment,
    runners: ProviderProcessRunners,
    local_environment: BTreeMap<String, String>,
    active_memory: Option<std::sync::Arc<crate::active_memory::hooks::ActiveMemoryHooks>>,
    version_checked_runs: tokio::sync::Mutex<BTreeSet<openengine_cluster_protocol::RunId>>,
    #[cfg(test)]
    test_permission_policy: Option<crate::native_v2_capsule::provider_process::PermissionPolicy>,
}

pub struct ClaudeAdapterConfig {
    pub provider: ClaudeProvider,
    pub executable: String,
    pub prefix_arguments: Vec<String>,
    pub workspace: PathBuf,
    pub runtime_home: PathBuf,
    /// Current-user home is available only to the built-in local target.
    pub local_user_home: Option<PathBuf>,
    /// Invoking-shell snapshot available only to the built-in local target.
    pub native_environment: LocalHarnessEnvironment,
    pub base_environment: ClaudeProcessEnvironment,
    pub process_pool: HostedProcessPool,
}

crate::active_memory::hooks::impl_active_memory_adapter!(ClaudeAdapter);

impl ClaudeAdapter {
    pub fn new(mut configuration: ClaudeAdapterConfig) -> Result<Self, ClaudeAdapterConfigError> {
        configuration.local_user_home = None;
        configuration.native_environment = LocalHarnessEnvironment::default();
        let runners = ProviderProcessRunners::hosted(configuration.process_pool);
        Self::configured(configuration, runners)
    }

    pub fn new_local(configuration: ClaudeAdapterConfig) -> Result<Self, ClaudeAdapterConfigError> {
        let inherit_selectors = configuration.provider == ClaudeProvider::Anthropic;
        let local_environment = configuration.native_environment.selected(LOCAL_ENVIRONMENT);
        let mut adapter = Self::configured(configuration, ProviderProcessRunners::local())?;
        adapter.local_environment = local_environment;
        if !inherit_selectors {
            adapter.local_environment.retain(|name, _| {
                !matches!(
                    name.as_str(),
                    "ANTHROPIC_API_KEY"
                        | "ANTHROPIC_AUTH_TOKEN"
                        | "CLAUDE_CODE_OAUTH_TOKEN"
                        | "CLAUDE_CODE_OAUTH_REFRESH_TOKEN"
                )
            });
        }
        if !inherit_selectors {
            adapter.local_environment.retain(|name, _| {
                !name.starts_with("CLAUDE_CODE_USE_") && !name.starts_with("ANTHROPIC_FOUNDRY_")
            });
        }
        Ok(adapter)
    }

    fn configured(
        configuration: ClaudeAdapterConfig,
        runners: ProviderProcessRunners,
    ) -> Result<Self, ClaudeAdapterConfigError> {
        if configuration.executable.is_empty() {
            return Err(ClaudeAdapterConfigError::EmptyExecutable);
        }
        Ok(Self {
            provider: configuration.provider,
            executable: configuration.executable,
            prefix_arguments: configuration.prefix_arguments,
            workspace: configuration.workspace,
            runtime_home: configuration.runtime_home,
            local_user_home: configuration.local_user_home,
            base_environment: configuration.base_environment,
            runners,
            local_environment: BTreeMap::new(),
            active_memory: None,
            version_checked_runs: tokio::sync::Mutex::new(BTreeSet::new()),
            #[cfg(test)]
            test_permission_policy: None,
        })
    }

    #[cfg(all(test, unix))]
    fn new_for_test(configuration: ClaudeAdapterConfig) -> Result<Self, ClaudeAdapterConfigError> {
        let mut adapter = Self::new_local(configuration)?;
        adapter.local_environment.clear();
        adapter.test_permission_policy =
            Some(crate::native_v2_capsule::provider_process::PermissionPolicy::Unset);
        Ok(adapter)
    }

    fn command(
        &self,
        turn: &ClaudeTurn<'_>,
        input: ClaudeCommandInput<'_>,
        redactions: &mut Vec<String>,
    ) -> Result<(ProcessSessionCommand, Option<PathBuf>), NodeRunnerError> {
        let invocation = turn.invocation;
        let NodeRuntimeBinding::Agent { model, effort, .. } = &invocation.node.binding else {
            return Err(NodeRunnerError::DriverDetail(
                "Claude command requires an agent runtime binding".to_owned(),
            ));
        };
        let access = agent_workspace_access(invocation.role).map_err(|error| {
            with_driver_detail(error, "Claude workspace policy rejected the node role")
        })?;
        let mut native_arguments = self.prefix_arguments.clone();
        let native = crate::harnesses::native_config::invocation_args(
            invocation,
            "claude",
            native_config::validate,
        )?;
        if self.runners.is_hosted() {
            native_config::validate_contained(&native).map_err(|detail| {
                crate::harnesses::native_config::failure(invocation, "claude", &detail)
            })?;
        }
        native_arguments.extend(native);
        if invocation.auxiliary || !invocation.node.binding.mcp().is_empty() {
            native_arguments.extend(mcp::arguments(
                invocation,
                input.files.home(),
                self.local_user_home.as_deref().map(|home| {
                    let user = self
                        .local_environment
                        .get("CLAUDE_CONFIG_DIR")
                        .filter(|s| !s.is_empty())
                        .map_or(home, std::path::Path::new);
                    (user, input.files.workspace.as_path())
                }),
                redactions,
            )?);
        }
        let argv = claude_arguments(
            native_arguments,
            ClaudeTurnArguments {
                model: model.as_str(),
                effort: *effort,
                resume_id: input.resume_id,
                json_schema: serde_json::to_string(
                    &invocation
                        .response
                        .provider_schema(ProviderSchemaDialect::Standard),
                )
                .map_err(|_| {
                    NodeRunnerError::DriverDetail(
                        "Claude response schema could not be serialized".to_owned(),
                    )
                })?,
            },
        );

        let mut environment = self
            .process_environment(&invocation.environment, input.files.home())
            .map_err(|error| with_driver_detail(error, "Claude provider environment is invalid"))?;
        environment.insert(
            "TMPDIR".to_owned(),
            input
                .files
                .scratch_text()
                .map_err(|error| NodeRunnerError::DriverDetail(error.to_string()))?,
        );
        crate::native_v2_capsule::provider_process::apply_execution_environment(
            &mut environment,
            invocation,
        )?;
        let mut command = ProcessSessionCommand {
            program: self.executable.clone(),
            argv,
            environment,
            workspace: crate::execution::driver::WorkspaceCapability {
                current_dir: input.files.workspace.clone(),
                mode: access,
            },
            deadline: None,
        };
        // Leave one native retry for server hints. Longer backoff belongs to the runner.
        command
            .environment
            .entry("CLAUDE_CODE_MAX_RETRIES".to_owned())
            .or_insert_with(|| "1".to_owned());
        let mut hook_executable = None;
        if let Some(memory) = &self.active_memory {
            memory.configure_with(
                &mut command,
                crate::active_memory::hooks::HookInstallation {
                    invocation,
                    home: input.files.home(),
                    // The hook returns memory only; a steer goes to stdin as a user message.
                    steers: input.steers.map_or(
                        crate::active_memory::hooks::SteerRoute::HookContext,
                        crate::active_memory::hooks::SteerRoute::Adapter,
                    ),
                },
                |command, capability| {
                    hook_executable = Some(memory::install(command, capability)?);
                    Ok(())
                },
            );
        }
        Ok((command, hook_executable))
    }

    fn process_environment(
        &self,
        resolved: &ResolvedEnvironment,
        runtime_home: &Path,
    ) -> Result<BTreeMap<String, String>, NodeRunnerError> {
        let mut environment = self.base_environment.clone_values();
        let runtime_home = runtime_home
            .to_str()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                NodeRunnerError::DriverDetail(
                    "Claude runtime home is not a valid non-empty platform path".to_owned(),
                )
            })?;
        let provider_home = self
            .local_user_home
            .as_deref()
            .and_then(Path::to_str)
            .filter(|value| !value.is_empty())
            .unwrap_or(runtime_home);
        environment.insert("HOME".to_owned(), provider_home.to_owned());
        // Hosted targets may expose a read-only or root-owned shared `/tmp`. Keep Claude's
        // sockets and temporary files inside the same provider-private session home instead.
        environment.insert("TMPDIR".to_owned(), runtime_home.to_owned());
        extend_declared_environment(&mut environment, resolved).map_err(|error| {
            with_driver_detail(
                error,
                "Claude declared environment conflicts with reserved process configuration",
            )
        })?;
        merge_local_environment(
            &mut environment,
            resolved,
            &self.local_environment,
            &[
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_AUTH_TOKEN",
                "CLAUDE_CODE_OAUTH_TOKEN",
                "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
            ],
        );
        configure_provider(&mut environment, self.provider).map_err(|error| {
            with_driver_detail(
                error,
                "Claude provider credentials are missing or conflict with other credentials",
            )
        })?;
        if self.runners.is_hosted() {
            environment.insert("DISABLE_AUTOUPDATER".to_owned(), "1".to_owned());
        }
        Ok(environment)
    }
}

impl ClaudeAdapter {
    async fn advance_turn(
        &self,
        turn: &ClaudeTurn<'_>,
        state: &mut ClaudeRunState,
    ) -> Result<ClaudeTurnAdvance, NodeRunnerError> {
        turn.session
            .core
            .ensure_live(ClosedSessionFailure::SessionLost)?;
        let prompt = state.response.prompt().to_owned();
        let attempt = self.execute_turn(turn, state, prompt).await?;
        if let Err(diagnostic) = observe_session(&mut state.resume_id, attempt_session_id(&attempt))
        {
            return Err(NodeRunnerError::DriverDetail(diagnostic.to_owned()));
        }
        resolve_claude_attempt(turn, state, attempt).await
    }

    async fn execute_turn(
        &self,
        turn: &ClaudeTurn<'_>,
        state: &mut ClaudeRunState,
        prompt: String,
    ) -> Result<ClaudeAttempt, NodeRunnerError> {
        let files = match turn.execution.prepare(turn.control).await {
            Ok(files) => files,
            Err(error) => return turn_process::failed_before_start(error, turn.control),
        };
        let environment = self.process_environment(&turn.invocation.environment, files.home())?;
        let home = environment
            .get("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(&environment["HOME"]).join(".claude"));
        if let Some(metadata) = turn
            .session
            .core
            .prepare_conversation(
                Some(conversation::layout(home, &self.workspace)),
                turn.invocation,
                turn.control,
            )
            .await?
        {
            state.resume_id = Some(metadata.id.clone());
            *turn.session.resume_id.lock().await = Some(metadata.id);
        }
        let prompt = match &self.active_memory {
            Some(hooks) => {
                hooks
                    .steer_prompt(turn.invocation, turn.control, prompt)
                    .await
            }
            None => prompt,
        };
        let (steers, steer_messages) = tokio::sync::mpsc::unbounded_channel();
        let mut redactions =
            provider_redactions(&turn.invocation.environment, &self.local_environment);
        let (command, hook_executable) = self.command(
            turn,
            ClaudeCommandInput {
                resume_id: state.resume_id.as_deref(),
                files: &files,
                steers: Some(steers),
            },
            &mut redactions,
        )?;
        let mut process = match self.open_turn_process(turn, files, command).await? {
            ClaudeProcessStart::Ready(process) => process,
            ClaudeProcessStart::Failed(attempt) => return Ok(attempt),
        };
        let (signals, turn_signals) = tokio::sync::mpsc::unbounded_channel();
        let mut transcript = ClaudeTranscript::new(redactions)
            .reporting_input(signals)
            .with_recovery(
                turn.control,
                self.provider == ClaudeProvider::Anthropic
                    && command::allows_subscription(&environment),
            );
        transcript.set_memory(self.active_memory.clone(), turn.invocation, hook_executable);
        let prompt = command::user_message(&prompt);
        let input = turn_process::TurnInput {
            prompt: &prompt,
            live: Some(stdin_messages::live(stdin_messages::LiveTurn {
                messages: steer_messages,
                signals: turn_signals,
                receipts: self
                    .active_memory
                    .clone()
                    .map(|hooks| (hooks, turn.invocation.node.reference.execution.get())),
                encode: command::user_message,
            })),
        };
        turn_process::finish_live_process(&mut process, input, transcript, turn.control).await
    }

    async fn open_turn_process(
        &self,
        turn: &ClaudeTurn<'_>,
        files: std::sync::Arc<ProviderExecutionFiles>,
        mut command: ProcessSessionCommand,
    ) -> Result<ClaudeProcessStart, NodeRunnerError> {
        if let Some(start) = self
            .require_supported_version(files.clone(), &command, turn)
            .await?
        {
            return Ok(start);
        }
        self.apply_permission_default(
            crate::harnesses::native_config::PermissionInput {
                files: files.clone(),
                config: turn.invocation.node.binding.harness_config(),
                redactions: &provider_redactions(
                    &turn.invocation.environment,
                    &self.local_environment,
                ),
            },
            &mut command,
            turn.control,
        )
        .await?;
        turn_process::open(files, command, turn.control).await
    }
}

async fn resolve_claude_attempt(
    turn: &ClaudeTurn<'_>,
    state: &ClaudeRunState,
    attempt: ClaudeAttempt,
) -> Result<ClaudeTurnAdvance, NodeRunnerError> {
    let result = match attempt {
        ClaudeAttempt::Complete(result) => result,
        ClaudeAttempt::Failed(failure) => return Ok(ClaudeTurnAdvance::ProviderFailure(failure)),
    };
    let response = resolve_agent_response_with_delivery(
        &turn.invocation.response,
        &result.message,
        ResponseDelivery::StructuredOutput,
        Some(
            turn.invocation
                .response_context(turn.execution.workspace(), turn.control),
        ),
    )?;
    state
        .retry
        .report_correction(
            turn.control,
            &response,
            state.response.corrections_exhausted(),
        )
        .await?;
    if matches!(response, AgentResponse::Correction { .. }) {
        if state.resume_id.is_none() {
            return Err(NodeRunnerError::DriverDetail(
                "Claude output did not provide a session identifier required for correction"
                    .to_owned(),
            ));
        }
        turn.control
            .emit(LiveOutput::new(
                LiveOutputStream::System,
                "Claude final output rejected; requesting correction",
            )?)
            .await?;
    }
    Ok(ClaudeTurnAdvance::Response(response))
}

struct ClaudeTurn<'a> {
    invocation: &'a DriverInvocation,
    session: &'a ClaudeSession,
    control: &'a DriverControl,
    execution: &'a ProviderExecution<'a>,
}

enum ClaudeTurnAdvance {
    Response(AgentResponse),
    ProviderFailure(ClaudeFailure),
}

struct ClaudeCommandInput<'a> {
    resume_id: Option<&'a str>,
    files: &'a ProviderExecutionFiles,
    /// Where the broker hands steers selected at this launch's tool calls.
    steers: Option<tokio::sync::mpsc::UnboundedSender<String>>,
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

mod registration;
pub(crate) use registration::registration;
mod access;
