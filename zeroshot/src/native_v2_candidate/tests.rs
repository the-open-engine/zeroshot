#![cfg(unix)]

use std::any::{Any, TypeId};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use openengine_cluster_protocol::{
    IdempotencyKey, NodeName, RunAttachEventNotification, RunAttachParams, RunForceParams, RunId,
    HostedRunListPageParams, RunLogEventNotification, RunLogsParams, RunStatus, RunStatusParams,
    RunSubmitParams, RunSubmitResult, RunWatchParams, TerminalResult, WorkerOutcome,
};
use openengine_cluster_server::{ClusterBackend, ConnectionContext};
use serde_json::{json, Value};

use super::*;
use crate::execution::process::HostedProcessPool;
use crate::execution::SessionScope;
use crate::native_v2_candidate::test_support::{
    TestDirectory, TestGitRepository, full_graph, git_output, success_node,
};
use crate::native_v2_admission::NativeV2Admission;
use crate::native_v2_capsule::{NativeCapsuleNodeEndpoint, RemoteCapsuleNodeRunner};
use crate::native_v2_cli::execution::{CliExecutionContext, execute_native_v2_cli_with_context};
use crate::native_v2_cli::{
    CliOutcome, CliRunForceResult, CliRunListResult, CliRunStatusResult,
    CliRunWatchEventNotification, CliSubscription, CliSubscriptionItem, NativeV2CliBackend,
    NativeV2CliCommand, NativeV2CliError, NeverDetach, RunCommand, RunGraph, TargetAdd,
    PreparedRunRequest,
};
use crate::native_v2_platform::{
    AllocatedCapsule, CapsuleAllocationUnavailable, CapsuleAllocator, CapsuleCleanup,
    CapsuleCleanupUnavailable, CapsuleDestroyed, ControllerClaimUnavailable,
    ExclusiveControllerClaim, NativeV2PlatformController,
};
use crate::native_v2_contract::{
    ClaudeProvider, CodexProvider, DeclaredConnections, DeclaredEnvironment,
    EnvironmentVariableName, NodeInvocation, RunSubmission, RunTitle, RuntimePlan, SourceBranchId,
    SourceRepositoryId, SourceRevisionId, ResolvedSource,
};
use crate::native_v2_delivery::{
    SourceDeliveryRead, SourceDeliverySnapshot, SourceHeadReconciliation,
    SourceReconciliationOutcome, DeliveryPollPolicy, DeliveryTarget, SourceDeliveryError,
    SourceChecks, SourceDeliveryCredential, SourceMergeRequestOutcome, SourcePushRequest,
    SourceReviewObservation, SourceReviewReceipt, SourceReviewRequest, SourceReviewState,
    GITHUB_TOKEN_ENV,
};
use crate::native_v2_runner::{NodeRole, NodeRunner};
use crate::native_v2_supervisor::{RunEnvironment, RunRuntimeExit};
use crate::v2_run_ledger::fake::FakeRunLedger;
use crate::worker_catalog::{self, ReasoningEffort};

type TempRepository = TestGitRepository;

impl CandidateAgents {
    fn new<T: NodeDriver + SessionFactory + 'static>(agent: Arc<T>) -> Self {
        Self {
            driver: agent.clone(),
            sessions: agent,
            memory: None,
        }
    }
}

struct ScriptedGitHub {
    remote: PathBuf,
    pushed: AtomicBool,
    merge_requested: AtomicBool,
}

impl ScriptedGitHub {
    fn new(remote: PathBuf) -> Self {
        Self {
            remote,
            pushed: AtomicBool::new(false),
            merge_requested: AtomicBool::new(false),
        }
    }
}

#[async_trait]
impl SourceDeliveryAuthority for ScriptedGitHub {
    fn forge_credential_field(&self) -> Option<&'static str> {
        Some(GITHUB_TOKEN_ENV)
    }

    async fn observe_review_base(
        &self,
        workspace: &std::path::Path,
        target: &DeliveryTarget,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<Option<String>, SourceDeliveryError> {
        crate::native_v2_candidate::test_support::local_delivery_authority(workspace, &self.remote)
            .observe_review_base(workspace, target, credential)
            .await
    }

    async fn observe_delivery(
        &self,
        request: SourceDeliveryRead<'_>,
        _credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceDeliverySnapshot, SourceDeliveryError> {
        let head_revision = request
            .known_review
            .map(|review| review.head_revision.clone());
        let review = request.known_review.map(|review| {
            review.observation(SourceReviewState::Open {
                checks: SourceChecks::Pending,
            })
        });
        Ok(SourceDeliverySnapshot {
            review,
            head_revision,
        })
    }

    async fn reconcile_delivery_head(
        &self,
        _request: SourceHeadReconciliation<'_>,
        _credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReconciliationOutcome, SourceDeliveryError> {
        Ok(SourceReconciliationOutcome::Unchanged)
    }

    async fn push_branch(
        &self,
        request: &SourcePushRequest,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<(), SourceDeliveryError> {
        if credential.expose() != "test-github-token" {
            return Err(SourceDeliveryError::Rejected);
        }
        let status = tokio::process::Command::new("/usr/bin/git")
            .arg("-C")
            .arg(&request.workspace)
            .arg("push")
            .arg(&self.remote)
            .arg(format!("HEAD:refs/heads/{}", request.head_branch))
            .status()
            .await
            .map_err(|_| SourceDeliveryError::Unavailable)?;
        let published = status.success();
        self.pushed.store(published, Ordering::SeqCst);
        published.then_some(()).ok_or(SourceDeliveryError::Rejected)
    }

    async fn open_or_update_review(
        &self,
        request: &SourceReviewRequest,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReviewReceipt, SourceDeliveryError> {
        if credential.expose() != "test-github-token" || !self.pushed.load(Ordering::SeqCst) {
            return Err(SourceDeliveryError::Rejected);
        }
        let target = request.target.clone();
        let head = (request.head_branch.clone(), request.head_revision.clone());
        Ok(SourceReviewReceipt {
            review_id: "17".to_owned(),
            repository: target.repository,
            target_branch: target.target_branch,
            head_branch: head.0,
            head_revision: head.1,
        })
    }

    async fn inspect_review(
        &self,
        review: &SourceReviewReceipt,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReviewObservation, SourceDeliveryError> {
        if credential.expose() != "test-github-token" {
            return Err(SourceDeliveryError::Rejected);
        }
        let state = if self.merge_requested.load(Ordering::SeqCst) {
            SourceReviewState::Merged {
                merge_revision: review.head_revision.clone(),
            }
        } else {
            SourceReviewState::Open {
                checks: SourceChecks::NotRequired,
            }
        };
        Ok(review.observation(state))
    }

    async fn request_merge(
        &self,
        _review: &SourceReviewReceipt,
        credential: SourceDeliveryCredential<'_>,
        _checkpoint: &dyn crate::source_code_provider::SourceReviewCheckpoint,
    ) -> Result<SourceMergeRequestOutcome, SourceDeliveryError> {
        if credential.expose() != "test-github-token" {
            return Err(SourceDeliveryError::Rejected);
        }
        self.merge_requested.store(true, Ordering::SeqCst);
        Ok(SourceMergeRequestOutcome::Accepted)
    }
}

struct AgentSession(AtomicBool);

#[async_trait]
impl NodeSession for AgentSession {
    fn as_any(&self) -> &dyn Any {
        self
    }

    async fn is_live(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    async fn close(&self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ScriptedRun {
    node: String,
    role: NodeRole,
    environment: Vec<String>,
    session: Option<usize>,
}

fn scripted_run(node: &str, role: NodeRole, environment: &[&str], session: usize) -> ScriptedRun {
    ScriptedRun {
        node: node.to_owned(),
        role,
        environment: environment.iter().map(|name| (*name).to_owned()).collect(),
        session: Some(session),
    }
}

struct ScriptedAgent {
    workspace: PathBuf,
    sessions: Mutex<Vec<Arc<AgentSession>>>,
    runs: Mutex<Vec<ScriptedRun>>,
    closed_runs: Mutex<Vec<RunId>>,
}

impl ScriptedAgent {
    fn new(workspace: PathBuf) -> Self {
        Self {
            workspace,
            sessions: Mutex::new(Vec::new()),
            runs: Mutex::new(Vec::new()),
            closed_runs: Mutex::new(Vec::new()),
        }
    }

    fn runs(&self) -> Vec<ScriptedRun> {
        self.runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn opened_sessions(&self) -> usize {
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    fn session_index(&self, session: &Arc<dyn NodeSession>) -> Option<usize> {
        let session = Arc::as_ptr(session).cast::<()>();
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .position(|opened| Arc::as_ptr(opened).cast::<()>() == session)
    }
}

#[async_trait]
impl SessionFactory for ScriptedAgent {
    async fn open(
        &self,
        _invocation: &NodeInvocation,
        _environment: &ResolvedEnvironment,
    ) -> Result<Arc<dyn NodeSession>, NodeRunnerError> {
        let session = Arc::new(AgentSession(AtomicBool::new(true)));
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(session.clone());
        Ok(session)
    }
}

#[async_trait]
impl NodeDriver for ScriptedAgent {
    async fn close_run(&self, run_id: &RunId) {
        self.closed_runs.lock().assert_value().push(run_id.clone());
    }

    async fn run(
        &self,
        invocation: DriverInvocation,
        control: DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        let session = self.session_index(&invocation.session);
        self.runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(ScriptedRun {
                node: invocation.node.reference.node.as_str().to_owned(),
                role: invocation.role,
                environment: invocation
                    .environment
                    .iter()
                    .map(|(name, _)| name.as_str().to_owned())
                    .collect(),
                session,
            });
        match invocation.role {
            NodeRole::Worker => {
                fs::write(self.workspace.join("result.txt"), "native v2\n")
                    .map_err(|_| NodeRunnerError::Driver)?;
                control
                    .emit(crate::native_v2_runner::LiveOutput::new(
                        crate::native_v2_runner::LiveOutputStream::Output,
                        "worker: mutation ready",
                    )?)
                    .await?;
                Ok(WorkerOutcome::Verified {
                    output: Value::Null,
                    artifacts: Vec::new(),
                })
            }
            NodeRole::Verifier => Ok(WorkerOutcome::Verifier {
                output: Value::Null,
                signals: BTreeMap::new(),
                diagnostic: Value::Null,
                artifacts: Vec::new(),
            }),
            NodeRole::GitDelivery | NodeRole::CommentDelivery => Err(NodeRunnerError::InvalidRole),
        }
    }
}

#[derive(Clone, Default)]
struct ClaimAuthority(Arc<AtomicBool>);

struct Claim(Arc<AtomicBool>);

impl ExclusiveControllerClaim for Claim {}

impl Drop for Claim {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

struct ConfirmCleanup(AtomicUsize);

#[async_trait]
impl CapsuleCleanup for ConfirmCleanup {
    async fn destroy_or_confirm_absent(
        &self,
        _exit: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(CapsuleDestroyed::confirmed())
    }
}

struct CandidateAllocator {
    claims: ClaimAuthority,
    workspace: PathBuf,
    target: DeliveryTarget,
    github: Arc<ScriptedGitHub>,
    agent: Arc<ScriptedAgent>,
    lane_agents: Vec<(RuntimeLane, Arc<ScriptedAgent>)>,
    cleanup: Arc<ConfirmCleanup>,
}

#[path = "tests/cli_backend.rs"]
mod cli_backend;
use cli_backend::InProcessCliBackend;

#[async_trait]
impl CapsuleAllocator for CandidateAllocator {
    async fn claim_controller(
        &self,
        _run_id: &RunId,
    ) -> Result<Arc<dyn ExclusiveControllerClaim>, ControllerClaimUnavailable> {
        if self.claims.0.swap(true, Ordering::SeqCst) {
            return Err(ControllerClaimUnavailable);
        }
        Ok(Arc::new(Claim(self.claims.0.clone())))
    }

    async fn allocate(
        &self,
        request: crate::native_v2_platform::CapsuleAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, CapsuleAllocationUnavailable> {
        let crate::native_v2_platform::CapsuleAllocationRequest {
            run_id: _run_id,
            admitted,
            github_token: _github_token,
            ..
        } = request;
        let delivery = Arc::new(NativeV2DeliveryAdapter::new(
            NativeV2DeliveryConfig {
                local_branch: None,
                delivery_run_id: RunId::new("candidate-test"),
                adopt_existing_delivery: false,
                git_identity: None,
                commit_identity: None,
                commit_co_author: None,
                workspace: self.workspace.clone(),
                git_program: PathBuf::from("/usr/bin/git"),
                target: self.target.clone(),
                poll: DeliveryPollPolicy::new(3, Duration::ZERO)
                    .map_err(|_| CapsuleAllocationUnavailable::Runtime)?,
            },
            self.github.clone(),
        ));
        let mut agents = BTreeMap::from([(
            admitted.runtime.lane(),
            CandidateAgents::new(self.agent.clone()),
        )]);
        agents.extend(
            self.lane_agents
                .iter()
                .map(|(lane, agent)| (lane.clone(), CandidateAgents::new(agent.clone()))),
        );
        let local = assemble_runner(
            admitted,
            agents,
            CandidateBindings {
                issues: None,
                scripts: None,
                git: Some(delivery),
                comment: None,
            },
            CandidatePlacement::Capsule,
        )
        .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        let endpoint = Arc::new(NativeCapsuleNodeEndpoint::new(Arc::new(local)));
        let remote = Arc::new(RemoteCapsuleNodeRunner::new(endpoint));
        Ok(AllocatedCapsule {
            launch_controller: None,
            request_continuation: None,
            file_publisher: None,
            node_instance_floor: Default::default(),
            vector_seed: Vec::new(),
            checkpoints: None,
            execution_seed: Vec::new(),
            loss: remote.connection_loss(),
            runner: remote,
            cleanup: self.cleanup.clone(),
        })
    }

    async fn destroy_or_confirm_absent(
        &self,
        _run_id: &RunId,
        exit: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        self.cleanup.destroy_or_confirm_absent(exit).await
    }
}

#[tokio::test]
async fn platform_oecp_candidate_runs_worker_and_trusted_merge_entirely_through_v2() {
    let repository = TempRepository::candidate();
    let target = DeliveryTarget::new("acme/project", "main", repository.base.clone())
        .assert_value_with("delivery target");
    let github = Arc::new(ScriptedGitHub::new(repository.remote.clone()));
    let agent = Arc::new(ScriptedAgent::new(repository.workspace.clone()));
    let cleanup = Arc::new(ConfirmCleanup(AtomicUsize::new(0)));
    let allocator = Arc::new(CandidateAllocator {
        claims: ClaimAuthority::default(),
        workspace: repository.workspace.clone(),
        target,
        github: github.clone(),
        agent: agent.clone(),
        lane_agents: Vec::new(),
        cleanup: cleanup.clone(),
    });
    let ledger = Arc::new(FakeRunLedger::new());
    let controller = Arc::new(
        NativeV2PlatformController::new(ledger, allocator)
            .await
            .assert_value_with("controller"),
    );
    let submitted = submit_through_cli(
        &repository,
        controller.clone(),
        RuntimePlanKind::Codex,
        available_environment(&[
            (GITHUB_TOKEN_ENV, "test-github-token"),
            ("OPENAI_API_KEY", "test-provider-token"),
        ]),
    )
    .await;
    let direct_status = ClusterBackend::run_status(
        &*controller,
        &ConnectionContext::default(),
        RunStatusParams::new(submitted.run_id.clone()),
    )
    .await
    .assert_value_with("direct OECP status");
    assert_eq!(direct_status.run_id, submitted.run_id);
    let terminal = wait_for_terminal(&controller, &submitted.run_id).await;

    let output = match terminal {
        TerminalResult::Succeeded { output } => Some(output),
        TerminalResult::Failed { .. } => None,
    }
    .assert_value_with("candidate succeeded");
    assert_eq!(output.pointer("/delivery/outcome"), Some(&json!("merged")));
    assert_eq!(
        output.pointer("/delivery/repository"),
        Some(&json!("acme/project"))
    );
    assert_eq!(
        agent.runs(),
        [scripted_run(
            "worker",
            NodeRole::Worker,
            &["OPENAI_API_KEY"],
            0
        )]
    );
    assert!(github.pushed.load(Ordering::SeqCst));
    assert!(github.merge_requested.load(Ordering::SeqCst));
    assert_eq!(cleanup.0.load(Ordering::SeqCst), 1);
    assert!(repository.workspace.join("result.txt").is_file());
    assert!(!git_output(&repository.remote, &["show-ref", "--heads"]).is_empty());
}

#[tokio::test]
async fn platform_oecp_candidate_runs_each_agent_node_on_its_own_lane_and_provider_access() {
    let repository = TempRepository::candidate();
    let target = DeliveryTarget::new("acme/project", "main", repository.base.clone())
        .assert_value_with("delivery target");
    let github = Arc::new(ScriptedGitHub::new(repository.remote.clone()));
    let codex = Arc::new(ScriptedAgent::new(repository.workspace.clone()));
    let claude = Arc::new(ScriptedAgent::new(repository.workspace.clone()));
    let cleanup = Arc::new(ConfirmCleanup(AtomicUsize::new(0)));
    let allocator = Arc::new(CandidateAllocator {
        claims: ClaimAuthority::default(),
        workspace: repository.workspace.clone(),
        target,
        github: github.clone(),
        agent: codex.clone(),
        lane_agents: vec![(claude_anthropic(), claude.clone())],
        cleanup: cleanup.clone(),
    });
    let controller = Arc::new(
        NativeV2PlatformController::new(Arc::new(FakeRunLedger::new()), allocator)
            .await
            .assert_value_with("controller"),
    );
    let submitted = submit_through_cli(
        &repository,
        controller.clone(),
        RuntimePlanKind::ClaudeReviewer,
        available_environment(&[
            (GITHUB_TOKEN_ENV, "test-github-token"),
            ("OPENAI_API_KEY", "test-openai-token"),
            ("ANTHROPIC_API_KEY", "test-anthropic-token"),
        ]),
    )
    .await;
    let terminal = wait_for_terminal(&controller, &submitted.run_id).await;

    assert!(
        matches!(terminal, TerminalResult::Succeeded { .. }),
        "cross-lane candidate must succeed: {terminal:?}"
    );
    for agent in [&codex, &claude] {
        assert!(
            agent
                .closed_runs
                .lock()
                .assert_value()
                .contains(&submitted.run_id)
        );
    }
    assert_eq!(
        codex.runs(),
        [scripted_run(
            "worker",
            NodeRole::Worker,
            &["OPENAI_API_KEY"],
            0
        )]
    );
    assert_eq!(
        claude.runs(),
        [scripted_run(
            "reviewer",
            NodeRole::Verifier,
            &["ANTHROPIC_API_KEY"],
            0
        )]
    );
    assert!(github.merge_requested.load(Ordering::SeqCst));
    assert_eq!(cleanup.0.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn node_instance_session_reused_through_a_loop_stays_on_its_lane() {
    let root = TestDirectory::new("candidate-session-lanes");
    let mut admitted = crate::native_v2_runner::test_support::admitted();
    set_agent_lane(
        admitted
            .runtime
            .nodes_mut()
            .get_mut(&NodeName::new("looped").assert_value())
            .assert_value(),
        claude_anthropic(),
    );
    let codex = Arc::new(ScriptedAgent::new(root.path().to_owned()));
    let claude = Arc::new(ScriptedAgent::new(root.path().to_owned()));
    let runner = assemble_runner(
        &admitted,
        BTreeMap::from([
            (codex_openai(), CandidateAgents::new(codex.clone())),
            (claude_anthropic(), CandidateAgents::new(claude.clone())),
        ]),
        CandidateBindings {
            issues: None,
            scripts: None,
            git: Some(routing_delivery(root.path())),
            comment: None,
        },
        CandidatePlacement::Local(SessionBoundary::Run),
    )
    .assert_value_with("candidate runner");

    for execution in 1..=2 {
        let mut request = crate::native_v2_runner::test_support::request(
            "candidate-session-lanes",
            "looped",
            (1, execution),
        );
        set_agent_lane(&mut request.invocation.binding, claude_anthropic());
        runner
            .start(request)
            .await
            .assert_value_with("start looped execution")
            .completion()
            .await
            .assert_value_with("looped execution completes");
    }

    let looped = scripted_run("looped", NodeRole::Worker, &[], 0);
    assert_eq!(claude.runs(), [looped.clone(), looped]);
    assert_eq!(claude.opened_sessions(), 1);
    assert!(codex.runs().is_empty());
    assert_eq!(codex.opened_sessions(), 0);
}

fn set_agent_lane(binding: &mut NodeRuntimeBinding, lane: RuntimeLane) {
    let NodeRuntimeBinding::Agent {
        lane: binding_lane, ..
    } = binding
    else {
        panic!("expected an agent binding");
    };
    *binding_lane = Some(lane);
}

fn available_environment(values: &[(&str, &str)]) -> BTreeMap<EnvironmentVariableName, String> {
    values
        .iter()
        .map(|(name, value)| {
            (
                EnvironmentVariableName::new(*name).assert_value_with("environment name"),
                (*value).to_owned(),
            )
        })
        .collect()
}

async fn submit_through_cli(
    repository: &TempRepository,
    controller: Arc<NativeV2PlatformController>,
    kind: RuntimePlanKind,
    environment: BTreeMap<EnvironmentVariableName, String>,
) -> RunSubmitResult {
    let graph_path = repository.root.child("graph.json");
    let input_path = repository.root.child("input.json");
    let runtime_path = repository.root.child("runtime.json");
    fs::write(
        &graph_path,
        serde_json::to_vec(&shipping_graph(kind)).assert_value_with("encode graph"),
    )
    .assert_value_with("write graph");
    fs::write(&input_path, b"{}\n").assert_value_with("write input");
    fs::write(
        &runtime_path,
        serde_json::to_vec(&runtime(kind)).assert_value_with("encode runtime"),
    )
    .assert_value_with("write runtime");
    let backend = InProcessCliBackend { controller };
    let available = |name: &str| {
        EnvironmentVariableName::new(name)
            .ok()
            .and_then(|name| environment.get(&name))
            .map(OsString::from)
    };
    let context = CliExecutionContext::new(&backend, &available);
    let mut output = Vec::new();
    let outcome = execute_native_v2_cli_with_context(
        NativeV2CliCommand::Run(Box::new(RunCommand {
            requests: None,
            workspace: None,
            controller: Default::default(),
            cwd: None,
            worktree: None,
            source_connection: None,
            source_forge: None,

            environment: None,
            bind_environment: Default::default(),
            target: Some("candidate-platform".to_owned()),
            title: RunTitle::new("Candidate end to end").assert_value_with("title"),
            selection: crate::native_v2_cli::RunSelection::Inline {
                graph: RunGraph::File(graph_path),
                runtime: crate::native_v2_cli::RunRuntime::Exact(runtime_path),
            },
            input: input_path.into(),
            repository: Some(crate::native_v2_cli::RunRepository::GitHub(
                SourceRepositoryId::new("acme/project").assert_value(),
            )),
            branch: Some(SourceBranchId::new("main").assert_value()),
            revision: Some(
                SourceRevisionId::new("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").assert_value(),
            ),
            detach: true,
            validate_only: false,
            submission_key: Some(
                IdempotencyKey::new("candidate-e2e").assert_value_with("submission key"),
            ),
            // The in-process target has no stored GitHub connection, so the shell token is sent.
            forward_github_token: true,
        })),
        &context,
        &mut NeverDetach,
        &mut output,
    )
    .await
    .assert_value_with("CLI run");
    assert_eq!(outcome, CliOutcome::Detached);
    let mut records = serde_json::Deserializer::from_slice(&output)
        .into_iter::<Value>()
        .collect::<Result<Vec<_>, _>>()
        .assert_value_with("CLI output records");
    assert_eq!(records.len(), 2);
    assert_eq!(
        records[0]["source"],
        "acme/project@main#aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    );
    serde_json::from_value(records.pop().assert_value()).assert_value_with("CLI receipt")
}

#[tokio::test]
async fn coverage_contract_candidate_builders_bind_only_to_their_admitted_lane_and_workspace() {
    let repository = TempRepository::candidate();
    let github = Arc::new(ScriptedGitHub::new(repository.remote.clone()));
    let codex = admitted(RuntimePlanKind::Codex).await;
    let codex_config = candidate_config(RuntimePlanKind::Codex, &repository, github.clone());
    build_native_v2_candidate(&codex, codex_config).assert_value_with("Codex candidate");

    let claude = admitted(RuntimePlanKind::Claude).await;
    let claude_config = candidate_config(RuntimePlanKind::Claude, &repository, github.clone());
    build_native_v2_candidate(&claude, claude_config).assert_value_with("Claude candidate");

    let mismatch = candidate_config(RuntimePlanKind::Claude, &repository, github.clone());
    let error = build_native_v2_candidate(&codex, mismatch)
        .assert_error_with("mismatched candidate must fail");
    assert_eq!(error, NativeV2CandidateError::RuntimeMismatch);

    assert!(!CandidatePlacement::Capsule.is_local());
    assert!(CandidatePlacement::Local(SessionBoundary::Run).is_local());
    assert!(matches!(
        CandidatePlacement::Capsule.session_boundary(),
        SessionBoundary::Run
    ));
    assert!(matches!(
        CandidatePlacement::Local(SessionBoundary::Owner).session_boundary(),
        SessionBoundary::Owner
    ));

    build_native_v2_candidate_with_github_token(
        &codex,
        candidate_config(RuntimePlanKind::Codex, &repository, github.clone()),
        Some(Arc::from("private-token")),
    )
    .assert_value_with("hosted candidate with token");
    build_local_native_v2_candidate(
        &codex,
        local_candidate_config(RuntimePlanKind::Codex, &repository, github.clone()),
    )
    .assert_value_with("local candidate");
    build_local_native_v2_candidate_with_github_token(
        &codex,
        local_candidate_config(RuntimePlanKind::Codex, &repository, github.clone()),
        Some(Arc::from("private-token")),
    )
    .assert_value_with("local candidate with token");
    build_local_owner_native_v2_candidate(
        &codex,
        local_candidate_config(RuntimePlanKind::Codex, &repository, github.clone()),
        TrustedDeliveryCapabilities {
            local_git_environment: Some(BTreeMap::new()),
            ..Default::default()
        },
    )
    .assert_value_with("owner-scoped local candidate");

    let mut mismatched_workspace =
        candidate_config(RuntimePlanKind::Codex, &repository, github.clone());
    mismatched_workspace
        .delivery
        .as_mut()
        .expect("delivery fixture")
        .config
        .workspace = repository.root.child("different-workspace");
    assert_eq!(
        validate_config(&codex, &mismatched_workspace).assert_error(),
        NativeV2CandidateError::WorkspaceMismatch
    );

    build_local_native_v2_candidate(
        &claude,
        local_candidate_config(RuntimePlanKind::Claude, &repository, github.clone()),
    )
    .assert_value_with("local Claude candidate");

    let pi = admitted(RuntimePlanKind::Pi).await;
    build_native_v2_candidate(
        &pi,
        candidate_config(RuntimePlanKind::Pi, &repository, github.clone()),
    )
    .assert_value_with("Pi candidate");
    build_local_native_v2_candidate(
        &pi,
        local_candidate_config(RuntimePlanKind::Pi, &repository, github.clone()),
    )
    .assert_value_with("local Pi candidate");
    assert_eq!(
        validate_config(
            &pi,
            &candidate_config(RuntimePlanKind::Codex, &repository, github),
        )
        .assert_error(),
        NativeV2CandidateError::RuntimeMismatch
    );
}

#[tokio::test]
async fn candidate_lanes_must_be_exactly_the_admitted_effective_lanes() {
    let repository = TempRepository::candidate();
    let github = Arc::new(ScriptedGitHub::new(repository.remote.clone()));
    let config = |kind| candidate_config(kind, &repository, github.clone());
    for lane in [
        copilot_github(),
        codex_openai(),
        RuntimeLane::new("codex", (CodexProvider::OpenRouter).name()).expect("valid built-in lane"),
        claude_anthropic(),
        RuntimeLane::new("claude", (ClaudeProvider::Bedrock).name()).expect("valid built-in lane"),
    ] {
        assert_eq!(harness_config(lane.clone(), &repository).lane(), lane);
    }

    let claude_override = admitted(RuntimePlanKind::ClaudeOverride).await;
    build_native_v2_candidate(&claude_override, config(RuntimePlanKind::ClaudeOverride))
        .assert_value_with("override plan takes its Claude lane");
    assert_eq!(
        build_native_v2_candidate(&claude_override, config(RuntimePlanKind::Codex))
            .assert_error_with("the unused run-level lane must be refused"),
        NativeV2CandidateError::RuntimeMismatch
    );

    let reviewed = admitted(RuntimePlanKind::ClaudeReviewer).await;
    build_native_v2_candidate(&reviewed, config(RuntimePlanKind::ClaudeReviewer))
        .assert_value_with("mixed plan takes both lanes");
    let mut reversed = config(RuntimePlanKind::ClaudeReviewer);
    reversed.lanes.reverse();
    build_local_native_v2_candidate(&reviewed, as_local(reversed))
        .assert_value_with("lane order does not matter");
    for missing in [RuntimePlanKind::Codex, RuntimePlanKind::Claude] {
        assert_eq!(
            validate_config(&reviewed, &config(missing)).assert_error(),
            NativeV2CandidateError::RuntimeMismatch
        );
    }
    let mut misplaced = config(RuntimePlanKind::ClaudeReviewer);
    let claude = misplaced
        .lanes
        .iter_mut()
        .find(|config| config.lane().harness_name() == "claude")
        .assert_value();
    claude.context.workspace = repository.root.child("different-workspace");
    assert_eq!(
        validate_config(&reviewed, &misplaced).assert_error(),
        NativeV2CandidateError::WorkspaceMismatch
    );

    let copilot_reviewed = admitted(RuntimePlanKind::CopilotReviewer).await;
    build_native_v2_candidate(&copilot_reviewed, config(RuntimePlanKind::CopilotReviewer))
        .assert_value_with("hosted plan takes its Copilot lane");
    build_local_native_v2_candidate(
        &copilot_reviewed,
        as_local(config(RuntimePlanKind::CopilotReviewer)),
    )
    .assert_value_with("local plan takes its Copilot lane");
    let mut copilot_misplaced = config(RuntimePlanKind::CopilotReviewer);
    let copilot = copilot_misplaced
        .lanes
        .iter_mut()
        .find(|config| config.lane().harness_name() == "copilot")
        .assert_value();
    copilot.context.workspace = repository.root.child("different-workspace");
    assert_eq!(
        validate_config(&copilot_reviewed, &copilot_misplaced).assert_error(),
        NativeV2CandidateError::WorkspaceMismatch
    );

    let codex = admitted(RuntimePlanKind::Codex).await;
    let mut duplicated = config(RuntimePlanKind::Codex);
    duplicated
        .lanes
        .push(harness_config(codex_openai(), &repository));
    duplicated
        .delivery
        .as_mut()
        .expect("delivery fixture")
        .config
        .workspace = repository.root.child("different-workspace");
    assert_eq!(
        validate_config(&codex, &duplicated).assert_error(),
        NativeV2CandidateError::RuntimeMismatch
    );
    let mut mismatched = config(RuntimePlanKind::Claude);
    mismatched
        .delivery
        .as_mut()
        .expect("delivery fixture")
        .config
        .workspace = repository.root.child("different-workspace");
    assert_eq!(
        validate_config(&codex, &mismatched).assert_error(),
        NativeV2CandidateError::RuntimeMismatch
    );

    let mut empty = config(RuntimePlanKind::Codex);
    empty.lanes.clear();
    assert_eq!(
        build_native_v2_candidate(&codex, empty)
            .assert_error_with("a plan with agent nodes needs their lanes"),
        NativeV2CandidateError::RuntimeMismatch
    );

    let without_agents = admitted_without_agents().await;
    assert!(without_agents.runtime.lanes().is_empty());
    let mut empty = config(RuntimePlanKind::Codex);
    empty.lanes.clear();
    empty.delivery = None;
    build_native_v2_candidate(&without_agents, empty)
        .assert_value_with("a plan without agent nodes takes no lanes");
    assert_eq!(
        build_native_v2_candidate(&without_agents, config(RuntimePlanKind::Codex))
            .assert_error_with("a lane no node runs on must be refused"),
        NativeV2CandidateError::RuntimeMismatch
    );
}

#[tokio::test]
async fn candidate_keys_each_built_adapter_by_the_lane_its_configuration_serves() {
    let repository = TempRepository::candidate();
    let github = Arc::new(ScriptedGitHub::new(repository.remote.clone()));
    let codex = harness_session_type(codex_openai(), &repository).await;
    assert_ne!(
        codex,
        harness_session_type(claude_anthropic(), &repository).await
    );
    assert_ne!(
        codex,
        harness_session_type(copilot_github(), &repository).await
    );

    for kind in [
        RuntimePlanKind::ClaudeReviewer,
        RuntimePlanKind::CopilotReviewer,
    ] {
        for placement in [
            CandidatePlacement::Capsule,
            CandidatePlacement::Local(SessionBoundary::Run),
        ] {
            let config = candidate_config(kind, &repository, github.clone());
            let config = if placement.is_local() {
                as_local(config)
            } else {
                config
            };
            let mut lanes = config.lanes;
            lanes.reverse();
            let agents = lane_agents(lanes, placement, None).assert_value_with("lane adapters");
            assert_eq!(
                agents.keys().cloned().collect::<BTreeSet<_>>(),
                runtime(kind).lanes()
            );
            for (lane, adapter) in &agents {
                assert_eq!(
                    Arc::as_ptr(&adapter.driver).cast::<()>(),
                    Arc::as_ptr(&adapter.sessions).cast::<()>(),
                    "lane {lane} must drive and open sessions through one adapter"
                );
                assert_eq!(
                    session_type(&*adapter.sessions).await,
                    harness_session_type(lane.clone(), &repository).await,
                    "lane {lane} holds another lane's adapter"
                );
            }
        }
    }
}

async fn harness_session_type(lane: RuntimeLane, repository: &TempRepository) -> TypeId {
    let adapter = harness_config(lane, repository)
        .build(None)
        .assert_value_with("registered harness adapter");
    session_type(&*adapter.sessions).await
}

async fn session_type(sessions: &dyn SessionFactory) -> TypeId {
    let request =
        crate::native_v2_runner::test_support::request("candidate-lanes", "worker", (1, 1));
    sessions
        .open(&request.invocation, &request.environment)
        .await
        .assert_value_with("agent session")
        .as_any()
        .type_id()
}

#[test]
fn candidate_node_lane_routes_each_agent_binding_only_to_its_own_lane() {
    let workspace = PathBuf::from("/nonexistent/candidate-routing");
    let codex = Arc::new(ScriptedAgent::new(workspace.clone()));
    let claude = Arc::new(ScriptedAgent::new(workspace.clone()));
    let codex_agent = Arc::as_ptr(&codex).cast::<()>();
    let claude_agent = Arc::as_ptr(&claude).cast::<()>();
    let routes = CandidateNodeLane {
        issues: None,
        scripts: None,
        decisions: None,
        comment_delivery: None,
        default_lane: codex_openai(),
        agents: BTreeMap::from([
            (codex_openai(), CandidateAgents::new(codex)),
            (claude_anthropic(), CandidateAgents::new(claude.clone())),
        ]),
        delivery: Some(routing_delivery(&workspace)),
    };

    assert_eq!(
        routed_agent(&routes, &agent_binding(Some(claude_anthropic()), "model")),
        Ok((claude_agent, claude_agent))
    );
    assert_eq!(
        routed_agent(&routes, &agent_binding(None, "model")),
        Ok((codex_agent, codex_agent))
    );
    assert_eq!(
        routed_agent(&routes, &agent_binding(Some(codex_openai()), "model")),
        Ok((codex_agent, codex_agent))
    );
    let unconfigured =
        RuntimeLane::new("claude", (ClaudeProvider::Bedrock).name()).expect("valid built-in lane");
    assert_eq!(
        routed_agent(&routes, &agent_binding(Some(unconfigured), "model")),
        Err(NodeRunnerError::Driver)
    );
    assert_eq!(
        routed_agent(&routes, &delivery_binding()),
        Err(NodeRunnerError::Driver)
    );

    let claude_only = CandidateNodeLane {
        issues: None,
        scripts: None,
        decisions: None,
        comment_delivery: None,
        default_lane: codex_openai(),
        agents: BTreeMap::from([(claude_anthropic(), CandidateAgents::new(claude))]),
        delivery: Some(routing_delivery(&workspace)),
    };
    assert_eq!(
        routed_agent(&claude_only, &agent_binding(None, "model")),
        Err(NodeRunnerError::Driver)
    );
}

fn routed_agent(
    routes: &CandidateNodeLane,
    binding: &NodeRuntimeBinding,
) -> Result<(*const (), *const ()), NodeRunnerError> {
    routes.agents_for(binding).map(|agents| {
        (
            Arc::as_ptr(&agents.driver).cast::<()>(),
            Arc::as_ptr(&agents.sessions).cast::<()>(),
        )
    })
}

fn routing_delivery(workspace: &Path) -> Arc<NativeV2DeliveryAdapter> {
    Arc::new(NativeV2DeliveryAdapter::new(
        NativeV2DeliveryConfig {
            local_branch: None,
            delivery_run_id: RunId::new("candidate-routing"),
            adopt_existing_delivery: false,
            git_identity: None,
            commit_identity: None,
            commit_co_author: None,
            workspace: workspace.to_owned(),
            git_program: PathBuf::from("/usr/bin/git"),
            target: DeliveryTarget::new("acme/project", "main", "a".repeat(40))
                .assert_value_with("target"),
            poll: DeliveryPollPolicy::new(2, Duration::ZERO).assert_value_with("poll"),
        },
        Arc::new(ScriptedGitHub::new(workspace.to_owned())),
    ))
}

async fn admitted_without_agents() -> AdmittedRun {
    let submission = serde_json::from_value(json!({
        "title": "Candidate without agents",
        "graph": full_graph(vec![success_node()]),
        "initialInput": null,
        "runtime": {
            "harness": "codex",
            "provider": "openai",
            "size": "medium",
            "nodes": {}
        },
        "source": {
            "repository": "acme/project",
            "branch": "main",
            "revision": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        },
        "submissionKey": "candidate-without-agents"
    }))
    .assert_value_with("submission without agents");
    NativeV2Admission
        .admit(submission)
        .await
        .assert_value_with("admitted without agents")
}

#[test]
fn candidate_source_has_no_route_to_the_replaced_runtime_paths() {
    let source = include_str!("../native_v2_candidate.rs");
    for forbidden in [
        ["cluster", "_ledger"].concat(),
        ["hosted", "_oecp"].concat(),
        ["native", "_admission"].concat(),
        ["Native", "Backend"].concat(),
    ] {
        assert!(!source.contains(&forbidden), "forbidden route {forbidden}");
    }
    for required in [
        "HarnessConfig",
        "NativeV2DeliveryAdapter",
        "NativeNodeRunner",
    ] {
        assert!(source.contains(required), "missing v2 seam {required}");
    }
}

#[path = "tests/fixtures.rs"]
mod fixtures;
use fixtures::{
    claude_anthropic, codex_openai, copilot_github, RuntimePlanKind, admitted, agent_binding,
    as_local, candidate_config, local_candidate_config, delivery_binding, harness_config, runtime,
    shipping_graph, wait_for_terminal,
};

use openengine_cluster_testkit::assertions::{AssertError, AssertValue, JsonAt};

#[tokio::test]
async fn candidate_delivery_applies_its_commit_identity_and_co_author_to_transport_commits() {
    use crate::native_v2_candidate::test_support::{
        BOT_AUTHOR, CO_AUTHOR, bot_commit_identity, co_author_identity, commit_all,
        commit_attribution, commit_authorship, git, path_text,
    };
    const REMOTE: &str = "https://forge.example/team/project.git";
    let repository = TestGitRepository::candidate();
    let workspace = &repository.workspace;
    let commit = |file: &str| {
        fs::write(workspace.join(file), format!("{file}\n")).assert_value();
        commit_all(workspace, file);
        git_output(workspace, &["rev-parse", "HEAD"])
    };
    let published_revision = commit("published");
    let local_revision = commit("local");
    git(workspace, &["checkout", "--detach", &published_revision]);
    let observed_revision = commit("upstream");
    let branch = "zeroshot/host-identity";
    git(
        workspace,
        &[
            "push",
            path_text(&repository.remote),
            &format!("{observed_revision}:refs/heads/{branch}"),
        ],
    );
    git(workspace, &["checkout", "--detach", &local_revision]);
    fs::write(workspace.join("dirty"), "dirty\n").assert_value();
    let program = repository.root.write_executable(
        "git-forge",
        &format!(
            r#"#!/bin/bash
set -eu
arguments=()
for argument in "$@"; do
  if [[ "$argument" == '{REMOTE}' ]]; then arguments+=('{remote}'); else arguments+=("$argument"); fi
done
exec /usr/bin/git "${{arguments[@]}}"
"#,
            remote = path_text(&repository.remote)
        ),
    );
    let source: ResolvedSource = serde_json::from_value(json!({
        "repository": "team/project", "branch": "main", "revision": repository.base,
        "remote": {"url": REMOTE}
    }))
    .assert_value();

    let delivery = NativeV2CandidateDelivery::new(
        NativeV2DeliveryConfig {
            local_branch: None,
            delivery_run_id: RunId::new("candidate-commit-identity"),
            adopt_existing_delivery: false,
            git_identity: None,
            commit_identity: Some(bot_commit_identity()),
            commit_co_author: Some(co_author_identity()),
            workspace: workspace.clone(),
            git_program: program.clone(),
            target: DeliveryTarget::new("team/project", "main", &repository.base).assert_value(),
            poll: DeliveryPollPolicy::default(),
        },
        SourceDeliveryFactoryRequest {
            source: &source,
            workspace,
            git_program: &program,
            gh_program: &repository.root.child("forge-cli-must-not-run"),
            home_directory: repository.root.path(),
            private_directory: repository.root.path(),
            git_identity: None,
            local_environment: None,
            forge_network: Default::default(),
            required_capabilities: crate::native_v2_delivery::DeliveryMode::Push
                .required_capabilities(),
            operator_diagnostics: None,
        },
        None,
    )
    .assert_value();
    assert_eq!(delivery.config.commit_identity, Some(bot_commit_identity()));

    let published = SourceReviewReceipt {
        review_id: String::new(),
        repository: "team/project".to_owned(),
        target_branch: "main".to_owned(),
        head_branch: branch.to_owned(),
        head_revision: published_revision,
    };
    let observed = SourceReviewReceipt {
        head_revision: observed_revision.clone(),
        ..published.clone()
    };
    let outcome = delivery
        .authority
        .reconcile_delivery_head(
            SourceHeadReconciliation {
                require_fast_forward: false,
                workspace,
                published: &published,
                observed: &observed,
                commit_message: "Preserve local work",
                authorized_update: false,
                adopting_existing: false,
            },
            SourceDeliveryCredential::token(""),
        )
        .await
        .assert_value();
    assert!(
        matches!(outcome, SourceReconciliationOutcome::NeedsWork(_)),
        "{outcome:?}"
    );
    assert_eq!(
        git_output(workspace, &["rev-parse", "HEAD^2"]),
        observed_revision
    );
    for (revision, kind) in [("HEAD", "reconcile merge"), ("HEAD^1", "prepared revision")] {
        assert_eq!(
            commit_authorship(workspace, revision),
            format!("{BOT_AUTHOR}|{BOT_AUTHOR}"),
            "{kind}"
        );
    }
    assert_eq!(
        commit_attribution(workspace, "HEAD^1"),
        format!("{BOT_AUTHOR}|{BOT_AUTHOR}\nPreserve local work\n\nCo-authored-by: {CO_AUTHOR}")
    );
    assert!(
        !git_output(workspace, &["show", "-s", "--format=%B", "HEAD"]).contains("Co-authored-by"),
        "the reconcile merge carries no work by the co-author"
    );
}
