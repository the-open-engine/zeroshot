use openengine_cluster_testkit::fixture::run_size;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use openengine_cluster_protocol::{
    CompiledGraphIr, DeclaredConnections, NodeName, NonEmptyVec, PositiveInteger, RunTitle,
    ResolvedSource, StructuralBounds, TerminationWitness,
};
use serde_json::{json, Value};
use tokio::sync::{broadcast, watch};

use super::*;
use crate::native_v2_candidate::test_support::{NodeRequestFixture, full_graph};
use crate::worker_catalog::ReasoningEffort;

impl DurableOutput {
    pub(crate) async fn recv_output(&mut self) -> Result<LiveOutput, AttachReceiveError> {
        loop {
            match self.recv().await? {
                DurableNodeEvent::Output { output, .. } => return Ok(output),
                DurableNodeEvent::TokenUsage(_)
                | DurableNodeEvent::DeliveryState(_)
                | DurableNodeEvent::DeliveryProgress(_) => {}
            }
        }
    }

    pub(crate) async fn recv_usage(
        &mut self,
    ) -> Result<Option<TokenUsageDelta>, AttachReceiveError> {
        loop {
            match self.recv().await? {
                DurableNodeEvent::Output { .. }
                | DurableNodeEvent::DeliveryState(_)
                | DurableNodeEvent::DeliveryProgress(_) => {}
                DurableNodeEvent::TokenUsage(usage) => return Ok(usage),
            }
        }
    }
}

pub(crate) fn binding(scope: SessionScope) -> NodeRuntimeBinding {
    NodeRuntimeBinding::Agent {
        lane: None,
        model: crate::worker_catalog::ModelId::new("gpt-5.6").assert_value(),
        effort: Some(ReasoningEffort::Max),
        harness_config: None,
        context_window: None,
        max_tokens: None,
        session_scope: scope,
        connections: DeclaredConnections::empty(),
    }
}

fn executable(name: &str, verifier: bool) -> Value {
    if verifier {
        json!({
            "kind": "verifier",
            "name": name,
            "worker": format!("agent.{name}@1"),
            "instructions": format!("Verify the {name} node."),
            "input": { "kind": "null" },
            "output": { "kind": "null" },
            "inputBindings": [],
            "writeBindings": [],
            "timeoutMs": 1000,
            "attempts": 1,
            "signals": {},
            "diagnostic": { "kind": "null" }
        })
    } else {
        json!({
            "kind": "step",
            "name": name,
            "worker": format!("agent.{name}@1"),
            "instructions": format!("Implement the {name} node."),
            "input": { "kind": "null" },
            "output": { "kind": "null" },
            "inputBindings": [],
            "writeBindings": [],
            "timeoutMs": 1000,
            "attempts": 1
        })
    }
}

fn source() -> ResolvedSource {
    serde_json::from_value(json!({
        "repository": "open-engine/zeroshot",
        "branch": "main",
        "revision": "0123456789abcdef0123456789abcdef01234567"
    }))
    .assert_value()
}

pub(crate) fn admitted() -> AdmittedRun {
    let verifier_names = ["left", "right", "verify", "slow_reuse", "fast_reuse"];
    let worker_names = ["worker1", "worker2", "looped", "fresh", "worker"];
    let mut children = verifier_names
        .iter()
        .map(|name| executable(name, true))
        .chain(worker_names.iter().map(|name| executable(name, false)))
        .collect::<Vec<_>>();
    children.push(json!({
        "kind": "succeed",
        "name": "done",
        "output": { "kind": "null" },
        "bindings": []
    }));
    let graph = full_graph(children);
    let root_name = graph.root.name().clone();
    let runtime_nodes = verifier_names
        .iter()
        .chain(worker_names.iter())
        .map(|name| {
            let scope = if matches!(*name, "looped" | "slow_reuse" | "fast_reuse") {
                SessionScope::NodeInstance
            } else {
                SessionScope::Execution
            };
            (NodeName::new(*name).assert_value(), binding(scope))
        })
        .collect();
    AdmittedRun {
        original_input: None,
        public_run_id: None,
        profile_name: None,
        environment_name: None,
        workspace: None,
        context_sources: Vec::new(),
        environment: None,
        title: RunTitle::new("Runner test run").assert_value(),
        graph: CompiledGraphIr {
            networks: BTreeMap::new(),
            profile: graph.profile,
            initial_input: graph.initial_input,
            policy: graph.policy,
            root: graph.root,
            bounds: StructuralBounds {
                termination: TerminationWitness::Acyclic {
                    order: NonEmptyVec::new(vec![root_name.clone()]).assert_value(),
                },
                max_node_executions: PositiveInteger::new(100).assert_value(),
                peak_concurrency: PositiveInteger::new(5).assert_value(),
                attempts_per_node: BTreeMap::from([(
                    root_name,
                    PositiveInteger::new(1).assert_value(),
                )]),
            },
        },
        initial_input: Value::Null,
        runtime: crate::native_v2_candidate::test_support::codex_runtime(
            run_size("medium"),
            runtime_nodes,
        ),
        source: Some(source()),
    }
}

pub(crate) fn request(run: &str, node: &str, identity: (u64, u64)) -> NodeRunRequest {
    let (node_instance, execution) = identity;
    let admitted = admitted();
    let binding = admitted
        .runtime
        .nodes()
        .get(&NodeName::new(node).assert_value())
        .assert_value()
        .clone();
    let action = if ["left", "right", "verify", "slow_reuse", "fast_reuse"].contains(&node) {
        "Verify"
    } else {
        "Implement"
    };
    NodeRequestFixture {
        run_id: run,
        node,
        node_instance,
        execution,
        worker: &format!("agent.{node}@1"),
        instructions: &format!("{action} the {node} node."),
        input: Value::Null,
        binding,
        environment: BTreeMap::new(),
    }
    .into_request()
}

pub(crate) fn node_started(
    reference: &ExecutionRef,
    input: Value,
) -> crate::v2_run_ledger::RunEvent {
    crate::v2_run_ledger::RunEvent::NodeStarted {
        reference: reference.clone(),
        occurrence: crate::full_v1_reducer::StructuralOccurrence {
            node: reference.node.clone(),
            map_indices: Vec::new(),
        },
        attempt: PositiveInteger::new(1).assert_value(),
        input,
    }
}

pub(crate) struct CountingSession {
    pub(crate) closed: Arc<AtomicUsize>,
}

#[async_trait]
impl NodeSession for CountingSession {
    fn as_any(&self) -> &dyn Any {
        self
    }

    async fn is_live(&self) -> bool {
        true
    }

    async fn close(&self) {
        self.closed.fetch_add(1, Ordering::SeqCst);
    }
}

#[derive(Default)]
pub(super) struct FakeSession {
    pub(super) live: AtomicBool,
    pub(super) closed: AtomicUsize,
}

impl FakeSession {
    fn live() -> Self {
        Self {
            live: AtomicBool::new(true),
            closed: AtomicUsize::new(0),
        }
    }
}

#[async_trait]
impl NodeSession for FakeSession {
    fn as_any(&self) -> &dyn Any {
        self
    }

    async fn is_live(&self) -> bool {
        self.live.load(Ordering::SeqCst)
    }

    async fn close(&self) {
        self.closed.fetch_add(1, Ordering::SeqCst);
        self.live.store(false, Ordering::SeqCst);
    }
}

#[derive(Default)]
pub(super) struct FakeFactory {
    pub(super) opened: AtomicUsize,
    pub(super) sessions: Mutex<Vec<Arc<FakeSession>>>,
}

#[async_trait]
impl SessionFactory for FakeFactory {
    async fn open(
        &self,
        _invocation: &NodeInvocation,
        _environment: &ResolvedEnvironment,
    ) -> Result<Arc<dyn NodeSession>, NodeRunnerError> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        let session = Arc::new(FakeSession::live());
        self.sessions.lock().assert_value().push(session.clone());
        Ok(session)
    }
}

pub(super) struct SelectiveBlockingFactory {
    pub(super) opened: AtomicUsize,
    pub(super) started: watch::Sender<bool>,
}

pub(super) struct GatedFactory {
    pub(super) opened: AtomicUsize,
    pub(super) started: watch::Sender<bool>,
    pub(super) release: watch::Receiver<bool>,
    pub(super) sessions: Mutex<Vec<Arc<FakeSession>>>,
}

#[async_trait]
impl SessionFactory for GatedFactory {
    async fn open(
        &self,
        _invocation: &NodeInvocation,
        _environment: &ResolvedEnvironment,
    ) -> Result<Arc<dyn NodeSession>, NodeRunnerError> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        let _ = self.started.send(true);
        let mut release = self.release.clone();
        while !*release.borrow_and_update() {
            release
                .changed()
                .await
                .map_err(|_| NodeRunnerError::SessionOpen)?;
        }
        let session = Arc::new(FakeSession::live());
        self.sessions.lock().assert_value().push(session.clone());
        Ok(session)
    }
}

#[async_trait]
impl SessionFactory for SelectiveBlockingFactory {
    async fn open(
        &self,
        invocation: &NodeInvocation,
        _environment: &ResolvedEnvironment,
    ) -> Result<Arc<dyn NodeSession>, NodeRunnerError> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        if invocation.reference.node.as_str() == "slow_reuse" {
            let _ = self.started.send(true);
            std::future::pending::<()>().await;
        }
        Ok(Arc::new(FakeSession::live()))
    }
}

#[derive(Default)]
pub(super) struct Concurrency {
    readers: AtomicUsize,
    writers: AtomicUsize,
    pub(super) max_readers: AtomicUsize,
    pub(super) overlap: AtomicBool,
}

struct Active<'a> {
    concurrency: &'a Concurrency,
    reader: bool,
}

impl Drop for Active<'_> {
    fn drop(&mut self) {
        let counter = if self.reader {
            &self.concurrency.readers
        } else {
            &self.concurrency.writers
        };
        counter.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Default)]
pub(super) struct FakeDriver {
    pub(super) concurrency: Concurrency,
    pub(super) slots: Mutex<Vec<(String, u64)>>,
}

pub(super) struct BurstDriver;

#[async_trait]
impl NodeDriver for BurstDriver {
    async fn run(
        &self,
        _invocation: DriverInvocation,
        control: DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        for index in 0..(LIVE_OUTPUT_CAPACITY + 44) {
            control
                .emit(LiveOutput::new(
                    LiveOutputStream::Output,
                    index.to_string(),
                )?)
                .await?;
        }
        Ok(WorkerOutcome::Verified {
            output: Value::Null,
            artifacts: Vec::new(),
        })
    }
}

#[async_trait]
impl NodeDriver for FakeDriver {
    async fn run(
        &self,
        invocation: DriverInvocation,
        control: DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        assert!(invocation.session.as_any().is::<FakeSession>());
        self.slots.lock().assert_value().push((
            invocation.node.reference.node.as_str().to_owned(),
            invocation.provider_session_slot.get(),
        ));
        let reader = invocation.role == NodeRole::Verifier;
        let counter = if reader {
            &self.concurrency.readers
        } else {
            &self.concurrency.writers
        };
        let active = counter.fetch_add(1, Ordering::SeqCst) + 1;
        if reader {
            self.concurrency
                .max_readers
                .fetch_max(active, Ordering::SeqCst);
        }
        if (reader && self.concurrency.writers.load(Ordering::SeqCst) > 0)
            || (!reader && self.concurrency.readers.load(Ordering::SeqCst) > 0)
            || (!reader && active > 1)
        {
            self.concurrency.overlap.store(true, Ordering::SeqCst);
        }
        let _active = Active {
            concurrency: &self.concurrency,
            reader,
        };
        control
            .emit(LiveOutput::new(LiveOutputStream::Output, "working").assert_value())
            .await?;
        let mut cancellation = control.cancellation();
        tokio::select! {
            _ = cancellation.cancelled() => Err(NodeRunnerError::Cancelled),
            _ = tokio::time::sleep(Duration::from_millis(40)) => {
                Ok(match invocation.role {
                    NodeRole::Verifier => WorkerOutcome::Verifier {
                        output: Value::Null,
                        signals: BTreeMap::new(),
                        diagnostic: Value::Null,
                        artifacts: Vec::new(),
                    },
                    NodeRole::Worker | NodeRole::GitDelivery | NodeRole::CommentDelivery => WorkerOutcome::Verified {
                        output: Value::Null,
                        artifacts: Vec::new(),
                    },
                })
            }
        }
    }
}

pub(super) fn runner() -> (NativeNodeRunner, Arc<FakeDriver>, Arc<FakeFactory>) {
    configured_runner(false)
}

pub(super) fn owner_runner() -> (NativeNodeRunner, Arc<FakeDriver>, Arc<FakeFactory>) {
    configured_runner(true)
}

fn configured_runner(owner_scoped: bool) -> (NativeNodeRunner, Arc<FakeDriver>, Arc<FakeFactory>) {
    let driver = Arc::new(FakeDriver::default());
    let factory = Arc::new(FakeFactory::default());
    let admitted = admitted();
    let runner = if owner_scoped {
        NativeNodeRunner::new_owner_scoped(&admitted, driver.clone(), factory.clone())
    } else {
        NativeNodeRunner::new(&admitted, driver.clone(), factory.clone())
    }
    .assert_value();
    (runner, driver, factory)
}

use openengine_cluster_testkit::assertions::{AssertValue};

/// A driver control for tests that drive one turn directly: nothing is cancelled, the live channel
/// holds one event, and the caller drains the durable channel it gets back.
pub(crate) fn control() -> (watch::Sender<bool>, DriverControl, DurableOutput) {
    control_with_capacity(1)
}

#[cfg(any(unix, feature = "contributed-harnesses"))]
pub(crate) fn checkpoint_control() -> (watch::Sender<bool>, DriverControl, DurableOutput) {
    let (cancel, mut control, output) = control();
    control.conversation_checkpoints = true;
    (cancel, control, output)
}

pub(crate) fn control_with_capacity(
    capacity: usize,
) -> (watch::Sender<bool>, DriverControl, DurableOutput) {
    let (cancel, cancellation) = watch::channel(false);
    let (live_output, _) = broadcast::channel(1);
    let (durable_output, durable) = super::output::durable_event_channel_with_capacity(capacity);
    (
        cancel,
        DriverControl {
            recovery: super::retry::Recovery::new(super::RetrySettings::default()),
            delivery_forge: None,
            token_usage_observation: Default::default(),
            conversation_checkpoints: false,
            restored_conversation: Arc::default(),
            delivery_publication: Arc::new(tokio::sync::Mutex::new(DeliveryPublication::default())),
            delivery_state: None,
            cancellation,
            live_output,
            durable_output,
        },
        durable,
    )
}

pub(crate) fn delivery_progress() -> Box<openengine_cluster_protocol::DeliveryStatus> {
    use openengine_cluster_protocol::{
        DeliveryChecks, DeliveryQueue, DeliveryReviewState, DeliveryStatus, UnixTimestampMillis,
    };
    Box::new(DeliveryStatus {
        provider: Some("source.github".to_owned()),
        repository: "acme/project".to_owned(),
        head_branch: "zeroshot/work".to_owned(),
        head_revision: "b".repeat(40),
        pull_request_id: Some("42".to_owned()),
        url: Some("https://github.com/acme/project/pull/42".to_owned()),
        state: DeliveryReviewState::Open,
        checks: Some(DeliveryChecks::Passed),
        merge_queue: Some(DeliveryQueue::Queued),
        observed_at: UnixTimestampMillis::new(1234567).assert_value(),
    })
}

pub(crate) fn delivery_checkpoint(
    state: Value,
    generation: u64,
) -> crate::native_v2_contract::DeliveryCheckpoint {
    crate::native_v2_contract::DeliveryCheckpoint {
        generation: PositiveInteger::new(generation).assert_value(),
        state,
    }
}

/// A later CI repair replaces worker output, while delivery facts belong to the host.
pub(crate) fn delivery_history(state: Value) -> Vec<crate::full_v1_reducer::DurableExecution> {
    use crate::full_v1_reducer::{
        DurableExecution, DurableExecutionState, HistoryPosition, StructuralOccurrence,
    };
    ["deliver", "worker"]
        .into_iter()
        .enumerate()
        .map(|(index, name)| {
            let sequence = index as u64 + 1;
            DurableExecution {
                origin_run_id: None,
                branch: None,
                delivery_state: (index == 0).then(|| {
                    crate::full_v1_reducer::DeliveryHistory::Acknowledged(delivery_checkpoint(
                        state.clone(),
                        2,
                    ))
                }),
                dispatch_position: HistoryPosition::new(sequence * 2).assert_value(),
                node_instance: NodeInstanceId::new(sequence).assert_value(),
                execution: ExecutionId::new(sequence).assert_value(),
                occurrence: StructuralOccurrence {
                    node: NodeName::new(name).assert_value(),
                    map_indices: Vec::new(),
                },
                attempt: PositiveInteger::new(1).assert_value(),
                input: Value::Null,
                state: DurableExecutionState::Settled {
                    position: HistoryPosition::new(sequence * 2 + 1).assert_value(),
                    outcome: WorkerOutcome::Verified {
                        output: json!({"reviewResponses":[]}),
                        artifacts: Vec::new(),
                    },
                },
            }
        })
        .collect()
}

pub(crate) async fn restart_delivery_state(repository: &std::path::Path, state: Value) -> Value {
    use crate::native_v2_supervisor::checkpoints::{DeliveryCheckpointStore, RunCheckpointStore};
    let store = DeliveryCheckpointStore::new(repository.to_owned());
    store
        .finish(&delivery_history(state.clone()))
        .await
        .assert_value();
    drop(store);
    // Restart has no execution seed and does not construct a workspace/Restic store.
    let recovered = DeliveryCheckpointStore::new(repository.to_owned());
    recovered.finish(&[]).await.assert_value();
    let retained = recovered
        .delivery_state()
        .await
        .assert_value()
        .assert_value();
    assert_eq!(retained.state, state);
    assert_eq!(std::fs::read_dir(repository).assert_value().count(), 1);
    retained.state
}

#[path = "test_support/delivery_recovery_tests.rs"]
mod delivery_recovery_tests;
pub(crate) use delivery_recovery_tests::interrupted_delivery_state;

/// Direct adapter fixture for a null-output worker; production dispatch owns both session IDs.
pub(crate) fn null_worker_invocation(
    request: NodeRunRequest,
    session: Arc<dyn NodeSession>,
) -> DriverInvocation {
    let provider_home_slot =
        if session_scope(&request.invocation.binding).assert_value() == SessionScope::Execution {
            NodeInstanceId::new(request.invocation.reference.execution.get()).assert_value()
        } else {
            request.invocation.reference.node_instance
        };
    DriverInvocation {
        file_roots: Vec::new(),
        dispatch: request.dispatch,
        host_context: None,
        provider_session_slot: request.invocation.reference.node_instance,
        provider_home_slot,
        auxiliary: false,
        node: request.invocation,
        role: NodeRole::Worker,
        response: NodeResponseContract::Worker {
            output: openengine_cluster_protocol::PayloadType::Null,
        },
        environment: request.environment,
        session,
    }
}

/// Exercise direct adapter rejection and retain its session for explicit cleanup assertions.
#[cfg(unix)]
pub(crate) async fn run_null_worker<T: NodeDriver + SessionFactory>(
    adapter: &T,
    request: NodeRunRequest,
) -> (
    Result<WorkerOutcome, NodeRunnerError>,
    String,
    Arc<dyn NodeSession>,
) {
    let session = adapter
        .open(&request.invocation, &request.environment)
        .await
        .assert_value();
    let invocation = null_worker_invocation(request, session.clone());
    let (_cancel, control, mut durable) = control();
    let (result, logs) = tokio::join!(adapter.run(invocation, control), async {
        let mut logs = Vec::new();
        while let Ok(output) = durable.recv_output().await {
            logs.push(output.text);
        }
        logs.join("\n")
    });
    (result, logs, session)
}
