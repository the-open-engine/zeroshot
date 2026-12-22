//! Native-v2 Codex harness for the OpenAI, OpenRouter, gateway, Amazon Bedrock, and Microsoft
//! Foundry provider lanes.
//!
//! One adapter serves one lane, and its provider is fixed when the adapter is constructed. Model,
//! effort, session scope, input, and declared environment remain per-node admitted values.
//! Provider sessions are harness-owned runtime state and never enter the durable runner contract.

mod chatgpt;
pub use chatgpt::DirectChatGpt;
pub(crate) use chatgpt::auth_conflict;
mod command;
pub(crate) mod conversation;
mod failure;
pub(crate) mod mcp;
pub(crate) mod memory;
mod native_config;
pub(crate) use native_config::is_chatgpt;
mod output;
mod permissions;
mod process;
mod protocol;
#[path = "session.rs"]
mod session;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use openengine_cluster_protocol::WorkerOutcome;

use crate::execution::driver::WorkspaceCapability;
use crate::execution::process::{HostedProcessPool, ProcessSessionCommand};
use crate::native_v2_capsule::provider_process::{
    ClosedSessionFailure, ProviderTurnFailure, ProviderFailureRetry, ProviderProcessRunners,
    ProviderExecution, ProviderExecutionFiles, ProviderFilesystemConfig, LocalHarnessEnvironment,
    agent_workspace_access, provider_redactions, with_driver_detail,
};
use crate::native_v2_contract::CodexProvider;
use crate::native_v2_runner::{
    AgentResponse, AgentResponseState, DriverControl, DriverInvocation, LiveOutput,
    LiveOutputStream, NodeRunnerError, ProviderSchemaDialect, ResolvedEnvironment,
    resolve_agent_response_with_dialect, RetryHint,
};

use command::{
    LOCAL_ENVIRONMENT, add_node_args, add_provider_args, agent_selection, configure_provider_auth,
    process_environment, path_text,
};
use output::CodexOutput;
use process::{ProcessTurnContext, exchange_turn, open_process};
use session::CodexSession;

/// Runtime capabilities required to launch Codex. None of these paths are durable run data.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeV2CodexConfig {
    pub provider: CodexProvider,
    pub executable: PathBuf,
    pub workspace: PathBuf,
    pub runtime_home: PathBuf,
    /// Current-user homes are available only to the built-in local target.
    pub local_user: Option<NativeV2CodexUser>,
    /// Invoking-shell snapshot available only to the built-in local target.
    pub native_environment: LocalHarnessEnvironment,
    pub base_environment: BTreeMap<String, String>,
    /// Explicit executable search path for Codex and commands launched by the agent.
    pub search_path: String,
    pub process_pool: HostedProcessPool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeV2CodexUser {
    pub home: PathBuf,
    pub codex_home: PathBuf,
}

/// Codex adapter for one provider lane.
pub struct NativeV2CodexAdapter {
    config: NativeV2CodexConfig,
    chatgpt: Option<std::sync::Arc<DirectChatGpt>>,
    runners: ProviderProcessRunners,
    local_environment: BTreeMap<String, String>,
    active_memory: Option<std::sync::Arc<crate::active_memory::hooks::ActiveMemoryHooks>>,
    #[cfg(test)]
    test_permission_policy: Option<crate::native_v2_capsule::provider_process::PermissionPolicy>,
}

crate::active_memory::hooks::impl_active_memory_adapter!(NativeV2CodexAdapter);

impl NativeV2CodexAdapter {
    #[must_use]
    pub fn new(mut config: NativeV2CodexConfig) -> Self {
        config.local_user = None;
        config.native_environment = LocalHarnessEnvironment::default();
        let process_pool = config.process_pool;
        Self {
            config,
            chatgpt: None,
            runners: ProviderProcessRunners::hosted(process_pool),
            #[cfg(test)]
            test_permission_policy: None,
            local_environment: BTreeMap::new(),
            active_memory: None,
        }
    }

    #[must_use]
    pub fn new_local(config: NativeV2CodexConfig) -> Self {
        let mut local_environment = config.native_environment.selected(LOCAL_ENVIRONMENT);
        if config.provider != CodexProvider::OpenAi {
            local_environment
                .retain(|name, _| !matches!(name.as_str(), "CODEX_API_KEY" | "OPENAI_API_KEY"));
        }
        Self {
            config,
            chatgpt: None,
            runners: ProviderProcessRunners::local(),
            #[cfg(test)]
            test_permission_policy: None,
            local_environment,
            active_memory: None,
        }
    }

    #[cfg(all(test, unix))]
    fn new_for_test(config: NativeV2CodexConfig) -> Self {
        let mut adapter = Self::new_local(config);
        adapter.local_environment.clear();
        adapter.test_permission_policy =
            Some(crate::native_v2_capsule::provider_process::PermissionPolicy::Unset);
        adapter
    }

    fn command(
        &self,
        turn: &CodexTurn<'_>,
        files: &ProviderExecutionFiles,
    ) -> Result<ProcessSessionCommand, NodeRunnerError> {
        let invocation = turn.invocation;
        let (model, effort) = agent_selection(&invocation.node.binding).map_err(|error| {
            with_driver_detail(error, "Codex command requires an agent runtime binding")
        })?;
        let access = agent_workspace_access(invocation.role).map_err(|error| {
            with_driver_detail(error, "Codex workspace policy rejected the node role")
        })?;
        let executable = path_text(&self.config.executable).map_err(|error| {
            with_driver_detail(error, "Codex executable path is not valid on this platform")
        })?;
        let workspace = files.workspace.clone();
        let mut environment = self
            .turn_environment(
                &invocation.environment,
                files.home(),
                invocation
                    .node
                    .binding
                    .harness_config()
                    .is_some_and(is_chatgpt),
            )
            .map_err(|error| with_driver_detail(error, "Codex provider environment is invalid"))?;
        let mut argv = vec![
            "app-server".to_owned(),
            "--listen".to_owned(),
            "stdio://".to_owned(),
        ];
        // Local OpenAI-compatible routing belongs to the user's Codex configuration.
        if !(self.config.local_user.is_some() && self.config.provider == CodexProvider::OpenAi) {
            add_provider_args(&mut argv, self.config.provider, &environment)?;
        }
        add_node_args(&mut argv, model.as_str(), effort.copied());
        let native = crate::harnesses::native_config::invocation_args(
            invocation,
            "codex",
            native_config::validate,
        )?;
        if self.runners.is_hosted() {
            native_config::validate_contained(&native).map_err(|detail| {
                crate::harnesses::native_config::failure(invocation, "codex", &detail)
            })?;
        }
        argv.extend(command::app_server_args(native));
        if !invocation.node.binding.mcp().is_empty() {
            if let Some(user) = &self.config.local_user {
                argv.extend(mcp::local(&invocation.node.binding, &user.codex_home)?);
            } else {
                mcp::install(invocation, files.home(), &mut environment)?;
            }
        }

        environment.entry("TMPDIR".to_owned()).or_insert(
            files
                .scratch_text()
                .map_err(|error| NodeRunnerError::DriverDetail(error.to_string()))?,
        );
        crate::native_v2_capsule::provider_process::apply_execution_environment(
            &mut environment,
            invocation,
        )?;
        let mut command = ProcessSessionCommand {
            program: executable,
            argv,
            environment,
            workspace: WorkspaceCapability {
                current_dir: workspace,
                mode: access,
            },
            deadline: None,
        };
        self.configure_memory(
            &mut command,
            crate::active_memory::hooks::HookInstallation {
                invocation,
                home: files.home(),
                // Native hooks retain their context in the Codex thread.
                steers: crate::active_memory::hooks::SteerRoute::HookContext,
            },
        );
        Ok(command)
    }

    fn configure_memory(
        &self,
        command: &mut ProcessSessionCommand,
        installation: crate::active_memory::hooks::HookInstallation<'_>,
    ) {
        if let Some(memory) = &self.active_memory {
            memory.configure_with(command, installation, memory::install);
        }
    }

    #[cfg(test)]
    fn provider_environment(
        &self,
        environment: &ResolvedEnvironment,
        runtime_home: &Path,
    ) -> Result<BTreeMap<String, String>, NodeRunnerError> {
        self.turn_environment(environment, runtime_home, false)
    }

    fn turn_environment(
        &self,
        environment: &ResolvedEnvironment,
        runtime_home: &Path,
        subscription: bool,
    ) -> Result<BTreeMap<String, String>, NodeRunnerError> {
        let (home, codex_home) = match &self.config.local_user {
            Some(local) => (
                path_text(&local.home).map_err(|error| {
                    with_driver_detail(error, "Codex user home is not a valid platform path")
                })?,
                path_text(&local.codex_home).map_err(|error| {
                    with_driver_detail(
                        error,
                        "Codex configuration home is not a valid platform path",
                    )
                })?,
            ),
            None => {
                let runtime_home = path_text(runtime_home).map_err(|error| {
                    with_driver_detail(error, "Codex runtime home is not a valid platform path")
                })?;
                (runtime_home.clone(), runtime_home)
            }
        };
        let mut values = process_environment(
            environment,
            home,
            codex_home,
            self.config.search_path.clone(),
        )
        .map_err(|error| {
            with_driver_detail(
                error,
                "Codex declared environment conflicts with reserved runtime configuration",
            )
        })?;
        values.extend(self.config.base_environment.clone());
        merge_local_environment(&mut values, environment, &self.local_environment);
        if subscription {
            if self.config.provider != CodexProvider::OpenAi
                || self.chatgpt.is_none()
                || !self.runners.is_hosted()
                || values.keys().any(|key| auth_conflict(key))
            {
                return Err(NodeRunnerError::DriverDetail("ChatGPT requires a direct Docker or Helm target without conflicting credentials or endpoints".into()));
            }
        } else {
            configure_provider_auth(
                &mut values,
                self.config.provider,
                self.config.local_user.is_some(),
            )
            .map_err(|error| {
                with_driver_detail(
                    error,
                    "Codex provider credentials are missing or conflict with reserved credentials",
                )
            })?;
        }
        disable_remote_control(&mut values);
        Ok(values)
    }

    async fn run_turn(
        &self,
        invocation: &DriverInvocation,
        session: &CodexSession,
        control: DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        let _turn = session.core.turn.lock().await;
        let execution = ProviderExecution::new(
            ProviderFilesystemConfig {
                runners: self.runners,
                root: &self.config.runtime_home,
                workspace: &self.config.workspace,
            },
            invocation,
            &session.core,
        );
        let turn = CodexTurn {
            invocation,
            session,
            control: &control,
            execution: &execution,
        };
        let redactions = provider_redactions(&invocation.environment, &self.local_environment);
        let prompt = invocation
            .agent_prompt()
            .map_err(|error| with_driver_detail(error, "Codex prompt could not be serialized"))?;
        let mut state = CodexRunState::new(prompt, redactions);
        loop {
            if let Some(outcome) = self
                .advance_run(&turn, &mut state)
                .await
                .map_err(|error| state.retry.redact_error(error))
                .map_err(|error| {
                    crate::harnesses::native_config::context_error(invocation, "codex", error)
                })?
            {
                session
                    .core
                    .record_conversation(
                        session.thread_id.lock().await.clone(),
                        *session.checkpoint_usage.lock().await,
                    )
                    .await;
                return Ok(outcome);
            }
        }
    }

    async fn advance_run(
        &self,
        turn: &CodexTurn<'_>,
        state: &mut CodexRunState,
    ) -> Result<Option<WorkerOutcome>, NodeRunnerError> {
        let advance = self.advance_turn(turn, state).await;
        if !matches!(&advance, Ok(CodexTurnAdvance::Response(_)))
            && let Some(hooks) = &self.active_memory
        {
            hooks
                .finish_steers(turn.invocation.node.reference.execution.get(), false)
                .await;
        }
        let advance = match advance {
            Err(NodeRunnerError::Driver) => CodexTurnAdvance::unclassified(String::new()),
            Err(NodeRunnerError::DriverDetail(detail)) if state.verify_account.is_some() => {
                return Err(NodeRunnerError::provider_stopped(detail));
            }
            Err(NodeRunnerError::DriverDetail(detail))
                if turn.invocation.node.binding.harness_config().is_none() =>
            {
                CodexTurnAdvance::unclassified(detail)
            }
            other => other?,
        };
        match advance {
            CodexTurnAdvance::Response(response) => state.accept_response(turn, response).await,
            CodexTurnAdvance::Failed {
                hint,
                diagnostic,
                accepted,
                account,
            } => {
                let session_id = turn.session.thread_id.lock().await.clone();
                let prompt = state
                    .retry
                    .after_turn_failure(
                        turn.control,
                        ProviderTurnFailure {
                            hint,
                            session_id,
                            diagnostic,
                        },
                    )
                    .await?;
                // A rejected turn/start RPC never accepted the prompt, including a correction.
                if accepted {
                    state.response.replace_prompt(prompt);
                }
                state.verify_account = account;
                Ok(None)
            }
        }
    }

    async fn advance_turn(
        &self,
        turn: &CodexTurn<'_>,
        state: &mut CodexRunState,
    ) -> Result<CodexTurnAdvance, NodeRunnerError> {
        let prompt = state.response.prompt().to_owned();
        turn.session
            .core
            .ensure_live(ClosedSessionFailure::Driver)?;
        let files = turn
            .execution
            .prepare(turn.control)
            .await
            .map_err(|error| {
                NodeRunnerError::provider_stopped(format!("provider process setup failed: {error}"))
            })?;
        let home = self
            .config
            .local_user
            .as_ref()
            .map_or_else(|| files.home().to_owned(), |user| user.codex_home.clone());
        if let Some(metadata) = turn
            .session
            .core
            .prepare_conversation(
                Some(conversation::layout(home)),
                turn.invocation,
                turn.control,
            )
            .await?
        {
            *turn.session.thread_id.lock().await = Some(metadata.id);
            *turn.session.usage.lock().await = metadata.usage;
        }
        let prompt = match &self.active_memory {
            Some(hooks) => {
                hooks
                    .steer_prompt(turn.invocation, turn.control, prompt)
                    .await
            }
            None => prompt,
        };
        let resume = turn.session.thread_id.lock().await.clone();
        // A failed or unmetered process may change the transcript. Never checkpoint its prior
        // turn's metadata or usage as if it covered those new bytes.
        *turn.session.checkpoint_usage.lock().await = None;
        turn.session.core.record_conversation(None, None).await;
        let output = self
            .execute_turn(
                turn,
                CodexTurnExecution {
                    files,
                    resume: resume.as_deref(),
                    verify_account: state.verify_account.as_deref(),
                    prompt: &prompt,
                    retry: &mut state.retry,
                },
            )
            .await?;
        if let Err(detail) = turn
            .session
            .record_attempt_thread(&output, resume.as_deref())
            .await
        {
            return Ok(CodexTurnAdvance::unclassified(detail.to_owned()));
        }
        resolve_codex_output(turn, output, state, resume.is_some()).await
    }

    async fn execute_turn(
        &self,
        turn: &CodexTurn<'_>,
        execution: CodexTurnExecution<'_>,
    ) -> Result<CodexOutput, NodeRunnerError> {
        let mut process = self
            .open_turn_process(turn, execution.files, execution.retry)
            .await?;
        process.limits = match execution.verify_account {
            Some(account) => protocol::Limits::Verify(account.to_owned()),
            None if self.config.provider == CodexProvider::OpenAi
                && (self.config.local_user.is_some() || process.login.is_some())
                && turn.control.subscription_wait_enabled() =>
            {
                protocol::Limits::Inspect
            }
            None => protocol::Limits::Disabled,
        };
        let mut redactions = execution.retry.redactions().to_vec();
        let context = ProcessTurnContext {
            control: turn.control,
            session: turn.session,
            resumed: execution.resume.is_some(),
            resume: execution.resume,
            invocation: turn.invocation,
        };
        let result = exchange_turn(&mut process, execution.prompt, &context, &mut redactions).await;
        execution.retry.extend_redactions(&redactions);
        result
    }

    async fn open_turn_process(
        &self,
        turn: &CodexTurn<'_>,
        files: std::sync::Arc<ProviderExecutionFiles>,
        retry: &mut ProviderFailureRetry,
    ) -> Result<process::CodexProcess, NodeRunnerError> {
        let mut command = self.command(turn, &files).map_err(|error| {
            match crate::harnesses::native_config::context_error(turn.invocation, "codex", error) {
                NodeRunnerError::DriverDetail(detail) => NodeRunnerError::provider_stopped(detail),
                error => error,
            }
        })?;
        let login = if turn
            .invocation
            .node
            .binding
            .harness_config()
            .is_some_and(is_chatgpt)
        {
            if command.environment.keys().any(|key| auth_conflict(key)) {
                return Err(NodeRunnerError::DriverDetail(
                    "ChatGPT conflicts with a provider credential or endpoint".into(),
                ));
            }
            command.argv.extend([
                "--config".into(),
                "cli_auth_credentials_store=\"ephemeral\"".into(),
            ]);
            Some(
                self.chatgpt
                    .as_ref()
                    .ok_or(NodeRunnerError::Driver)?
                    .login()?,
            )
        } else {
            None
        };
        let network_capability = command
            .environment
            .get("ZEROSHOT_STEERING_CAPABILITY")
            .cloned();
        let mut native_redactions = self
            .apply_permission_default(
                turn.invocation.auxiliary,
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
        crate::native_v2_capsule::provider_process::apply_execution_environment(
            &mut command.environment,
            turn.invocation,
        )?;
        if let Some(hooks) = &self.active_memory {
            hooks.configure_network_environment(
                &mut command.environment,
                turn.invocation,
                network_capability.as_deref().map(Path::new),
            );
        }
        native_redactions.extend(command.environment.get("CODEX_API_KEY").cloned());
        if let Some(login) = &login {
            native_redactions.push(login.token().to_owned());
        }
        retry.extend_redactions(&native_redactions);
        let mut process = open_process(files, command, turn.control).await?;
        process.login = login;
        Ok(process)
    }
}

fn disable_remote_control(environment: &mut BTreeMap<String, String>) {
    const MARKER: &str = "CODEX_INTERNAL_APP_SERVER_REMOTE_CONTROL_DISABLED";
    // Stdio still resolves saved preferences. Windows treats environment names as
    // case-insensitive, so remove aliases before forcing this owned child to stay private.
    environment.retain(|name, _| !name.eq_ignore_ascii_case(MARKER));
    environment.insert(MARKER.to_owned(), "1".to_owned());
}

fn merge_local_environment(
    values: &mut BTreeMap<String, String>,
    declared: &ResolvedEnvironment,
    local: &BTreeMap<String, String>,
) {
    let declared_auth = declared
        .iter()
        .any(|(name, _)| matches!(name.as_str(), "CODEX_API_KEY" | "OPENAI_API_KEY"));
    for (name, value) in local {
        if !declared_auth || !matches!(name.as_str(), "CODEX_API_KEY" | "OPENAI_API_KEY") {
            values.entry(name.clone()).or_insert_with(|| value.clone());
        }
    }
}

struct CodexTurn<'a> {
    invocation: &'a DriverInvocation,
    session: &'a CodexSession,
    control: &'a DriverControl,
    execution: &'a ProviderExecution<'a>,
}

struct CodexTurnExecution<'a> {
    files: std::sync::Arc<ProviderExecutionFiles>,
    resume: Option<&'a str>,
    verify_account: Option<&'a str>,
    prompt: &'a str,
    retry: &'a mut ProviderFailureRetry,
}

struct CodexRunState {
    verify_account: Option<String>,
    response: AgentResponseState,
    retry: ProviderFailureRetry,
}

impl CodexRunState {
    fn new(prompt: String, redactions: Vec<String>) -> Self {
        Self {
            verify_account: None,
            retry: ProviderFailureRetry::new("Codex", prompt.clone(), redactions),
            response: AgentResponseState::new(prompt),
        }
    }

    async fn accept_response(
        &mut self,
        turn: &CodexTurn<'_>,
        response: AgentResponse,
    ) -> Result<Option<WorkerOutcome>, NodeRunnerError> {
        self.retry.report_response(turn.control, &response).await?;
        self.response.accept("Codex", turn.control, response).await
    }
}

enum CodexTurnAdvance {
    Failed {
        hint: Option<RetryHint>,
        diagnostic: String,
        accepted: bool,
        account: Option<String>,
    },
    Response(AgentResponse),
}

impl CodexTurnAdvance {
    fn unclassified(diagnostic: String) -> Self {
        Self::Failed {
            hint: Some(RetryHint::Unclassified),
            diagnostic,
            accepted: true,
            account: None,
        }
    }
}

async fn resolve_codex_output(
    turn: &CodexTurn<'_>,
    output: CodexOutput,
    state: &CodexRunState,
    resumed: bool,
) -> Result<CodexTurnAdvance, NodeRunnerError> {
    let accepted = output.accepted();
    if let Some(reset) = &output.reset {
        return Ok(CodexTurnAdvance::Failed {
            hint: Some(RetryHint::ResetAt(reset.at)),
            diagnostic: output
                .failure_message()
                .unwrap_or("Codex usage exhausted")
                .to_owned(),
            accepted,
            account: Some(reset.account.clone()),
        });
    }
    if let Some(error) = output.rejection() {
        return match error {
            NodeRunnerError::ProviderFailure(hint, diagnostic) if hint != RetryHint::Permanent => {
                Ok(CodexTurnAdvance::Failed {
                    hint: Some(hint),
                    diagnostic,
                    accepted,
                    account: None,
                })
            }
            error => Err(error),
        };
    }
    if let Some(failure) = output.failure_message() {
        if turn.invocation.node.binding.harness_config().is_some() && !output.task_started {
            return Err(NodeRunnerError::DriverDetail(failure.to_owned()));
        }
        // A resumed process that disconnects without a terminal response can use
        // the graph's fresh-session crash attempt. Rejections were handled above.
        let lost_session = resumed
            && accepted
            && output.disconnected()
            && state.verify_account.is_none()
            && !turn.control.provider_tool_seen();
        return Ok(CodexTurnAdvance::Failed {
            hint: (!lost_session).then_some(RetryHint::Unclassified),
            diagnostic: failure.to_owned(),
            accepted: true,
            account: None,
        });
    }
    let response = resolve_agent_response_with_dialect(
        &turn.invocation.response,
        output.final_message()?,
        ProviderSchemaDialect::OpenAiStrict,
        Some(turn.invocation.filepaths(turn.execution.workspace())),
    )?;
    state
        .retry
        .report_correction(
            turn.control,
            &response,
            state.response.corrections_exhausted(),
        )
        .await?;
    if let Some(diagnostic) = turn
        .session
        .missing_required_thread(turn.invocation, &response)
        .await
    {
        return Ok(CodexTurnAdvance::unclassified(diagnostic.to_owned()));
    }
    if matches!(response, AgentResponse::Correction { .. }) {
        turn.control
            .emit(LiveOutput::new(
                LiveOutputStream::System,
                "Codex final output rejected; requesting correction",
            )?)
            .await?;
    }
    Ok(CodexTurnAdvance::Response(response))
}

#[cfg(test)]
#[path = "tests/environment_portable.rs"]
mod environment_tests;
#[cfg(test)]
mod tests;

mod registration;
pub(crate) use registration::registration;
mod access;
