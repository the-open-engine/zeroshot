//! Antigravity CLI adapter for native-v2 graph nodes.
//!
//! One adapter serves the `google` lane. Admission has already selected the model, effort,
//! session scope and declared environment for each node. Only the local adapter uses the current
//! user's home, with its saved sign-in and settings.
//!
//! It drives `agy` with stream-json on both pipes, one process per turn, and reads the tool calls
//! from the event stream. Antigravity loads hooks only from its home's and the workspace's
//! configuration. Where the home is the run's own, a hook before each model call hands it the
//! steers and memory lessons selected at the tool calls before. A user's home and workspace are
//! left alone: there, and for whatever no model call took, they are written to stdin when the
//! turn ends, and Antigravity takes them as a further turn.

mod command;
mod conversation;
pub(crate) mod mcp;
mod native_config;
mod permissions;
mod registration;
mod session;
mod transcript;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::json;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::active_memory::hooks::{
    ActiveMemoryHooks, HookInstallation, NextCall, SteerCarrier, SteerRoute, ToolCall, native,
};
use crate::execution::process::ProcessSessionCommand;
use crate::harnesses::adapters::core::stdin_messages::{self, TurnSignal};
use crate::native_v2_capsule::HarnessProcessEnvironment;
use crate::native_v2_capsule::provider_process::{
    ClosedSessionFailure, ProviderAttempt, ProviderExecution, ProviderExecutionFiles,
    ProviderProcessRunners, ProviderTurnFailure, provider_redactions, write_provider_file_below,
    turn::{self as turn_process, ProviderProcessStart},
};
use crate::native_v2_runner::{
    AgentResponse, DriverControl, DriverInvocation, LiveOutput, LiveOutputStream, NodeRunnerError,
    ResponseDelivery, resolve_agent_response_with_delivery,
};
use session::{AntigravityRunState, AntigravitySession};
use transcript::{AntigravityTranscript, TurnEvent};

pub(crate) use registration::registration;

pub(crate) struct AntigravityAdapter {
    executable: String,
    workspace: PathBuf,
    runtime_home: PathBuf,
    /// Current-user home for the built-in local target; `None` for hosted placements.
    local_user_home: Option<PathBuf>,
    base_environment: HarnessProcessEnvironment,
    runners: ProviderProcessRunners,
    local_environment: BTreeMap<String, String>,
    active_memory: Option<Arc<ActiveMemoryHooks>>,
}

crate::active_memory::hooks::impl_active_memory_adapter!(AntigravityAdapter);

struct AntigravityTurn<'a> {
    invocation: &'a DriverInvocation,
    session: &'a AntigravitySession,
    control: &'a DriverControl,
    execution: &'a ProviderExecution<'a>,
    /// Declared and ambient credential values, kept out of everything the turn publishes.
    redactions: &'a [String],
}

/// The sending side of a turn's stdin: the user messages to write, and what stdout reported.
struct StdinFeed {
    messages: UnboundedSender<String>,
    signals: UnboundedSender<TurnSignal>,
    /// What tool calls selected, until a model call takes it or the turn ends.
    next_call: Arc<NextCall>,
}

enum AntigravityTurnAdvance {
    Response(AgentResponse),
    ProviderFailure(ProviderTurnFailure),
}

impl AntigravityAdapter {
    /// Antigravity keeps its settings, sign-in and conversations under the home: the user's own
    /// on a local run, the session's private one elsewhere.
    fn home<'a>(&'a self, files: &'a ProviderExecutionFiles) -> &'a Path {
        self.local_user_home.as_deref().unwrap_or(files.home())
    }

    /// The turn's process, and where its tool calls hold what they select for the next model call.
    fn command(
        &self,
        invocation: &DriverInvocation,
        files: &ProviderExecutionFiles,
        conversation: Option<&str>,
    ) -> Result<(ProcessSessionCommand, Arc<NextCall>), NodeRunnerError> {
        let selected = (invocation.auxiliary && self.local_user_home.is_some())
            || !invocation.node.binding.mcp().is_empty();
        if selected && self.local_user_home.is_none() {
            mcp::install(invocation, files.home())?;
        }
        let next_call = Arc::new(NextCall::default());
        if let Some(conversation) = conversation {
            next_call.open(conversation);
        }
        let mut command = command::command(command::CommandRequest {
            executable: &self.executable,
            invocation,
            files,
            home: if selected {
                files.home()
            } else {
                self.home(files)
            },
            base_environment: &self.base_environment,
            local_environment: &self.local_environment,
            conversation,
        })?;
        // A shared server has already read the user's unfiltered MCP configuration.
        if selected {
            command.argv.push("--no-server".into());
        }
        let Some(memory) = &self.active_memory else {
            return Ok((command, next_call));
        };
        if self.local_user_home.is_some() {
            memory
                .configure_network_command(&mut command, invocation, files.home())
                .map_err(|error| {
                    NodeRunnerError::DriverDetail(format!(
                        "network capability installation failed: {error}"
                    ))
                })?;
        } else {
            let home = files.home();
            let installation = HookInstallation {
                invocation,
                home,
                steers: SteerRoute::NextCall(next_call.clone()),
            };
            memory.configure_with(&mut command, installation, |_, capability| {
                install_hook(home, capability)
            });
        }
        Ok((command, next_call))
    }

    fn redactions(&self, invocation: &DriverInvocation) -> Vec<String> {
        provider_redactions(&invocation.environment, &self.local_environment)
    }

    async fn advance_turn(
        &self,
        turn: &AntigravityTurn<'_>,
        state: &mut AntigravityRunState,
    ) -> Result<AntigravityTurnAdvance, NodeRunnerError> {
        turn.session
            .core
            .ensure_live(ClosedSessionFailure::SessionLost)?;
        let prompt = state.response.prompt().to_owned();
        let result = match self.execute_turn(turn, state, prompt).await? {
            ProviderAttempt::Complete(result) => result,
            ProviderAttempt::Failed(mut failure) => {
                state.observe(failure.session_id.as_deref())?;
                failure.session_id.clone_from(&state.conversation);
                return Ok(AntigravityTurnAdvance::ProviderFailure(failure));
            }
        };
        state.observe(result.session_id.as_deref())?;
        let response = resolve_agent_response_with_delivery(
            &turn.invocation.response,
            &result.message,
            ResponseDelivery::Message,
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
            turn.control
                .emit(LiveOutput::new(
                    LiveOutputStream::System,
                    "Antigravity final output rejected; requesting correction",
                )?)
                .await?;
        }
        Ok(AntigravityTurnAdvance::Response(response))
    }

    async fn execute_turn(
        &self,
        turn: &AntigravityTurn<'_>,
        state: &mut AntigravityRunState,
        prompt: String,
    ) -> Result<ProviderAttempt, NodeRunnerError> {
        let files = match turn.execution.prepare(turn.control).await {
            Ok(files) => files,
            Err(error) => return turn_process::failed_before_start(error, turn.control),
        };
        let mut redactions = turn.redactions.to_vec();
        let mut conversation_home = self.home(&files);
        if let Some(user) = &self.local_user_home
            && (turn.invocation.auxiliary || !turn.invocation.node.binding.mcp().is_empty())
        {
            redactions.extend(mcp::local_profile(turn.invocation, files.home(), user)?);
            if !user.join(".gemini/antigravity-cli").is_dir() {
                conversation_home = files.home();
            }
        }
        if let Some(metadata) = turn
            .session
            .core
            .prepare_conversation(
                Some(conversation::layout(conversation_home)),
                turn.invocation,
                turn.control,
            )
            .await?
        {
            state.conversation = Some(metadata.id);
        }
        let prompt = match &self.active_memory {
            Some(hooks) => {
                hooks
                    .steer_prompt(turn.invocation, turn.control, prompt)
                    .await
            }
            None => prompt,
        };
        // A node fails rather than run on the part of its task Antigravity would keep.
        if prompt.len() > command::MAX_MESSAGE_BYTES {
            return Err(NodeRunnerError::DriverDetail(format!(
                "Antigravity prompt is {} bytes, but Antigravity keeps only the first {} bytes \
                 of a message; shorten the node's instructions or input",
                prompt.len(),
                command::MAX_MESSAGE_BYTES
            )));
        }
        let (mut command, next_call) =
            self.command(turn.invocation, &files, state.conversation.as_deref())?;
        if self.permissive(turn, &files).await? {
            command
                .argv
                .push("--dangerously-skip-permissions".to_owned());
        }
        let mut process = match turn_process::open(files, command, turn.control).await? {
            ProviderProcessStart::Ready(process) => process,
            ProviderProcessStart::Failed(attempt) => return Ok(attempt),
        };
        let (events, reported) = unbounded_channel();
        let (signals, turn_signals) = unbounded_channel();
        let (messages, sent) = unbounded_channel();
        let transcript = AntigravityTranscript::new(redactions)
            .with_control(turn.control)
            .reporting(events);
        let prompt = command::user_message(&prompt);
        let input = turn_process::TurnInput {
            prompt: &prompt,
            live: Some(stdin_messages::live(stdin_messages::LiveTurn {
                messages: sent,
                signals: turn_signals,
                receipts: self
                    .active_memory
                    .clone()
                    .map(|hooks| (hooks, turn.invocation.node.reference.execution.get())),
                encode: command::user_message,
            })),
        };
        let stdin = StdinFeed {
            messages,
            signals,
            next_call,
        };
        let relay = self.relay(turn.invocation, reported, stdin);
        let finish =
            turn_process::finish_live_process(&mut process, input, transcript, turn.control);
        tokio::join!(finish, relay).0
    }

    /// Hands the stdin side of a turn what stdout reported, in that order: a message is written
    /// before its turn's result can close stdin. A steer and a memory lesson selected at a tool
    /// call wait for the next model call. What none took becomes user messages when the turn
    /// ends, which Antigravity takes as a further turn, so the lessons of a turn share one
    /// message. The transcript ends the relay, and with it stdin, when the output has been read.
    async fn relay(
        &self,
        invocation: &DriverInvocation,
        mut reported: UnboundedReceiver<TurnEvent>,
        stdin: StdinFeed,
    ) {
        while let Some(event) = reported.recv().await {
            let input = match event {
                TurnEvent::ToolCall(input) => input,
                TurnEvent::Signal(signal) => {
                    if signal == TurnSignal::Result {
                        let left = stdin.next_call.take();
                        let lessons = Some(left.context.join("\n\n")).filter(|l| !l.is_empty());
                        for message in left.steers.into_iter().chain(lessons) {
                            let _ = stdin.messages.send(message);
                        }
                    }
                    let _ = stdin.signals.send(signal);
                    continue;
                }
            };
            // The next model call may come before this tool call's selection is held.
            if let Some(conversation) = input["session_id"].as_str() {
                stdin.next_call.open(conversation);
            }
            let Some(hooks) = &self.active_memory else {
                continue;
            };
            let call = ToolCall {
                invocation,
                input: &input,
                workspace: &self.workspace,
                steers: SteerCarrier::ShownMessage,
                context_kept: true,
            };
            let (_, delivery) = hooks.tool_delivery(call).await;
            stdin.next_call.hold(delivery);
        }
    }
}

/// Antigravity reads hooks only from configuration such as its home's, here the session's own:
/// before every model call the hook asks the run what that call is to be handed.
fn install_hook(home: &Path, capability: &Path) -> std::io::Result<()> {
    let hooks = json!({"zeroshot":{"PreInvocation":[native::command_handler(capability)?]}});
    let bytes = hooks.to_string();
    write_provider_file_below(home, &[".gemini", "config"], "hooks.json", bytes.as_bytes())
        .map(|_| ())
}

#[cfg(test)]
mod tests;
