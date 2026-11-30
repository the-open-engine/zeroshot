use async_trait::async_trait;
use openengine_cluster_protocol::{RunId, WorkerOutcome};
use tokio::sync::Mutex;

use crate::execution::SessionScope;
use crate::native_v2_capsule::provider_process::{
    ProviderExecution, ProviderFilesystemConfig, ProviderFailure, ProviderFailureRetry,
    ProviderSessionCore, impl_provider_node_session, provider_redactions,
};
use crate::native_v2_contract::{NodeInvocation, NodeRuntimeBinding};
use crate::native_v2_runner::{
    AgentResponse, AgentResponseState, DriverControl, DriverInvocation, NodeDriver, NodeRunnerError,
};

use super::{ClaudeAdapter, ClaudeAttempt, ClaudeTurn, ClaudeTurnAdvance, prompt};

const MISSING_REUSABLE_SESSION: &str =
    "Claude output did not provide a session identifier for reusable session";

pub(super) struct ClaudeSession {
    pub(super) core: ProviderSessionCore,
    pub(super) resume_id: Mutex<Option<String>>,
}

impl ClaudeSession {
    fn new() -> Self {
        Self {
            core: ProviderSessionCore::new(),
            resume_id: Mutex::new(None),
        }
    }
}

impl_provider_node_session!(ClaudeSession);

crate::native_v2_capsule::provider_process::impl_provider_session_factory!(
    ClaudeAdapter,
    ClaudeSession::new(),
    super::conversation::FORMAT
);

#[async_trait]
impl NodeDriver for ClaudeAdapter {
    async fn close_run(&self, run_id: &RunId) {
        self.version_checked_runs.lock().await.remove(run_id);
    }

    async fn run(
        &self,
        invocation: DriverInvocation,
        control: DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        let invocation = self.memory_invocation(invocation);
        let session = crate::native_v2_capsule::provider_process::invocation_session::<
            ClaudeSession,
        >(&invocation)?;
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
        let turn = ClaudeTurn {
            invocation: &invocation,
            session,
            control: &control,
            execution: &execution,
        };
        let mut state = ClaudeRunState::new(
            &invocation,
            session,
            provider_redactions(&invocation.environment, &self.local_environment),
        )
        .await?;
        loop {
            if let Some(outcome) = self
                .advance_run(&turn, &mut state, &control)
                .await
                .map_err(|error| state.retry.redact_error(error))
                .map_err(|error| {
                    crate::harnesses::native_config::context_error(&invocation, "claude", error)
                })?
            {
                retain_session(&invocation.node, session, state.resume_id.as_deref()).await?;
                session
                    .core
                    .record_conversation(session.resume_id.lock().await.clone(), None)
                    .await;
                return Ok(outcome);
            }
        }
    }
}

impl ClaudeAdapter {
    async fn advance_run(
        &self,
        turn: &ClaudeTurn<'_>,
        state: &mut ClaudeRunState,
        control: &DriverControl,
    ) -> Result<Option<WorkerOutcome>, NodeRunnerError> {
        let advance = self.advance_turn(turn, state).await;
        if !matches!(&advance, Ok(ClaudeTurnAdvance::Response(_)))
            && let Some(hooks) = &self.active_memory
        {
            hooks
                .finish_steers(turn.invocation.node.reference.execution.get(), false)
                .await;
        }
        match advance {
            Ok(ClaudeTurnAdvance::Response(response)) => {
                if requires_session(&turn.invocation.node) && state.resume_id.is_none() {
                    state
                        .retry_provider_failure(turn, false, MISSING_REUSABLE_SESSION)
                        .await?;
                }
                state.accept_response(control, response).await
            }
            Ok(ClaudeTurnAdvance::ProviderFailure {
                retryable,
                diagnostic,
            }) => {
                state
                    .retry_provider_failure(turn, retryable, &diagnostic)
                    .await?;
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}

pub(super) struct ClaudeRunState {
    pub(super) resume_id: Option<String>,
    pub(super) response: AgentResponseState,
    pub(super) retry: ProviderFailureRetry,
}

impl ClaudeRunState {
    async fn new(
        invocation: &DriverInvocation,
        session: &ClaudeSession,
        redactions: Vec<String>,
    ) -> Result<Self, NodeRunnerError> {
        let prompt = prompt(invocation)?;
        Ok(Self {
            resume_id: session.resume_id.lock().await.clone(),
            retry: ProviderFailureRetry::new("Claude", prompt.clone(), redactions),
            response: AgentResponseState::new(prompt),
        })
    }

    async fn accept_response(
        &mut self,
        control: &DriverControl,
        response: AgentResponse,
    ) -> Result<Option<WorkerOutcome>, NodeRunnerError> {
        self.retry.report_response(control, &response).await?;
        self.response.accept("Claude", control, response).await
    }

    async fn retry_provider_failure(
        &mut self,
        turn: &ClaudeTurn<'_>,
        retryable: bool,
        detail: &str,
    ) -> Result<(), NodeRunnerError> {
        let prompt = self
            .retry
            .after_failure(
                turn.control,
                ProviderFailure {
                    detail: Some(detail),
                    retryable,
                    has_session: self.resume_id.is_some(),
                },
            )
            .await?;
        self.response.replace_prompt(prompt);
        Ok(())
    }
}

async fn retain_session(
    invocation: &NodeInvocation,
    session: &ClaudeSession,
    observed: Option<&str>,
) -> Result<(), NodeRunnerError> {
    if !requires_session(invocation) {
        return Ok(());
    }
    let observed = observed
        .ok_or_else(|| NodeRunnerError::DriverDetail(MISSING_REUSABLE_SESSION.to_owned()))?;
    let mut retained = session.resume_id.lock().await;
    observe_session(&mut retained, Some(observed))
        .map_err(|detail| NodeRunnerError::DriverDetail(detail.to_owned()))
}

fn requires_session(invocation: &NodeInvocation) -> bool {
    matches!(
        invocation.binding,
        NodeRuntimeBinding::Agent {
            session_scope: SessionScope::NodeInstance,
            ..
        }
    )
}

pub(super) fn attempt_session_id(attempt: &ClaudeAttempt) -> Option<&str> {
    match attempt {
        ClaudeAttempt::Complete(result) => result.session_id.as_deref(),
        ClaudeAttempt::Failed(failure) => failure.session_id.as_deref(),
    }
}

pub(super) fn observe_session(
    retained: &mut Option<String>,
    observed: Option<&str>,
) -> Result<(), &'static str> {
    let Some(observed) = observed else {
        return Ok(());
    };
    match retained.as_deref() {
        Some(existing) if existing != observed => {
            Err("Claude output changed session identifier across turns")
        }
        Some(_) => Ok(()),
        None => {
            *retained = Some(observed.to_owned());
            Ok(())
        }
    }
}
