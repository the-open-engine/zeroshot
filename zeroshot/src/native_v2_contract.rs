//! Minimal, secret-free composition contracts for the native-v2 engine.
//!
//! `GraphSpec` remains the graph language. This module only binds executable graph leaves to
//! harness/provider lanes and defines the neutral values exchanged by admission, the reducer, the
//! runner, and the run ledger. It deliberately contains no admission or execution policy.

use std::fmt;
use std::marker::PhantomData;
use std::num::NonZeroU64;

use openengine_cluster_protocol::{
    CompiledGraphIr, GraphSpec, IdempotencyKey, NodeInstructions, NodeName, RunId, TokenCount,
    WorkerOutcome, WorkerRef,
};
pub use openengine_cluster_protocol::{
    ClaudeProvider, CodexProvider, CopilotProvider, ConnectionKey, DeclaredConnections,
    DeclaredEnvironment, EnvironmentVariableName, GitRemoteUrl, GitTransportCredentials, ModelId,
    NodeRuntimeBinding, PiProvider, PullRequestFeedback, ReasoningEffort, ResolvedGitRemote,
    ResolvedSource, RunSize, RunSubmission, RunTitle, RuntimeLane, RuntimePlan, SessionScope,
    SourceBranchId, SourceForgeIdentity, SourceForgeProviderId, SourceRepositoryId,
    SourceRevisionId, MAX_DECLARED_CONNECTIONS, MAX_DECLARED_ENVIRONMENT_NAMES,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use serde_json::Value;
use thiserror::Error;

/// Graph-visible push-only delivery worker.
pub const GIT_DELIVERY_PUSH_WORKER_REF: &str = "builtin.git-delivery.push@1";
/// Legacy open-only PR delivery worker.
pub const GIT_DELIVERY_PR_WORKER_REF: &str = "builtin.git-delivery.pr@1";
/// PR delivery that waits for technical readiness and considers feedback.
pub const GIT_DELIVERY_PR_V2_WORKER_REF: &str = "builtin.git-delivery.pr@2";
/// Graph-visible merge delivery worker backed by the shared Git delivery implementation.
pub const GIT_DELIVERY_MERGE_WORKER_REF: &str = "builtin.git-delivery.merge@1";
/// Merge delivery with an authoritative merge revision in its v2 receipt.
pub const GIT_DELIVERY_MERGE_V2_WORKER_REF: &str = "builtin.git-delivery.merge@2";
/// Feedback-aware merge delivery with an authoritative v3 receipt.
pub const GIT_DELIVERY_MERGE_V3_WORKER_REF: &str = "builtin.git-delivery.merge@3";
/// Conventional connection key used by built-in GitHub checkout and delivery behavior.
pub const GITHUB_CONNECTION_KEY: &str = "github";

/// Identity-neutral request used before a host resolves mutable source selection.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunSubmissionIntent {
    /// Saved selection text captured at launch; never resolved again during observation/recovery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_name: Option<openengine_cluster_protocol::RunLaunchName>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_name: Option<openengine_cluster_protocol::RunLaunchName>,
    pub title: RunTitle,
    pub graph: GraphSpec,
    pub initial_input: Value,
    pub runtime: RuntimePlan,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<openengine_cluster_protocol::RuntimeEnvironment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<openengine_cluster_protocol::RunWorkspace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<SourceBranchId>,
    pub submission_key: IdempotencyKey,
}

impl From<&RunSubmission> for RunSubmissionIntent {
    fn from(submission: &RunSubmission) -> Self {
        Self {
            profile_name: submission.profile_name.clone(),
            environment_name: submission.environment_name.clone(),
            title: submission.title.clone(),
            graph: submission.graph.clone(),
            initial_input: submission.initial_input.clone(),
            runtime: submission.runtime.clone(),
            environment: submission.environment.clone(),
            workspace: submission.workspace.clone(),
            branch: None,
            submission_key: submission.submission_key.clone(),
        }
    }
}

/// Admission's secret-free output. The compiler promotes the unchanged `GraphSpec` to the existing
/// verified `CompiledGraphIr`; later stages never execute raw graph syntax.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AdmittedRun {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_input: Option<serde_json::Value>,
    /// Durable public submission identity, assigned only by the admitting host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_run_id: Option<RunId>,
    /// Saved selection text captured at launch; never resolved again during observation/recovery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_name: Option<openengine_cluster_protocol::RunLaunchName>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_name: Option<openengine_cluster_protocol::RunLaunchName>,
    pub title: RunTitle,
    pub graph: CompiledGraphIr,
    pub initial_input: Value,
    pub runtime: RuntimePlan,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<openengine_cluster_protocol::RuntimeEnvironment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<openengine_cluster_protocol::RunWorkspace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ResolvedSource>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_sources: Vec<ResolvedSource>,
}

impl AdmittedRun {
    /// Display snapshots do not change the identity of a keyed submission.
    #[must_use]
    pub fn same_submission(&self, other: &Self) -> bool {
        let mut comparable = self.clone();
        comparable.public_run_id = other.public_run_id.clone();
        comparable.profile_name = other.profile_name.clone();
        comparable.environment_name = other.environment_name.clone();
        comparable == *other
    }

    /// Immutable requirements retained for recovery, including private source transport access.
    #[must_use]
    pub fn connection_requirements(
        &self,
    ) -> std::collections::BTreeMap<
        ConnectionKey,
        std::collections::BTreeSet<EnvironmentVariableName>,
    > {
        openengine_cluster_protocol::run_connection_requirements_with_source(
            &self.runtime,
            self.environment.as_ref(),
            self.source.as_ref(),
        )
    }
}

impl RunSubmissionIntent {
    #[must_use]
    pub fn connection_requirements(
        &self,
    ) -> openengine_cluster_protocol::RunConnectionRequirements {
        openengine_cluster_protocol::run_connection_requirements(
            &self.runtime,
            self.environment.as_ref(),
        )
        .into_iter()
        .map(|(key, names)| (key, names.into_iter().collect()))
        .collect()
    }
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
#[error("identity must be greater than zero")]
pub struct IdentityError;

/// Positive numeric identity whose marker keeps distinct identity domains type-safe.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PositiveIdentity<Tag> {
    value: NonZeroU64,
    marker: PhantomData<fn() -> Tag>,
}

impl<Tag> PositiveIdentity<Tag> {
    pub fn new(value: u64) -> Result<Self, IdentityError> {
        let value = NonZeroU64::new(value).ok_or(IdentityError)?;
        Ok(Self {
            value,
            marker: PhantomData,
        })
    }

    #[must_use]
    pub const fn get(self) -> u64 {
        self.value.get()
    }
}

impl<Tag> TryFrom<u64> for PositiveIdentity<Tag> {
    type Error = IdentityError;

    fn try_from(value: u64) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl<Tag> fmt::Display for PositiveIdentity<Tag> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.value.fmt(formatter)
    }
}

impl<Tag> Serialize for PositiveIdentity<Tag> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_u64(self.value.get())
    }
}

impl<'de, Tag> Deserialize<'de> for PositiveIdentity<Tag> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = u64::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum NodeInstanceIdentity {}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ExecutionIdentity {}

pub type NodeInstanceId = PositiveIdentity<NodeInstanceIdentity>;
pub type ExecutionId = PositiveIdentity<ExecutionIdentity>;

/// Stable address for one dispatch. A node instance survives loop revisits; an execution does not.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ExecutionRef {
    /// Original dispatch owner, independent of its current controller.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_run_id: Option<RunId>,
    pub run_id: RunId,
    pub node: NodeName,
    pub node_instance: NodeInstanceId,
    pub execution: ExecutionId,
}

impl ExecutionRef {
    /// The shared, opaque selector used by attach, logs and failure diagnostics.
    pub(crate) fn public_execution(
        &self,
    ) -> Result<openengine_cluster_protocol::ExecutionRef, &'static str> {
        let mut digest = Sha256::new();
        digest.update(b"zeroshot/native-v2/execution-ref/v1\0");
        digest.update(
            self.origin_run_id
                .as_ref()
                .unwrap_or(&self.run_id)
                .as_str()
                .as_bytes(),
        );
        digest.update(b"\0");
        digest.update(self.node.as_str().as_bytes());
        digest.update(b"\0");
        digest.update(self.node_instance.to_string().as_bytes());
        digest.update(b"\0");
        digest.update(self.execution.to_string().as_bytes());
        let token = digest
            .finalize()
            .iter()
            .fold(String::from("nv2-"), |mut token, byte| {
                use std::fmt::Write as _;
                let _ = write!(token, "{byte:02x}");
                token
            });
        openengine_cluster_protocol::ExecutionRef::new(token)
    }
}

pub(crate) fn visible_text(text: &str) -> String {
    let mut visible = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_control() {
            visible.extend(character.escape_default());
        } else {
            visible.push(character);
        }
    }
    visible
}
/// Provider-neutral usage reported for exactly one launched agent invocation.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TokenUsageDelta {
    pub input_tokens: TokenCount,
    pub output_tokens: TokenCount,
    pub cache_read_input_tokens: Option<TokenCount>,
    pub cache_creation_input_tokens: Option<TokenCount>,
}

impl TokenUsageDelta {
    /// Checked sum of invocation usage; optional counters require a value on both sides.
    pub(crate) fn checked_add(self, right: Self) -> Option<Self> {
        Some(TokenUsageDelta {
            input_tokens: self.input_tokens.checked_add(right.input_tokens)?,
            output_tokens: self.output_tokens.checked_add(right.output_tokens)?,
            cache_read_input_tokens: add_optional_tokens(
                self.cache_read_input_tokens,
                right.cache_read_input_tokens,
            )?,
            cache_creation_input_tokens: add_optional_tokens(
                self.cache_creation_input_tokens,
                right.cache_creation_input_tokens,
            )?,
        })
    }
}

fn add_optional_tokens(
    left: Option<TokenCount>,
    right: Option<TokenCount>,
) -> Option<Option<TokenCount>> {
    match (left, right) {
        (Some(left), Some(right)) => left.checked_add(right).map(Some),
        _ => Some(None),
    }
}

pub(crate) fn parse_token_usage_delta(
    value: Option<&Value>,
    cache_read_key: Option<&str>,
    cache_creation_key: Option<&str>,
) -> Option<TokenUsageDelta> {
    let usage = value?.as_object()?;
    Some(TokenUsageDelta {
        input_tokens: token_count(usage.get("input_tokens")?)?,
        output_tokens: token_count(usage.get("output_tokens")?)?,
        cache_read_input_tokens: optional_token_count(usage, cache_read_key)?,
        cache_creation_input_tokens: optional_token_count(usage, cache_creation_key)?,
    })
}

fn optional_token_count(
    usage: &serde_json::Map<String, Value>,
    key: Option<&str>,
) -> Option<Option<TokenCount>> {
    let Some(key) = key else {
        return Some(None);
    };
    match usage.get(key) {
        Some(value) => token_count(value).map(Some),
        None => Some(None),
    }
}

fn token_count(value: &Value) -> Option<TokenCount> {
    TokenCount::new(value.as_u64()?).ok()
}

/// Secret-free runner request produced by the reducer/supervisor boundary.
///
/// Workspace access and resolved environment values are runtime capabilities and do not belong in
/// this durable value.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NodeInvocation {
    pub reference: ExecutionRef,
    pub worker: WorkerRef,
    pub instructions: Option<NodeInstructions>,
    pub input: Value,
    pub binding: NodeRuntimeBinding,
}

/// Credential-free delivery facts retained independently of graph and workspace rollback.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DeliveryCheckpoint {
    pub generation: openengine_cluster_protocol::PositiveInteger,
    pub state: Value,
}

impl DeliveryCheckpoint {
    pub fn latest(left: Option<Self>, right: Option<Self>) -> Result<Option<Self>, &'static str> {
        match (left, right) {
            (Some(left), Some(right)) if left.generation == right.generation && left != right => {
                Err("conflicting delivery checkpoint generations")
            }
            (Some(left), Some(right)) if right.generation > left.generation => Ok(Some(right)),
            (Some(left), _) => Ok(Some(left)),
            (_, right) => Ok(right),
        }
    }
}

/// Normalized completion returned to the supervisor and safe to append to the run ledger.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NodeCompletion {
    pub reference: ExecutionRef,
    pub outcome: WorkerOutcome,
}

#[cfg(test)]
#[path = "native_v2_contract/tests.rs"]
mod tests;
