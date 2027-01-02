//! Pure admission compiler for the native-v2 MVP.
//!
//! Admission keeps [`GraphSpec`] unchanged. It resolves executable leaves into an exact,
//! graph-local [`WorkerRegistry`], validates the actual initial input and secret-free runtime
//! bindings, and delegates the workflow-language invariants to [`ProductionGraphVerifier`]. No
//! method in this module allocates a workspace, resolves an environment value, or performs another
//! runtime effect.

use std::collections::BTreeMap;

use async_trait::async_trait;
use openengine_cluster_protocol::{
    ArtifactResultProfile, AutonomyPolicy, CapabilityPolicy, GraphNode, GraphProfile, GraphSpec,
    MediaType, NodeName, PayloadValueError, RedactionClass, StackDelivery, TypeId, WorkerContract,
    WorkerDescriptor, WorkerProtocolBinding, WorkerRef,
};
use openengine_cluster_server::admission::{GraphVerifier, VerificationError};
use openengine_cluster_server::graph_verifier::ProductionGraphVerifier;
use openengine_cluster_server::worker_registry::{WorkerRegistry, WorkerRegistryError};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::native_v2_contract::{
    AdmittedRun, GIT_DELIVERY_MERGE_V2_WORKER_REF, GIT_DELIVERY_MERGE_V3_WORKER_REF,
    GIT_DELIVERY_PR_V2_WORKER_REF, NodeRuntimeBinding, RunSubmission, RunSubmissionIntent,
    RuntimePlan,
};
use crate::native_v2_delivery::GITHUB_TOKEN_ENV;
use openengine_cluster_protocol::MAX_DECLARED_ENVIRONMENT_NAMES;

pub(crate) const MAX_AGENT_VERIFIER_ATTEMPTS: u64 = 2;

pub mod profile_expansion;

mod delivery_input;
mod sizes;
pub use sizes::resolve_runtime_size;

/// First executable node requiring a later continuation, including in a nested graph.
#[must_use]
pub fn suspension_node(root: &GraphNode) -> Option<NodeName> {
    executable_declarations(root)
        .into_iter()
        .find(|node| {
            matches!(
                node.worker.as_str(),
                crate::native_v2_wait::WAIT_WORKER_REF
                    | crate::native_v2_request::inbox::INBOX_WORKER_REF
                    | crate::native_v2_request::ASK_WORKER_REF
            )
        })
        .map(|node| node.name)
}

const fn stack_delivery_node(delivery: &StackDelivery) -> &'static str {
    match delivery {
        StackDelivery::Merge => "Git merge delivery node (merge@2 or merge@3)",
        StackDelivery::StackedPullRequests => "Git pull-request delivery node (pr@2)",
    }
}

/// Host policy for graph-visible Git delivery.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryPolicy {
    /// Local execution may leave changes in the run workspace.
    #[default]
    Optional,
    /// Hosted execution requires exactly one graph-visible delivery node.
    Required,
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum NativeV2AdmissionError {
    #[error("invalid runtime: {0}")]
    InvalidRuntime(String),
    #[error("native-v2 requires graph profile openengine.graph.full/v1")]
    UnsupportedGraphProfile,
    #[error("invalid runtime environment: {0}")]
    InvalidEnvironment(String),
    #[error("initial input does not match GraphSpec.initialInput: {0}")]
    InitialInput(#[from] PayloadValueError),
    #[error("loop iteration count at {path} must be a positive safe integer")]
    InvalidLoopLimit { path: String },
    #[error("executable node {node} uses unsupported native-v2 attempt count {attempts}")]
    Attempts { node: NodeName, attempts: u64 },
    #[error("runtime plan has no binding for executable node {node}")]
    MissingRuntimeBinding { node: NodeName },
    #[error("runtime plan contains a binding for non-executable node {node}")]
    UnexpectedRuntimeBinding { node: NodeName },
    #[error("invalid runtime binding for node {node}: {detail}")]
    InvalidRuntimeBinding { node: NodeName, detail: String },
    #[error("agent-backed node {node} requires authored instructions")]
    MissingAgentInstructions { node: NodeName },
    #[error("Git delivery node {node} rejects authored instructions")]
    DeliveryInstructionsForbidden { node: NodeName },
    #[error("Git delivery binding {node} must be attached to a verifier node")]
    DeliveryMustBeVerifier { node: NodeName },
    #[error("Git delivery binding {node} uses unsupported worker {worker}")]
    UnsupportedDeliveryWorker { node: NodeName, worker: WorkerRef },
    #[error(
        "graph-visible Git delivery worker {worker} at node {node} requires a Git delivery binding"
    )]
    DeliveryWorkerRequiresBinding { node: NodeName, worker: WorkerRef },
    #[error("delivery policy {policy:?} rejects {found} graph-visible Git delivery nodes")]
    DeliveryNodeCount {
        policy: DeliveryPolicy,
        found: usize,
    },
    #[error("Git delivery requires a committed repository source")]
    DeliverySourceRequired,
    #[error("invalid comment delivery: {0}")]
    InvalidCommentDelivery(String),
    #[error("invalid source delivery: {0}")]
    InvalidSourceDelivery(String),
    #[error(
        "stack delivery {:?} requires exactly one graph-visible {}",
        .delivery.as_str(),
        stack_delivery_node(.delivery)
    )]
    StackDeliveryRequired { delivery: StackDelivery },
    #[error("stack agent node {node} must not declare GH_TOKEN")]
    StackAgentGitHubToken { node: NodeName },
    #[error(
        "run declares {found} unique environment names; maximum is {MAX_DECLARED_ENVIRONMENT_NAMES}"
    )]
    DeclaredEnvironmentTooLarge { found: usize },
    #[error("Git delivery node {node} declares an invalid contract for worker {worker}")]
    InvalidDeliveryContract { node: NodeName, worker: WorkerRef },
    #[error("Git delivery node {node} has invalid metadata: {detail}")]
    InvalidDeliveryInput { node: NodeName, detail: String },
    #[error(
        "worker {worker} is reused with inconsistent executable declarations ({first}, {second})"
    )]
    InconsistentWorkerReuse {
        worker: WorkerRef,
        first: NodeName,
        second: NodeName,
    },
    #[error(
        "Git delivery node {delivery} may overlap writer {writer}; sequence delivery after writers settle"
    )]
    ConcurrentDelivery {
        delivery: NodeName,
        writer: NodeName,
    },
    #[error(
        "map {map} may repeat publication node {delivery} across items, including at concurrency one"
    )]
    ConcurrentMapDelivery { map: NodeName, delivery: NodeName },
    #[error("graph-local worker descriptor could not be constructed: {0}")]
    WorkerDescriptor(String),
    #[error(transparent)]
    GraphVerification(#[from] VerificationError),
}

/// Pure native-v2 admission entry point.
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeV2Admission;

/// Host-selected implementation registries and policy for one pure admission operation.
#[derive(Clone, Copy)]
pub struct NativeV2AdmissionContext<'a> {
    pub harnesses: &'a crate::harnesses::HarnessRegistry,
    pub source: Option<&'a crate::source_code_provider::SourceCodeProviderRegistry>,
    pub delivery_policy: DeliveryPolicy,
    pub run_sizes: Option<&'a openengine_cluster_protocol::TargetRunSizesDiscovery>,
    /// Host-owned continuation history permits requests after workspace snapshots are disabled.
    pub checkpointless_requests: bool,
    /// Authenticated host inbox matching and continuation support.
    pub request_inbox: bool,
    /// None preserves local policy. Hosted admission requires explicit opt-out support and
    /// refuses checkpoint-dependent graph paths even when the host supports opt-out.
    pub hosted_workspace_checkpoint_opt_out: Option<bool>,
}

impl<'a> NativeV2AdmissionContext<'a> {
    #[must_use]
    pub fn new(
        harnesses: &'a crate::harnesses::HarnessRegistry,
        delivery_policy: DeliveryPolicy,
    ) -> Self {
        Self {
            harnesses,
            source: None,
            delivery_policy,
            run_sizes: None,
            checkpointless_requests: false,
            request_inbox: false,
            hosted_workspace_checkpoint_opt_out: None,
        }
    }

    #[must_use]
    pub fn with_source_registry(
        mut self,
        source: &'a crate::source_code_provider::SourceCodeProviderRegistry,
    ) -> Self {
        self.source = Some(source);
        self
    }

    #[must_use]
    pub fn with_run_sizes(
        mut self,
        run_sizes: &'a openengine_cluster_protocol::TargetRunSizesDiscovery,
    ) -> Self {
        self.run_sizes = Some(run_sizes);
        self
    }
}

impl NativeV2Admission {
    /// Validates one reusable graph/runtime profile without requiring run-specific input.
    pub async fn validate_profile(
        &self,
        graph: &GraphSpec,
        runtime: &RuntimePlan,
        delivery_policy: DeliveryPolicy,
    ) -> Result<(), NativeV2AdmissionError> {
        let harnesses = crate::harnesses::HarnessRegistry::local();
        let mut context = NativeV2AdmissionContext::new(&harnesses, delivery_policy);
        // Reusable definitions can describe host-only nodes. Execution admission separately
        // requires an explicit authenticated host capability.
        context.request_inbox = true;
        self.validate_profile_with_context(graph, runtime, context)
            .await
    }

    /// Validates against the host's enabled implementations without runtime effects.
    pub async fn validate_profile_with_context(
        &self,
        graph: &GraphSpec,
        runtime: &RuntimePlan,
        context: NativeV2AdmissionContext<'_>,
    ) -> Result<(), NativeV2AdmissionError> {
        if graph.profile != GraphProfile::Full {
            return Err(NativeV2AdmissionError::UnsupportedGraphProfile);
        }
        let declarations = validate_graph_bindings(graph, runtime, context)?;
        wait::validate_timeouts(&graph.root)?;
        validate_delivery_concurrency(&graph.root)?;
        comment::validate_comment_profile(graph)?;
        let registry = GraphBoundWorkerRegistry::from_declarations(graph, &declarations, runtime)?;
        ProductionGraphVerifier::new(registry)
            .verify(graph)
            .await
            .map(|_| ())
            .map_err(Into::into)
    }

    /// Validates a reusable profile for a stack whose sole delivery node matches its delivery.
    pub(crate) async fn validate_stack_profile(
        &self,
        graph: &GraphSpec,
        runtime: &RuntimePlan,
        delivery: StackDelivery,
    ) -> Result<(), NativeV2AdmissionError> {
        if let Some(node) = suspension_node(&graph.root).or_else(|| {
            crate::native_v2_request::launch::nodes(&graph.root)
                .into_iter()
                .find(|node| {
                    node.worker.as_str() == openengine_cluster_protocol::HANDOFF_WORKER_REF
                })
                .map(|node| node.name.clone())
        }) {
            return Err(NativeV2AdmissionError::InvalidRuntimeBinding {
                node,
                detail: "stack profiles cannot contain waits, requests or handoffs".to_owned(),
            });
        }
        self.validate_profile(graph, runtime, DeliveryPolicy::Required)
            .await?;
        let workers: &[&str] = match delivery {
            StackDelivery::Merge => &[
                GIT_DELIVERY_MERGE_V2_WORKER_REF,
                GIT_DELIVERY_MERGE_V3_WORKER_REF,
            ],
            StackDelivery::StackedPullRequests => &[GIT_DELIVERY_PR_V2_WORKER_REF],
        };
        if !executable_declarations(&graph.root)
            .iter()
            .any(|declaration| workers.contains(&declaration.worker.as_str()))
        {
            return Err(NativeV2AdmissionError::StackDeliveryRequired { delivery });
        }
        if runtime.postmortem_runtime().is_some_and(|binding| {
            binding
                .declared_connections()
                .environment_names()
                .any(|name| name.as_str() == GITHUB_TOKEN_ENV)
        }) {
            return Err(NativeV2AdmissionError::InvalidRuntime(
                "stack postmortem cannot declare GH_TOKEN".into(),
            ));
        }
        if let Some(node) = runtime.nodes().iter().find_map(|(node, binding)| {
            let NodeRuntimeBinding::Agent { connections, .. } = binding else {
                return None;
            };
            connections
                .environment_names()
                .any(|name| name.as_str() == GITHUB_TOKEN_ENV)
                .then_some(node.clone())
        }) {
            return Err(NativeV2AdmissionError::StackAgentGitHubToken { node });
        }
        Ok(())
    }

    /// Admits with the local policy, where graph-visible delivery is optional.
    pub async fn admit(
        &self,
        submission: RunSubmission,
    ) -> Result<AdmittedRun, NativeV2AdmissionError> {
        self.admit_with_policy(submission, DeliveryPolicy::Optional)
            .await
    }

    /// Admits with an explicit host delivery policy.
    pub async fn admit_with_policy(
        &self,
        submission: RunSubmission,
        delivery_policy: DeliveryPolicy,
    ) -> Result<AdmittedRun, NativeV2AdmissionError> {
        let harnesses = crate::harnesses::HarnessRegistry::local();
        self.admit_with_context(
            submission,
            NativeV2AdmissionContext::new(&harnesses, delivery_policy),
        )
        .await
    }

    /// Uses the caller's registered source adapters with the same graph and runtime admission.
    pub async fn admit_with_source_registry(
        &self,
        submission: RunSubmission,
        registry: &crate::source_code_provider::SourceCodeProviderRegistry,
    ) -> Result<AdmittedRun, NativeV2AdmissionError> {
        let harnesses = crate::harnesses::HarnessRegistry::local();
        let context = NativeV2AdmissionContext::new(&harnesses, DeliveryPolicy::Optional)
            .with_source_registry(registry);
        self.admit_with_context(submission, context).await
    }

    /// Admits through exactly the implementation registries selected by the execution host.
    pub async fn admit_with_context(
        &self,
        mut submission: RunSubmission,
        context: NativeV2AdmissionContext<'_>,
    ) -> Result<AdmittedRun, NativeV2AdmissionError> {
        if let Some(catalog) = context.run_sizes {
            submission
                .runtime
                .inherit_environment_size(submission.environment.as_ref());
            resolve_runtime_size(&mut submission.runtime, catalog)?;
        } else if submission.runtime.size.is_none() {
            return Err(NativeV2AdmissionError::InvalidRuntime(
                "the target must resolve a concrete run size before admission".to_owned(),
            ));
        }
        if submission.workspace.is_some()
            && (submission.source.is_some() || !submission.context_sources.is_empty())
        {
            return Err(NativeV2AdmissionError::InvalidEnvironment(
                "workspace mode rejects repository source and context repositories".into(),
            ));
        }
        let RunSubmission {
            profile_name,
            environment_name,
            title,
            graph,
            initial_input,
            runtime,
            environment,
            source,
            context_sources,
            workspace,
            submission_key,
        } = submission;
        let prepared = prepare_submission(
            RunSubmissionIntent {
                profile_name: None,
                environment_name: None,
                title,
                graph,
                initial_input,
                runtime,
                environment,
                workspace: workspace.clone(),
                branch: None,
                submission_key,
            },
            context,
        )?;
        openengine_cluster_protocol::validate_context_sources(
            prepared.environment.as_ref(),
            &context_sources,
            source.as_ref(),
        )
        .map_err(|error| NativeV2AdmissionError::InvalidEnvironment(error.to_string()))?;
        validate_source_delivery_with_registry(source.as_ref(), &prepared.graph, context.source)?;
        if !comment::named_comment(&prepared.runtime)? {
            let comment = comment::resolve_comment_input_at(
                &prepared.graph.root,
                &prepared.initial_input,
                source
                    .as_ref()
                    .and_then(|source| source.remote.as_ref())
                    .and_then(|remote| remote.forge.as_ref()),
            )?;
            if comment.as_ref().is_some_and(|i| {
                matches!(
                    i.destination.provider.id().as_str(),
                    crate::issue_tracker::write::JIRA | crate::issue_tracker::write::LINEAR
                )
            }) {
                return Err(NativeV2AdmissionError::InvalidCommentDelivery(
                    "tracker comments require a named resource connection".into(),
                ));
            }
        }
        issue::validate_destinations(&prepared.runtime, source.as_ref())?;
        let verified = verify_submission(&prepared).await?;

        Ok(AdmittedRun {
            original_input: None,
            public_run_id: None,
            profile_name,
            environment_name,
            title: prepared.title,
            graph: verified,
            initial_input: prepared.initial_input,
            runtime: prepared.runtime,
            environment: prepared.environment,
            source,
            context_sources,
            workspace,
        })
    }

    /// Verifies a source-neutral intent before a host resolves environment or source state.
    pub async fn validate_intent(
        &self,
        intent: &RunSubmissionIntent,
        delivery_policy: DeliveryPolicy,
    ) -> Result<(), NativeV2AdmissionError> {
        let harnesses = crate::harnesses::HarnessRegistry::local();
        self.validate_intent_with_context(
            intent,
            NativeV2AdmissionContext::new(&harnesses, delivery_policy),
        )
        .await
    }

    /// Validates an intent before host effects using the selected implementation registries.
    pub async fn validate_intent_with_context(
        &self,
        intent: &RunSubmissionIntent,
        context: NativeV2AdmissionContext<'_>,
    ) -> Result<(), NativeV2AdmissionError> {
        let prepared = prepare_submission(intent.clone(), context)?;
        verify_submission(&prepared).await.map(|_| ())
    }
}

pub(crate) fn delivery_mode(root: &GraphNode) -> Option<crate::native_v2_delivery::DeliveryMode> {
    executable_declarations(root)
        .into_iter()
        .find_map(|declaration| {
            crate::native_v2_delivery::DeliveryMode::from_worker(&declaration.worker)
        })
}

pub(crate) fn delivery_capabilities(
    root: &GraphNode,
) -> Vec<crate::source_code_provider::SourceCapability> {
    let mut capabilities = Vec::new();
    for declaration in executable_declarations(root) {
        if let Some(mode) =
            crate::native_v2_delivery::DeliveryMode::from_worker(&declaration.worker)
        {
            for capability in mode.required_capabilities() {
                if !capabilities.contains(capability) {
                    capabilities.push(*capability);
                }
            }
        }
    }
    capabilities
}

pub(crate) fn validate_source_delivery(
    source: Option<&openengine_cluster_protocol::ResolvedSource>,
    graph: &GraphSpec,
) -> Result<(), NativeV2AdmissionError> {
    validate_source_delivery_with_registry(source, graph, None)
}

fn validate_source_delivery_with_registry(
    source: Option<&openengine_cluster_protocol::ResolvedSource>,
    graph: &GraphSpec,
    registry: Option<&crate::source_code_provider::SourceCodeProviderRegistry>,
) -> Result<(), NativeV2AdmissionError> {
    let capabilities = delivery_capabilities(&graph.root);
    if capabilities.is_empty() {
        return Ok(());
    }
    let source = source.ok_or(NativeV2AdmissionError::DeliverySourceRequired)?;
    match registry {
        Some(registry) => {
            crate::source_code_provider::adapters::core::validate_delivery_source_with_registry(
                source,
                &capabilities,
                registry,
            )
        }
        None => crate::source_code_provider::adapters::core::validate_delivery_source(
            source,
            &capabilities,
        ),
    }
    .map_err(|error| NativeV2AdmissionError::InvalidSourceDelivery(error.to_string()))
}

struct PreparedSubmission {
    title: crate::native_v2_contract::RunTitle,
    graph: GraphSpec,
    initial_input: serde_json::Value,
    runtime: RuntimePlan,
    environment: Option<openengine_cluster_protocol::RuntimeEnvironment>,
    declarations: Vec<ExecutableDeclaration>,
}

fn prepare_submission(
    intent: RunSubmissionIntent,
    context: NativeV2AdmissionContext<'_>,
) -> Result<PreparedSubmission, NativeV2AdmissionError> {
    let RunSubmissionIntent {
        profile_name: _,
        environment_name: _,
        title,
        mut graph,
        initial_input,
        mut runtime,
        environment,
        branch,
        workspace,
        submission_key: _,
    } = intent;
    validate_workspace_mode(workspace.as_ref(), &graph, environment.as_ref())?;
    if workspace.is_some() && branch.is_some() {
        return Err(NativeV2AdmissionError::InvalidEnvironment(
            "workspace mode rejects a Git branch".into(),
        ));
    }
    validate_run_environment(&runtime, environment.as_ref())?;
    validate_graph_input(&graph, &initial_input)?;
    loop_limits::bind_input_limits(&mut graph.root, &initial_input)?;
    let declarations = validate_graph_bindings(&graph, &runtime, context)?;
    wait::validate_timeouts(&graph.root)?;
    runtime.max_concurrency = Some(
        openengine_cluster_protocol::PositiveInteger::new(runtime.effective_max_concurrency())
            .map_err(|error| NativeV2AdmissionError::InvalidRuntime(error.to_string()))?,
    );
    validate_delivery_concurrency(&graph.root)?;
    delivery_input::validate_known_metadata(&graph.root, &initial_input)?;
    comment::validate_comment_profile(&graph)?;
    comment::validate_comment_input_shape(&graph.root, &initial_input, &runtime)?;

    Ok(PreparedSubmission {
        title,
        graph,
        initial_input,
        runtime,
        environment,
        declarations,
    })
}

/// Refuses a teardown where the run host cannot run one, such as a target outside Linux.
pub(crate) fn validate_teardown_support(
    environment: Option<&openengine_cluster_protocol::RuntimeEnvironment>,
) -> Result<(), NativeV2AdmissionError> {
    if environment.is_some_and(|environment| environment.teardown.is_some()) {
        return Err(NativeV2AdmissionError::InvalidEnvironment(
            "environment teardown is not supported on this run host".to_owned(),
        ));
    }
    Ok(())
}

pub(crate) fn validate_run_environment(
    runtime: &RuntimePlan,
    environment: Option<&openengine_cluster_protocol::RuntimeEnvironment>,
) -> Result<(), NativeV2AdmissionError> {
    if let Some(environment) = environment {
        environment
            .validate()
            .map_err(|error| NativeV2AdmissionError::InvalidEnvironment(error.to_string()))?;
        if environment
            .variables
            .keys()
            .any(|key| crate::native_v2_codex::auth_conflict(key.as_str()))
            && runtime.execution_bindings().any(|node| {
                node.harness_config()
                    .is_some_and(crate::native_v2_codex::is_chatgpt)
            })
        {
            return Err(NativeV2AdmissionError::InvalidEnvironment(
                "ChatGPT authentication conflicts with a runtime credential or endpoint".into(),
            ));
        }
        environment
            .validate_context_git_environment(
                runtime
                    .execution_bindings()
                    .flat_map(|binding| binding.declared_connections().environment_names()),
            )
            .map_err(|error| NativeV2AdmissionError::InvalidEnvironment(error.to_string()))?;
    }
    validation::validate_declared_environment(runtime, environment)
}

async fn verify_submission(
    prepared: &PreparedSubmission,
) -> Result<openengine_cluster_protocol::CompiledGraphIr, NativeV2AdmissionError> {
    let registry = GraphBoundWorkerRegistry::from_declarations(
        &prepared.graph,
        &prepared.declarations,
        &prepared.runtime,
    )?;
    ProductionGraphVerifier::new(registry)
        .verify(&prepared.graph)
        .await
        .map(|verified| verified.compiled_ir)
        .map_err(Into::into)
}

mod comment;
mod issue;
mod issue_number;
pub use issue_number::{carries_issue_url, input_names_issue_url};
mod source_access;
pub use source_access::{delivery_credential_destinations, materialize_delivery_access};
pub(crate) use comment::{
    resolve_comment_input_at, admitted_comment_input, named_comment, comment_node, comment_target,
};
mod concurrency;
mod loop_limits;
mod networks;
mod validation;
use networks::validate_graph_bindings;
use concurrency::validate_delivery_concurrency;
pub(crate) use validation::{sole_delivery_node, writer_nodes};
use validation::{
    ExecutableDeclaration, executable_declarations, validate_executable_bindings,
    validate_graph_input,
};
pub(crate) fn executable_runtime_roles(root: &GraphNode) -> Vec<(NodeName, bool)> {
    validation::executable_runtime_roles(root)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RuntimeRole {
    Request,
    Script,
    Agent,
    Decision,
    GitDelivery,
    CommentDelivery,
    IssueDelivery,
}

#[derive(Clone, Debug)]
struct ResolvedDeclaration {
    first_node: NodeName,
    contract: WorkerContract,
    role: RuntimeRole,
}

/// Exact registry synthesized solely from executable declarations in one submitted graph.
#[derive(Clone, Debug)]
pub struct GraphBoundWorkerRegistry {
    descriptors: BTreeMap<WorkerRef, WorkerDescriptor>,
    /// Request nodes share one fixed worker reference, and each declares its own answer shape.
    /// They resolve by node only: the reference alone names no descriptor.
    request_nodes: BTreeMap<NodeName, WorkerDescriptor>,
}

impl GraphBoundWorkerRegistry {
    fn from_declarations(
        graph: &GraphSpec,
        declarations: &[ExecutableDeclaration],
        runtime: &RuntimePlan,
    ) -> Result<Self, NativeV2AdmissionError> {
        let mut resolved = BTreeMap::<WorkerRef, ResolvedDeclaration>::new();
        let mut request_nodes = BTreeMap::new();
        for declaration in declarations {
            let Some(binding) = runtime.nodes().get(&declaration.name) else {
                continue;
            };
            let role = runtime_role(binding);
            let request = role == RuntimeRole::Request
                && (declaration.worker.as_str() == crate::native_v2_request::ASK_WORKER_REF
                    || openengine_cluster_protocol::RunRelationship::from_worker(
                        declaration.worker.as_str(),
                    )
                    .is_some());
            if request {
                request_nodes.insert(
                    declaration.name.clone(),
                    descriptor(
                        graph,
                        declaration.worker.clone(),
                        declaration.contract.clone(),
                    )?,
                );
                continue;
            }
            if let Some(first) = resolved.get(&declaration.worker) {
                if first.role != role || first.contract != declaration.contract {
                    return Err(NativeV2AdmissionError::InconsistentWorkerReuse {
                        worker: declaration.worker.clone(),
                        first: first.first_node.clone(),
                        second: declaration.name.clone(),
                    });
                }
                continue;
            }
            resolved.insert(
                declaration.worker.clone(),
                ResolvedDeclaration {
                    first_node: declaration.name.clone(),
                    contract: declaration.contract.clone(),
                    role,
                },
            );
        }

        let descriptors = resolved
            .into_iter()
            .map(|(worker, declaration)| {
                descriptor(graph, worker.clone(), declaration.contract).map(|value| (worker, value))
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            descriptors,
            request_nodes,
        })
    }
}

fn descriptor(
    graph: &GraphSpec,
    worker: WorkerRef,
    contract: WorkerContract,
) -> Result<WorkerDescriptor, NativeV2AdmissionError> {
    let descriptor =
        WorkerDescriptor {
            worker,
            graph_profiles: vec![GraphProfile::Full],
            binding: WorkerProtocolBinding::builtin_v1(),
            contract,
            capability_policy: CapabilityPolicy {
                autonomy: AutonomyPolicy::Strict,
                permission_policy: graph.policy.policy.clone(),
            },
            artifact_profile: ArtifactResultProfile {
                allowed_type_ids: vec![TypeId::new("openengine.result@1").map_err(|error| {
                    NativeV2AdmissionError::WorkerDescriptor(error.to_string())
                })?],
                allowed_media_types: vec![MediaType::new("application/json").map_err(|error| {
                    NativeV2AdmissionError::WorkerDescriptor(error.to_string())
                })?],
                minimum_redaction: RedactionClass::Internal,
            },
            credential_requirements: Vec::new(),
        };
    descriptor
        .validate()
        .map_err(|error| NativeV2AdmissionError::WorkerDescriptor(error.to_string()))?;
    Ok(descriptor)
}

#[async_trait]
impl WorkerRegistry for GraphBoundWorkerRegistry {
    async fn resolve(&self, worker: &WorkerRef) -> Result<WorkerDescriptor, WorkerRegistryError> {
        self.descriptors
            .get(worker)
            .cloned()
            .ok_or_else(|| WorkerRegistryError::NotFound {
                worker: worker.clone(),
            })
    }

    async fn resolve_node(
        &self,
        worker: &WorkerRef,
        path: &[String],
    ) -> Result<WorkerDescriptor, WorkerRegistryError> {
        let request = path
            .last()
            .and_then(|name| NodeName::new(name.as_str()).ok())
            .and_then(|name| self.request_nodes.get(&name))
            .filter(|descriptor| descriptor.worker == *worker);
        match request {
            Some(descriptor) => Ok(descriptor.clone()),
            None => self.resolve(worker).await,
        }
    }
}

#[cfg(test)]
#[path = "native_v2_admission/tests.rs"]
pub(crate) mod tests;

fn runtime_role(binding: &NodeRuntimeBinding) -> RuntimeRole {
    match binding {
        NodeRuntimeBinding::Request {} => RuntimeRole::Request,
        NodeRuntimeBinding::Script { .. } => RuntimeRole::Script,
        NodeRuntimeBinding::Agent { .. } => RuntimeRole::Agent,
        NodeRuntimeBinding::Decision { .. } => RuntimeRole::Decision,
        NodeRuntimeBinding::GitDelivery { .. } => RuntimeRole::GitDelivery,
        NodeRuntimeBinding::CommentDelivery { .. } => RuntimeRole::CommentDelivery,
        NodeRuntimeBinding::IssueDelivery { .. } => RuntimeRole::IssueDelivery,
    }
}

mod wait;

/// Workspace mode is checked after profile expansion and before any source or allocation work.
pub fn validate_workspace_mode(
    workspace: Option<&openengine_cluster_protocol::RunWorkspace>,
    graph: &GraphSpec,
    environment: Option<&openengine_cluster_protocol::RuntimeEnvironment>,
) -> Result<(), NativeV2AdmissionError> {
    let Some(workspace) = workspace else {
        return Ok(());
    };
    workspace
        .validate()
        .map_err(|error| NativeV2AdmissionError::InvalidEnvironment(error.into()))?;
    if !delivery_capabilities(&graph.root).is_empty() {
        return Err(NativeV2AdmissionError::InvalidEnvironment(
            "Git delivery requires a repository workspace".into(),
        ));
    }
    if environment.is_some_and(|environment| !environment.context_repositories.is_empty()) {
        return Err(NativeV2AdmissionError::InvalidEnvironment(
            "workspace mode rejects contextRepositories".into(),
        ));
    }
    Ok(())
}
