use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use openengine_cluster_protocol::{
    GraphNode, GraphSpec, NodeName, RunId, Sha256Digest, TerminalResult, WorkerErrorCode,
    WorkerOutcome,
};
use serde_json::{Value, json};

use super::*;
use crate::native_v2_admission::NativeV2Admission;
use crate::native_v2_contract::RunSubmission;
use crate::execution::SessionScope;
use crate::native_v2_runner::test_support::CountingSession;
use crate::native_v2_runner::{
    DriverControl, DriverInvocation, LiveOutput, LiveOutputStream, NativeNodeRunner, NodeDriver,
    NodeRole, NodeSession, SessionFactory,
};
use crate::v2_run_ledger::CreateRun;
use crate::v2_run_ledger::fake::FakeRunLedger;

#[derive(Default)]
struct FakeSessionFactory {
    opened: AtomicUsize,
    closed: Arc<AtomicUsize>,
}

#[async_trait]
impl SessionFactory for FakeSessionFactory {
    async fn open(
        &self,
        _invocation: &NodeInvocation,
        _environment: &ResolvedEnvironment,
    ) -> Result<Arc<dyn NodeSession>, NodeRunnerError> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        Ok(Arc::new(CountingSession {
            closed: self.closed.clone(),
        }))
    }
}

#[derive(Clone)]
enum Behavior {
    Complete {
        delay: Duration,
        outcome: WorkerOutcome,
    },
    RunTool {
        delay: Duration,
        outcome: WorkerOutcome,
    },
    Fail(NodeRunnerError),
    Reported {
        message: &'static str,
        result: Result<WorkerOutcome, NodeRunnerError>,
    },
    Together(Arc<tokio::sync::Barrier>),
    CancelAfterStart(Arc<tokio::sync::Barrier>, NodeRunnerError),
    DelayedCancellation {
        cancelled: Arc<tokio::sync::Notify>,
        cleanup: Arc<tokio::sync::Notify>,
    },
    VerifierThenHang(WorkerOutcome),
    Hang,
}

#[derive(Default)]
struct DriverState {
    scripts: BTreeMap<String, VecDeque<Behavior>>,
    starts: Vec<String>,
    contexts: Vec<(ExecutionRef, crate::native_v2_runner::NodeDispatchMetadata)>,
    emissions: Vec<String>,
    cancellations: Vec<String>,
    active: usize,
    max_active: usize,
}

#[derive(Clone, Default)]
struct FakeDriver {
    state: Arc<StdMutex<DriverState>>,
}

impl FakeDriver {
    fn scripted(scripts: impl IntoIterator<Item = (&'static str, Vec<Behavior>)>) -> Self {
        let state = DriverState {
            scripts: scripts
                .into_iter()
                .map(|(node, values)| (node.to_owned(), values.into()))
                .collect(),
            ..DriverState::default()
        };
        Self {
            state: Arc::new(StdMutex::new(state)),
        }
    }

    fn state(&self) -> MutexGuard<'_, DriverState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn starts(&self, node: &str) -> usize {
        self.state()
            .starts
            .iter()
            .filter(|started| started.as_str() == node)
            .count()
    }

    fn cancellations(&self, node: &str) -> usize {
        self.state()
            .cancellations
            .iter()
            .filter(|cancelled| cancelled.as_str() == node)
            .count()
    }

    fn emissions(&self, node: &str) -> usize {
        self.state()
            .emissions
            .iter()
            .filter(|emitted| emitted.as_str() == node)
            .count()
    }

    fn max_active(&self) -> usize {
        self.state().max_active
    }
}

#[async_trait]
impl NodeDriver for FakeDriver {
    async fn run(
        &self,
        invocation: DriverInvocation,
        mut control: DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        let node = invocation.node.reference.node.as_str().to_owned();
        let behavior = {
            let mut state = self.state();
            state.starts.push(node.clone());
            state
                .contexts
                .push((invocation.node.reference.clone(), invocation.dispatch));
            state.active += 1;
            state.max_active = state.max_active.max(state.active);
            state
                .scripts
                .get_mut(&node)
                .and_then(VecDeque::pop_front)
                .unwrap_or_else(|| Behavior::Complete {
                    delay: Duration::ZERO,
                    outcome: success_for(invocation.role),
                })
        };
        control
            .emit(LiveOutput::new(LiveOutputStream::Output, node.clone())?)
            .await?;
        self.state().emissions.push(node.clone());
        let running_tool = matches!(behavior, Behavior::RunTool { .. });
        if running_tool {
            control.provider_tool(false);
        }
        let result = match behavior {
            Behavior::Complete { delay, outcome } | Behavior::RunTool { delay, outcome } => {
                tokio::select! {
                    _ = tokio::time::sleep(delay) => Ok(outcome),
                    _ = control.cancelled() => {
                        self.state().cancellations.push(node.clone());
                        Err(NodeRunnerError::Cancelled)
                    }
                }
            }
            Behavior::Together(barrier) => {
                tokio::select! {
                    _ = barrier.wait() => Ok(success_for(invocation.role)),
                    _ = control.cancelled() => Err(NodeRunnerError::Cancelled),
                }
            }
            Behavior::CancelAfterStart(barrier, error) => {
                barrier.wait().await;
                control.cancelled().await;
                self.state().cancellations.push(node.clone());
                Err(error)
            }
            Behavior::Hang => {
                control.cancelled().await;
                self.state().cancellations.push(node.clone());
                Err(NodeRunnerError::Cancelled)
            }
            Behavior::DelayedCancellation { cancelled, cleanup } => {
                control.cancelled().await;
                self.state().cancellations.push(node.clone());
                cancelled.notify_one();
                cleanup.notified().await;
                Err(NodeRunnerError::Cancelled)
            }
            Behavior::VerifierThenHang(outcome) => {
                crate::native_v2_capsule::provider_process::report_verifier_result(
                    &outcome,
                    &[],
                    &control,
                )
                .await?;
                control.cancelled().await;
                self.state().cancellations.push(node.clone());
                Err(NodeRunnerError::Cancelled)
            }
            Behavior::Fail(error) => Err(error),
            Behavior::Reported { message, result } => {
                control
                    .emit(LiveOutput::diagnostic(
                        openengine_cluster_protocol::FailureDiagnosticKind::Failure,
                        message,
                    ))
                    .await?;
                result
            }
        };
        if running_tool {
            control.provider_tool(true);
        }
        if let Ok(outcome) = &result {
            crate::native_v2_capsule::provider_process::report_verifier_result(
                outcome,
                &[],
                &control,
            )
            .await?;
        }
        self.state().active -= 1;
        result
    }
}

fn success_for(role: NodeRole) -> WorkerOutcome {
    match role {
        NodeRole::Worker | NodeRole::GitDelivery | NodeRole::CommentDelivery => {
            WorkerOutcome::Verified {
                output: Value::Null,
                artifacts: Vec::new(),
            }
        }
        NodeRole::Verifier => verifier_outcome("accepted"),
    }
}

fn verifier_outcome(label: &str) -> WorkerOutcome {
    WorkerOutcome::Verifier {
        output: Value::Null,
        signals: BTreeMap::from([(
            serde_json::from_value(json!("verdict")).assert_value_with("field name"),
            serde_json::from_value(json!(label)).assert_value_with("enum label"),
        )]),
        diagnostic: Value::Null,
        artifacts: Vec::new(),
    }
}

struct Harness {
    supervisor: NativeV2Supervisor,
    ledger: Arc<FakeRunLedger>,
    driver: Arc<FakeDriver>,
    sessions: Arc<FakeSessionFactory>,
}

impl Harness {
    fn spawn_drive(
        &self,
    ) -> tokio::task::JoinHandle<Result<TerminalResult, NativeV2SupervisorError>> {
        let supervisor = self.supervisor.clone();
        tokio::spawn(async move { supervisor.drive().await })
    }
}

#[derive(Clone, Default)]
struct FakeLiveRegistrar {
    registered: Arc<StdMutex<Vec<ExecutionRef>>>,
    closed: Arc<StdMutex<usize>>,
}

struct FakeLiveRegistration {
    closed: Arc<StdMutex<usize>>,
}

#[derive(Clone)]
struct RejectLiveRegistrar {
    driver: Arc<FakeDriver>,
}

#[async_trait]
impl LiveOutputRegistrar for FakeLiveRegistrar {
    async fn register(
        &self,
        reference: &ExecutionRef,
        _source: LiveOutputSource,
    ) -> Result<Box<dyn LiveOutputRegistration>, LiveOutputUnavailable> {
        self.registered
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(reference.clone());
        Ok(Box::new(FakeLiveRegistration {
            closed: self.closed.clone(),
        }))
    }
}

#[async_trait]
impl LiveOutputRegistration for FakeLiveRegistration {
    async fn close(self: Box<Self>) {
        *self
            .closed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) += 1;
    }
}

#[async_trait]
impl LiveOutputRegistrar for RejectLiveRegistrar {
    async fn register(
        &self,
        _reference: &ExecutionRef,
        _source: LiveOutputSource,
    ) -> Result<Box<dyn LiveOutputRegistration>, LiveOutputUnavailable> {
        while self.driver.emissions("worker") == 0 {
            tokio::task::yield_now().await;
        }
        Err(LiveOutputUnavailable)
    }
}

async fn harness(graph: GraphSpec, initial_input: Value, driver: FakeDriver) -> Harness {
    harness_with_session_scope(graph, initial_input, driver, SessionScope::Execution).await
}

async fn harness_with_session_scope(
    graph: GraphSpec,
    initial_input: Value,
    driver: FakeDriver,
    session_scope: SessionScope,
) -> Harness {
    harness_with_options(
        graph,
        initial_input,
        driver,
        HarnessOptions {
            max_concurrency: None,
            session_scope,
            resolver: None,
        },
    )
    .await
}

struct HarnessOptions {
    max_concurrency: Option<u64>,
    session_scope: SessionScope,
    resolver: Option<Arc<dyn RunConnectionResolver>>,
}

async fn harness_with_options(
    graph: GraphSpec,
    initial_input: Value,
    driver: FakeDriver,
    options: HarnessOptions,
) -> Harness {
    let runtime_nodes = executable_names(&graph.root)
        .into_iter()
        .map(|name| {
            let connections = if options.resolver.is_some() {
                json!({name.clone(): ["OPENAI_API_KEY"]})
            } else {
                json!({})
            };
            if crate::native_v2_request::find(
                &graph.root,
                &NodeName::new(name.clone()).assert_value(),
            )
            .is_some_and(|node| {
                matches!(
                    node.worker.as_str(),
                    crate::native_v2_request::ASK_WORKER_REF
                        | crate::native_v2_wait::WAIT_WORKER_REF
                        | crate::native_v2_request::inbox::INBOX_WORKER_REF
                        | openengine_cluster_protocol::HANDOFF_WORKER_REF
                        | openengine_cluster_protocol::TRIGGER_WORKER_REF
                )
            }) {
                return (name, json!({"kind":"request"}));
            }
            (
                name,
                json!({
                    "kind": "agent",
                    "model": "gpt-5.6",
                    "effort": "max",
                    "sessionScope": options.session_scope,
                    "connections": connections
                }),
            )
        })
        .collect::<serde_json::Map<_, _>>();
    let submission: RunSubmission = serde_json::from_value(json!({
        "title": "Supervisor test",
        "graph": graph,
        "initialInput": initial_input,
        "runtime": {
            "harness": "codex",
            "provider": "openai",
            "size": "medium",
            "maxConcurrency":options.max_concurrency,
            "nodes": runtime_nodes
        },
        "source": {
            "repository": "open-engine/zeroshot",
            "branch": "main",
            "revision": "0123456789abcdef0123456789abcdef01234567"
        },
        "submissionKey": "supervisor-test"
    }))
    .assert_value_with("valid submission");
    let submission_key = submission.submission_key.clone();
    let harnesses = crate::harnesses::HarnessRegistry::local();
    let mut context = crate::native_v2_admission::NativeV2AdmissionContext::new(
        &harnesses,
        DeliveryPolicy::Optional,
    );
    context.request_inbox = true;
    let admitted = NativeV2Admission
        .admit_with_context(submission, context)
        .await
        .assert_value_with("graph admits");
    let run_id = RunId::new("run-supervisor-test");
    let ledger = Arc::new(FakeRunLedger::new());
    ledger
        .create_or_get(CreateRun {
            run_id: run_id.clone(),
            submission_key,
            submission_digest: Sha256Digest::new("0".repeat(64)).assert_value_with("digest"),
            admitted: admitted.clone(),
        })
        .await
        .assert_value_with("create run");
    let driver = Arc::new(driver);
    let sessions = Arc::new(FakeSessionFactory::default());
    let runner = Arc::new(
        NativeNodeRunner::new(&admitted, driver.clone(), sessions.clone())
            .assert_value_with("runner"),
    );
    let environment = match options.resolver {
        Some(resolver) => RunEnvironment::with_resolver(
            &admitted.runtime,
            admitted.environment.as_ref(),
            BTreeMap::new(),
            DynamicConnectionPlan {
                resolver,
                keys: admitted
                    .runtime
                    .connection_requirements()
                    .into_keys()
                    .collect(),
                source_connection: None,
            },
        ),
        None => RunEnvironment::exact(
            &admitted.runtime,
            admitted.environment.as_ref(),
            BTreeMap::new(),
        ),
    }
    .assert_value_with("run environment");
    Harness {
        supervisor: NativeV2Supervisor::new(run_id, ledger.clone(), runner, Arc::new(environment)),
        ledger,
        driver,
        sessions,
    }
}

#[path = "tests/launch.rs"]
mod launch;
#[path = "tests/support_graph.rs"]
mod support_graph;
use support_graph::*;
#[path = "tests/cases_1.rs"]
mod cases_1;
#[path = "tests/cases_2.rs"]
mod cases_2;
#[path = "tests/cases_3.rs"]
mod cases_3;
#[path = "tests/delivery_gate.rs"]
mod delivery_gate;
#[path = "tests/resolution.rs"]
mod resolution;

use openengine_cluster_testkit::assertions::{AssertValue};

#[path = "tests/startup.rs"]
mod startup;

#[path = "tests/terminalization.rs"]
mod terminalization;

#[path = "tests/verifier_evidence.rs"]
mod verifier_evidence;

#[path = "tests/failure_logs.rs"]
mod failure_logs;
#[path = "tests/provider_quotas.rs"]
mod provider_quotas;

#[path = "tests/versions.rs"]
mod versions;

#[path = "tests/checkpoint_seed.rs"]
mod checkpoint_seed;
#[path = "tests/checkpoints.rs"]
mod checkpoint_tests;
#[path = "tests/identity_floor.rs"]
mod identity_floor;

#[path = "tests/postmortem.rs"]
mod postmortem_tests;

#[path = "tests/suspension.rs"]
mod suspension_tests;

#[path = "tests/inbox.rs"]
mod inbox_tests;

#[path = "tests/concurrency.rs"]
mod concurrency;

#[path = "tests/input_sizes.rs"]
mod input_sizes;

#[path = "tests/artifacts.rs"]
mod artifacts;
