use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    ConnectionKey, EnvironmentVariableName, GraphSpec, IdempotencyKey, NodeName, RunId,
    RunConnectionValues, RunStatusResult, TargetConnectionResolver,
};

use super::{
    NodeRuntimeBinding, RunSize, ResolvedSource, RuntimeLane, HarnessId, ProviderId,
    ActiveMemoryConfig, GlobalAgentsConfig,
};

/// Portable runtime selection. Compatibility belongs to the host's installed harness registry.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RuntimePlan {
    pub harness: HarnessId,
    pub provider: ProviderId,
    /// Overrides the environment size. If both are absent, the target chooses its default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<RunSize>,
    /// Maximum owned leaf and auxiliary executions. Omission uses 64 on every placement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "RuntimePlan::deserialize_max_concurrency")]
    #[schemars(range(max = 65_536_u64))]
    pub max_concurrency: Option<crate::PositiveInteger>,
    /// Local workspace snapshots. Run history remains durable when disabled.
    #[serde(
        default = "default_workspace_checkpoints",
        skip_serializing_if = "workspace_checkpoints_enabled"
    )]
    pub workspace_checkpoints: bool,
    #[serde(default, skip_serializing_if = "ActiveMemoryConfig::is_default")]
    pub active_memory: ActiveMemoryConfig,
    #[serde(default, skip_serializing_if = "GlobalAgentsConfig::is_default")]
    pub global_agents: GlobalAgentsConfig,
    pub nodes: BTreeMap<NodeName, NodeRuntimeBinding>,
}

impl RuntimePlan {
    pub const DEFAULT_MAX_CONCURRENCY: u64 = 64;
    pub const MAX_CONCURRENCY: u64 = 65_536;

    /// Decode the same bounded concurrency value in full and uniform runtime plans.
    pub fn deserialize_max_concurrency<'de, D>(
        deserializer: D,
    ) -> Result<Option<crate::PositiveInteger>, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Option::<crate::PositiveInteger>::deserialize(deserializer)?;
        if value.is_some_and(|limit| limit.get() > Self::MAX_CONCURRENCY) {
            return Err(serde::de::Error::custom("maxConcurrency exceeds 65536"));
        }
        Ok(value)
    }

    #[must_use]
    pub fn effective_max_concurrency(&self) -> u64 {
        self.max_concurrency
            .map_or(Self::DEFAULT_MAX_CONCURRENCY, |value| value.get())
    }

    #[must_use]
    pub fn new(
        lane: RuntimeLane,
        size: impl Into<Option<RunSize>>,
        nodes: BTreeMap<NodeName, NodeRuntimeBinding>,
    ) -> Self {
        Self {
            harness: lane.harness,
            provider: lane.provider,
            size: size.into(),
            max_concurrency: None,
            workspace_checkpoints: true,
            active_memory: ActiveMemoryConfig::default(),
            global_agents: GlobalAgentsConfig::default(),
            nodes,
        }
    }

    #[must_use]
    pub const fn active_memory(&self) -> &ActiveMemoryConfig {
        &self.active_memory
    }

    pub fn active_memory_mut(&mut self) -> &mut ActiveMemoryConfig {
        &mut self.active_memory
    }

    #[must_use]
    pub const fn global_agents(&self) -> &GlobalAgentsConfig {
        &self.global_agents
    }

    pub fn global_agents_mut(&mut self) -> &mut GlobalAgentsConfig {
        &mut self.global_agents
    }

    #[must_use]
    pub const fn size(&self) -> Option<&RunSize> {
        self.size.as_ref()
    }

    /// Apply the environment default to a run copy before target size validation.
    pub fn inherit_environment_size(&mut self, environment: Option<&super::RuntimeEnvironment>) {
        if self.size.is_none() {
            self.size = environment.and_then(|definition| definition.size.clone());
        }
    }

    #[must_use]
    pub const fn nodes(&self) -> &BTreeMap<NodeName, NodeRuntimeBinding> {
        &self.nodes
    }

    #[must_use]
    pub fn nodes_mut(&mut self) -> &mut BTreeMap<NodeName, NodeRuntimeBinding> {
        &mut self.nodes
    }

    #[must_use]
    pub fn lane(&self) -> RuntimeLane {
        RuntimeLane {
            harness: self.harness.clone(),
            provider: self.provider.clone(),
        }
    }

    /// The binding's own lane, else the run-level lane; trusted delivery has no model lane.
    #[must_use]
    pub fn effective_lane(&self, binding: &NodeRuntimeBinding) -> Option<RuntimeLane> {
        match binding {
            NodeRuntimeBinding::Agent { lane, .. } => {
                Some(lane.clone().unwrap_or_else(|| self.lane()))
            }
            NodeRuntimeBinding::Request {}
            | NodeRuntimeBinding::Script { .. }
            | NodeRuntimeBinding::Decision { .. }
            | NodeRuntimeBinding::GitDelivery { .. }
            | NodeRuntimeBinding::IssueDelivery { .. }
            | NodeRuntimeBinding::CommentDelivery { .. } => None,
        }
    }

    /// An independently configured agent needs resources only while its postmortem is active.
    /// Inherited agents already participate through the graph.
    #[must_use]
    pub fn postmortem_runtime(&self) -> Option<&NodeRuntimeBinding> {
        let config = &self.global_agents.postmortem;
        config
            .runtime
            .as_deref()
            .filter(|_| config.enabled && self.active_memory.enabled())
    }

    /// Explicit conflict repair is prepared even when Active Memory is disabled.
    #[must_use]
    pub fn handoff_reconciliation_runtime(&self) -> Option<&NodeRuntimeBinding> {
        self.global_agents.handoff_reconciliation.runtime.as_deref()
    }

    /// Bindings requiring provider, lane and connection preparation for this run.
    pub fn execution_bindings(&self) -> impl Iterator<Item = &NodeRuntimeBinding> {
        self.nodes
            .values()
            .chain(self.postmortem_runtime())
            .chain(self.handoff_reconciliation_runtime())
    }

    pub fn execution_bindings_mut(&mut self) -> impl Iterator<Item = &mut NodeRuntimeBinding> {
        let enabled = self.postmortem_runtime().is_some();
        self.nodes
            .values_mut()
            .chain(
                self.global_agents
                    .postmortem
                    .runtime
                    .as_deref_mut()
                    .filter(move |_| enabled),
            )
            .chain(
                self.global_agents
                    .handoff_reconciliation
                    .runtime
                    .as_deref_mut(),
            )
    }

    /// Distinct effective lanes of the agent bindings, ordered by opaque harness/provider names.
    #[must_use]
    pub fn lanes(&self) -> BTreeSet<RuntimeLane> {
        self.execution_bindings()
            .filter_map(|binding| self.effective_lane(binding))
            .collect()
    }

    /// Whether the plan needs a host that can execute script steps or verifiers.
    #[must_use]
    pub fn has_scripts(&self) -> bool {
        self.nodes()
            .values()
            .any(|binding| matches!(binding, NodeRuntimeBinding::Script { .. }))
    }

    /// Durable effects require a local controller journal.
    #[must_use]
    pub fn has_script_effects(&self) -> bool {
        self.nodes().values().any(|binding| {
            matches!(
                binding,
                NodeRuntimeBinding::Script {
                    effect: Some(_),
                    ..
                }
            )
        })
    }

    /// Whether any agent binding carries its own `lane`, even one equal to the run-level lane.
    #[must_use]
    pub fn has_lane_overrides(&self) -> bool {
        self.execution_bindings()
            .any(|binding| matches!(binding, NodeRuntimeBinding::Agent { lane: Some(_), .. }))
    }

    /// Union of the fields required from each connection key across all executable nodes.
    #[must_use]
    pub fn connection_requirements(
        &self,
    ) -> BTreeMap<ConnectionKey, BTreeSet<EnvironmentVariableName>> {
        let mut requirements = BTreeMap::<ConnectionKey, BTreeSet<EnvironmentVariableName>>::new();
        for binding in self.execution_bindings() {
            for (key, fields) in binding.declared_connections().iter() {
                requirements
                    .entry(key.clone())
                    .or_default()
                    .extend(fields.iter().cloned());
            }
        }
        requirements
    }
}

const fn default_workspace_checkpoints() -> bool {
    true
}

const fn workspace_checkpoints_enabled(enabled: &bool) -> bool {
    *enabled
}

/// Immutable, secret-free native-v2 submission admitted by the selected target.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunSubmission {
    /// Saved selection text captured at launch; never resolved again during observation/recovery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_name: Option<super::RunLaunchName>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_name: Option<super::RunLaunchName>,
    pub title: super::RunTitle,
    pub graph: GraphSpec,
    pub initial_input: Value,
    pub runtime: RuntimePlan,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<super::RuntimeEnvironment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<super::RunWorkspace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ResolvedSource>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_sources: Vec<ResolvedSource>,
    pub submission_key: IdempotencyKey,
}

impl RunSubmission {
    /// Launch names are display snapshots, not submission identity inputs.
    #[must_use]
    pub fn without_launch_names(&self) -> Self {
        let mut submission = self.clone();
        submission.profile_name = None;
        submission.environment_name = None;
        submission
    }

    /// Whether the immutable source needs the generic Git transport discovery marker.
    #[must_use]
    pub fn requires_git_transport(&self) -> bool {
        self.source
            .as_ref()
            .is_some_and(|source| source.requires_git_transport())
            || self
                .context_sources
                .iter()
                .any(ResolvedSource::requires_git_transport)
    }

    /// Exact fields required by nodes, preparation, and the admitted source transport.
    #[must_use]
    pub fn connection_requirements(
        &self,
    ) -> BTreeMap<ConnectionKey, BTreeSet<EnvironmentVariableName>> {
        run_connection_requirements_with_source(
            &self.runtime,
            self.environment.as_ref(),
            self.source.as_ref(),
        )
    }
}

/// Combine node and preparation requirements without resolving any connection values.
#[must_use]
pub fn run_connection_requirements(
    runtime: &RuntimePlan,
    environment: Option<&super::RuntimeEnvironment>,
) -> BTreeMap<ConnectionKey, BTreeSet<EnvironmentVariableName>> {
    let mut requirements = runtime.connection_requirements();
    if let Some(environment) = environment {
        for (key, fields) in environment.connections.iter() {
            requirements
                .entry(key.clone())
                .or_default()
                .extend(fields.iter().cloned());
        }
    }
    requirements
}

/// Combine all immutable requirements without resolving or forwarding credentials.
#[must_use]
pub fn run_connection_requirements_with_source(
    runtime: &RuntimePlan,
    environment: Option<&super::RuntimeEnvironment>,
    source: Option<&ResolvedSource>,
) -> BTreeMap<ConnectionKey, BTreeSet<EnvironmentVariableName>> {
    let mut requirements = run_connection_requirements(runtime, environment);
    if let Some(remote) = source.and_then(|source| source.remote.as_ref()) {
        for (key, fields) in remote.connection_requirements() {
            requirements.entry(key).or_default().extend(fields);
        }
    }
    requirements
}

/// Trusted controller bootstrap admission. The host assigns the only public run identity before
/// controller start; the immutable submission remains identity-neutral.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunSubmitParams {
    pub run_id: RunId,
    pub submission: RunSubmission,
}

/// A successful submission returns the one public identity used by every later run method.
#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunSubmitResult {
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip, default = "crate::private_run_id")]
    #[schemars(skip)]
    pub current_part_id: RunId,
}

#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunResumeParams {
    /// Optional observed run position. A changed run refuses recovery before admission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub if_revision: Option<crate::Cursor>,
    #[doc(hidden)]
    #[serde(skip)]
    #[schemars(skip)]
    pub public_answer: Option<super::RequestAnswer>,
    #[doc(hidden)]
    #[serde(skip)]
    #[schemars(skip)]
    pub answer_actor: Option<super::VerifiedAnswerActor>,
    /// Keep the exact current workspace unless explicitly true. Sent only with the
    /// openengine.workspace-preservation/v1 discovery capability.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discard_workspace_changes: Option<bool>,
    /// Complete successor runtime replacement. Omission retains the saved runtime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<super::RunResumeRuntime>,
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip, default = "crate::private_run_id")]
    #[schemars(skip)]
    pub part_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip, default = "crate::private_run_id")]
    #[schemars(skip)]
    pub successor_run_id: RunId,
    /// Omission continues a suspension or selects the newest eligible surviving entry checkpoint
    /// of a failed run, keeping current files. Without an eligible checkpoint, select restart explicitly.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_resume_selection"
    )]
    pub from: Option<super::RunResumeFrom>,
    /// Identity reserved by the controlling host for an accepted live answer record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_vector_id: Option<crate::VectorId>,
    /// Fresh static connection values for the resumed run.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub connections: RunConnectionValues,
    /// Run-scoped callback used to resolve fresh dynamic connection values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_resolver: Option<TargetConnectionResolver>,
    /// Fresh GitHub credential for private source checkout or Git delivery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_token: Option<String>,
    /// Fresh generic Git authority, excluded from immutable source and submission identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_credentials: Option<super::GitTransportCredentials>,
    /// Author and committer of every commit the resumed run's delivery creates. Omission keeps the
    /// target's default delivery identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_identity: Option<crate::CommitIdentity>,
    /// Person credited by a `Co-authored-by` trailer on every commit carrying the resumed run's
    /// changes. Author and committer stay as `commitIdentity` selects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_co_author: Option<crate::CommitIdentity>,
}

fn deserialize_resume_selection<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<super::RunResumeFrom>, D::Error> {
    let selected = Option::<super::RunResumeFrom>::deserialize(deserializer)?;
    if matches!(
        &selected,
        Some(
            super::RunResumeFrom::Answer {
                request_id: None,
                ..
            } | super::RunResumeFrom::Expiry { request_id: None }
        )
    ) {
        return Err(serde::de::Error::custom(
            "answer and expiry require requestId",
        ));
    }
    Ok(selected)
}

impl RunResumeParams {
    /// Address the original submission. The authority selects and locks its current execution.
    pub fn new(run_id: RunId) -> Self {
        Self {
            run_id,
            part_id: crate::private_run_id(),
            successor_run_id: crate::private_run_id(),
            if_revision: None,
            public_answer: None,
            answer_actor: None,
            discard_workspace_changes: None,
            runtime: None,
            from: None,
            answer_vector_id: None,
            connections: BTreeMap::new(),
            connection_resolver: None,
            github_token: None,
            git_credentials: None,
            commit_identity: None,
            commit_co_author: None,
        }
    }
    /// The host can deliver this answer to the running worker in place.
    #[doc(hidden)]
    pub fn is_live_answer(&self) -> bool {
        self.successor_run_id == self.part_id
            && self
                .from
                .as_ref()
                .and_then(super::RunResumeFrom::request_id)
                .is_some()
    }

    /// Detect configuration and credentials that need a new worker.
    #[doc(hidden)]
    pub fn has_successor_configuration(&self) -> bool {
        self.discard_workspace_changes == Some(true)
            || self.runtime.is_some()
            || !self.connections.is_empty()
            || self.connection_resolver.is_some()
            || self.github_token.is_some()
            || self.git_credentials.is_some()
            || self.commit_identity.is_some()
            || self.commit_co_author.is_some()
    }
}

impl std::fmt::Debug for RunResumeParams {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RunResumeParams")
            .field("runtime", &self.runtime)
            .field("run_id", &self.run_id)
            .field("from", &self.from)
            .field("connections", &self.connections.keys().collect::<Vec<_>>())
            .field("connection_resolver", &self.connection_resolver)
            .field(
                "github_token",
                &self.github_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("git_credentials", &self.git_credentials)
            .field("commit_identity", &self.commit_identity)
            .field("commit_co_author", &self.commit_co_author)
            .finish()
    }
}

#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunResumeResult {
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip, default = "crate::private_run_id")]
    #[schemars(skip)]
    pub current_part_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip, default = "crate::private_run_id")]
    #[schemars(skip)]
    pub resumed_from: RunId,
}

#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunDiscardWorkspaceParams {
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip)]
    #[schemars(skip)]
    pub part_id: Option<RunId>,
}

impl RunDiscardWorkspaceParams {
    /// Discard the retained workspace of a run.
    pub fn new(run_id: RunId) -> Self {
        Self {
            run_id,
            part_id: None,
        }
    }
}

#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunDiscardWorkspaceResult {
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip, default = "crate::private_run_id")]
    #[schemars(skip)]
    pub part_id: RunId,
    pub discarded: bool,
}

/// The MVP inventory has no filters or pagination controls.
#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunListParams {}

/// Current durable projections for every retained run.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunListResult {
    pub runs: Vec<RunStatusResult>,
}
