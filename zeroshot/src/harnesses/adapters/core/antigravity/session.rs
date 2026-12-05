use async_trait::async_trait;
use openengine_cluster_protocol::WorkerOutcome;
use tokio::sync::Mutex;

use crate::native_v2_capsule::provider_process::{
    ProviderExecution, ProviderFailure, ProviderFailureRetry, ProviderFilesystemConfig,
    ProviderSessionCore, impl_provider_node_session, invocation_session, reuses_session,
};
use crate::native_v2_runner::{
    AgentResponseState, DriverControl, DriverInvocation, NodeDriver, NodeRunnerError,
};

use super::{AntigravityAdapter, AntigravityTurn, AntigravityTurnAdvance};

pub(super) struct AntigravitySession {
    pub(super) core: ProviderSessionCore,
    /// The conversation Antigravity assigned, continued by every later turn of the session.
    conversation: Mutex<Option<String>>,
}

impl AntigravitySession {
    fn new() -> Self {
        Self {
            core: ProviderSessionCore::new(),
            conversation: Mutex::new(None),
        }
    }
}

impl_provider_node_session!(AntigravitySession);

crate::native_v2_capsule::provider_process::impl_provider_session_factory!(
    AntigravityAdapter,
    AntigravitySession::new(),
    super::conversation::FORMAT
);

pub(super) struct AntigravityRunState {
    pub(super) conversation: Option<String>,
    pub(super) response: AgentResponseState,
    pub(super) retry: ProviderFailureRetry,
}

impl AntigravityRunState {
    /// Antigravity names the conversation in every turn's output. A different name would split
    /// one node session across two conversations.
    pub(super) fn observe(&mut self, reported: Option<&str>) -> Result<(), NodeRunnerError> {
        match (&self.conversation, reported) {
            (Some(known), Some(reported)) if known != reported => {
                Err(NodeRunnerError::DriverDetail(
                    "Antigravity output changed conversation across turns".to_owned(),
                ))
            }
            (None, Some(reported)) => {
                self.conversation = Some(reported.to_owned());
                Ok(())
            }
            _ => Ok(()),
        }
    }

    async fn retry_provider_failure(
        &mut self,
        control: &DriverControl,
        retryable: bool,
        detail: &str,
    ) -> Result<(), NodeRunnerError> {
        let prompt = self
            .retry
            .after_failure(
                control,
                ProviderFailure {
                    detail: Some(detail),
                    retryable,
                    has_session: self.conversation.is_some(),
                },
            )
            .await?;
        self.response.replace_prompt(prompt);
        Ok(())
    }
}

#[async_trait]
impl NodeDriver for AntigravityAdapter {
    async fn run(
        &self,
        invocation: DriverInvocation,
        control: DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        let invocation = self.memory_invocation(invocation);
        let session = invocation_session::<AntigravitySession>(&invocation)?;
        let _turn = session.core.turn.lock().await;
        let execution = ProviderExecution::new(
            ProviderFilesystemConfig {
                runners: self.runners,
                root: &self.runtime_home,
                workspace: &self.workspace,
            },
            &invocation,
            &session.core,
        );
        let redactions = self.redactions(&invocation);
        let turn = AntigravityTurn {
            invocation: &invocation,
            session,
            control: &control,
            execution: &execution,
            redactions: &redactions,
        };
        let prompt = invocation.agent_prompt()?;
        let mut state = AntigravityRunState {
            conversation: session.conversation.lock().await.clone(),
            retry: ProviderFailureRetry::new("Antigravity", prompt.clone(), redactions.clone()),
            response: AgentResponseState::new_for(
                &invocation,
                prompt,
                Some(&self.workspace),
                redactions.clone(),
            ),
        };
        loop {
            let outcome = self
                .advance_run(&turn, &mut state)
                .await
                .map_err(|error| state.retry.redact_error(error))
                .map_err(|error| {
                    crate::harnesses::native_config::context_error(
                        &invocation,
                        "antigravity",
                        error,
                    )
                })?;
            if let Some(outcome) = outcome {
                if reuses_session(&invocation.node.binding) && state.conversation.is_none() {
                    return Err(NodeRunnerError::DriverDetail(
                        "Antigravity output named no conversation for a reusable session"
                            .to_owned(),
                    ));
                }
                session
                    .conversation
                    .lock()
                    .await
                    .clone_from(&state.conversation);
                session
                    .core
                    .record_conversation(state.conversation, None)
                    .await;
                return Ok(outcome);
            }
        }
    }
}

impl AntigravityAdapter {
    async fn advance_run(
        &self,
        turn: &AntigravityTurn<'_>,
        state: &mut AntigravityRunState,
    ) -> Result<Option<WorkerOutcome>, NodeRunnerError> {
        let advance = self.advance_turn(turn, state).await;
        if !matches!(&advance, Ok(AntigravityTurnAdvance::Response(_)))
            && let Some(hooks) = &self.active_memory
        {
            hooks
                .finish_steers(turn.invocation.node.reference.execution.get(), false)
                .await;
        }
        match advance? {
            AntigravityTurnAdvance::Response(response) => {
                state.retry.report_response(turn.control, &response).await?;
                state
                    .response
                    .accept("Antigravity", turn.control, response)
                    .await
            }
            AntigravityTurnAdvance::ProviderFailure {
                retryable,
                diagnostic,
            } => {
                state
                    .retry_provider_failure(turn.control, retryable, &diagnostic)
                    .await?;
                Ok(None)
            }
        }
    }
}
