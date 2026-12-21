use super::*;
use openengine_cluster_protocol::{RunSuspension, UnixTimestampMillis};
use std::sync::atomic::AtomicU64;

#[path = "suspension/conversations.rs"]
mod conversations;
#[path = "suspension/publication.rs"]
mod publication;

fn wait_node() -> Value {
    json!({"kind":"verifier","name":"wait","worker":crate::native_v2_wait::WAIT_WORKER_REF,
        "input":crate::native_v2_wait::input_schema().assert_value(),"output":{"kind":"null"},
        "signals":crate::native_v2_wait::signal_labels().assert_value(),
        "diagnostic":crate::native_v2_wait::diagnostic_schema().assert_value(),
        "inputBindings":[{"target":["durationMs"],"value":{"source":"state","path":["durationMs"]}}],
        "writeBindings":[],"attempts":1})
}

async fn waiting(threshold: Option<Duration>) -> (Harness, Arc<AtomicU64>) {
    waiting_duration(threshold, 3 * 24 * 60 * 60 * 1000).await
}

async fn waiting_duration(threshold: Option<Duration>, duration: i64) -> (Harness, Arc<AtomicU64>) {
    let state = json!({"kind":"record","fields":{"durationMs":{"required":true,"type":{"kind":"integer"}}}});
    let graph = graph(
        sequence(
            vec![wait_node(), step("after", 10000), succeed("done")],
            state.clone(),
        ),
        state,
    );
    let mut harness = harness(graph, json!({"durationMs":duration}), FakeDriver::default()).await;
    let (supervisor, _) = super::checkpoint_tests::RecordingCheckpointStore::attach(&harness);
    let clock = Arc::new(AtomicU64::new(1_762_905_600_000));
    let clock_read = clock.clone();
    harness.supervisor = supervisor
        .with_wait_threshold(threshold)
        .with_wall_clock(Arc::new(move || {
            UnixTimestampMillis::new(clock_read.load(Ordering::SeqCst)).assert_value()
        }));
    (harness, clock)
}

async fn wait_active(harness: &Harness) {
    loop {
        if harness
            .supervisor
            .snapshot()
            .await
            .assert_value()
            .active_executions()
            .any(|execution| execution.reference.node.as_str() == "wait")
        {
            return;
        }
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn long_wait_tracks_wall_clock_and_checks_after_machine_sleep() {
    let (harness, clock) = waiting(None).await;
    let task = harness.spawn_drive();
    wait_active(&harness).await;
    clock.fetch_add(2 * 24 * 60 * 60 * 1000, Ordering::SeqCst);
    tokio::time::advance(Duration::from_secs(60)).await;
    assert!(!task.is_finished());
    clock.fetch_add(24 * 60 * 60 * 1000, Ordering::SeqCst);
    tokio::time::advance(Duration::from_secs(60)).await;
    assert!(matches!(
        task.await.assert_value().assert_value(),
        TerminalResult::Succeeded { .. }
    ));
    assert_eq!(harness.driver.starts("wait"), 0);
    assert_eq!(harness.driver.starts("after"), 1);
}

#[tokio::test(start_paused = true)]
async fn threshold_suspends_without_advancing_time() {
    let (harness, clock) = waiting(Some(Duration::from_secs(3600))).await;
    let before = clock.load(Ordering::SeqCst);
    assert!(matches!(
        harness.supervisor.drive().await,
        Err(NativeV2SupervisorError::Suspended)
    ));
    assert_eq!(clock.load(Ordering::SeqCst), before);
    let snapshot = harness.supervisor.snapshot().await.assert_value();
    assert!(
        matches!(snapshot.suspension,Some(RunSuspension::Wait{wait,..}) if wait.due_at.get()==before+3*24*60*60*1000)
    );
    let waiter = snapshot
        .executions
        .values()
        .find(|node| node.reference.node.as_str() == "wait")
        .assert_value();
    assert!(matches!(
        waiter.state,
        crate::v2_run_ledger::NodeState::SuspendedWait { .. }
    ));
    assert!(waiter.outcome().is_none());
    assert_eq!(harness.driver.starts("after"), 0);
}

#[tokio::test(start_paused = true)]
async fn command_interrupts_only_in_place_wait_not_executing_workers() {
    let (harness, _) = waiting(None).await;
    let task = harness.spawn_drive();
    wait_active(&harness).await;
    harness.supervisor.suspend().await.assert_value();
    assert!(matches!(
        task.await.assert_value(),
        Err(NativeV2SupervisorError::Suspended)
    ));
    assert!(matches!(
        harness
            .supervisor
            .snapshot()
            .await
            .assert_value()
            .suspension,
        Some(RunSuspension::Wait { .. })
    ));
}

#[tokio::test(start_paused = true)]
async fn force_stop_cancels_in_place_wait() {
    let (harness, _) = waiting(None).await;
    let task = harness.spawn_drive();
    wait_active(&harness).await;
    harness.supervisor.force_stop().await.assert_value();
    assert!(
        matches!(task.await.assert_value().assert_value(), TerminalResult::Failed{reason,..} if reason.as_str()=="force_stopped")
    );
    assert_eq!(harness.driver.starts("after"), 0);
}

#[tokio::test(start_paused = true)]
async fn suspension_waits_for_entire_parallel_group() {
    let group = json!({"kind":"par","name":"group","state":null_type(),
        "branches":[step("left",10000),step("right",10000)],"join":{"kind":"all"},"promotedStatePaths":[]});
    let mut harness = harness(
        graph(
            sequence(
                vec![group, step("after", 10000), succeed("done")],
                null_type(),
            ),
            null_type(),
        ),
        Value::Null,
        FakeDriver::scripted([
            ("left", vec![super::checkpoint_tests::completed_after(100)]),
            ("right", vec![super::checkpoint_tests::completed_after(200)]),
        ]),
    )
    .await;
    let (supervisor, _) = super::checkpoint_tests::RecordingCheckpointStore::attach(&harness);
    harness.supervisor = supervisor;
    let task = harness.spawn_drive();
    while harness.driver.starts("left") == 0 {
        tokio::task::yield_now().await;
    }
    harness.supervisor.suspend().await.assert_value();
    assert!(matches!(
        task.await.assert_value(),
        Err(NativeV2SupervisorError::Suspended)
    ));
    assert_eq!(harness.driver.starts("right"), 1);
    assert_eq!(harness.driver.starts("after"), 0);
    assert!(
        harness
            .supervisor
            .snapshot()
            .await
            .assert_value()
            .active_executions()
            .next()
            .is_none()
    );
}

#[tokio::test(start_paused = true)]
async fn suspension_waits_for_all_map_waves() {
    let mut harness = harness_with_options(
        super::checkpoint_tests::mapped_waves_graph(),
        json!({"items":["a","b","c","d","e"]}),
        FakeDriver::scripted([(
            "first",
            vec![
                super::checkpoint_tests::completed_after(100),
                super::checkpoint_tests::completed_after(200),
                super::checkpoint_tests::completed_after(300),
                super::checkpoint_tests::completed_after(400),
                super::checkpoint_tests::completed_after(500),
            ],
        )]),
        HarnessOptions {
            max_concurrency: Some(1),
            session_scope: SessionScope::Execution,
            resolver: None,
        },
    )
    .await;
    let (supervisor, _) = super::checkpoint_tests::RecordingCheckpointStore::attach(&harness);
    harness.supervisor = supervisor;
    let task = harness.spawn_drive();
    while harness.driver.starts("first") == 0 {
        tokio::task::yield_now().await;
    }
    harness.supervisor.suspend().await.assert_value();
    assert!(matches!(
        task.await.assert_value(),
        Err(NativeV2SupervisorError::Suspended)
    ));
    assert_eq!(harness.driver.starts("first"), 5);
    assert_eq!(harness.driver.starts("second"), 5);
    assert_eq!(harness.driver.max_active(), 1);
    assert_eq!(harness.driver.starts("after"), 0);
}

#[tokio::test(start_paused = true)]
async fn wait_shorter_than_threshold_stays_in_place() {
    let (harness, clock) = waiting_duration(Some(Duration::from_secs(1)), 999).await;
    let task = harness.spawn_drive();
    wait_active(&harness).await;
    assert!(
        harness
            .supervisor
            .snapshot()
            .await
            .assert_value()
            .suspension
            .is_none()
    );
    clock.fetch_add(999, Ordering::SeqCst);
    tokio::time::advance(Duration::from_secs(60)).await;
    assert!(matches!(
        task.await.assert_value().assert_value(),
        TerminalResult::Succeeded { .. }
    ));
    assert_eq!(harness.driver.starts("after"), 1);
}

#[tokio::test(start_paused = true)]
async fn waits_at_or_above_threshold_suspend_with_original_deadlines() {
    for duration in [1000, 1001] {
        let (harness, clock) = waiting_duration(Some(Duration::from_secs(1)), duration).await;
        let before = clock.load(Ordering::SeqCst);
        assert!(matches!(
            harness.supervisor.drive().await,
            Err(NativeV2SupervisorError::Suspended)
        ));
        assert_eq!(clock.load(Ordering::SeqCst), before);
        let snapshot = harness.supervisor.snapshot().await.assert_value();
        assert!(
            matches!(snapshot.suspension, Some(RunSuspension::Wait { wait, .. }) if wait.due_at.get() == before + duration as u64)
        );
        assert_eq!(harness.driver.starts("after"), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn wait_threshold_survives_ledger_latency_but_elapsed_waits_complete() {
    for (duration, latency) in [(1000, 2), (1001, 2), (1000, 1000), (1000, 1001)] {
        let (mut harness, clock) = waiting_duration(Some(Duration::from_secs(1)), duration).await;
        clock.store(
            crate::native_v2_runner::current_timestamp().get() + 1000,
            Ordering::SeqCst,
        );
        // Each append, including the wait vector, advances the supervisor's wall clock.
        let append_clock = clock.clone();
        harness.supervisor.ledger = Arc::new(harness.ledger.as_ref().clone().with_wall_clock(
            Arc::new(move || {
                UnixTimestampMillis::new(
                    append_clock.fetch_add(latency, Ordering::SeqCst) + latency,
                )
                .assert_value()
            }),
        ));
        let result = tokio::time::timeout(Duration::from_secs(1), harness.supervisor.drive())
            .await
            .assert_value();
        let snapshot = harness.supervisor.snapshot().await.assert_value();
        let tail = harness
            .ledger
            .snapshot_and_tail(&harness.supervisor.run_id, None)
            .await
            .assert_value();
        let (due_at, recorded_at) = tail
            .events
            .iter()
            .find_map(|record| match &record.event {
                RunEvent::Vector { vector } => match vector.content {
                    openengine_cluster_protocol::RunVectorContent::Wait { due_at, .. } => {
                        Some((due_at, record.recorded_at.assert_value()))
                    }
                    _ => None,
                },
                _ => None,
            })
            .assert_value();
        assert_eq!(recorded_at.get(), due_at.get() - duration as u64 + latency);
        if latency < duration as u64 {
            assert!(matches!(result, Err(NativeV2SupervisorError::Suspended)));
            assert!(
                matches!(snapshot.suspension, Some(RunSuspension::Wait { wait, .. }) if wait.due_at == due_at)
            );
            assert_eq!(harness.driver.starts("after"), 0);
        } else {
            assert!(matches!(
                result.assert_value(),
                TerminalResult::Succeeded { .. }
            ));
            assert!(snapshot.suspension.is_none());
            assert_eq!(harness.driver.starts("after"), 1);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn short_parallel_timer_settles_before_long_timer_suspension() {
    let state = json!({"kind":"record","fields":{
        "shortMs":{"required":true,"type":{"kind":"integer"}},
        "longMs":{"required":true,"type":{"kind":"integer"}}
    }});
    let mut short = wait_node();
    short["name"] = json!("short");
    short["inputBindings"][0]["value"]["path"] = json!(["shortMs"]);
    let mut long = wait_node();
    long["inputBindings"][0]["value"]["path"] = json!(["longMs"]);
    let parallel = json!({"kind":"par","name":"timers","state":state,
        "branches":[short,long],"join":{"kind":"all"},"promotedStatePaths":[]});
    let mut harness = harness(
        graph(
            sequence(
                vec![parallel, step("after", 10000), succeed("done")],
                state.clone(),
            ),
            state,
        ),
        json!({"shortMs":999,"longMs":1001}),
        FakeDriver::default(),
    )
    .await;
    let (supervisor, _) = super::checkpoint_tests::RecordingCheckpointStore::attach(&harness);
    let clock = Arc::new(AtomicU64::new(1_762_905_600_000));
    let read = clock.clone();
    harness.supervisor = supervisor
        .with_wait_threshold(Some(Duration::from_secs(1)))
        .with_wall_clock(Arc::new(move || {
            UnixTimestampMillis::new(read.load(Ordering::SeqCst)).assert_value()
        }));
    let task = harness.spawn_drive();
    while harness
        .supervisor
        .snapshot()
        .await
        .assert_value()
        .branches
        .len()
        != 2
    {
        tokio::task::yield_now().await;
    }
    assert!(!task.is_finished());
    assert!(
        harness
            .supervisor
            .snapshot()
            .await
            .assert_value()
            .suspension
            .is_none()
    );
    clock.fetch_add(999, Ordering::SeqCst);
    tokio::time::advance(Duration::from_secs(60)).await;
    assert!(matches!(
        task.await.assert_value(),
        Err(NativeV2SupervisorError::Suspended)
    ));
    let snapshot = harness.supervisor.snapshot().await.assert_value();
    let short = snapshot
        .executions
        .values()
        .find(|execution| execution.reference.node.as_str() == "short")
        .assert_value();
    assert!(short.outcome().is_some());
    assert!(
        matches!(snapshot.suspension, Some(RunSuspension::Wait { wait, .. }) if wait.due_at.get() == clock.load(Ordering::SeqCst) + 2)
    );
    assert_eq!(harness.driver.starts("after"), 0);
}

#[tokio::test(start_paused = true)]
async fn engine_wait_bound_and_immediate_durations_settle_without_provider_work() {
    for duration in [
        -1,
        0,
        crate::native_v2_wait::MAX_WAIT_MILLIS as i64,
        crate::native_v2_wait::MAX_WAIT_MILLIS as i64 + 1,
    ] {
        let (harness, clock) = waiting_duration(None, duration).await;
        let task = harness.spawn_drive();
        if duration == crate::native_v2_wait::MAX_WAIT_MILLIS as i64 {
            wait_active(&harness).await;
            assert!(!task.is_finished());
            clock.fetch_add(duration as u64, Ordering::SeqCst);
            tokio::time::advance(Duration::from_secs(60)).await;
        }
        task.await.assert_value().assert_value();
        let snapshot = harness.supervisor.snapshot().await.assert_value();
        let waiter = snapshot
            .executions
            .values()
            .find(|node| node.reference.node.as_str() == "wait")
            .assert_value();
        assert_eq!(
            matches!(waiter.outcome(), Some(WorkerOutcome::Error { .. })),
            duration > crate::native_v2_wait::MAX_WAIT_MILLIS as i64
        );
        assert_eq!(harness.driver.starts("wait"), 0);
    }
}

#[tokio::test]
async fn mixed_parallel_frontier_batches_worker_starts_in_reducer_order() {
    let state = json!({"kind":"record","fields":{"durationMs":{"required":true,"type":{"kind":"integer"}}}});
    let branches = vec![
        step("a", 10000),
        step("b", 10000),
        wait_node(),
        step("x", 10000),
        step("y", 10000),
    ];
    let par = json!({"kind":"par","name":"parallel","state":state,"branches":branches,"join":{"kind":"all"},"promotedStatePaths":[]});
    let plan = graph(sequence(vec![par, succeed("done")], state.clone()), state);
    let mut harness = harness(plan, json!({"durationMs":0}), FakeDriver::default()).await;
    let clock = AtomicU64::new(crate::native_v2_runner::current_timestamp().get() + 1);
    harness.supervisor.ledger = Arc::new(harness.ledger.as_ref().clone().with_wall_clock(
        Arc::new(move || {
            UnixTimestampMillis::new(clock.fetch_add(1, Ordering::SeqCst)).assert_value()
        }),
    ));
    assert!(matches!(
        harness.supervisor.drive().await.assert_value(),
        TerminalResult::Succeeded { .. }
    ));
    let tail = harness
        .ledger
        .snapshot_and_tail(&harness.supervisor.run_id, None)
        .await
        .assert_value();
    let (order, stamps): (Vec<_>, Vec<_>) = tail
        .events
        .iter()
        .filter_map(|record| {
            if let RunEvent::NodeStarted { reference, .. } = &record.event {
                Some((reference.node.as_str(), record.recorded_at.assert_value()))
            } else {
                None
            }
        })
        .unzip();
    assert_eq!(order, ["a", "b", "wait", "x", "y"]);
    assert_eq!(stamps[0], stamps[1]);
    assert!(stamps[1] < stamps[2] && stamps[2] < stamps[3]);
    assert_eq!(stamps[3], stamps[4]);
}
