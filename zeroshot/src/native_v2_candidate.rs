//! Composition root for the integrated native-v2 capsule candidate.
//!
//! The platform controller owns admission, durability, observation, and runtime allocation. Inside
//! one allocated capsule this module binds one agent adapter per runtime lane together with the
//! trusted Git delivery lane and hands the resulting runner to the private capsule transport.

#[path = "native_v2_candidate/provider_access.rs"]
mod provider_access;
pub(crate) use provider_access::{
    ProviderAccessPlacement, materialize_provider_access,
    materialize_provider_access_with_registry, supports_authored_access,
};

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use openengine_cluster_protocol::{GitTransportCredentials, RunId};
use std::sync::Arc;

use async_trait::async_trait;
use thiserror::Error;

use crate::native_v2_comment_delivery::{
    CommentDriver, CommentAuthority, NativeV2CommentDeliveryConfig, CommentPublicationStore,
};
use crate::source_code_provider::adapters::core::{
    SourceDeliveryFactoryError, SourceDeliveryFactoryRequest, delivery_authority,
};
use crate::native_v2_contract::{AdmittedRun, NodeInvocation, NodeRuntimeBinding, RuntimeLane};
use crate::native_v2_delivery::validation::TrustedDeliveryValidator;
use crate::native_v2_delivery::{
    SourceDeliveryAuthority, NativeV2DeliveryAdapter, NativeV2DeliveryConfig,
    TrustedGitHubTokenFile,
};
use crate::native_v2_runner::{
    DriverControl, DriverInvocation, NativeNodeRunner, NodeDriver, NodeRunnerError, NodeSession,
    ResolvedEnvironment, SessionFactory,
};

pub(crate) mod decision;
mod script;
pub(crate) use script::ScriptAdapter;
pub(crate) mod stateless;
mod timing;

#[cfg(test)]
#[path = "native_v2_candidate/tests.rs"]
mod tests;

#[cfg(test)]
pub(crate) mod test_support;

pub use crate::harnesses::HarnessConfig as NativeV2HarnessConfig;

// Library embedders may supply a host-owned recall capability; storage and orchestration stay internal.
pub use crate::active_memory::hooks::{ActiveMemoryHooks, ActiveMemorySource, HookQuery};

pub struct NativeV2CandidateConfig {
    pub active_memory: Option<Arc<ActiveMemoryHooks>>,
    pub lanes: Vec<NativeV2HarnessConfig>,
    pub workspace: PathBuf,
    pub delivery: Option<NativeV2CandidateDelivery>,
    pub comment_delivery: Option<NativeV2CandidateCommentDelivery>,
}

pub struct NativeV2CandidateCommentDelivery {
    pub config: NativeV2CommentDeliveryConfig,
    pub authority: CommentAuthority,
    pub store: Arc<dyn CommentPublicationStore>,
}

/// All delivery authority is present together, only when the graph declares delivery.
pub struct NativeV2CandidateDelivery {
    pub config: NativeV2DeliveryConfig,
    pub authority: Arc<dyn SourceDeliveryAuthority>,
    pub git_credentials: Option<GitTransportCredentials>,
}

impl NativeV2CandidateDelivery {
    /// Builds the source authority from `config`, so its commit identity authors both workspace
    /// commits and every merge the shared transport creates, and its co-author is credited on
    /// every revision the transport prepares.
    pub(crate) fn new(
        config: NativeV2DeliveryConfig,
        source: SourceDeliveryFactoryRequest<'_>,
        git_credentials: Option<GitTransportCredentials>,
    ) -> Result<Self, SourceDeliveryFactoryError> {
        let authority = delivery_authority(
            source,
            config.commit_identity.as_ref(),
            config.commit_co_author.as_ref(),
        )?;
        Ok(Self {
            config,
            authority,
            git_credentials,
        })
    }
}

#[derive(Clone, Copy)]
enum CandidatePlacement {
    Capsule,
    Local(SessionBoundary),
}

#[derive(Clone, Copy)]
enum SessionBoundary {
    Run,
    Owner,
}

impl CandidatePlacement {
    fn is_local(self) -> bool {
        matches!(self, Self::Local(_))
    }

    fn session_boundary(self) -> SessionBoundary {
        match self {
            Self::Capsule | Self::Local(SessionBoundary::Run) => SessionBoundary::Run,
            Self::Local(SessionBoundary::Owner) => SessionBoundary::Owner,
        }
    }
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum NativeV2CandidateError {
    #[error("candidate lanes do not match the admitted graph runtime")]
    RuntimeMismatch,
    #[error("agent and delivery adapters must use the same run workspace")]
    WorkspaceMismatch,
    #[error("hosted scripts require a contained process pool")]
    ScriptHostUnavailable,
    #[error("{}", openengine_cluster_protocol::SCRIPT_EFFECTS_LOCAL_ONLY)]
    ScriptEffectLocalOnly,
    #[error(transparent)]
    Harness(#[from] crate::harnesses::HarnessError),
    #[error(transparent)]
    Runner(#[from] NodeRunnerError),
}

/// Builds the complete capsule-local runner for one admitted native-v2 run.
pub fn build_native_v2_candidate(
    admitted: &AdmittedRun,
    config: NativeV2CandidateConfig,
) -> Result<NativeNodeRunner, NativeV2CandidateError> {
    build_candidate(
        admitted,
        config,
        CandidatePlacement::Capsule,
        TrustedDeliveryCapabilities::default(),
    )
}

/// Hosted candidate with a trusted Git credential visible only to checkout and delivery.
pub fn build_native_v2_candidate_with_github_token(
    admitted: &AdmittedRun,
    config: NativeV2CandidateConfig,
    github_token: Option<Arc<str>>,
) -> Result<NativeNodeRunner, NativeV2CandidateError> {
    build_candidate(
        admitted,
        config,
        CandidatePlacement::Capsule,
        TrustedDeliveryCapabilities {
            token: github_token,
            ..Default::default()
        },
    )
}

/// Host composition with private delivery capabilities, never authored runtime fields.
pub(crate) fn build_hosted_native_v2_candidate(
    admitted: &AdmittedRun,
    config: NativeV2CandidateConfig,
    trusted: TrustedDeliveryCapabilities,
) -> Result<NativeNodeRunner, NativeV2CandidateError> {
    build_candidate(admitted, config, CandidatePlacement::Capsule, trusted)
}

/// Builds the same candidate with child processes running as the invoking local user.
pub fn build_local_native_v2_candidate(
    admitted: &AdmittedRun,
    config: NativeV2CandidateConfig,
) -> Result<NativeNodeRunner, NativeV2CandidateError> {
    build_candidate(
        admitted,
        config,
        CandidatePlacement::Local(SessionBoundary::Run),
        TrustedDeliveryCapabilities::default(),
    )
}

/// Local equivalent of [`build_native_v2_candidate_with_github_token`].
pub fn build_local_native_v2_candidate_with_github_token(
    admitted: &AdmittedRun,
    config: NativeV2CandidateConfig,
    github_token: Option<Arc<str>>,
) -> Result<NativeNodeRunner, NativeV2CandidateError> {
    build_candidate(
        admitted,
        config,
        CandidatePlacement::Local(SessionBoundary::Run),
        TrustedDeliveryCapabilities {
            token: github_token,
            ..Default::default()
        },
    )
}

/// Local candidate whose reusable node sessions survive multiple supervisor runs.
pub(crate) fn build_local_owner_native_v2_candidate(
    admitted: &AdmittedRun,
    config: NativeV2CandidateConfig,
    trusted: TrustedDeliveryCapabilities,
) -> Result<NativeNodeRunner, NativeV2CandidateError> {
    build_candidate(
        admitted,
        config,
        CandidatePlacement::Local(SessionBoundary::Owner),
        trusted,
    )
}

#[derive(Default)]
pub(crate) struct TrustedDeliveryCapabilities {
    pub(crate) handoff_return: Option<crate::native_v2_request::handoff::ReturnAuthority>,
    pub(crate) issues: Option<Arc<crate::native_v2_issue_delivery::IssueDriver>>,
    pub(crate) review_binding_recorder: Option<crate::native_v2_delivery::ReviewBindingRecorder>,
    pub(crate) recovered_review: Option<crate::native_v2_delivery::contract::RecoveredReview>,
    pub(crate) token: Option<Arc<str>>,
    pub(crate) token_file: Option<TrustedGitHubTokenFile>,
    pub(crate) validator: Option<TrustedDeliveryValidator>,
    // Private bootstrap context, never part of authored or durable candidate configuration.
    pub(crate) script_effects_root: Option<PathBuf>,
    pub(crate) hosted_scripts: Option<ScriptAdapter>,
    pub(crate) local_git_environment: Option<BTreeMap<String, String>>,
}

pub(crate) fn build_local_native_v2_candidate_with_authority(
    admitted: &AdmittedRun,
    config: NativeV2CandidateConfig,
    authority: TrustedDeliveryCapabilities,
) -> Result<NativeNodeRunner, NativeV2CandidateError> {
    build_candidate(
        admitted,
        config,
        CandidatePlacement::Local(SessionBoundary::Run),
        authority,
    )
}

fn build_candidate(
    admitted: &AdmittedRun,
    config: NativeV2CandidateConfig,
    placement: CandidatePlacement,
    trusted: TrustedDeliveryCapabilities,
) -> Result<NativeNodeRunner, NativeV2CandidateError> {
    validate_config(admitted, &config)?;
    if crate::native_v2_issue_delivery::has_issues(admitted) != trusted.issues.is_some() {
        return Err(NativeV2CandidateError::Runner(
            NodeRunnerError::DriverDetail("host cannot retain issue delivery records".into()),
        ));
    }
    let scripts = if !admitted.runtime.has_scripts() {
        None
    } else if placement.is_local() {
        Some(
            ScriptAdapter::new(
                config.workspace.clone(),
                trusted.local_git_environment.as_ref(),
            )
            .with_effects_root(trusted.script_effects_root),
        )
    } else {
        if admitted.runtime.has_script_effects() {
            return Err(NativeV2CandidateError::ScriptEffectLocalOnly);
        }
        Some(
            trusted
                .hosted_scripts
                .ok_or(NativeV2CandidateError::ScriptHostUnavailable)?,
        )
    };
    let NativeV2CandidateConfig {
        lanes,
        delivery,
        active_memory,
        comment_delivery,
        ..
    } = config;
    let source_is_github_com = admitted.source.as_ref().is_some_and(is_github_com_source);
    let comment_is_github_com = comment_delivery.as_ref().is_some_and(|delivery| {
        crate::source_code_provider::adapters::core::comment_destination(
            &delivery.config.expected_url,
        )
        .is_ok_and(|destination| {
            destination.provider.id().as_str()
                == crate::source_code_provider::adapters::core::GITHUB_PROVIDER_ID
                && destination.base_url.as_deref() == Some("https://github.com")
        })
    });
    let delivery = delivery.map(|delivery| {
        Arc::new(
            NativeV2DeliveryAdapter::new(delivery.config, delivery.authority)
                .with_handoff_return(trusted.handoff_return)
                .with_recovered_review(trusted.recovered_review.filter(|_| placement.is_local()))
                .with_review_binding_recorder(
                    trusted
                        .review_binding_recorder
                        .filter(|_| placement.is_local()),
                )
                .with_local_git_environment(
                    trusted
                        .local_git_environment
                        .filter(|_| placement.is_local()),
                )
                .with_trusted_github_token(
                    source_is_github_com
                        .then(|| trusted.token.clone())
                        .flatten(),
                )
                .with_trusted_github_token_file(
                    source_is_github_com
                        .then(|| trusted.token_file.clone())
                        .flatten(),
                )
                .with_trusted_delivery_validator(trusted.validator)
                .with_git_credentials(delivery.git_credentials),
        )
    });
    let active_memory = active_memory.or_else(|| {
        admitted
            .runtime
            .execution_bindings()
            .any(|binding| matches!(binding, NodeRuntimeBinding::Agent { .. }))
            .then(|| ActiveMemoryHooks::empty().ok().map(Arc::new))
            .flatten()
    });
    let agents = lane_agents(lanes, placement, active_memory)?;
    let comment_delivery = comment_delivery.map(|delivery| {
        Arc::new(CommentDriver {
            config: delivery.config,
            authority: delivery.authority,
            store: delivery.store,
            token: comment_is_github_com.then_some(trusted.token).flatten(),
            token_file: comment_is_github_com
                .then_some(trusted.token_file)
                .flatten(),
        })
    });
    assemble_runner(
        admitted,
        agents,
        CandidateBindings {
            git: delivery,
            comment: comment_delivery,
            scripts,
            issues: trusted.issues,
        },
        placement,
    )
}

pub(crate) fn is_github_com_source(source: &crate::native_v2_contract::ResolvedSource) -> bool {
    let Some(remote) = &source.remote else {
        return true;
    };
    remote.forge.as_ref().is_some_and(|forge| {
        forge.provider.as_str() == crate::source_code_provider::adapters::core::GITHUB_PROVIDER_ID
            && forge
                .base_url
                .as_ref()
                .is_none_or(|base| base.as_str() == "https://github.com")
    })
}

fn lane_agents(
    lanes: Vec<NativeV2HarnessConfig>,
    placement: CandidatePlacement,
    memory: Option<Arc<crate::active_memory::hooks::ActiveMemoryHooks>>,
) -> Result<BTreeMap<RuntimeLane, CandidateAgents>, NativeV2CandidateError> {
    lanes
        .into_iter()
        .map(|harness| {
            Ok((
                harness.lane(),
                build_lane_agents(harness, placement, memory.clone())?,
            ))
        })
        .collect()
}

fn build_lane_agents(
    harness: NativeV2HarnessConfig,
    placement: CandidatePlacement,
    memory: Option<Arc<crate::active_memory::hooks::ActiveMemoryHooks>>,
) -> Result<CandidateAgents, NativeV2CandidateError> {
    if harness.context.host.is_local() != placement.is_local() {
        return Err(NativeV2CandidateError::RuntimeMismatch);
    }
    let adapter = harness.build(memory.clone())?;
    Ok(CandidateAgents {
        driver: adapter.driver,
        sessions: adapter.sessions,
        memory,
    })
}

fn validate_config(
    admitted: &AdmittedRun,
    config: &NativeV2CandidateConfig,
) -> Result<(), NativeV2CandidateError> {
    let mut lanes = BTreeSet::new();
    for harness in &config.lanes {
        if !lanes.insert(harness.lane()) {
            return Err(NativeV2CandidateError::RuntimeMismatch);
        }
    }
    if lanes != admitted.runtime.lanes() {
        return Err(NativeV2CandidateError::RuntimeMismatch);
    }
    if config
        .lanes
        .iter()
        .any(|harness| harness.workspace() != config.workspace.as_path())
        || config
            .delivery
            .as_ref()
            .is_some_and(|delivery| delivery.config.workspace != config.workspace)
    {
        return Err(NativeV2CandidateError::WorkspaceMismatch);
    }
    let declares_delivery = admitted
        .runtime
        .nodes()
        .values()
        .any(|binding| matches!(binding, NodeRuntimeBinding::GitDelivery { .. }));
    let declares_comment = admitted
        .runtime
        .nodes()
        .values()
        .any(|binding| matches!(binding, NodeRuntimeBinding::CommentDelivery { .. }));
    if declares_delivery != config.delivery.is_some()
        || declares_comment != config.comment_delivery.is_some()
    {
        return Err(NativeV2CandidateError::RuntimeMismatch);
    }
    Ok(())
}

fn assemble_runner(
    admitted: &AdmittedRun,
    agents: BTreeMap<RuntimeLane, CandidateAgents>,
    deliveries: CandidateBindings,
    placement: CandidatePlacement,
) -> Result<NativeNodeRunner, NativeV2CandidateError> {
    let routes = Arc::new(CandidateNodeLane {
        default_lane: admitted.runtime.lane(),
        agents,
        delivery: deliveries.git,
        comment_delivery: deliveries.comment,
        scripts: deliveries.scripts,
        issues: deliveries.issues,
        decisions: admitted
            .runtime
            .nodes()
            .values()
            .any(|binding| matches!(binding, NodeRuntimeBinding::Decision { .. }))
            .then(crate::native_v2_candidate::decision::DecisionAdapter::new)
            .transpose()?,
    });
    Ok(match placement.session_boundary() {
        SessionBoundary::Run => NativeNodeRunner::new(admitted, routes.clone(), routes)?,
        SessionBoundary::Owner => {
            NativeNodeRunner::new_owner_scoped(admitted, routes.clone(), routes)?
        }
    })
}

struct CandidateBindings {
    issues: Option<Arc<crate::native_v2_issue_delivery::IssueDriver>>,
    scripts: Option<script::ScriptAdapter>,
    git: Option<Arc<NativeV2DeliveryAdapter>>,
    comment: Option<Arc<CommentDriver>>,
}

struct CandidateAgents {
    driver: Arc<dyn NodeDriver>,
    sessions: Arc<dyn SessionFactory>,
    memory: Option<Arc<crate::active_memory::hooks::ActiveMemoryHooks>>,
}

/// Routes only by the admitted closed binding: agent nodes use their effective lane's adapter,
/// never another lane's, and the graph-visible delivery verifier uses trusted Git delivery.
struct CandidateNodeLane {
    issues: Option<Arc<crate::native_v2_issue_delivery::IssueDriver>>,
    scripts: Option<script::ScriptAdapter>,
    decisions: Option<crate::native_v2_candidate::decision::DecisionAdapter>,
    default_lane: RuntimeLane,
    agents: BTreeMap<RuntimeLane, CandidateAgents>,
    delivery: Option<Arc<NativeV2DeliveryAdapter>>,
    comment_delivery: Option<Arc<CommentDriver>>,
}

impl CandidateNodeLane {
    fn agents_for(
        &self,
        binding: &NodeRuntimeBinding,
    ) -> Result<&CandidateAgents, NodeRunnerError> {
        match binding {
            NodeRuntimeBinding::Agent { lane, .. } => self
                .agents
                .get(&lane.clone().unwrap_or_else(|| self.default_lane.clone()))
                .ok_or(NodeRunnerError::Driver),
            NodeRuntimeBinding::Request {}
            | NodeRuntimeBinding::Script { .. }
            | NodeRuntimeBinding::Decision { .. }
            | NodeRuntimeBinding::GitDelivery { .. }
            | NodeRuntimeBinding::IssueDelivery { .. }
            | NodeRuntimeBinding::CommentDelivery { .. } => Err(NodeRunnerError::Driver),
        }
    }
}

impl CandidateNodeLane {
    async fn run_agent(
        &self,
        invocation: DriverInvocation,
        control: DriverControl,
    ) -> Result<openengine_cluster_protocol::WorkerOutcome, NodeRunnerError> {
        let agents = self.agents_for(&invocation.node.binding)?;
        let execution = invocation.node.reference.execution.get();
        let result = agents.driver.run(invocation, control).await;
        if let Some(hooks) = &agents.memory {
            let successful = matches!(&result, Ok(outcome) if !matches!(outcome, openengine_cluster_protocol::WorkerOutcome::Error { .. }));
            hooks.finish_steers(execution, successful).await;
        }
        if result.is_err()
            || matches!(
                result,
                Ok(openengine_cluster_protocol::WorkerOutcome::Error { .. })
            )
        {
            if let Some(memory) = &agents.memory {
                memory.execution_failed();
            }
        }
        result
    }
}

async fn open_binding<T: SessionFactory>(
    adapter: Option<&T>,
    invocation: &NodeInvocation,
    environment: &ResolvedEnvironment,
) -> Result<Arc<dyn NodeSession>, NodeRunnerError> {
    adapter
        .ok_or(NodeRunnerError::Driver)?
        .open(invocation, environment)
        .await
}

async fn run_binding<T: NodeDriver>(
    adapter: Option<&T>,
    invocation: DriverInvocation,
    control: DriverControl,
) -> Result<openengine_cluster_protocol::WorkerOutcome, NodeRunnerError> {
    adapter
        .ok_or(NodeRunnerError::Driver)?
        .run(invocation, control)
        .await
}

#[async_trait]
impl SessionFactory for CandidateNodeLane {
    fn validate_conversation(
        &self,
        binding: &NodeRuntimeBinding,
        source: &crate::native_v2_runner::conversations::ConversationSource,
    ) -> Result<(), &'static str> {
        self.agents_for(binding)
            .map_err(|_| "checkpoint conversation has no configured agent lane")?
            .sessions
            .validate_conversation(binding, source)
    }

    async fn open(
        &self,
        invocation: &NodeInvocation,
        environment: &ResolvedEnvironment,
    ) -> Result<Arc<dyn NodeSession>, NodeRunnerError> {
        match &invocation.binding {
            NodeRuntimeBinding::Request {} => Err(NodeRunnerError::InvalidRole),
            NodeRuntimeBinding::Agent { .. } => {
                self.agents_for(&invocation.binding)?
                    .sessions
                    .open(invocation, environment)
                    .await
            }
            NodeRuntimeBinding::Script { .. } => {
                open_binding(self.scripts.as_ref(), invocation, environment).await
            }
            NodeRuntimeBinding::Decision { .. } => {
                open_binding(self.decisions.as_ref(), invocation, environment).await
            }
            NodeRuntimeBinding::IssueDelivery { .. } => {
                open_binding(self.issues.as_deref(), invocation, environment).await
            }
            NodeRuntimeBinding::CommentDelivery { .. } => {
                open_binding(self.comment_delivery.as_deref(), invocation, environment).await
            }
            NodeRuntimeBinding::GitDelivery { .. } => {
                open_binding(self.delivery.as_deref(), invocation, environment).await
            }
        }
    }
}

#[async_trait]
impl NodeDriver for CandidateNodeLane {
    fn delivery_hooks(&self) -> Option<Arc<crate::active_memory::hooks::ActiveMemoryHooks>> {
        self.agents.values().find_map(|agent| agent.memory.clone())
    }

    async fn close_run(&self, run_id: &RunId) {
        for agents in self.agents.values() {
            agents.driver.close_run(run_id).await;
        }
        if let Some(adapter) = &self.scripts {
            adapter.close_run(run_id).await;
        }
        if let Some(adapter) = &self.decisions {
            adapter.close_run(run_id).await;
        }
        if let Some(adapter) = &self.comment_delivery {
            adapter.close_run(run_id).await;
        }
        if let Some(adapter) = &self.delivery {
            adapter.close_run(run_id).await;
        }
    }

    async fn run(
        &self,
        invocation: DriverInvocation,
        control: DriverControl,
    ) -> Result<openengine_cluster_protocol::WorkerOutcome, NodeRunnerError> {
        match &invocation.node.binding {
            NodeRuntimeBinding::Request {} => Err(NodeRunnerError::InvalidRole),
            NodeRuntimeBinding::Agent { .. } => self.run_agent(invocation, control).await,
            NodeRuntimeBinding::Script { .. } => {
                run_binding(self.scripts.as_ref(), invocation, control).await
            }
            NodeRuntimeBinding::Decision { .. } => {
                run_binding(self.decisions.as_ref(), invocation, control).await
            }
            NodeRuntimeBinding::IssueDelivery { .. } => {
                run_binding(self.issues.as_deref(), invocation, control).await
            }
            NodeRuntimeBinding::CommentDelivery { .. } => {
                run_binding(self.comment_delivery.as_deref(), invocation, control).await
            }
            NodeRuntimeBinding::GitDelivery { .. } => {
                run_binding(self.delivery.as_deref(), invocation, control).await
            }
        }
    }
}
