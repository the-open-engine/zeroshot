use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use crate::v2_run_ledger::steering;
use openengine_cluster_testkit::assertions::AssertValue;
use crate::active_memory::hooks::{
    ActiveMemoryHooks,
    tests::{invocation, steer_record},
};

// How the wrapped ledger handles the next steer receipt write.
#[derive(Clone, Copy, PartialEq)]
enum Receipt {
    // Fails at once.
    Fail,
    // Starts, then waits for the test's release, then commits: a write that is already
    // under way when its caller gives up.
    HeldCommit,
    // Starts, then waits for the test's release, then fails without committing.
    HeldFail,
}

// Each page is legal and timely, but the complete record takes longer than a callback.
struct SlowPages {
    ledger: Arc<dyn RunLedger>,
    reads: Mutex<Vec<Option<Cursor>>>,
    fail_next_read: AtomicBool,
    next_receipt: Mutex<Option<Receipt>>,
    receipt: PublicationGate,
    publication: Option<Arc<PublicationGate>>,
}
#[derive(Default)]
struct PublicationGate {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}
#[async_trait::async_trait]
impl RunLedger for SlowPages {
    async fn create_or_get(
        &self,
        request: crate::v2_run_ledger::CreateRun,
    ) -> Result<crate::v2_run_ledger::CreateRunOutcome, RunLedgerError> {
        self.ledger.create_or_get(request).await
    }
    async fn get(
        &self,
        run: &RunId,
    ) -> Result<Option<crate::v2_run_ledger::StoredRun>, RunLedgerError> {
        self.ledger.get(run).await
    }
    async fn get_by_submission_key(
        &self,
        key: &openengine_cluster_protocol::IdempotencyKey,
    ) -> Result<Option<crate::v2_run_ledger::StoredRun>, RunLedgerError> {
        self.ledger.get_by_submission_key(key).await
    }
    async fn list(&self) -> Result<Vec<crate::v2_run_ledger::RunSummary>, RunLedgerError> {
        self.ledger.list().await
    }
    async fn append(
        &self,
        run: &RunId,
        events: Vec<RunEvent>,
    ) -> Result<crate::v2_run_ledger::AppendResult, RunLedgerError> {
        let receipt = matches!(events.first(), Some(RunEvent::Vector { vector })
            if matches!(vector.content, RunVectorContent::SteerReceipt { .. }))
        .then(|| self.next_receipt.lock().assert_value().take())
        .flatten();
        if let Some(receipt) = receipt {
            if receipt != Receipt::Fail {
                // Held until released, so what the callbacks see in between does not
                // depend on scheduling or write speed.
                self.receipt.entered.notify_one();
                self.receipt.release.notified().await;
            }
            if receipt != Receipt::HeldCommit {
                return Err(RunLedgerError::Storage);
            }
        }
        if let Some(gate) = &self.publication
            && matches!(events.first(), Some(RunEvent::Vector { vector })
                if matches!(vector.content, RunVectorContent::Steer { network: Some(_), .. }))
        {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        self.ledger.append(run, events).await
    }
    async fn request_force_stop(
        &self,
        run: &RunId,
    ) -> Result<crate::v2_run_ledger::AppendResult, RunLedgerError> {
        self.ledger.request_force_stop(run).await
    }
    async fn request_suspend(
        &self,
        run: &RunId,
    ) -> Result<crate::v2_run_ledger::AppendResult, RunLedgerError> {
        self.ledger.request_suspend(run).await
    }
    async fn vector_cursor(&self, run: &RunId, id: &VectorId) -> Result<Cursor, RunLedgerError> {
        self.ledger.vector_cursor(run, id).await
    }
    async fn snapshot_and_tail(
        &self,
        run: &RunId,
        after: Option<&Cursor>,
    ) -> Result<SnapshotAndTail, RunLedgerError> {
        if self.fail_next_read.swap(false, Ordering::SeqCst) {
            return Err(RunLedgerError::Storage);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        let result = self.ledger.snapshot_and_tail(run, after).await;
        if result.is_ok() {
            self.reads.lock().assert_value().push(after.cloned());
        }
        result
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn steer_many_maximum_entries_progress_across_callback_deadlines_and_reach_new_prompts() {
    use crate::v2_run_ledger::{CreateRun, sqlite::SqliteRunLedger};
    let (source, run) = steer_record().await;
    let stored = source.get(&run).await.assert_value().assert_value();
    let directory = tempfile::tempdir().assert_value();
    let ledger = Arc::new(SlowPages {
        ledger: Arc::new(
            SqliteRunLedger::open(directory.path().join("ledger.sqlite")).assert_value(),
        ),
        reads: Mutex::default(),
        fail_next_read: AtomicBool::new(false),
        next_receipt: Mutex::new(Some(Receipt::Fail)),
        receipt: PublicationGate::default(),
        publication: None,
    });
    ledger
        .create_or_get(CreateRun {
            run_id: run.clone(),
            submission_key: stored.submission_key,
            submission_digest: stored.submission_digest,
            admitted: stored.admitted,
        })
        .await
        .assert_value();
    let hooks = ActiveMemoryHooks::empty().assert_value();
    hooks.bind_ledger(run.clone(), ledger.clone());
    let mut first = invocation();
    tokio::time::timeout(Duration::from_secs(30), async {
        while hooks.prepare_steers(&mut first, false).await.is_none() {}
    })
    .await
    .assert_value();
    let events: Vec<_> = (0..257)
        .map(|i| {
            vector_event(
                &run,
                RunVectorContent::Steer {
                    node: None,
                    mode: Default::default(),
                    network: None,
                    text: format!(
                        "{i:03}{}",
                        "x".repeat(openengine_cluster_protocol::MAX_NODE_INSTRUCTIONS_BYTES - 3)
                    ),
                },
            )
            .assert_value()
        })
        .collect();
    let expected: Vec<_> = events
        .iter()
        .map(|e| match e {
            RunEvent::Vector { vector } => vector.id.clone(),
            _ => unreachable!(),
        })
        .collect();
    let mut after = ledger
        .append(&run, events)
        .await
        .assert_value()
        .snapshot
        .cursor;
    let mut received = Vec::new();
    let mut offered = BTreeSet::new();
    let mut repeated = false;
    tokio::time::timeout(Duration::from_secs(30), async {
        while received.len() < expected.len() {
            let (query, delivery) = hooks
                .tool_delivery(crate::active_memory::hooks::ToolCall::hook(
                    &first,
                    &serde_json::json!({"tool_name":"Read"}),
                    std::path::Path::new("/workspace"),
                ))
                .await;
            let mut position = 0;
            let mut previous = None;
            for id in &delivery.steers {
                let i = expected
                    .iter()
                    .position(|expected| expected == id)
                    .assert_value();
                assert!(previous.is_none_or(|previous| i > previous));
                previous = Some(i);
                let text = format!(
                    "[{id}] {i:03}{}",
                    "x".repeat(openengine_cluster_protocol::MAX_NODE_INSTRUCTIONS_BYTES - 3)
                );
                let found = delivery.context[position..].find(&text).assert_value();
                assert_eq!(found, if position == 0 { PREAMBLE.len() } else { 1 });
                position += found + text.len();
                repeated |= !offered.insert(id.clone());
            }
            if !delivery.steers.is_empty() {
                assert_eq!(&delivery.context[position..], "\n</steer>");
            }
            let forced_failure =
                !delivery.steers.is_empty() && ledger.next_receipt.lock().assert_value().is_some();
            hooks.acknowledge(&query, &delivery).await;
            // A failed receipt write leaves its offer due. Read durable receipts through
            // the same connection before advancing.
            loop {
                let events = ledger
                    .ledger
                    .steering_events(&run, Some(&after))
                    .await
                    .assert_value();
                if events.is_empty() {
                    break;
                }
                for stored in events {
                    after = stored.cursor;
                    if let RunEvent::Vector { vector } = stored.event
                        && let RunVectorContent::SteerReceipt { steer_id, .. } = vector.content
                    {
                        assert!(offered.contains(&steer_id));
                        if !received.contains(&steer_id) {
                            assert_eq!(expected.get(received.len()), Some(&steer_id));
                            received.push(steer_id);
                        }
                    }
                }
            }
            if forced_failure {
                assert!(received.is_empty());
            }
        }
    })
    .await
    .assert_value();
    assert_eq!(received, expected);
    assert!(repeated, "a failed receipt must leave its offer due");
    assert!(ledger.next_receipt.lock().assert_value().is_none());
    let reads = ledger.reads.lock().assert_value().clone();
    assert_eq!(reads.iter().filter(|cursor| cursor.is_none()).count(), 2);
    assert!(
        reads
            .iter()
            .flatten()
            .any(|cursor| cursor.as_str() != "v2:0")
    );
    let (_, delivery) = hooks
        .tool_delivery(crate::active_memory::hooks::ToolCall::hook(
            &first,
            &serde_json::json!({"tool_name":"Read"}),
            std::path::Path::new("/workspace"),
        ))
        .await;
    assert!(delivery.context.is_empty());
    // A new conversation needs every standing steer in its prompt, even though a full scan
    // exceeds one callback deadline and another conversation has already received all of them.
    let hooks = ActiveMemoryHooks::empty().assert_value();
    hooks.bind_ledger(run.clone(), ledger.clone());
    let mut next = invocation();
    next.node.reference.execution = crate::native_v2_contract::ExecutionId::new(3).assert_value();
    next.provider_home_slot = crate::native_v2_contract::NodeInstanceId::new(3).assert_value();
    ledger.fail_next_read.store(true, Ordering::SeqCst);
    let mut attempts = 0;
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            attempts += 1;
            if hooks.prepare_steers(&mut next, false).await.is_some() {
                break;
            }
        }
    })
    .await
    .assert_value();
    assert!(attempts >= 2, "the failed read must be retried");
    let prompt = next.host_context.as_ref().assert_value();
    assert!(prompt.len() > 64 * 1024 * 1024);
    let mut position = 0;
    for (i, id) in expected.iter().enumerate() {
        let entry = format!(
            "[{id}] {i:03}{}",
            "x".repeat(openengine_cluster_protocol::MAX_NODE_INSTRUCTIONS_BYTES - 3)
        );
        let found = prompt[position..].find(&entry).assert_value();
        assert_eq!(found, if i == 0 { PREAMBLE.len() } else { 1 });
        position += found + entry.len();
    }
    assert_eq!(&prompt[position..], "\n</steer>");
    hooks
        .finish_steers(next.node.reference.execution.get(), true)
        .await;
    let vectors = steering::all(ledger.ledger.as_ref(), &run)
        .await
        .assert_value();
    // A lost acknowledgement may leave more than one receipt vector. Count each
    // (steer, execution) once, just as status does, and require every expected pair.
    let receipts: BTreeSet<_> = vectors
        .into_iter()
        .filter_map(|vector| match vector.content {
            RunVectorContent::SteerReceipt {
                steer_id,
                execution,
                ..
            } => Some((steer_id, execution)),
            _ => None,
        })
        .collect();
    let expected_receipts: BTreeSet<_> = expected
        .iter()
        .flat_map(|id| {
            [&first.node.reference, &next.node.reference]
                .map(|reference| (id.clone(), reference.public_execution().assert_value()))
        })
        .collect();
    assert_eq!(receipts, expected_receipts);
    assert_eq!(receipts.len(), 514);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn steer_restored_conversation_keeps_receipts_until_its_provider_home_is_replaced() {
    let (ledger, run) = steer_record().await;
    let hooks = ActiveMemoryHooks::empty().assert_value();
    hooks.bind_ledger(run.clone(), ledger.clone());
    let mut first = invocation();
    if let openengine_cluster_protocol::NodeRuntimeBinding::Agent { session_scope, .. } =
        &mut first.node.binding
    {
        *session_scope = crate::execution::SessionScope::NodeInstance;
    }
    let direction = crate::active_memory::hooks::tests::record_steer(
        ledger.as_ref(),
        &run,
        "Standing direction",
    )
    .await;
    ledger
        .append(
            &run,
            vec![
                vector_event(
                    &run,
                    RunVectorContent::SteerReceipt {
                        steer_id: direction.steer.id,
                        conversation: "predecessor/node-instance/1".into(),
                        execution: first.node.reference.public_execution().assert_value(),
                        node_instance: first.node.reference.node_instance.get(),
                    },
                )
                .assert_value(),
            ],
        )
        .await
        .assert_value();
    let vectors = steering::all(ledger.as_ref(), &run).await.assert_value();
    hooks.restore_steers(
        first.node.reference.node_instance.get(),
        SteeringReceipts {
            conversation: "predecessor/node-instance/1".into(),
            receipts: BTreeSet::from([vectors.last().assert_value().id.clone()]),
        },
    );
    let delivery = hooks.prepare_steers(&mut first, true).await.assert_value();
    assert!(first.host_context.is_none());
    hooks.finish_steers(delivery, true).await;
    let mut revisit = first.clone();
    revisit.node.reference.execution =
        crate::native_v2_contract::ExecutionId::new(3).assert_value();
    let delivery = hooks
        .prepare_steers(&mut revisit, false)
        .await
        .assert_value();
    assert!(revisit.host_context.is_none());
    hooks.finish_steers(delivery, false).await;
    let mut fresh = revisit;
    fresh.node.reference.execution = crate::native_v2_contract::ExecutionId::new(4).assert_value();
    fresh.provider_home_slot = crate::native_v2_contract::NodeInstanceId::new(9).assert_value();
    let delivery = hooks.prepare_steers(&mut fresh, false).await.assert_value();
    assert!(
        fresh
            .host_context
            .as_ref()
            .assert_value()
            .contains("Standing direction")
    );
    hooks.finish_steers(delivery, true).await;
    assert_eq!(
        steering::status(ledger.as_ref(), &run)
            .await
            .assert_value()
            .steers[0]
            .received_executions,
        2
    );
}

async fn successor(ledger: &dyn RunLedger, source: &RunId, next: &RunId) {
    let previous = ledger.get(source).await.assert_value().assert_value();
    ledger
        .create_or_get(crate::v2_run_ledger::CreateRun {
            run_id: next.clone(),
            submission_key: openengine_cluster_protocol::IdempotencyKey::new(next.as_str())
                .assert_value(),
            submission_digest: previous.submission_digest,
            admitted: previous.admitted,
        })
        .await
        .assert_value();
    crate::v2_run_ledger::vectors::inherit(ledger, ledger, (source, next), (None, None))
        .await
        .assert_value();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn steer_snapshot_receipts_exclude_later_receipts_across_repeated_successors_and_legacy_restore()
 {
    use crate::native_v2_contract::ExecutionId;
    use openengine_cluster_protocol::RunSteerParams;
    let (ledger, run) = steer_record().await;
    let hooks = ActiveMemoryHooks::empty().assert_value();
    hooks.bind_ledger(run.clone(), ledger.clone());
    let mut first = invocation();
    if let openengine_cluster_protocol::NodeRuntimeBinding::Agent { session_scope, .. } =
        &mut first.node.binding
    {
        *session_scope = crate::execution::SessionScope::NodeInstance;
    }
    steering::record(
        ledger.as_ref(),
        RunSteerParams {
            node: None,
            mode: Default::default(),
            part_id: None,
            run_id: run.clone(),
            text: "before-snapshot".into(),
        },
    )
    .await
    .assert_value();
    let id = hooks.prepare_steers(&mut first, false).await.assert_value();
    hooks.finish_steers(id, true).await;
    let snapshot = hooks.capture_steers();
    steering::record(
        ledger.as_ref(),
        RunSteerParams {
            node: None,
            mode: Default::default(),
            part_id: None,
            run_id: run.clone(),
            text: "after-snapshot".into(),
        },
    )
    .await
    .assert_value();
    let mut later = first.clone();
    later.host_context = None;
    later.node.reference.execution = ExecutionId::new(3).assert_value();
    let id = hooks.prepare_steers(&mut later, false).await.assert_value();
    hooks.finish_steers(id, true).await;
    let mut previous = run;
    let mut saved = snapshot;
    for (index, success) in [false, true, true].into_iter().enumerate() {
        let next = RunId::new(format!("steer-snapshot-next-{index}"));
        successor(ledger.as_ref(), &previous, &next).await;
        let hooks = ActiveMemoryHooks::empty().assert_value();
        hooks.bind_ledger(next.clone(), ledger.clone());
        for (instance, receipts) in &saved {
            hooks.restore_steers(instance.get(), receipts.clone());
        }
        let mut turn = first.clone();
        turn.host_context = None;
        turn.node.reference.run_id = next.clone();
        let id = hooks.prepare_steers(&mut turn, true).await.assert_value();
        if index < 2 {
            let context = turn.host_context.as_ref().assert_value();
            assert!(!context.contains("before-snapshot"));
            assert_eq!(context.matches("after-snapshot").count(), 1);
        } else {
            assert!(turn.host_context.is_none());
        }
        hooks.finish_steers(id, success).await;
        saved = hooks.capture_steers();
        previous = next;
    }
    let next = RunId::new("steer-legacy-snapshot");
    successor(ledger.as_ref(), &previous, &next).await;
    let hooks = ActiveMemoryHooks::empty().assert_value();
    hooks.bind_ledger(next.clone(), ledger);
    first.host_context = None;
    first.node.reference.run_id = next;
    hooks.prepare_steers(&mut first, true).await.assert_value();
    let context = first.host_context.as_ref().assert_value();
    assert!(context.contains("before-snapshot"));
    assert!(context.contains("after-snapshot"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn network_timeout_keeps_the_started_write_fenced_until_retirement_drains() {
    use crate::active_memory::hooks::publish_network;
    let (ledger, run) = steer_record().await;
    let gate = Arc::new(PublicationGate::default());
    let ledger = Arc::new(SlowPages {
        ledger,
        reads: Mutex::default(),
        fail_next_read: AtomicBool::new(false),
        next_receipt: Mutex::default(),
        receipt: PublicationGate::default(),
        publication: Some(gate.clone()),
    });
    let hooks = Arc::new(ActiveMemoryHooks::empty().assert_value());
    let worker = NodeName::new("worker").assert_value();
    let network = NodeName::new("alpha").assert_value();
    hooks.configure_networks(&BTreeMap::from([(
        network.clone(),
        SteeringNetwork {
            members: BTreeSet::from([worker.clone()]),
            publishers: BTreeSet::from([worker]),
        },
    )]));
    hooks.bind_ledger(run.clone(), ledger.clone());
    let mut sender = invocation();
    hooks
        .prepare_steers(&mut sender, false)
        .await
        .assert_value();
    let home = tempfile::tempdir().assert_value();
    let path = hooks
        .capability_file(&sender, home.path(), home.path())
        .assert_value()
        .assert_value();
    let capability: crate::active_memory::hooks::broker::Capability =
        serde_json::from_slice(&std::fs::read(&path).assert_value()).assert_value();
    let params = NetworkSteerParams {
        run_id: run.clone(),
        text: "delayed-note".into(),
        mode: SteeringMode::Once,
        networks: vec![network],
    };
    let publication = tokio::task::spawn_blocking(move || publish_network(&path, params));
    tokio::time::timeout(Duration::from_secs(2), gate.entered.notified())
        .await
        .assert_value();
    let error = publication.await.assert_value().unwrap_err();
    assert!(error.to_string().contains("outcome is unknown"));
    let callback = tokio::task::spawn_blocking(move || {
        crate::active_memory::hooks::tests::callback(
            &capability,
            &capability.token,
            serde_json::json!({"tool_name":"Read"}),
        )
    });
    assert!(
        tokio::time::timeout(Duration::from_secs(1), callback)
            .await
            .assert_value()
            .assert_value()
            .is_empty()
    );
    let finishing_hooks = hooks.clone();
    let mut finishing = tokio::spawn(async move { finishing_hooks.finish_steers(2, false).await });
    assert!(
        tokio::time::timeout(Duration::from_millis(30), &mut finishing)
            .await
            .is_err()
    );
    assert!(!finishing.is_finished());
    gate.release.notify_one();
    tokio::time::timeout(Duration::from_secs(2), finishing)
        .await
        .assert_value()
        .assert_value();
    let status = steering::status(ledger.as_ref(), &run).await.assert_value();
    assert_eq!(status.steers.len(), 1);
    assert_eq!(status.steers[0].excerpt, "delayed-note");
}

// Copilot takes a steer as a user message sent into the turn in progress and reports it when it
// enters the conversation. Only then is it handed over. From then on a successor inherits the
// receipt, and the conversation is not given the steer again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn steer_sent_as_a_message_is_received_when_shown_and_delivered_once() {
    use crate::active_memory::hooks::{SteerCarrier, ToolCall};
    let (ledger, run) = steer_record().await;
    let hooks = ActiveMemoryHooks::empty().assert_value();
    hooks.bind_ledger(run.clone(), ledger.clone());
    let mut first = invocation();
    if let openengine_cluster_protocol::NodeRuntimeBinding::Agent { session_scope, .. } =
        &mut first.node.binding
    {
        *session_scope = crate::execution::SessionScope::NodeInstance;
    }
    let instance = first.node.reference.node_instance;
    let execution = hooks.prepare_steers(&mut first, false).await.assert_value();
    assert!(first.host_context.is_none());
    steering::record(
        ledger.as_ref(),
        openengine_cluster_protocol::RunSteerParams {
            node: None,
            part_id: None,
            run_id: run.clone(),
            text: "Standing direction".into(),
            mode: openengine_cluster_protocol::SteeringMode::Standing,
        },
    )
    .await
    .assert_value();
    let tool = serde_json::json!({"tool_name":"Read"});
    let message = |invocation| ToolCall {
        invocation,
        input: &tool,
        workspace: std::path::Path::new("/workspace"),
        steers: SteerCarrier::ShownMessage,
        context_kept: false,
    };
    let (query, delivery) = hooks.tool_delivery(message(&first)).await;
    assert!(delivery.context.is_empty(), "the steer is no hook context");
    assert_eq!(delivery.steers.len(), 1);
    // A message speaks as its sender and asks once more, after the text, to be followed.
    assert!(delivery.steer.starts_with(MESSAGE_PREAMBLE));
    assert!(
        delivery
            .steer
            .ends_with(&format!("] Standing direction\n{MESSAGE_CLOSING}</steer>"))
    );
    let received = || async {
        steering::status(ledger.as_ref(), &run)
            .await
            .assert_value()
            .steers[0]
            .received_executions
    };
    // The carrier taking the answer is not the hand-over.
    hooks.acknowledge(&query, &delivery).await;
    assert_eq!(received().await, 0);
    // The message is on its way: no later tool call of this execution sends it again.
    let (_, again) = hooks.tool_delivery(message(&first)).await;
    assert!(again.steers.is_empty() && again.steer.is_empty());
    assert!(hooks.capture_steers()[&instance].receipts.is_empty());

    hooks.steer_shown(execution, &delivery.steer).await;
    assert_eq!(received().await, 1);
    // The message is part of the conversation: a successor that restores it inherits the receipt,
    // also when the turn that took the message fails afterwards.
    assert_eq!(hooks.capture_steers()[&instance].receipts.len(), 1);
    hooks.finish_steers(execution, false).await;
    assert_eq!(hooks.capture_steers()[&instance].receipts.len(), 1);

    let mut later = first.clone();
    later.host_context = None;
    later.node.reference.execution = crate::native_v2_contract::ExecutionId::new(3).assert_value();
    let execution = hooks.prepare_steers(&mut later, false).await.assert_value();
    assert!(later.host_context.is_none(), "once is the bound");
    let (_, at_tool_call) = hooks.tool_delivery(message(&later)).await;
    assert!(at_tool_call.steers.is_empty());
    hooks.finish_steers(execution, true).await;
    assert_eq!(received().await, 1);
}

// A message is void once a new native launch starts: the steer is due again and travels with the
// prompt, whose receipt is the hand-over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn steer_message_that_was_never_shown_is_due_again_at_the_next_prompt() {
    use crate::active_memory::hooks::{SteerCarrier, ToolCall};
    let (ledger, run) = steer_record().await;
    let hooks = ActiveMemoryHooks::empty().assert_value();
    hooks.bind_ledger(run.clone(), ledger.clone());
    let mut first = invocation();
    let execution = hooks.prepare_steers(&mut first, false).await.assert_value();
    steering::record(
        ledger.as_ref(),
        openengine_cluster_protocol::RunSteerParams {
            node: None,
            mode: Default::default(),
            part_id: None,
            run_id: run.clone(),
            text: "Standing direction".into(),
        },
    )
    .await
    .assert_value();
    let tool = serde_json::json!({"tool_name":"Read"});
    let message = |invocation| ToolCall {
        invocation,
        input: &tool,
        workspace: std::path::Path::new("/workspace"),
        steers: SteerCarrier::ShownMessage,
        context_kept: true,
    };
    let (_, delivery) = hooks.tool_delivery(message(&first)).await;
    assert_eq!(delivery.steers.len(), 1);
    let received = || async {
        steering::status(ledger.as_ref(), &run)
            .await
            .assert_value()
            .steers[0]
            .received_executions
    };
    // Sent is not shown: nothing is received yet.
    assert_eq!(received().await, 0);
    // A retried native launch of the same execution: the earlier message never arrived.
    first.host_context = None;
    assert_eq!(
        hooks.prepare_steers(&mut first, false).await,
        Some(execution)
    );
    assert!(
        first
            .host_context
            .as_ref()
            .assert_value()
            .contains("Standing direction")
    );
    // The prompt carried it, so it counts as received while the turn still runs. Text that only
    // resembles the lost message adds nothing.
    assert_eq!(received().await, 1);
    hooks.steer_shown(execution, &delivery.steer).await;
    hooks.finish_steers(execution, true).await;
    assert_eq!(received().await, 1);
}

async fn held_ledger(next_receipt: Receipt) -> (Arc<SlowPages>, RunId) {
    let (ledger, run) = steer_record().await;
    let ledger = Arc::new(SlowPages {
        ledger,
        reads: Mutex::default(),
        fail_next_read: AtomicBool::new(false),
        next_receipt: Mutex::new(Some(next_receipt)),
        receipt: PublicationGate::default(),
        publication: None,
    });
    (ledger, run)
}

async fn prepared(hooks: &ActiveMemoryHooks, invocation: &mut DriverInvocation) {
    tokio::time::timeout(Duration::from_secs(30), async {
        while hooks.prepare_steers(invocation, false).await.is_none() {}
    })
    .await
    .assert_value();
}

async fn tool_call(hooks: &ActiveMemoryHooks, invocation: &DriverInvocation) -> HookDelivery {
    let (query, delivery) = hooks
        .tool_delivery(crate::active_memory::hooks::ToolCall::hook(
            invocation,
            &serde_json::json!({"tool_name":"Read"}),
            std::path::Path::new("/workspace"),
        ))
        .await;
    hooks.acknowledge(&query, &delivery).await;
    delivery
}

// Polls tool calls until one offers a steer.
async fn offered_again(hooks: &ActiveMemoryHooks, invocation: &DriverInvocation) -> HookDelivery {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let delivery = tool_call(hooks, invocation).await;
            if !delivery.steers.is_empty() {
                break delivery;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .assert_value()
}

// Waits until the steers have the given number of durable receipts each.
async fn received(ledger: &dyn RunLedger, run: &RunId, expected: &[u64]) {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let status = steering::status(ledger, run).await.assert_value();
            let received: Vec<_> = status
                .steers
                .iter()
                .map(|steer| steer.received_executions)
                .collect();
            if received == expected {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .assert_value();
}

async fn durable_receipts(ledger: &dyn RunLedger, run: &RunId) -> usize {
    steering::all(ledger, run)
        .await
        .assert_value()
        .iter()
        .filter(|vector| matches!(vector.content, RunVectorContent::SteerReceipt { .. }))
        .count()
}

async fn started(ledger: &SlowPages) {
    tokio::time::timeout(Duration::from_secs(30), ledger.receipt.entered.notified())
        .await
        .assert_value();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn steer_receipt_write_that_outlasts_the_callback_commits_once_and_is_never_reoffered() {
    let (ledger, run) = held_ledger(Receipt::HeldCommit).await;
    let hooks = ActiveMemoryHooks::empty().assert_value();
    hooks.bind_ledger(run.clone(), ledger.clone());
    let mut first = invocation();
    prepared(&hooks, &mut first).await;
    let steer = crate::active_memory::hooks::tests::record_steer(ledger.as_ref(), &run, "held")
        .await
        .steer
        .id;
    let delivery = tool_call(&hooks, &first).await;
    assert_eq!(delivery.steers, [steer]);
    // The callback gave up at its deadline; its write has started and may still commit.
    started(&ledger).await;
    assert_eq!(durable_receipts(ledger.as_ref(), &run).await, 0);
    for _ in 0..3 {
        let delivery = tool_call(&hooks, &first).await;
        assert!(delivery.steers.is_empty());
        assert!(!delivery.context.contains("<steer>"));
    }
    // A snapshot references the pending receipt, which is not yet a canonical one.
    let pending = hooks.capture_steers();
    let pending: BTreeSet<_> = pending.values().flat_map(|r| r.receipts.clone()).collect();
    assert_eq!(pending.len(), 1);
    assert_eq!(durable_receipts(ledger.as_ref(), &run).await, 0);
    ledger.receipt.release.notify_one();
    received(ledger.as_ref(), &run, &[1]).await;
    assert!(tool_call(&hooks, &first).await.steers.is_empty());
    assert_eq!(durable_receipts(ledger.as_ref(), &run).await, 1);
    // The same receipt is now canonical, so a resumed conversation does not receive the
    // steer again while a fresh one does.
    let committed: BTreeSet<_> = hooks
        .capture_steers()
        .values()
        .flat_map(|r| r.receipts.clone())
        .collect();
    assert_eq!(committed, pending);
    let captured = hooks.capture_steers();
    let successor = ActiveMemoryHooks::empty().assert_value();
    successor.bind_ledger(run.clone(), ledger.clone());
    let saved = captured.values().next().assert_value().clone();
    successor.restore_steers(first.node.reference.node_instance.get(), saved);
    let mut resumed = first.clone();
    resumed.node.reference.execution =
        crate::native_v2_contract::ExecutionId::new(5).assert_value();
    let continued = successor
        .prepare_steers(&mut resumed, true)
        .await
        .assert_value();
    assert!(resumed.host_context.is_none());
    successor.finish_steers(continued, true).await;
    let mut fresh = first.clone();
    fresh.node.reference.execution = crate::native_v2_contract::ExecutionId::new(6).assert_value();
    fresh.provider_home_slot = crate::native_v2_contract::NodeInstanceId::new(9).assert_value();
    successor
        .prepare_steers(&mut fresh, false)
        .await
        .assert_value();
    assert!(fresh.host_context.as_ref().assert_value().contains("held"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn steer_receipt_write_that_fails_after_the_callback_is_offered_again_and_retried() {
    let (ledger, run) = held_ledger(Receipt::HeldFail).await;
    let hooks = ActiveMemoryHooks::empty().assert_value();
    hooks.bind_ledger(run.clone(), ledger.clone());
    let mut first = invocation();
    prepared(&hooks, &mut first).await;
    let steer = crate::active_memory::hooks::tests::record_steer(ledger.as_ref(), &run, "retry")
        .await
        .steer
        .id;
    assert_eq!(
        tool_call(&hooks, &first).await.steers,
        std::slice::from_ref(&steer)
    );
    started(&ledger).await;
    assert!(tool_call(&hooks, &first).await.steers.is_empty());
    assert_eq!(
        hooks
            .capture_steers()
            .values()
            .next()
            .assert_value()
            .receipts
            .len(),
        1
    );
    ledger.receipt.release.notify_one();
    // The confirmed failure released the reservation and left no receipt or snapshot reference.
    let delivery = offered_again(&hooks, &first).await;
    assert_eq!(delivery.steers, [steer]);
    assert!(delivery.context.contains("retry"));
    received(ledger.as_ref(), &run, &[1]).await;
    assert!(tool_call(&hooks, &first).await.steers.is_empty());
    assert_eq!(durable_receipts(ledger.as_ref(), &run).await, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn steer_cancelled_callback_leaves_its_started_write_owning_the_reservation() {
    for receipt in [Receipt::HeldCommit, Receipt::HeldFail] {
        let (ledger, run) = held_ledger(receipt).await;
        let hooks = ActiveMemoryHooks::empty().assert_value();
        hooks.bind_ledger(run.clone(), ledger.clone());
        let mut first = invocation();
        prepared(&hooks, &mut first).await;
        crate::active_memory::hooks::tests::record_steer(ledger.as_ref(), &run, "cancelled").await;
        let (query, delivery) = hooks
            .tool_delivery(crate::active_memory::hooks::ToolCall::hook(
                &first,
                &serde_json::json!({"tool_name":"Read"}),
                std::path::Path::new("/workspace"),
            ))
            .await;
        assert_eq!(delivery.steers.len(), 1);
        // Drop the acknowledgement once its write has started, well inside the deadline.
        let mut acknowledgement = Box::pin(hooks.acknowledge(&query, &delivery));
        tokio::select! {
            () = &mut acknowledgement => unreachable!("the write is held"),
            () = started(&ledger) => {}
        }
        drop(acknowledgement);
        assert!(tool_call(&hooks, &first).await.steers.is_empty());
        ledger.receipt.release.notify_one();
        if receipt == Receipt::HeldCommit {
            received(ledger.as_ref(), &run, &[1]).await;
            assert!(tool_call(&hooks, &first).await.steers.is_empty());
        } else {
            // The task still owned the reservation and released it on the failure.
            assert_eq!(offered_again(&hooks, &first).await.steers.len(), 1);
            received(ledger.as_ref(), &run, &[1]).await;
        }
        assert_eq!(durable_receipts(ledger.as_ref(), &run).await, 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn network_pending_receipt_holds_once_per_instance_and_standing_per_conversation() {
    use crate::v2_run_ledger::steering::record_network;
    let (ledger, run) = held_ledger(Receipt::HeldCommit).await;
    let hooks = ActiveMemoryHooks::empty().assert_value();
    let name = |value: &str| NodeName::new(value).assert_value();
    hooks.configure_networks(&BTreeMap::from([(
        name("alpha"),
        SteeringNetwork {
            members: BTreeSet::from([name("worker"), name("reader")]),
            publishers: BTreeSet::from([name("worker")]),
        },
    )]));
    hooks.bind_ledger(run.clone(), ledger.clone());
    let turn = |node: &str, instance: u64, execution: u64, home: u64| {
        let mut invocation = invocation();
        invocation.node.reference.node = name(node);
        invocation.node.reference.node_instance =
            crate::native_v2_contract::NodeInstanceId::new(instance).assert_value();
        invocation.node.reference.execution =
            crate::native_v2_contract::ExecutionId::new(execution).assert_value();
        invocation.provider_home_slot =
            crate::native_v2_contract::NodeInstanceId::new(home).assert_value();
        invocation
    };
    let mut origin = turn("worker", 1, 2, 1);
    let mut reader = turn("reader", 5, 5, 5);
    for invocation in [&mut origin, &mut reader] {
        prepared(&hooks, invocation).await;
    }
    let source = SteerOrigin {
        node: origin.node.reference.node.clone(),
        node_instance: origin.node.reference.node_instance.get(),
        execution: origin.node.reference.public_execution().assert_value(),
    };
    for (text, mode) in [
        ("peer-once-note", SteeringMode::Once),
        ("peer-standing-note", SteeringMode::Standing),
    ] {
        record_network(
            ledger.as_ref(),
            NetworkSteerParams {
                run_id: run.clone(),
                text: text.into(),
                mode,
                networks: vec![name("alpha")],
            },
            source.clone(),
        )
        .await
        .assert_value();
    }
    assert_eq!(tool_call(&hooks, &reader).await.steers.len(), 2);
    started(&ledger).await;
    assert!(tool_call(&hooks, &reader).await.steers.is_empty());
    // Another node instance is a different consumer of the Once steer, and its own
    // conversation needs the Standing one, though the first receipts are still pending.
    let mut other = turn("reader", 6, 6, 6);
    prepared(&hooks, &mut other).await;
    assert!(
        other
            .host_context
            .as_ref()
            .assert_value()
            .contains("peer-once-note")
    );
    assert!(
        other
            .host_context
            .as_ref()
            .assert_value()
            .contains("peer-standing-note")
    );
    hooks.finish_steers(6, true).await;
    // The origin instance never receives its own publication.
    assert!(
        !origin
            .host_context
            .as_ref()
            .assert_value()
            .contains("peer-once-note")
    );
    assert!(tool_call(&hooks, &origin).await.steers.is_empty());
    ledger.receipt.release.notify_one();
    received(ledger.as_ref(), &run, &[2, 2]).await;
    assert!(tool_call(&hooks, &reader).await.steers.is_empty());
    assert!(tool_call(&hooks, &other).await.steers.is_empty());
    assert_eq!(durable_receipts(ledger.as_ref(), &run).await, 4);
}
