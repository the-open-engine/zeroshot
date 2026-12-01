//! Antigravity CLI adapter for native-v2 graph nodes.
//!
//! One adapter serves the `google` lane. Admission has already selected the model, effort,
//! session scope and declared environment for each node. Only the local adapter uses the current
//! user's home, with its saved sign-in and settings.
//!
//! It drives `agy` with stream-json on both pipes: one process per turn, the prompt as the first
//! stdin message, then each steer selected at a tool call and, when a turn ends, that turn's
//! memory lessons as one message. Antigravity loads hooks only from its user and project
//! configuration, which a run never writes, so the adapter reads the tool calls from the event
//! stream instead.

mod command;
mod conversation;
mod native_config;
mod permissions;
mod registration;
mod session;
mod transcript;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::active_memory::hooks::{ActiveMemoryHooks, SteerCarrier, ToolCall};
use crate::execution::process::ProcessSessionCommand;
use crate::harnesses::adapters::core::stdin_messages::{self, TurnSignal};
use crate::native_v2_capsule::HarnessProcessEnvironment;
use crate::native_v2_capsule::provider_process::{
    ClosedSessionFailure, ProviderAttempt, ProviderExecution, ProviderExecutionFiles,
    ProviderProcessRunners, provider_redactions,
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
}

enum AntigravityTurnAdvance {
    Response(AgentResponse),
    ProviderFailure { retryable: bool, diagnostic: String },
}

impl AntigravityAdapter {
    /// Antigravity keeps its settings, sign-in and conversations under the home: the user's own
    /// on a local run, the session's private one elsewhere.
    fn home<'a>(&'a self, files: &'a ProviderExecutionFiles) -> &'a Path {
        self.local_user_home.as_deref().unwrap_or(files.home())
    }

    fn command(
        &self,
        invocation: &DriverInvocation,
        files: &ProviderExecutionFiles,
        conversation: Option<&str>,
    ) -> Result<ProcessSessionCommand, NodeRunnerError> {
        let mut command = command::command(command::CommandRequest {
            executable: &self.executable,
            invocation,
            files,
            home: self.home(files),
            base_environment: &self.base_environment,
            local_environment: &self.local_environment,
            conversation,
        })?;
        if let Some(memory) = &self.active_memory {
            memory
                .configure_network_command(&mut command, invocation, files.home())
                .map_err(|error| {
                    NodeRunnerError::DriverDetail(format!(
                        "network capability installation failed: {error}"
                    ))
                })?;
        }
        Ok(command)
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
            ProviderAttempt::Failed(failure) => {
                state.observe(failure.session_id.as_deref())?;
                return Ok(AntigravityTurnAdvance::ProviderFailure {
                    retryable: failure.retryable,
                    diagnostic: failure.diagnostic,
                });
            }
        };
        state.observe(result.session_id.as_deref())?;
        let response = resolve_agent_response_with_delivery(
            &turn.invocation.response,
            &result.message,
            ResponseDelivery::Message,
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
        if let Some(metadata) = turn
            .session
            .core
            .prepare_conversation(
                Some(conversation::layout(self.home(&files))),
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
        let mut command = self.command(turn.invocation, &files, state.conversation.as_deref())?;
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
        let transcript = AntigravityTranscript::new(turn.redactions.to_vec()).reporting(events);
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
        let relay = self.relay(turn.invocation, reported, StdinFeed { messages, signals });
        let finish =
            turn_process::finish_live_process(&mut process, input, transcript, turn.control);
        tokio::join!(finish, relay).0
    }

    /// Hands the stdin side of a turn what stdout reported, in that order: a message is written
    /// before its turn's result can close stdin. A steer and a memory lesson selected at a tool
    /// call become user messages. Antigravity takes one when the turn in progress has ended, as
    /// a further turn, so the lessons of a turn share one message. The transcript ends the
    /// relay, and with it stdin, when the output has been read.
    async fn relay(
        &self,
        invocation: &DriverInvocation,
        mut reported: UnboundedReceiver<TurnEvent>,
        stdin: StdinFeed,
    ) {
        let mut lessons = Vec::new();
        while let Some(event) = reported.recv().await {
            let input = match event {
                TurnEvent::ToolCall(input) => input,
                TurnEvent::Signal(signal) => {
                    if signal == TurnSignal::Result && !lessons.is_empty() {
                        let _ = stdin
                            .messages
                            .send(std::mem::take(&mut lessons).join("\n\n"));
                    }
                    let _ = stdin.signals.send(signal);
                    continue;
                }
            };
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
            if !delivery.steer.is_empty() {
                let _ = stdin.messages.send(delivery.steer);
            }
            if !delivery.context.is_empty() {
                lessons.push(delivery.context);
            }
        }
    }
}

#[cfg(test)]
mod tests;
