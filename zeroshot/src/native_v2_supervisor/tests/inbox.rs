use super::*;
use crate::native_v2_hosting::{HostedWorkspace, HostedWorkspaceRequest, HostedWorkspaceStorage};
use crate::native_v2_request::inbox::{
    self as inbox, InboxWaitOutcome, InboxWaitSelection, InboxWaitSync, InboxWaitSyncError,
    InboxWaitSyncResult,
};
use crate::native_v2_supervisor::checkpoints::CheckpointError;
use openengine_cluster_protocol::{RunSuspension, UnixTimestampMillis, VectorId};
use std::sync::atomic::AtomicU64;

const CHILD: &str = "018f5e78-7f95-7c22-8d98-3f15af20c991";

#[derive(Default)]
struct Host {
    calls: StdMutex<Vec<InboxWaitSync>>,
    reply: StdMutex<Option<InboxWaitOutcome>>,
    override_response: StdMutex<Option<InboxWaitSyncResult>>,
    revoked: AtomicBool,
    unavailable: AtomicBool,
    exits: StdMutex<Vec<RunRuntimeExit>>,
    timeouts: AtomicBool,
    revoke_after_match: AtomicBool,
}

#[async_trait]
impl HostedWorkspaceStorage for Host {
    fn supports_request_inbox(&self) -> bool {
        true
    }

    async fn sync_inbox_waits(
        &self,
        _: &RunId,
        frontier: &InboxWaitSync,
    ) -> Result<InboxWaitSyncResult, InboxWaitSyncError> {
        // Exercise the actual wire consumers before using these values in lifecycle tests.
        let decoded: InboxWaitSync =
            serde_json::from_value(serde_json::to_value(frontier).assert_value()).assert_value();
        assert_eq!(&decoded, frontier);
        self.calls.lock().assert_value().push(frontier.clone());
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(InboxWaitSyncError::Unavailable);
        }
        if self.revoke_after_match.swap(false, Ordering::SeqCst) {
            assert!(matches!(
                self.reply.lock().assert_value().take(),
                Some(InboxWaitOutcome::Received { .. })
            ));
            self.revoked.store(true, Ordering::SeqCst);
            return Err(InboxWaitSyncError::Unavailable);
        }
        if self.revoked.load(Ordering::SeqCst) && !frontier.active_holds.is_empty() {
            return Err(InboxWaitSyncError::AuthorityRevoked);
        }
        if let Some(response) = self.override_response.lock().assert_value().take() {
            return Ok(response);
        }
        let mut response = self.reply.lock().assert_value();
        // The host owns arbitration. Prefer the registered specific waiter in this fixture.
        let selected = frontier
            .active_holds
            .iter()
            .filter(|hold| match response.as_ref() {
                Some(InboxWaitOutcome::Received { run_id, .. }) => {
                    hold.from_run_id.as_ref().is_none_or(|from| from == run_id)
                }
                _ => true,
            })
            .min_by_key(|hold| {
                (
                    hold.from_run_id.is_none(),
                    hold.entered_at,
                    &hold.occurrence_id,
                )
            });
        let outcomes = frontier
            .active_holds
            .iter()
            .map(|hold| InboxWaitSelection {
                occurrence_id: hold.occurrence_id.clone(),
                outcome: if selected
                    .is_some_and(|selected| selected.occurrence_id == hold.occurrence_id)
                {
                    response.take().unwrap_or_else(|| {
                        if self.timeouts.load(Ordering::SeqCst) {
                            InboxWaitOutcome::Timeout
                        } else {
                            InboxWaitOutcome::Pending
                        }
                    })
                } else {
                    InboxWaitOutcome::Pending
                },
            })
            .collect();
        let result = InboxWaitSyncResult {
            accepted_cut: frontier.ledger_cut,
            outcomes,
        };
        let decoded: InboxWaitSyncResult =
            serde_json::from_value(serde_json::to_value(&result).assert_value()).assert_value();
        assert_eq!(decoded, result);
        Ok(decoded)
    }

    async fn retain_delivery_state(
        &self,
        _: &RunId,
        _: &crate::native_v2_contract::DeliveryCheckpoint,
    ) -> Result<(), CheckpointError> {
        Ok(())
    }
    async fn prepare(
        &self,
        _: HostedWorkspaceRequest<'_>,
    ) -> Result<HostedWorkspace, CheckpointError> {
        Err(std::io::Error::other("unused fixture preparation").into())
    }
}

fn received() -> InboxWaitOutcome {
    InboxWaitOutcome::Received {
        run_id: RunId::new(CHILD),
        request_id: VectorId::new("request-one").assert_value(),
    }
}

fn waiter(name: &str, filtered: bool) -> Value {
    let mut node = inbox::tests::waiter(name);
    if filtered {
        node["inputBindings"] =
            json!([{"target":["fromRunId"],"value":{"source":"state","path":["child"]}}]);
    }
    node
}

fn inbox_graph() -> GraphSpec {
    let state =
        json!({"kind":"record","fields":{"child":{"type":{"kind":"string"},"required":true}}});
    graph(
        sequence(
            vec![
                json!({"kind":"par","name":"parallel","state":state,"branches":[waiter("specific", true),waiter("wildcard", false),step("sibling",10000)],"join":{"kind":"all"},"promotedStatePaths":[]}),
                succeed("done"),
            ],
            state.clone(),
        ),
        state,
    )
}

async fn waiting(graph: GraphSpec) -> (Harness, Arc<Host>, Arc<AtomicU64>) {
    let initial = if graph.initial_input == openengine_cluster_protocol::PayloadType::Null {
        Value::Null
    } else {
        json!({"child":CHILD})
    };
    waiting_with_input(graph, initial, FakeDriver::default()).await
}

async fn waiting_with_input(
    graph: GraphSpec,
    initial: Value,
    driver: FakeDriver,
) -> (Harness, Arc<Host>, Arc<AtomicU64>) {
    let mut harness = harness(graph, initial, driver).await;
    let (supervisor, _) = super::checkpoint_tests::RecordingCheckpointStore::attach(&harness);
    let host = Arc::new(Host::default());
    let clock = Arc::new(AtomicU64::new(1_762_905_600_000));
    let read = clock.clone();
    harness.supervisor = supervisor
        .with_request_inbox(Some(host.clone()))
        .with_wait_threshold(Some(Duration::from_secs(60)))
        .with_wall_clock(Arc::new(move || {
            UnixTimestampMillis::new(read.load(Ordering::SeqCst)).assert_value()
        }));
    (harness, host, clock)
}

#[tokio::test(start_paused = true)]
async fn inbox_map_items_and_loop_visits_get_distinct_durable_occurrences() {
    let state = json!({"kind":"record","fields":{"items":{"required":true,"type":{"kind":"array","items":{"kind":"string"}}}}});
    let mapped = json!({"kind":"map","name":"children","state":state,"maxItems":2,
        "over":{"source":"state","path":["items"]},"promotedStatePaths":[],"body":waiter("mapped",false)});
    let repeated = json!({"kind":"loop","name":"rounds","state":state,"maxIterations":2,
        "until":signal_guard("check","accepted"),"promotedStatePaths":[],
        "body":{"kind":"seq","name":"round","state":state,"promotedStatePaths":[],
            "children":[waiter("repeated",false),verifier("check",10000)]}});
    let checks = ["rejected", "accepted"].map(|signal| Behavior::Complete {
        delay: Duration::ZERO,
        outcome: verifier_outcome(signal),
    });
    let driver = FakeDriver::scripted([("check", checks.into())]);
    let spec = graph(
        sequence(vec![mapped, repeated, succeed("done")], state.clone()),
        state,
    );
    let (harness, host, _) = waiting_with_input(spec, json!({"items":["one","two"]}), driver).await;
    host.timeouts.store(true, Ordering::SeqCst);
    assert!(matches!(
        harness.supervisor.drive().await.assert_value(),
        TerminalResult::Succeeded { .. }
    ));
    {
        let calls = host.calls.lock().assert_value();
        let occurrences: BTreeSet<_> = calls
            .iter()
            .flat_map(|call| call.active_holds.iter().map(|hold| &hold.occurrence_id))
            .collect();
        assert_eq!(occurrences.len(), 4);
        assert_eq!(
            calls[0].active_holds.len(),
            2,
            "map entries must be published together"
        );
    }
    let snapshot = harness.supervisor.snapshot().await.assert_value();
    for name in ["mapped", "repeated"] {
        assert_eq!(
            snapshot
                .executions
                .values()
                .filter(|execution| execution.reference.node.as_str() == name)
                .count(),
            2
        );
    }
}

async fn registered(host: &Host, count: usize) {
    for _ in 0..10000 {
        if host
            .calls
            .lock()
            .assert_value()
            .iter()
            .any(|call| call.active_holds.len() == count)
        {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("frontier was not registered");
}

#[tokio::test(start_paused = true)]
async fn inbox_batches_parallel_waiters_wakes_one_and_keeps_siblings_running() {
    let (harness, host, clock) = waiting(inbox_graph()).await;
    let task = harness.spawn_drive();
    registered(&host, 2).await;
    assert!(
        host.calls
            .lock()
            .assert_value()
            .iter()
            .all(|call| call.active_holds.len() == 2)
    );
    let initial = host.calls.lock().assert_value()[0].clone();
    assert_ne!(
        initial.active_holds[0].occurrence_id,
        initial.active_holds[1].occurrence_id
    );
    for hold in &initial.active_holds {
        assert_eq!(
            hold.due_at.get(),
            clock.load(Ordering::SeqCst) + inbox::DEFAULT_TIMEOUT_MILLIS
        );
        assert_eq!(hold.warm_until.get(), hold.entered_at.get() + 60000);
    }
    assert!(
        !task.is_finished(),
        "a seven-day timeout must stay warm on entry"
    );
    *host.reply.lock().assert_value() = Some(received());
    harness.supervisor.branch_changed.notify_one();
    registered(&host, 1).await;
    let snapshot = harness.supervisor.snapshot().await.assert_value();
    let specific = snapshot
        .executions
        .values()
        .find(|node| node.reference.node.as_str() == "specific")
        .assert_value();
    assert!(
        matches!(specific.outcome(), Some(WorkerOutcome::Verifier { output, signals, .. }) if output == &json!({"runId":CHILD,"requestId":"request-one"}) && signals.values().any(|label| label.as_str() == "received"))
    );
    assert_eq!(harness.driver.starts("sibling"), 1);
    assert!(!task.is_finished());
    *host.reply.lock().assert_value() = Some(InboxWaitOutcome::Timeout);
    harness.supervisor.branch_changed.notify_one();
    assert!(matches!(
        task.await.assert_value().assert_value(),
        TerminalResult::Succeeded { .. }
    ));
    assert!(
        host.calls
            .lock()
            .assert_value()
            .last()
            .assert_value()
            .active_holds
            .is_empty()
    );
    let snapshot = harness.supervisor.snapshot().await.assert_value();
    let wildcard = snapshot
        .executions
        .values()
        .find(|node| node.reference.node.as_str() == "wildcard")
        .assert_value();
    assert!(
        matches!(wildcard.outcome(), Some(WorkerOutcome::Verifier { output, signals, .. }) if output == &json!({}) && signals.values().any(|label| label.as_str() == "timeout"))
    );
}

#[tokio::test(start_paused = true)]
async fn inbox_pending_on_entry_completes_without_a_provider_turn() {
    let spec = graph(
        sequence(
            vec![
                waiter("receive", false),
                step("after", 10000),
                succeed("done"),
            ],
            null_type(),
        ),
        null_type(),
    );
    let (harness, host, _) = waiting(spec).await;
    *host.reply.lock().assert_value() = Some(received());
    assert!(matches!(
        harness.supervisor.drive().await.assert_value(),
        TerminalResult::Succeeded { .. }
    ));
    assert_eq!(harness.driver.starts("receive"), 0);
    assert_eq!(harness.driver.starts("after"), 1);
    let calls = host.calls.lock().assert_value();
    assert_eq!(calls[0].active_holds.len(), 1);
    assert!(
        calls[1].active_holds.is_empty(),
        "retirement precedes later graph work"
    );
}

#[tokio::test(start_paused = true)]
async fn inbox_campaign_example_routes_exact_receipts_and_silence() {
    let graph: GraphSpec = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../docs/assets/request-inbox/campaign.graph.json"
    )))
    .unwrap_or_else(|error| panic!("campaign graph must decode: {error}"));
    let input: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../docs/assets/request-inbox/campaign.input.json"
    )))
    .assert_value();
    for has_question in [false, true] {
        let driver = FakeDriver::scripted([(
            "launch_children",
            vec![Behavior::Complete {
                delay: Duration::ZERO,
                outcome: WorkerOutcome::Verified {
                    output: json!({"children":[{"runId":CHILD},{"runId":"018f5e78-7f95-7c22-8d98-3f15af20c992"}]}),
                    artifacts: Vec::new(),
                },
            }],
        )]);
        let (harness, host, _) = waiting_with_input(graph.clone(), input.clone(), driver).await;
        if has_question {
            *host.reply.lock().assert_value() = Some(received());
        }
        host.timeouts.store(true, Ordering::SeqCst);
        assert!(matches!(
            harness.supervisor.drive().await.assert_value(),
            TerminalResult::Succeeded { .. }
        ));
        assert_eq!(
            harness.driver.starts("inspect_silence"),
            if has_question { 1 } else { 2 }
        );
        assert_eq!(
            harness.driver.starts("answer_question"),
            usize::from(has_question)
        );
        let snapshot = harness.supervisor.snapshot().await.assert_value();
        for answer in snapshot
            .executions
            .values()
            .filter(|node| node.reference.node.as_str() == "answer_question")
        {
            assert_eq!(
                answer.input,
                json!({"target":input["target"],"childRunId":CHILD})
            );
        }
        let received: Vec<_> = snapshot
            .executions
            .values()
            .filter_map(|node| match node.outcome() {
                Some(WorkerOutcome::Verifier {
                    output, signals, ..
                }) if signals.iter().any(|(field, label)| {
                    field.as_str() == "inbox" && label.as_str() == "received"
                }) =>
                {
                    Some(output)
                }
                _ => None,
            })
            .collect();
        assert_eq!(received.len(), usize::from(has_question));
        if has_question {
            assert_eq!(
                received[0],
                &json!({"runId":CHILD,"requestId":"request-one"})
            );
        }
        assert!(
            host.calls
                .lock()
                .assert_value()
                .iter()
                .flat_map(|call| &call.active_holds)
                .all(|hold| hold.due_at.get() - hold.entered_at.get() == 120000)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn inbox_suspension_and_restore_preserve_the_entire_original_frontier() {
    let spec = inbox_graph();
    let (harness, host, clock) = waiting(spec.clone()).await;
    let task = harness.spawn_drive();
    registered(&host, 2).await;
    let original = host.calls.lock().assert_value()[0].active_holds.clone();
    clock.fetch_add(60000, Ordering::SeqCst);
    harness.supervisor.branch_changed.notify_one();
    assert!(matches!(
        task.await.assert_value(),
        Err(NativeV2SupervisorError::Suspended)
    ));
    let snapshot = harness.supervisor.snapshot().await.assert_value();
    assert!(matches!(
        snapshot.suspension,
        Some(RunSuspension::Inbox { .. })
    ));
    let history = continuation_history(&snapshot).assert_value();
    assert_eq!(
        history
            .iter()
            .filter(
                |execution| execution.branch.as_ref().is_some_and(|branch| matches!(
                    branch.suspension,
                    Some(RunSuspension::Inbox { .. })
                ))
            )
            .count(),
        2
    );
    let (restored, restored_host, restored_clock) = waiting(spec).await;
    restored_clock.store(clock.load(Ordering::SeqCst), Ordering::SeqCst);
    restored
        .ledger
        .append(
            &restored.supervisor.run_id,
            history
                .into_iter()
                .map(|execution| RunEvent::PriorExecution { execution })
                .collect(),
        )
        .await
        .assert_value();
    *restored_host.reply.lock().assert_value() = Some(received());
    assert!(matches!(
        restored.supervisor.drive().await,
        Err(NativeV2SupervisorError::Suspended)
    ));
    let calls = restored_host.calls.lock().assert_value();
    assert_eq!(calls[0].active_holds, original);
    assert_eq!(calls.last().assert_value().active_holds.len(), 1);
    assert_eq!(harness.driver.starts("sibling"), 1);
    assert_eq!(restored.driver.starts("sibling"), 0);
}

#[tokio::test(start_paused = true)]
async fn inbox_parallel_join_retires_wait_before_draining_cancelled_workers() {
    let winner = Arc::new(tokio::sync::Barrier::new(2));
    let sibling = Arc::new(tokio::sync::Barrier::new(2));
    let cancelled = Arc::new(tokio::sync::Notify::new());
    let cleanup = Arc::new(tokio::sync::Notify::new());
    let driver = FakeDriver::scripted([
        ("winner", vec![Behavior::Together(winner.clone())]),
        ("sibling", vec![Behavior::Together(sibling.clone())]),
        (
            "loser",
            vec![Behavior::DelayedCancellation {
                cancelled: cancelled.clone(),
                cleanup: cleanup.clone(),
            }],
        ),
    ]);
    let spec = graph(
        sequence(
            vec![
                json!({"kind":"par","name":"outer","state":null_type(),
                    "join":{"kind":"all"},"promotedStatePaths":[],"branches":[
                        {"kind":"par","name":"race","state":null_type(),
                            "join":{"kind":"any"},"promotedStatePaths":[],
                            "branches":[waiter("retired",false),step("loser",10000),step("winner",10000)]},
                        step("sibling",10000)]}),
                waiter("later", false),
                succeed("done"),
            ],
            null_type(),
        ),
        null_type(),
    );
    let (harness, host, _) = waiting_with_input(spec, Value::Null, driver).await;
    let task = harness.spawn_drive();
    registered(&host, 1).await;
    winner.wait().await;
    cancelled.notified().await;
    let during_cleanup = harness.supervisor.snapshot().await.assert_value();
    let frontier = host
        .calls
        .lock()
        .assert_value()
        .last()
        .assert_value()
        .clone();

    // Publish against the host's last acknowledged frontier while cleanup is blocked.
    // An obsolete registration consumes the question immediately; otherwise it stays pending
    // for the next waiter. Drain all fixture work before asserting either result.
    let consumed_by_retired_wait = !frontier.active_holds.is_empty();
    if !consumed_by_retired_wait {
        *host.reply.lock().assert_value() = Some(received());
    }
    host.timeouts.store(true, Ordering::SeqCst);
    cleanup.notify_one();
    sibling.wait().await;
    let terminal = task.await.assert_value().assert_value();
    assert!(matches!(terminal, TerminalResult::Succeeded { .. }));
    assert!(
        !consumed_by_retired_wait,
        "retired wait consumed the question during cleanup"
    );
    assert_eq!(during_cleanup.inbox_frontier_cut, Some(frontier.ledger_cut));
    assert_eq!(
        during_cleanup.inbox_acknowledged_cut,
        Some(frontier.ledger_cut)
    );
    assert!(during_cleanup.executions.values().any(|node| {
        node.reference.node.as_str() == "retired" && matches!(node.state, NodeState::Voided { .. })
    }));
    assert!(during_cleanup.executions.values().any(|node| {
        node.reference.node.as_str() == "sibling" && matches!(node.state, NodeState::Active)
    }));
    let snapshot = harness.supervisor.snapshot().await.assert_value();
    assert!(snapshot.executions.values().any(|node| {
        node.reference.node.as_str() == "later"
            && matches!(&node.state, NodeState::Completed { outcome, .. }
                if outcome == &inbox::outcome(&received()).assert_value())
    }));
}

#[async_trait]
impl RunRuntimeCleanup for Host {
    async fn cleanup(&self, exit: RunRuntimeExit) -> Result<(), RuntimeCleanupUnavailable> {
        self.exits.lock().assert_value().push(exit);
        Ok(())
    }
}

#[tokio::test(start_paused = true)]
async fn inbox_outage_during_stop_releases_runtime_and_keeps_retirement_pending() {
    let (mut harness, host, _) = waiting(inbox_graph()).await;
    harness.supervisor.runtime_cleanup = Some(host.clone());
    let mut active = dispatch_initial(&harness).await;
    let supervisor = &harness.supervisor;
    supervisor.publish_inbox_frontier().await.assert_value();
    supervisor.force_stop().await.assert_value();
    supervisor.drain_failed_tasks(&mut active.tasks).await;
    host.unavailable.store(true, Ordering::SeqCst);
    assert!(matches!(
        supervisor
            .cleanup_runtime(RunRuntimeExit::ForceStopped)
            .await,
        Err(NativeV2SupervisorError::InboxSync(
            InboxWaitSyncError::Unavailable
        ))
    ));
    assert_eq!(
        *host.exits.lock().assert_value(),
        [RunRuntimeExit::ForceStopped]
    );
    let pending = supervisor.snapshot().await.assert_value();
    assert!(pending.inbox_retired);
    assert_ne!(pending.inbox_frontier_cut, pending.inbox_acknowledged_cut);
    host.unavailable.store(false, Ordering::SeqCst);
    supervisor.retire_inbox_frontier().await.assert_value();
    let synced = supervisor.snapshot().await.assert_value();
    assert_eq!(synced.inbox_acknowledged_cut, pending.inbox_frontier_cut);
}

#[tokio::test(start_paused = true)]
async fn inbox_empty_barrier_retries_the_identical_cut_after_a_lost_acknowledgment() {
    let (harness, host, _) = waiting(inbox_graph()).await;
    let mut active = dispatch_initial(&harness).await;
    harness
        .supervisor
        .publish_inbox_frontier()
        .await
        .assert_value();
    let snapshot = harness.supervisor.snapshot().await.assert_value();
    let voids = snapshot
        .executions
        .values()
        .filter(|node| matches!(node.state, NodeState::SuspendedInbox { .. }))
        .map(|node| RunEvent::ExecutionVoided {
            reference: node.reference.clone(),
            reason: ExecutionVoidReason::ParallelJoin,
        })
        .collect();
    harness
        .ledger
        .append(&harness.supervisor.run_id, voids)
        .await
        .assert_value();
    host.unavailable.store(true, Ordering::SeqCst);
    assert!(matches!(
        harness.supervisor.publish_inbox_frontier().await,
        Err(NativeV2SupervisorError::InboxSync(
            InboxWaitSyncError::Unavailable
        ))
    ));
    let cut = harness
        .supervisor
        .snapshot()
        .await
        .assert_value()
        .inbox_frontier_cut
        .assert_value();
    host.unavailable.store(false, Ordering::SeqCst);
    harness
        .supervisor
        .publish_inbox_frontier()
        .await
        .assert_value();
    assert!(
        host.calls
            .lock()
            .assert_value()
            .iter()
            .filter(|call| call.active_holds.is_empty())
            .all(|call| call.ledger_cut == cut)
    );
    let calls = host.calls.lock().assert_value().len();
    harness
        .supervisor
        .publish_inbox_frontier()
        .await
        .assert_value();
    assert_eq!(
        host.calls.lock().assert_value().len(),
        calls,
        "acknowledged empty frontiers do not poll"
    );
    harness.supervisor.force_stop().await.assert_value();
    harness
        .supervisor
        .drain_failed_tasks(&mut active.tasks)
        .await;
}

#[tokio::test(start_paused = true)]
async fn inbox_stale_or_partial_host_results_never_complete_a_branch() {
    let (harness, host, _) = waiting(inbox_graph()).await;
    let mut active = dispatch_initial(&harness).await;
    let snapshot = harness.supervisor.snapshot().await.assert_value();
    let cut = snapshot.inbox_frontier_cut.assert_value();
    assert!(cursor_sequence(&snapshot.cursor).assert_value() > cut);
    let holds = inbox::active_holds(&snapshot);
    let selections: Vec<_> = holds
        .iter()
        .map(|hold| InboxWaitSelection {
            occurrence_id: hold.occurrence_id.clone(),
            outcome: received(),
        })
        .collect();
    *host.override_response.lock().assert_value() = Some(InboxWaitSyncResult {
        accepted_cut: cut - 1,
        outcomes: selections.clone(),
    });
    assert!(
        harness
            .supervisor
            .publish_inbox_frontier()
            .await
            .assert_value()
    );
    let snapshot = harness.supervisor.snapshot().await.assert_value();
    assert!(snapshot.inbox_frontier_cut.assert_value() > cut);
    for outcomes in [selections[..1].to_vec(), selections] {
        *host.override_response.lock().assert_value() = Some(InboxWaitSyncResult {
            accepted_cut: snapshot.inbox_frontier_cut.assert_value(),
            outcomes,
        });
        assert!(matches!(
            harness.supervisor.publish_inbox_frontier().await,
            Err(NativeV2SupervisorError::InboxSync(
                InboxWaitSyncError::InvalidResponse
            ))
        ));
    }
    let snapshot = harness.supervisor.snapshot().await.assert_value();
    assert_eq!(inbox::active_holds(&snapshot), holds);
    assert!(
        snapshot
            .executions
            .values()
            .all(|node| node.outcome().is_none())
    );
    assert!(
        !serde_json::to_string(&snapshot)
            .assert_value()
            .contains("request-one")
    );
    harness.supervisor.force_stop().await.assert_value();
    harness
        .supervisor
        .drain_failed_tasks(&mut active.tasks)
        .await;
}

#[tokio::test(start_paused = true)]
async fn inbox_revocation_fails_the_verifier_without_output_or_timeout() {
    assert_revocation(false).await;
}

#[tokio::test(start_paused = true)]
async fn inbox_lost_match_response_rechecks_authority_before_disclosing_ids() {
    assert_revocation(true).await;
}

async fn assert_revocation(after_match: bool) {
    let spec = graph(
        sequence(vec![waiter("receive", false), succeed("done")], null_type()),
        null_type(),
    );
    let (harness, host, _) = waiting(spec).await;
    if after_match {
        *host.reply.lock().assert_value() = Some(received());
        host.revoke_after_match.store(true, Ordering::SeqCst);
    } else {
        host.revoked.store(true, Ordering::SeqCst);
    }
    assert!(matches!(
        harness.supervisor.drive().await.assert_value(),
        TerminalResult::Failed { .. }
    ));
    let snapshot = harness.supervisor.snapshot().await.assert_value();
    let node = snapshot
        .executions
        .values()
        .find(|node| node.reference.node.as_str() == "receive")
        .assert_value();
    assert!(matches!(node.outcome(), Some(WorkerOutcome::Error { .. })));
    let text = serde_json::to_string(&snapshot).assert_value();
    assert!(!text.contains("request-one") && !text.contains(CHILD));
    assert_eq!(
        host.calls
            .lock()
            .assert_value()
            .iter()
            .filter(|call| !call.active_holds.is_empty())
            .count(),
        if after_match { 2 } else { 1 }
    );
}
