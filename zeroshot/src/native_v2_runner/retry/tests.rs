use std::sync::Arc;
use async_trait::async_trait;
use openengine_cluster_testkit::assertions::AssertValue;

use super::*;
use crate::native_v2_runner::{
    NativeNodeRunner, NodeRunner,
    test_support::{admitted, control, control_with_capacity, request, FakeFactory},
};

#[test]
fn bounded_host_durations() {
    assert_eq!(duration("5m"), Some(Duration::from_secs(300)));
    assert_eq!(duration("24h"), Some(Duration::from_secs(86_400)));
    assert_eq!(duration("0"), Some(Duration::ZERO));
    assert_eq!(duration("81s"), Some(Duration::from_secs(81)));
    for input in ["5 minutes", "3d", "20ms", "9999999999999999999h", "-1", ""] {
        assert!(duration(input).is_none());
    }
}

#[test]
fn jitter_is_bounded_and_never_shortens_a_provider_delay() {
    for seed in [0, 200, 400, u32::MAX] {
        for (attempt, base) in [5, 10, 20, 40, 60].into_iter().enumerate() {
            let delay = backoff(RetryHint::Throttled, attempt as u8, seed);
            assert!((base * 800..=base * 1200).contains(&delay.as_millis()));
            assert!(delay <= MAX_DELAY);
        }
        let minimum = Duration::from_secs(90);
        assert!(backoff(RetryHint::After(minimum), 0, seed) >= minimum);
    }
}

#[tokio::test(start_paused = true)]
async fn attempts_are_local_and_both_budgets_are_finite() {
    let (_cancel, first, _logs) = control_with_capacity(16);
    let (_other_cancel, second, _other_logs) = control();
    for _ in 0..MAX_RETRIES {
        first
            .retry_provider("test", RetryHint::Throttled)
            .await
            .assert_value();
    }
    let stopped = first.retry_provider("test", RetryHint::Transient).await;
    assert!(matches!(
        stopped,
        Err(NodeRunnerError::ProviderFailure(RetryHint::Permanent, _))
    ));
    second.provider_retrying();
    tokio::time::advance(Duration::from_secs(299)).await;
    second.provider_retrying();
    assert!(
        second
            .retry_provider("test", RetryHint::Transient)
            .await
            .is_err()
    );
    assert_eq!(second.recovery.state.borrow().attempts, 0);
}

#[tokio::test(start_paused = true)]
async fn quota_wait_uses_its_own_ceiling_and_resumes_only_once() {
    let (_cancel, control, _logs) = control_with_capacity(4);
    let now = OffsetDateTime::now_utc().unix_timestamp();
    let start = Instant::now();
    for reset in [0, now - 1, now + 90_000, i64::MAX] {
        let result = control
            .retry_provider("test", RetryHint::ResetAt(reset))
            .await;
        assert!(matches!(result, Err(NodeRunnerError::QuotaExhausted(_))));
    }
    assert!(start.elapsed().is_zero());
    control.provider_retrying();
    tokio::select! {
        result = control.retry_provider("test", RetryHint::ResetAt(now + 3600)) => result.assert_value(),
        _ = control.recovery.expired() => panic!("ordinary retry deadline interrupted subscription wait"),
    }
    assert!((3599..=3601).contains(&start.elapsed().as_secs()));
    for hint in [RetryHint::ResetAt(now + 7200), RetryHint::Throttled] {
        assert!(control.retry_provider("test", hint).await.is_err());
    }
}

#[tokio::test(start_paused = true)]
async fn cancellation_interrupts_short_and_long_waits() {
    let reset = OffsetDateTime::now_utc().unix_timestamp() + 3600;
    for hint in [RetryHint::ResetAt(reset), RetryHint::Throttled] {
        let (cancel, control, mut logs) = control();
        let trigger = async {
            logs.recv().await.assert_value();
            cancel.send_replace(true);
        };
        let start = Instant::now();
        let (result, ()) = tokio::join!(control.retry_provider("test", hint), trigger);
        assert_eq!(result, Err(NodeRunnerError::Cancelled));
        assert!(start.elapsed().is_zero());
    }
}

#[tokio::test(start_paused = true)]
async fn tool_time_is_exempt_and_unsettled_work_blocks_continuation() {
    let (_cancel, control, _logs) = control();
    control.provider_tool(false);
    control.provider_tool(false);
    control.provider_tool(true);
    assert!(
        control
            .retry_provider("test", RetryHint::Transient)
            .await
            .is_err()
    );
    let watchdog = control.recovery.expired();
    tokio::pin!(watchdog);
    assert!(
        tokio::time::timeout(Duration::from_secs(7200), &mut watchdog)
            .await
            .is_err()
    );
    control.provider_tool(true);
    let start = Instant::now();
    watchdog.await;
    assert_eq!(start.elapsed(), Duration::from_secs(300));
}

#[tokio::test(start_paused = true)]
async fn explicit_provider_outage_expires_even_while_a_tool_is_open() {
    let (_cancel, control, _logs) = control();
    control.provider_tool(false);
    control.provider_retrying();
    let start = Instant::now();
    control.recovery.expired().await;
    assert_eq!(start.elapsed(), Duration::from_secs(300));
}

struct Probe;

#[async_trait]
impl NodeDriver for Probe {
    async fn run(
        &self,
        invocation: DriverInvocation,
        mut control: DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        match invocation.node.reference.node.as_str() {
            "worker" => {
                control.cancelled().await;
                tokio::time::sleep(Duration::from_secs(2)).await;
                Err(NodeRunnerError::Cancelled)
            }
            "worker1" => {
                control.cancelled().await;
                Err(NodeRunnerError::CleanupUnconfirmed)
            }
            _ => {
                let reset = OffsetDateTime::now_utc().unix_timestamp() + 7200;
                control
                    .retry_provider("test", RetryHint::ResetAt(reset))
                    .await?;
                Ok(WorkerOutcome::Verified {
                    output: serde_json::Value::Null,
                    artifacts: vec![],
                })
            }
        }
    }
}

fn probe_runner() -> NativeNodeRunner {
    NativeNodeRunner::new(
        &admitted(),
        Arc::new(Probe),
        Arc::new(FakeFactory::default()),
    )
    .assert_value()
}

#[tokio::test(start_paused = true)]
async fn watchdog_cancels_then_awaits_cleanup_and_preserves_quarantine() {
    for node in ["worker", "worker1"] {
        let runner = probe_runner();
        let start = Instant::now();
        let result = runner
            .start(request("run", node, (1, 1)))
            .await
            .assert_value()
            .completion()
            .await;
        if node == "worker" {
            assert!(matches!(
                result,
                Err(NodeRunnerError::ProviderFailure(RetryHint::Permanent, _))
            ));
            assert_eq!(start.elapsed(), Duration::from_secs(302));
        } else {
            assert_eq!(result, Err(NodeRunnerError::CleanupUnconfirmed));
            assert_eq!(start.elapsed(), Duration::from_secs(300));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn hosted_and_auxiliary_turns_never_sleep_until_reset() {
    let runner = probe_runner();
    let auxiliary = runner.auxiliary_factory().fork(&admitted()).assert_value();
    let hosted = runner.clone().with_subscription_wait(false);
    let start = Instant::now();
    for restricted in [&hosted as &dyn NodeRunner, auxiliary.as_ref()] {
        let result = restricted
            .start(request("run", "worker2", (1, 1)))
            .await
            .assert_value()
            .completion()
            .await;
        assert!(matches!(result, Err(NodeRunnerError::QuotaExhausted(_))));
    }
    assert!(start.elapsed().is_zero());
    runner
        .start(request("run", "worker2", (2, 2)))
        .await
        .assert_value()
        .completion()
        .await
        .assert_value();
    assert!((7199..=7201).contains(&start.elapsed().as_secs()));
}
