use super::*;
use crate::native_v2_runner::{ResolvedEnvironment, RetrySettings};
use tokio::time::Instant;

pub(super) enum InitialEnvironment {
    Ready(ResolvedEnvironment),
    Stopped(DispatchResult),
}

impl NativeV2Supervisor {
    pub(super) async fn resolve_initial_environment(
        &self,
        invocation: &NodeInvocation,
        deadline: Option<Instant>,
        cancel: &mut oneshot::Receiver<ExecutionInterrupt>,
    ) -> Result<InitialEnvironment, NativeV2SupervisorError> {
        tokio::select! {
            biased;
            stopped = self.wait_startup_interrupt(deadline, cancel) => {
                Ok(InitialEnvironment::Stopped(stopped))
            }
            result = self.resolve_environment_with_retry(invocation) => result,
        }
    }

    pub(super) fn startup_interrupt(
        &self,
        deadline: Option<Instant>,
        cancel: &mut oneshot::Receiver<ExecutionInterrupt>,
    ) -> Option<DispatchResult> {
        if *self.resolution_stop.borrow()
            || !matches!(cancel.try_recv(), Err(oneshot::error::TryRecvError::Empty))
        {
            return Some(DispatchResult::Interrupted);
        }
        deadline
            .filter(|deadline| *deadline <= Instant::now())
            .map(|_| DispatchResult::TimedOut)
    }

    pub(super) async fn wait_startup_interrupt(
        &self,
        deadline: Option<Instant>,
        cancel: &mut oneshot::Receiver<ExecutionInterrupt>,
    ) -> DispatchResult {
        let mut stopping = self.resolution_stop.subscribe();
        if let Some(stopped) = self.startup_interrupt(deadline, cancel) {
            return stopped;
        }
        tokio::select! {
            biased;
            _ = stopping.changed() => DispatchResult::Interrupted,
            _ = cancel => DispatchResult::Interrupted,
            _ = crate::execution::process::wait_for_deadline(deadline) => DispatchResult::TimedOut,
        }
    }

    async fn resolve_environment_with_retry(
        &self,
        invocation: &NodeInvocation,
    ) -> Result<InitialEnvironment, NativeV2SupervisorError> {
        let deadline = Instant::now() + RetrySettings::from_env(false).transient;
        let mut attempt = 0;
        while Instant::now() < deadline {
            let resolution = self.environment.resolve(&invocation.binding);
            let Ok(result) = tokio::time::timeout_at(deadline, resolution).await else {
                break;
            };
            match result {
                Ok(environment) => return Ok(InitialEnvironment::Ready(environment)),
                Err(RunEnvironmentError::ResolutionUnavailable) => {
                    let Some(delay) = RetrySettings::connection_delay(attempt) else {
                        break;
                    };
                    if Instant::now() + delay >= deadline {
                        break;
                    }
                    self.log_resolution_retry(&invocation.reference, delay)
                        .await?;
                    tokio::time::sleep(delay).await;
                    attempt += 1;
                }
                Err(error) => {
                    return Ok(InitialEnvironment::Stopped(DispatchResult::Completed(Ok(
                        NodeCompletion {
                            reference: invocation.reference.clone(),
                            outcome: resolution_failure(error),
                        },
                    ))));
                }
            }
        }
        Ok(InitialEnvironment::Stopped(DispatchResult::Completed(Err(
            NodeRunnerError::provider_stopped("connection resolution retry budget exhausted"),
        ))))
    }

    async fn log_resolution_retry(
        &self,
        reference: &ExecutionRef,
        delay: Duration,
    ) -> Result<(), NativeV2SupervisorError> {
        self.ledger
            .append(
                &self.run_id,
                vec![RunEvent::SafeLog {
                    diagnostic: None,
                    execution: Some(reference.execution),
                    timestamp: crate::native_v2_runner::current_timestamp(),
                    stream: SafeLogStream::System,
                    line: SafeLogLine::new(format!(
                        "Node {} waiting for connection resolution; retrying in {}ms",
                        reference.node.as_str(),
                        delay.as_millis(),
                    ))?,
                }],
            )
            .await?;
        Ok(())
    }
}

fn resolution_failure(error: RunEnvironmentError) -> WorkerOutcome {
    match error {
        RunEnvironmentError::ResolutionRefused => WorkerOutcome::authentication_refusal(),
        _ => WorkerOutcome::malformed(),
    }
}
