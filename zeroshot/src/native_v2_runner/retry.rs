//! One recovery budget per agent invocation. Only adapters can turn native evidence into a hint.
use std::time::Duration;

use time::OffsetDateTime;
use tokio::{sync::watch, time::Instant};

use super::{
    DriverControl, DriverInvocation, LiveOutput, LiveOutputStream, NodeDriver, NodeRunnerError,
    WorkerOutcome,
};

const MAX_RETRIES: u8 = 5;
const MAX_DELAY: Duration = Duration::from_secs(60);
const RETRY_ENV: &str = "ZEROSHOT_PROVIDER_RETRY_TIMEOUT";
const RESET_ENV: &str = "ZEROSHOT_SUBSCRIPTION_WAIT_TIMEOUT";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetryHint {
    /// Only a single continuation is safe without a precise cause.
    Unclassified,
    Throttled,
    Transient,
    After(Duration),
    /// Absolute Unix seconds of a verified, blocking subscription window.
    ResetAt(i64),
    Permanent,
}

#[derive(Clone, Copy)]
pub(crate) struct RetrySettings {
    pub(crate) transient: Duration,
    subscription: Duration,
}

impl Default for RetrySettings {
    fn default() -> Self {
        Self {
            transient: Duration::from_secs(300),
            subscription: Duration::from_secs(86_400),
        }
    }
}

impl RetrySettings {
    pub(crate) fn connection_delay(attempt: u8) -> Option<Duration> {
        (attempt < MAX_RETRIES)
            .then(|| backoff(RetryHint::Transient, attempt, getrandom::u32().unwrap_or(0)))
    }

    pub(crate) fn from_env(allow_subscription: bool) -> Self {
        let defaults = Self::default();
        let transient = std::env::var(RETRY_ENV)
            .ok()
            .and_then(|value| duration(&value))
            .filter(|value| !value.is_zero())
            .unwrap_or(defaults.transient);
        let subscription = if allow_subscription {
            match std::env::var(RESET_ENV) {
                Ok(value) if !value.is_empty() => duration(&value).unwrap_or_default(),
                Err(std::env::VarError::NotUnicode(_)) => Duration::ZERO,
                _ => defaults.subscription,
            }
        } else {
            Duration::ZERO
        };
        Self {
            transient,
            subscription,
        }
    }
}

fn duration(value: &str) -> Option<Duration> {
    let (digits, factor) = match value.as_bytes().last()? {
        b's' => (value.strip_suffix('s')?, 1),
        b'm' => (value.strip_suffix('m')?, 60),
        b'h' => (value.strip_suffix('h')?, 3600),
        _ => (value, 1),
    };
    let seconds = digits.parse::<u64>().ok()?.checked_mul(factor)?;
    (seconds <= 30 * 86_400).then(|| Duration::from_secs(seconds))
}

impl NodeRunnerError {
    pub(crate) fn provider_stopped(message: impl Into<String>) -> Self {
        Self::ProviderFailure(RetryHint::Permanent, message.into())
    }
}

/// The driver owns all native retry loops. A separate observer only requests cancellation, so
/// an expired budget still drains process output, reports usage and confirms descendant cleanup.
#[derive(Clone)]
pub(super) struct Recovery {
    settings: RetrySettings,
    state: watch::Sender<State>,
}

#[derive(Clone, Copy)]
struct State {
    last_progress: Instant,
    outage: Option<Instant>,
    attempts: u8,
    waiting_for_reset: bool,
    resumed: bool,
    active_tools: usize,
    tool_seen: bool,
}

impl State {
    fn deadline(self, timeout: Duration) -> Option<Instant> {
        if self.waiting_for_reset || (self.active_tools > 0 && self.outage.is_none()) {
            return None;
        }
        Some(self.outage.unwrap_or(self.last_progress) + timeout)
    }

    fn retry_delay(
        &mut self,
        hint: RetryHint,
        timeout: Duration,
    ) -> Result<Duration, NodeRunnerError> {
        let since = *self.outage.get_or_insert_with(Instant::now);
        if self.attempts >= MAX_RETRIES || (hint == RetryHint::Unclassified && self.attempts != 0) {
            return Err(NodeRunnerError::provider_stopped(
                "provider retry attempts exhausted",
            ));
        }
        let delay = backoff(hint, self.attempts, getrandom::u32().unwrap_or(0));
        if delay >= timeout.saturating_sub(since.elapsed()) {
            return Err(NodeRunnerError::provider_stopped(
                "next provider retry exceeds the retry time budget",
            ));
        }
        self.attempts += 1;
        Ok(delay)
    }
}

fn backoff(hint: RetryHint, attempts: u8, seed: u32) -> Duration {
    if let RetryHint::After(delay) = hint {
        return delay
            .max(Duration::from_secs(1))
            .saturating_add(Duration::from_millis(u64::from(seed % 251)));
    }
    let base = (5_000_u64 << attempts.min(MAX_RETRIES)).min(60_000);
    Duration::from_millis(base * (800 + u64::from(seed % 401)) / 1000).min(MAX_DELAY)
}

impl Recovery {
    pub(super) fn new(settings: RetrySettings) -> Self {
        let state = watch::Sender::new(State {
            last_progress: Instant::now(),
            outage: None,
            attempts: 0,
            waiting_for_reset: false,
            resumed: false,
            active_tools: 0,
            tool_seen: false,
        });
        Self { settings, state }
    }

    async fn expired(&self) {
        let mut updates = self.state.subscribe();
        loop {
            let deadline = updates
                .borrow_and_update()
                .deadline(self.settings.transient);
            tokio::select! {
                biased;
                _ = updates.changed() => {},
                _ = crate::execution::process::wait_for_deadline(deadline) => return,
            }
        }
    }
}

impl DriverControl {
    /// Genuine model output may still be buffered or private. Retry notices never count.
    pub(crate) fn provider_progress(&self) {
        self.recovery.state.send_modify(|state| {
            state.last_progress = Instant::now();
            state.outage = None;
        });
    }

    pub(crate) fn subscription_wait_enabled(&self) -> bool {
        !self.recovery.settings.subscription.is_zero()
            && !self.is_restored_conversation()
            && !self.provider_tool_active()
    }

    pub(crate) fn provider_retrying(&self) {
        self.recovery.state.send_modify(|state| {
            state.outage.get_or_insert_with(Instant::now);
        });
    }

    pub(crate) fn provider_tool_receipt(&self) {
        self.recovery.state.send_modify(|state| {
            state.tool_seen = true;
            state.last_progress = Instant::now();
            state.outage = None;
        });
    }

    pub(crate) fn provider_tool(&self, completed: bool) {
        self.recovery.state.send_modify(|state| {
            state.tool_seen = true;
            state.active_tools = if completed {
                state.active_tools.saturating_sub(1)
            } else {
                state.active_tools.saturating_add(1)
            };
            state.last_progress = Instant::now();
            state.outage = None;
        });
    }

    pub(crate) fn provider_tool_active(&self) -> bool {
        self.recovery.state.borrow().active_tools != 0
    }

    pub(crate) fn provider_tool_seen(&self) -> bool {
        self.recovery.state.borrow().tool_seen
    }

    pub(crate) async fn retry_provider(
        &self,
        provider: &'static str,
        hint: RetryHint,
    ) -> Result<(), NodeRunnerError> {
        if self.is_cancelled() {
            return Err(NodeRunnerError::Cancelled);
        }
        if self.provider_tool_active() || self.is_restored_conversation() {
            return Err(NodeRunnerError::provider_stopped(
                "provider session cannot be safely replayed",
            ));
        }
        if self.recovery.state.borrow().resumed {
            return Err(NodeRunnerError::provider_stopped(
                "provider still unavailable after subscription reset",
            ));
        }
        if let RetryHint::ResetAt(seconds) = hint {
            return self.wait_for_reset(provider, seconds).await;
        }
        if hint == RetryHint::Permanent {
            return Err(NodeRunnerError::provider_stopped(
                "provider rejected the request",
            ));
        }
        let mut state = *self.recovery.state.borrow();
        let delay = state.retry_delay(hint, self.recovery.settings.transient)?;
        self.recovery.state.send_replace(state);
        let label = match hint {
            RetryHint::Unclassified => "provider failed; continuing once".to_owned(),
            _ => {
                let cause = if hint == RetryHint::Throttled {
                    "rate limited"
                } else {
                    "temporarily unavailable"
                };
                format!("{cause} ({}/{MAX_RETRIES})", state.attempts)
            }
        };
        self.wait_for_provider(
            delay,
            format!("{provider} {label}. Retrying in {}ms", delay.as_millis()),
        )
        .await
    }

    async fn wait_for_reset(&self, provider: &str, seconds: i64) -> Result<(), NodeRunnerError> {
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let reset = OffsetDateTime::from_unix_timestamp(seconds).map_err(|_| {
            NodeRunnerError::QuotaExhausted(format!("{provider} supplied an invalid reset time"))
        })?;
        let delay = Duration::from_secs(seconds.saturating_sub(now).max(0) as u64);
        if delay.is_zero() || delay > self.recovery.settings.subscription {
            return Err(NodeRunnerError::QuotaExhausted(format!(
                "{provider} reset at {reset} outside the automatic wait window. Resume after usage is available."
            )));
        }
        self.recovery
            .state
            .send_modify(|state| state.waiting_for_reset = true);
        self.wait_for_provider(
            delay,
            format!("{provider} subscription exhausted. Waiting until {reset} ({delay:?})"),
        )
        .await?;
        self.recovery.state.send_modify(|state| {
            state.waiting_for_reset = false;
            state.resumed = true;
            state.last_progress = Instant::now();
            state.outage = None;
        });
        Ok(())
    }

    async fn wait_for_provider(
        &self,
        delay: Duration,
        message: String,
    ) -> Result<(), NodeRunnerError> {
        let at = openengine_cluster_protocol::UnixTimestampMillis::new(
            super::current_timestamp()
                .get()
                .saturating_add(delay.as_millis() as u64),
        )
        .map_err(|_| NodeRunnerError::provider_stopped("invalid retry time"))?;
        self.emit(LiveOutput::new(
            LiveOutputStream::ProviderRetry(Some(at)),
            message,
        )?)
        .await?;
        let mut cancellation = self.cancellation();
        tokio::select! {
            biased;
            _ = cancellation.cancelled() => Err(NodeRunnerError::Cancelled),
            _ = tokio::time::sleep(delay) => self.emit(LiveOutput::new(
                LiveOutputStream::ProviderRetry(None), "Provider wait finished. Continuing session"
            )?).await,
        }
    }
}

pub(super) async fn run_agent(
    driver: &dyn NodeDriver,
    invocation: DriverInvocation,
    mut control: DriverControl,
) -> Result<WorkerOutcome, NodeRunnerError> {
    let watchdog = control.recovery.clone();
    let mut external = control.cancellation();
    let (cancel, signal) = watch::channel(control.is_cancelled());
    control.cancellation = signal;
    let work = driver.run(invocation, control);
    tokio::pin!(work);
    let expired = tokio::select! {
        biased;
        _ = external.cancelled() => false,
        result = &mut work => return result,
        _ = watchdog.expired() => true,
    };
    cancel.send_replace(true);
    let result = work.await;
    if expired && !matches!(result, Err(NodeRunnerError::CleanupUnconfirmed)) {
        return Err(NodeRunnerError::provider_stopped(format!(
            "provider made no progress for {:?}. Retry budget exhausted",
            watchdog.settings.transient
        )));
    }
    result
}

#[cfg(test)]
mod tests;
