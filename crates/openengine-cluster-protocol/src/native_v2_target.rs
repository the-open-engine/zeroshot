//! Native-v2 target HTTP boundary shared by the CLI, target server, and hosting authority.
//!
//! These values are deliberately separate from OECP JSON-RPC methods. HTTP submission is the
//! only run-creation seam; OECP begins after a target has accepted the exact immutable run.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};

mod execution;
pub use execution::{TargetExecutionCapabilities, TARGET_EXECUTION_CAPABILITIES_KIND};
mod problem;
mod publication;
mod registered;
mod workflows;
pub use publication::*;
pub use workflows::*;
pub use registered::*;
pub(crate) mod request_inbox;
pub use request_inbox::*;
mod resource;
pub use resource::{PreparedResource, ResourceKind, ResourceRequest, SourceComparison};
mod run_sizes;
mod world;
pub use world::{TargetWorldDiscovery, WORLD_READ_KIND};

pub use run_sizes::{
    MAX_RUN_SIZE_DESCRIPTION_BYTES, MAX_TARGET_RUN_SIZES, RUN_SIZES_KIND, RunSizeDescriptor,
    TargetRunSizesDiscovery,
};

pub use problem::{
    MAX_TARGET_HTTP_PROBLEM_CODE_BYTES, MAX_TARGET_HTTP_PROBLEM_DETAILS_BYTES,
    MAX_TARGET_HTTP_PROBLEM_MESSAGE_BYTES, TARGET_REQUEST_CONFLICT_CODE, TARGET_RUN_REJECTED_CODE,
    TargetHttpProblem,
};

use crate::{
    ConnectionKey, EnvironmentVariableName, NativeV2RunValueError, RunId, RunSubmission,
    TargetRunProfilesDiscovery, MAX_DECLARED_ENVIRONMENT_NAMES,
};

pub const TARGET_DISCOVERY_PATH: &str = "/.well-known/zeroshot-native-v2";
pub const TARGET_RUN_PATH: &str = "/native-v2/v6/run";
pub const TARGET_RESOURCE_RESOLUTION_PATH: &str = "/native-v2/resources/resolve";
pub const TARGET_TASK_RESOLUTION_PATH: &str = "/native-v2/tasks/resolve";
pub const TARGET_SESSION_PATH: &str = "/native-v2/oecp-session";
pub const TARGET_OECP_PATH: &str = "/native-v2/oecp";
pub const TARGET_PRIVATE_BOOTSTRAP_PATH: &str = "/native-v2/private-bootstrap";
pub const TARGET_OPERATOR_DIAGNOSTICS_PATH_PREFIX: &str = "/native-v2/operator-diagnostics/";
pub const TARGET_DISCOVERY_KIND: &str = "zeroshot.native-v2-target/v7";
pub const TARGET_CONTROLLER_AUDIENCE: &str = "controller";
pub const HOSTED_RUNS_KIND: &str = "zeroshot.hosted-runs/v6";
pub const RUN_LAUNCH_NAMES_KIND: &str = "openengine.run-launch-names/v1";
/// Exact opt-in to launch-name fields on a v1 history definition response.
pub const RUN_LAUNCH_NAMES_HEADER: &str = "x-zeroshot-run-launch-names";
pub const RUN_HISTORY_KIND: &str = "zeroshot.run-history/v1";
pub const RUN_HISTORY_TIMELINE_KIND: &str = "zeroshot.run-history-timeline/v2";
pub const WORKSPACE_PRESERVATION_KIND: &str = "openengine.workspace-preservation/v1";
pub const CONNECTIONS_KIND: &str = "zeroshot.connections/v1";
pub const STATIC_CONNECTION_KIND: &str = "static";
/// A GitHub App installation whose repository-scoped token is minted by the hosted target.
pub const GITHUB_APP_INSTALLATION_CONNECTION_KIND: &str = "github-app-installation";

const MAX_CONNECTION_VALUE_BYTES: usize = 64 * 1024;
const MAX_CONNECTION_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionScope {
    User,
    Org,
}

/// Bounded static credential fields. Debug output exposes field names, never secret values.
#[derive(Clone, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct StaticConnectionValues(BTreeMap<EnvironmentVariableName, String>);

impl StaticConnectionValues {
    pub fn new(
        values: BTreeMap<EnvironmentVariableName, String>,
    ) -> Result<Self, NativeV2RunValueError> {
        if values.is_empty() || values.len() > MAX_DECLARED_ENVIRONMENT_NAMES {
            return Err(NativeV2RunValueError(
                "static connection must contain 1..=64 fields",
            ));
        }
        let mut total = 0_usize;
        for (name, value) in &values {
            if value.is_empty() || value.contains('\0') || value.len() > MAX_CONNECTION_VALUE_BYTES
            {
                return Err(NativeV2RunValueError(
                    "static connection values must be non-empty, NUL-free, and at most 64 KiB",
                ));
            }
            total = total
                .checked_add(name.as_str().len())
                .and_then(|size| size.checked_add(value.len()))
                .ok_or(NativeV2RunValueError(
                    "static connection exceeds the aggregate size bound",
                ))?;
        }
        if total > MAX_CONNECTION_BYTES {
            return Err(NativeV2RunValueError(
                "static connection exceeds the aggregate size bound",
            ));
        }
        Ok(Self(values))
    }

    #[must_use]
    pub const fn as_map(&self) -> &BTreeMap<EnvironmentVariableName, String> {
        &self.0
    }

    #[must_use]
    pub fn field_names(&self) -> Vec<EnvironmentVariableName> {
        self.0.keys().cloned().collect()
    }
}

impl<'de> Deserialize<'de> for StaticConnectionValues {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Self::new(BTreeMap::<EnvironmentVariableName, String>::deserialize(
            deserializer,
        )?)
        .map_err(serde::de::Error::custom)
    }
}

impl fmt::Debug for StaticConnectionValues {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StaticConnectionValues")
            .field("fields", &self.0.keys().collect::<Vec<_>>())
            .field("values", &"[REDACTED]")
            .finish()
    }
}

impl JsonSchema for StaticConnectionValues {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "StaticConnectionValues".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        generator.subschema_for::<BTreeMap<EnvironmentVariableName, String>>()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ConnectionSetRequest {
    pub key: ConnectionKey,
    pub scope: ConnectionScope,
    pub values: StaticConnectionValues,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ConnectionDeleteRequest {
    pub key: ConnectionKey,
    pub scope: ConnectionScope,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ConnectionListRequest {
    pub scope: ConnectionScope,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ConnectionSummary {
    pub key: ConnectionKey,
    pub scope: ConnectionScope,
    pub kind: String,
    pub fields: Vec<EnvironmentVariableName>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ConnectionListResult {
    pub connections: Vec<ConnectionSummary>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ConnectionMutationResult {
    pub connection: ConnectionSummary,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ConnectionDeleteResult {
    pub deleted: bool,
}

/// Ephemeral, keyed connection snapshots supplied with one run.
///
/// Each included key carries only fields declared for that key by the runtime. A hosted target may
/// receive a partial map and resolve omitted keys from its user and organization stores. A direct
/// target requires an exact map before dispatch. Keeping values keyed until node start allows two
/// different connections to use the same environment name on different nodes without conflation.
pub type RunConnectionValues = BTreeMap<ConnectionKey, StaticConnectionValues>;

/// Exact fields requested from dynamic connections at one resolution point.
pub type RunConnectionRequirements = BTreeMap<ConnectionKey, Vec<EnvironmentVariableName>>;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ConnectionResolveRequest {
    pub run_id: RunId,
    pub connections: RunConnectionRequirements,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ConnectionResolveResult {
    pub connections: RunConnectionValues,
}

/// Run-scoped callback authority for dynamic connection keys.
#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TargetConnectionResolver {
    pub endpoint: String,
    pub bearer_token: String,
    pub keys: Vec<ConnectionKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_connection: Option<ConnectionKey>,
}

impl fmt::Debug for TargetConnectionResolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TargetConnectionResolver")
            .field("endpoint", &self.endpoint)
            .field("bearer_token", &"[REDACTED]")
            .field("keys", &self.keys)
            .field("source_connection", &self.source_connection)
            .finish()
    }
}

/// Per-attempt login for the submitting host. The placeholder can be exchanged
/// only through this run's authenticated CONNECT bridge.
#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct UpstreamCli {
    pub origin: String,
    pub organization: String,
    pub placeholder: String,
}

/// Ephemeral access to a credential service on the already authenticated upstream.
/// Only the runner sees the grant. It is never part of the stored submission.
#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct UpstreamProxy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli: Option<UpstreamCli>,
    pub grant: String,
    pub hosts: Vec<String>,
    /// Authenticated per-attempt MCP bindings. This document contains only proxy handles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<serde_json::Value>,
}

/// One run envelope. Explicit secret values are ephemeral and excluded from submission identity.
#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TargetRunRequest {
    /// Require a named runner-side connection for the primary Git checkout only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout_connection: Option<ConnectionKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_proxy: Option<UpstreamProxy>,
    /// Route requests exclusively to the authenticated calling run. Hosted ordinary launches only.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::request_inbox::deserialize_requests"
    )]
    pub requests: Option<crate::RunRequests>,
    pub run_id: RunId,
    pub submission: RunSubmission,
    pub connections: RunConnectionValues,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_credentials: Option<crate::GitTransportCredentials>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_resolver: Option<TargetConnectionResolver>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_token: Option<String>,
    /// Limit this token to the primary source checkout. Never lend it to delivery or context repositories.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub github_token_checkout_only: bool,
    /// Author and committer of every commit this run's delivery creates. Omission keeps the
    /// target's default delivery identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_identity: Option<CommitIdentity>,
    /// Person credited by a `Co-authored-by` trailer on every commit carrying this run's changes.
    /// Author and committer stay as `commitIdentity` selects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_co_author: Option<CommitIdentity>,
}

const MAX_COMMIT_IDENTITY_FIELD_BYTES: usize = 256;

/// A host-selected Git identity for commits created by delivery: their author and committer, or
/// the co-author credited in their messages. Each value has at most 256 UTF-8 bytes, no control
/// characters, `<` or `>`, and at least one character that Git keeps after trimming whitespace
/// and `.,:;"'\`.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(try_from = "CommitIdentityWire")]
pub struct CommitIdentity {
    name: String,
    email: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CommitIdentityWire {
    #[schemars(
        length(min = 1, max = 256),
        regex(
            pattern = r#"^[^\u0000-\u001F\u007F-\u009F<>]*[^\s\u0000-\u001F\u007F-\u009F<>.,:;"'\\][^\u0000-\u001F\u007F-\u009F<>]*$"#
        )
    )]
    name: String,
    #[schemars(
        length(min = 1, max = 256),
        regex(
            pattern = r#"^[^\u0000-\u001F\u007F-\u009F<>]*[^\s\u0000-\u001F\u007F-\u009F<>.,:;"'\\][^\u0000-\u001F\u007F-\u009F<>]*$"#
        )
    )]
    email: String,
}

impl CommitIdentity {
    /// Validates one exact Git identity; see the type documentation for the bounds.
    pub fn new(
        name: impl Into<String>,
        email: impl Into<String>,
    ) -> Result<Self, NativeV2RunValueError> {
        let (name, email) = (name.into(), email.into());
        if !valid_commit_identity_field(&name) {
            return Err(NativeV2RunValueError(
                "commit identity name must be at most 256 bytes, free of control characters, '<' and '>', and not empty after Git trims it",
            ));
        }
        if !valid_commit_identity_field(&email) {
            return Err(NativeV2RunValueError(
                "commit identity email must be at most 256 bytes, free of control characters, '<' and '>', and not empty after Git trims it",
            ));
        }
        Ok(Self { name, email })
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn email(&self) -> &str {
        &self.email
    }
}

impl TryFrom<CommitIdentityWire> for CommitIdentity {
    type Error = NativeV2RunValueError;

    fn try_from(wire: CommitIdentityWire) -> Result<Self, Self::Error> {
        Self::new(wire.name, wire.email)
    }
}

fn valid_commit_identity_field(value: &str) -> bool {
    // Git trims these characters around identity values, so reject values with nothing left.
    let ignored_by_git = |character: char| {
        character.is_whitespace() || matches!(character, '.' | ',' | ':' | ';' | '"' | '\'' | '\\')
    };
    !value.trim_matches(ignored_by_git).is_empty()
        && value.len() <= MAX_COMMIT_IDENTITY_FIELD_BYTES
        && !value
            .chars()
            .any(|character| character.is_control() || matches!(character, '<' | '>'))
}

impl TargetRunRequest {
    /// New metadata or private credential forms require explicit target support before upload.
    #[must_use]
    pub fn requires_git_transport(&self) -> bool {
        self.submission.requires_git_transport() || self.git_credentials.is_some()
    }
}

impl fmt::Debug for TargetRunRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TargetRunRequest")
            .field("run_id", &self.run_id)
            .field("submission", &self.submission)
            .field("connections", &connection_shape(&self.connections))
            .field("connection_values", &"[REDACTED]")
            .field("connection_resolver", &self.connection_resolver)
            .field("github_token", &redacted(&self.github_token))
            .field("git_credentials", &self.git_credentials)
            .field("commit_identity", &self.commit_identity)
            .field("commit_co_author", &self.commit_co_author)
            .finish()
    }
}

fn connection_shape(
    connections: &RunConnectionValues,
) -> BTreeMap<&ConnectionKey, Vec<EnvironmentVariableName>> {
    connections
        .iter()
        .map(|(key, values)| (key, values.field_names()))
        .collect()
}

fn redacted(secret: &Option<String>) -> Option<&'static str> {
    secret.as_ref().map(|_| "[REDACTED]")
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TargetRunReceipt {
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip, default = "crate::private_run_id")]
    pub current_part_id: RunId,
}

/// One bounded, sanitized platform diagnostic retained outside public run observation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TargetOperatorDiagnostic {
    pub id: String,
    pub run_id: RunId,
    pub code: String,
    pub operation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

/// Private target snapshot of the small retained operator-diagnostic buffer.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TargetOperatorDiagnostics {
    pub diagnostics: Vec<TargetOperatorDiagnostic>,
}

/// A hosted authority requires a run so it can route to one exact task attempt. Direct targets
/// may omit it for target-wide operations such as listing runs.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TargetOecpSessionRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
}

/// Same-authority OECP access. Bearer values are never included in Debug output.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TargetOecpSession {
    pub endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_token: Option<String>,
}

/// Authenticated ciphertext delivered once to a private target task.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TargetPrivateBootstrapRequest {
    pub nonce: String,
    pub ciphertext: String,
}

impl fmt::Debug for TargetOecpSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TargetOecpSession")
            .field("endpoint", &self.endpoint)
            .field(
                "bearer_token",
                &self.bearer_token.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetAuthentication {
    HostedOauth,
    PrivateCapability,
    None,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TargetOAuthDiscovery {
    pub metadata_url: String,
    pub device_authorization_endpoint: String,
    pub token_endpoint: String,
    pub revocation_endpoint: String,
    pub client_id: String,
    pub device_grant_type: String,
    pub device_exchange_fields: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TargetLoginSessionDiscovery {
    pub route_template: String,
    pub method: String,
    pub cache_policy: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetHostedRunRoutes {
    pub list: String,
    pub status: String,
    pub watch: String,
    pub logs: String,
    pub force: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetHostedRunsDiscovery {
    pub kind: String,
    pub base_url: String,
    pub route_templates: TargetHostedRunRoutes,
}

pub const HOSTED_RUN_CONTROLS_KIND: &str = "openengine.hosted-run-controls/v1";

/// Optional POST routes relative to `hosted_runs.base_url`; the hosted run routes stay frozen.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetHostedRunControlsDiscovery {
    pub kind: String,
    pub route_templates: TargetHostedRunControlRoutes,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetHostedRunControlRoutes {
    pub suspend: String,
    pub vectors: String,
    pub vector: String,
}

/// Authenticated tar streaming, independent of resume/checkpoint RPCs.
pub const WORKSPACE_EXPORT_KIND: &str = "openengine.workspace-export/v1";

/// Route relative to the same-origin `hosted_runs.base_url`, with exactly one `{run_id}`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetWorkspaceExportDiscovery {
    pub kind: String,
    pub route_template: String,
}

/// Strict HTTP POST body; run identity must also match the advertised route's path.
/// A successful response is a raw `application/x-tar` stream, never a JSON-RPC result.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunExportWorkspaceParams {
    pub run_id: crate::RunId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_checkpoint: Option<crate::CheckpointId>,
}

pub const HOSTED_WORKSPACE_RECOVERY_KIND: &str = "openengine.hosted-workspace-recovery/v1";
pub const HOSTED_WORKSPACE_RECOVERY_V2_KIND: &str = "openengine.hosted-workspace-recovery/v2";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetHostedWorkspaceRecoveryRoutes {
    pub resume: String,
    pub checkpoints: String,
    pub discard_workspace: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetHostedWorkspaceRecoveryDiscovery {
    pub kind: String,
    pub route_templates: TargetHostedWorkspaceRecoveryRoutes,
}

/// Read-only routes for the bounded native run-history projection.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TargetRunHistoryRoutes {
    pub list: String,
    pub detail: String,
    pub page: String,
}

/// One same-origin native run-history capability advertised by a target host.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TargetRunHistoryDiscovery {
    pub kind: String,
    pub base_url: String,
    pub route_templates: TargetRunHistoryRoutes,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetConnectionRoutes {
    pub list: String,
    pub set: String,
    pub delete: String,
    pub resolve: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TargetConnectionsDiscovery {
    pub kind: String,
    pub base_url: String,
    pub route_templates: TargetConnectionRoutes,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dynamic_kinds: Vec<String>,
}

pub const WORKSPACE_CHECKPOINTS_KIND: &str = "openengine.workspace-checkpoints/v1";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetWorkspaceCheckpointsDiscovery {
    pub kind: String,
}

pub const RESUME_RUNTIME_KIND: &str = "openengine.resume-runtime/v1";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetResumeRuntimeDiscovery {
    pub kind: String,
}

pub const WORKSPACE_CHECKPOINT_OPT_OUT_KIND: &str = "openengine.workspace-checkpoint-opt-out/v1";

/// Per-run hosted opt-out, independent of checkpoint listing and recovery support.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetWorkspaceCheckpointOptOutDiscovery {
    pub kind: String,
}

pub const WORKSPACE_RECOVERY_KIND: &str = "openengine.workspace-recovery/v1";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetWorkspaceRecoveryDiscovery {
    pub kind: String,
}

pub const SCRIPT_BINDINGS_KIND: &str = "openengine.script-bindings/v1";
pub const SCRIPT_EFFECTS_LOCAL_ONLY: &str = "Durable script effects require local execution.";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetScriptBindingsDiscovery {
    pub kind: String,
}

pub const POSTMORTEM_RUNTIME_KIND: &str = "openengine.postmortem-runtime/v1";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetPostmortemRuntimeDiscovery {
    pub kind: String,
}

pub const DECISION_MODELS_KIND: &str = "openengine.decision-models/v1";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetDecisionModelsDiscovery {
    pub kind: String,
}

pub const ISSUE_REFERENCES_KIND: &str = "openengine.issue-references/v1";

/// Delivery links an issue named by URL in `issueNumber`: GitHub, Jira Cloud or Linear.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetIssueReferencesDiscovery {
    pub kind: String,
}

/// The target resolves implicit provider access after choosing an executor.
/// A client must still forward all explicitly declared bindings.
pub const DEFERRED_PROVIDER_ACCESS_KIND: &str = "openengine.deferred-provider-access/v1";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetDeferredProviderAccessDiscovery {
    pub kind: String,
}

pub const SAVED_PROFILE_IMPORTS_KIND: &str = "openengine.saved-profile-imports/v1";

/// Host-owned snapshot expansion through the existing saved-profile run operation.
/// Frozen at `{"kind": ...}`; new data requires a new extension key.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetSavedProfileImportsDiscovery {
    pub kind: String,
}

pub const NODE_RUNTIME_LANES_KIND: &str = "openengine.node-runtime-lanes/v1";

/// Frozen at `{"kind": ...}` so older clients parse it; new data needs a new extension key.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetNodeRuntimeLanesDiscovery {
    pub kind: String,
}

pub const MANAGED_MCP_KIND: &str = "zeroshot.managed-mcp/v1";

/// Only advertise tested harnesses. A missing filter capability rejects exact subsets.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TargetMcpDiscovery {
    pub kind: String,
    pub harnesses: std::collections::BTreeMap<crate::HarnessId, McpCapability>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct McpCapability {
    pub tool_filtering: bool,
}

pub const RUNTIME_HARNESSES_KIND: &str = "openengine.runtime-harnesses/v1";
pub const MAX_TARGET_RUNTIME_LANES: usize = 128;

/// The target's enabled harness/provider pairs, independently of model or credential availability.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetRuntimeHarnessesDiscovery {
    pub kind: String,
    #[serde(deserialize_with = "deserialize_runtime_harness_lanes")]
    pub lanes: Vec<crate::RuntimeLane>,
}

impl TargetRuntimeHarnessesDiscovery {
    pub fn new(lanes: Vec<crate::RuntimeLane>) -> Result<Self, NativeV2RunValueError> {
        validate_runtime_harness_lanes(&lanes)?;
        Ok(Self {
            kind: RUNTIME_HARNESSES_KIND.to_owned(),
            lanes,
        })
    }

    /// Also checks metadata assembled directly by a Rust host.
    pub fn validate(&self) -> Result<(), NativeV2RunValueError> {
        validate_runtime_harness_lanes(&self.lanes)
    }
}

fn validate_runtime_harness_lanes(
    lanes: &[crate::RuntimeLane],
) -> Result<(), NativeV2RunValueError> {
    if lanes.len() > MAX_TARGET_RUNTIME_LANES {
        return Err(NativeV2RunValueError(
            "runtime harness catalog exceeds 128 lanes",
        ));
    }
    if lanes.iter().collect::<BTreeSet<_>>().len() != lanes.len() {
        return Err(NativeV2RunValueError(
            "runtime harness catalog contains duplicate lanes",
        ));
    }
    Ok(())
}

fn deserialize_runtime_harness_lanes<'de, D>(
    deserializer: D,
) -> Result<Vec<crate::RuntimeLane>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let lanes = Vec::<crate::RuntimeLane>::deserialize(deserializer)?;
    validate_runtime_harness_lanes(&lanes).map_err(serde::de::Error::custom)?;
    Ok(lanes)
}

pub const GIT_TRANSPORT_KIND: &str = "openengine.git-transport/v1";

/// Frozen at `{"kind": ...}`; generic source and credential envelopes require this marker.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetGitTransportDiscovery {
    pub kind: String,
}

pub const ISSUE_DELIVERY_KIND: &str = "openengine.issue-delivery/v1";
pub const COMMENT_DELIVERY_KIND: &str = "openengine.comment-delivery/v1";
pub const RESOURCE_DELIVERY_KIND: &str = "openengine.resource-delivery/v1";
pub const RESOURCE_RESOLUTION_KIND: &str = "openengine.resource-resolution/v1";
pub const TASK_RESOLUTION_KIND: &str = "openengine.task-resolution/v1";

/// Frozen marker; routes and future capability details belong in separate extensions.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetIssueDeliveryDiscovery {
    pub kind: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetCommentDeliveryDiscovery {
    pub kind: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetTaskResolutionDiscovery {
    pub kind: String,
    pub resolve: String,
}

/// The host accepts launch-name snapshots on submissions and opt-in history definitions.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetRunLaunchNamesDiscovery {
    pub kind: String,
}

/// Source-side snapshot and tail selection for direct run logs.
pub const LOG_SELECTION_KIND: &str = "openengine.log-selection/v1";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetLogSelectionDiscovery {
    pub kind: String,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "snake_case")]
pub struct TargetDiscoveryExtensions {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "execution::deserialize_capability"
    )]
    pub execution_capabilities: Option<TargetExecutionCapabilities>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub registered_workflows: Option<RegisteredWorkflows>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub registered_recovery: Option<TargetWorkspaceRecoveryDiscovery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_selection: Option<TargetLogSelectionDiscovery>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "world::deserialize_capability"
    )]
    pub world: Option<TargetWorldDiscovery>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::request_inbox::deserialize_capability"
    )]
    pub request_inbox: Option<crate::TargetRequestInboxDiscovery>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::memory_export::deserialize_capability"
    )]
    pub memory_export: Option<crate::TargetMemoryExportDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_preservation: Option<TargetWorkspaceRecoveryDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_history_timeline: Option<TargetRunHistoryDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_launch_names: Option<TargetRunLaunchNamesDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_workspaces: Option<crate::RunWorkspacesDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<crate::TargetFilesDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_runtime: Option<TargetResumeRuntimeDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steering: Option<TargetSteeringDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_wait: Option<TargetRequestWaitDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_ask: Option<TargetRequestAskDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_ids: Option<TargetRequestAskDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hosted_inbox: Option<TargetHostedInboxDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_suspension: Option<TargetRunSuspensionDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_vectors: Option<TargetRunVectorsDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<crate::TargetApiKeyDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hosted_runs: Option<TargetHostedRunsDiscovery>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::native_v2_hosted::deserialize_list_page_capability"
    )]
    pub hosted_run_list_page: Option<crate::TargetHostedRunListPageDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hosted_run_controls: Option<TargetHostedRunControlsDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_history: Option<TargetRunHistoryDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stacks: Option<crate::TargetStacksDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connections: Option<TargetConnectionsDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_profiles: Option<TargetRunProfilesDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_recovery: Option<TargetWorkspaceRecoveryDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_checkpoints: Option<TargetWorkspaceCheckpointsDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_checkpoint_opt_out: Option<TargetWorkspaceCheckpointOptOutDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hosted_workspace_recovery: Option<TargetHostedWorkspaceRecoveryDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_export: Option<TargetWorkspaceExportDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_runtime_lanes: Option<TargetNodeRuntimeLanesDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_profile_imports: Option<TargetSavedProfileImportsDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deferred_provider_access: Option<TargetDeferredProviderAccessDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_harnesses: Option<TargetRuntimeHarnessesDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub managed_mcp: Option<TargetMcpDiscovery>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "run_sizes::deserialize_catalog"
    )]
    pub run_size_catalog: Option<TargetRunSizesDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub script_bindings: Option<TargetScriptBindingsDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub postmortem_runtime: Option<TargetPostmortemRuntimeDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision_models: Option<TargetDecisionModelsDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue_references: Option<TargetIssueReferencesDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_transport: Option<TargetGitTransportDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment_delivery: Option<TargetCommentDeliveryDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue_delivery: Option<TargetIssueDeliveryDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_delivery: Option<TargetIssueDeliveryDiscovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_resolution: Option<TargetTaskResolutionDiscovery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_resolution: Option<TargetTaskResolutionDiscovery>,
}

/// One discovery document for direct Docker targets and OAuth-hosted targets.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TargetDiscoveryDocument {
    pub kind: String,
    pub authentication: TargetAuthentication,
    pub run_path: String,
    pub session_path: String,
    pub oecp_path: String,
    pub audience: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_bootstrap_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth: Option<TargetOAuthDiscovery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_session: Option<TargetLoginSessionDiscovery>,
    #[serde(default, skip_serializing_if = "TargetDiscoveryExtensions::is_empty")]
    pub extensions: TargetDiscoveryExtensions,
}

impl TargetDiscoveryExtensions {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.world.is_none()
            && self.execution_capabilities.is_none()
            && self.log_selection.is_none()
            && self.memory_export.is_none()
            && self.run_launch_names.is_none()
            && self.files.is_none()
            && self.api_key.is_none()
            && self.hosted_runs.is_none()
            && self.hosted_run_list_page.is_none()
            && self.history_extensions_empty()
            && self.stacks.is_none()
            && self.connections.is_none()
            && self.run_profiles.is_none()
            && self.controller_extensions_empty()
    }

    const fn history_extensions_empty(&self) -> bool {
        self.run_history.is_none()
            && self.run_history_timeline.is_none()
            && self.workspace_preservation.is_none()
    }

    const fn controller_extensions_empty(&self) -> bool {
        self.request_inbox.is_none()
            && self.run_suspension.is_none()
            && self.steering.is_none()
            && self.hosted_run_controls.is_none()
            && self.run_vectors.is_none()
            && self.request_wait.is_none()
            && self.request_ask.is_none()
            && self.request_ids.is_none()
            && self.hosted_inbox.is_none()
            && self.workspace_recovery.is_none()
            && self.registered_recovery.is_none()
            && self.registered_workflows.is_none()
            && self.resume_runtime.is_none()
            && self.workspace_checkpoints.is_none()
            && self.workspace_checkpoint_opt_out.is_none()
            && self.hosted_workspace_recovery.is_none()
            && self.workspace_export.is_none()
            && self.runtime_extensions_empty()
            && self.issue_references.is_none()
            && self.run_workspaces.is_none()
            && self.git_transport.is_none()
            && self.issue_delivery.is_none()
            && self.resource_delivery.is_none()
            && self.comment_delivery.is_none()
            && self.task_resolution.is_none()
            && self.resource_resolution.is_none()
    }

    const fn runtime_extensions_empty(&self) -> bool {
        self.node_runtime_lanes.is_none()
            && self.saved_profile_imports.is_none()
            && self.deferred_provider_access.is_none()
            && self.runtime_harnesses.is_none()
            && self.managed_mcp.is_none()
            && self.run_size_catalog.is_none()
            && self.script_bindings.is_none()
            && self.postmortem_runtime.is_none()
            && self.decision_models.is_none()
    }
}

impl TargetDiscoveryDocument {
    pub fn with_request_inbox(mut self) -> Self {
        self.extensions.request_inbox = Some(crate::TargetRequestInboxDiscovery {
            kind: crate::REQUEST_INBOX_KIND.into(),
        });
        self
    }

    pub fn with_run_launch_names(mut self) -> Self {
        self.extensions.run_launch_names = Some(TargetRunLaunchNamesDiscovery {
            kind: RUN_LAUNCH_NAMES_KIND.into(),
        });
        self
    }

    pub fn with_run_workspaces(mut self) -> Self {
        self.extensions.run_workspaces = Some(crate::RunWorkspacesDiscovery {
            kind: crate::RUN_WORKSPACES_KIND.into(),
        });
        self
    }

    /// Advertises explicit host support; omission preserves required workspace checkpoints.
    #[must_use]
    pub fn with_workspace_checkpoint_opt_out(mut self) -> Self {
        self.extensions.workspace_checkpoint_opt_out =
            Some(TargetWorkspaceCheckpointOptOutDiscovery {
                kind: WORKSPACE_CHECKPOINT_OPT_OUT_KIND.to_owned(),
            });
        self
    }

    /// Advertises machine sizes accepted by this host independently of billing or credentials.
    #[must_use]
    pub fn with_run_sizes(mut self, catalog: TargetRunSizesDiscovery) -> Self {
        self.extensions.run_size_catalog = Some(catalog);
        self
    }

    /// Advertises contained script steps and verifiers without durable effects.
    #[must_use]
    pub fn with_script_bindings(mut self) -> Self {
        self.extensions.script_bindings = Some(TargetScriptBindingsDiscovery {
            kind: SCRIPT_BINDINGS_KIND.to_owned(),
        });
        self
    }

    /// Advertises independent Active Memory postmortem agents.
    #[must_use]
    pub fn with_postmortem_runtime(mut self) -> Self {
        self.extensions.postmortem_runtime = Some(TargetPostmortemRuntimeDiscovery {
            kind: POSTMORTEM_RUNTIME_KIND.to_owned(),
        });
        self
    }

    /// Advertises the System One choice binding on native verifier nodes.
    #[must_use]
    pub fn with_decision_models(mut self) -> Self {
        self.extensions.decision_models = Some(TargetDecisionModelsDiscovery {
            kind: DECISION_MODELS_KIND.to_owned(),
        });
        self
    }

    /// Advertises issue URLs in delivery `issueNumber`.
    #[must_use]
    pub fn with_issue_references(mut self) -> Self {
        self.extensions.issue_references = Some(TargetIssueReferencesDiscovery {
            kind: ISSUE_REFERENCES_KIND.to_owned(),
        });
        self
    }

    #[must_use]
    pub fn with_resource_delivery(mut self) -> Self {
        self.extensions.resource_delivery = Some(TargetIssueDeliveryDiscovery {
            kind: RESOURCE_DELIVERY_KIND.into(),
        });
        self
    }

    #[must_use]
    pub fn with_issue_delivery(mut self) -> Self {
        self.extensions.issue_delivery = Some(TargetIssueDeliveryDiscovery {
            kind: ISSUE_DELIVERY_KIND.into(),
        });
        self
    }

    #[must_use]
    pub fn with_comment_delivery(mut self) -> Self {
        self.extensions.comment_delivery = Some(TargetCommentDeliveryDiscovery {
            kind: COMMENT_DELIVERY_KIND.to_owned(),
        });
        self
    }

    #[must_use]
    pub fn with_resource_resolution(mut self) -> Self {
        self.extensions.resource_resolution = Some(TargetTaskResolutionDiscovery {
            kind: RESOURCE_RESOLUTION_KIND.into(),
            resolve: TARGET_RESOURCE_RESOLUTION_PATH.into(),
        });
        self
    }

    #[must_use]
    pub fn with_task_resolution(mut self) -> Self {
        self.extensions.task_resolution = Some(TargetTaskResolutionDiscovery {
            kind: TASK_RESOLUTION_KIND.to_owned(),
            resolve: TARGET_TASK_RESOLUTION_PATH.to_owned(),
        });
        self
    }

    #[must_use]
    pub fn direct(authentication: TargetAuthentication) -> Self {
        Self {
            kind: TARGET_DISCOVERY_KIND.to_owned(),
            authentication,
            run_path: TARGET_RUN_PATH.to_owned(),
            session_path: TARGET_SESSION_PATH.to_owned(),
            oecp_path: TARGET_OECP_PATH.to_owned(),
            audience: TARGET_CONTROLLER_AUDIENCE.to_owned(),
            private_bootstrap_path: matches!(
                authentication,
                TargetAuthentication::PrivateCapability
            )
            .then(|| TARGET_PRIVATE_BOOTSTRAP_PATH.to_owned()),
            oauth: None,
            login_session: None,
            extensions: TargetDiscoveryExtensions::default(),
        }
    }

    /// Advertises standing direction through the target's existing run connection.
    #[must_use]
    pub fn with_steering(mut self) -> Self {
        self.extensions.steering = Some(TargetSteeringDiscovery {
            kind: STEERING_KIND.to_owned(),
        });
        self
    }

    /// Adds checkpoint listing and entry-point resume support for direct and private targets.
    #[must_use]
    pub fn with_run_suspension(mut self) -> Self {
        self.extensions.request_wait = Some(TargetRequestWaitDiscovery {
            kind: REQUEST_WAIT_KIND.to_owned(),
        });
        self.extensions.run_suspension = Some(TargetRunSuspensionDiscovery {
            kind: RUN_SUSPENSION_KIND.to_owned(),
        });
        self.extensions.run_vectors = Some(TargetRunVectorsDiscovery {
            kind: RUN_VECTORS_KIND.to_owned(),
        });
        self
    }

    pub fn with_workspace_checkpoints(mut self) -> Self {
        if !matches!(self.authentication, TargetAuthentication::HostedOauth) {
            self.extensions.workspace_checkpoints = Some(TargetWorkspaceCheckpointsDiscovery {
                kind: WORKSPACE_CHECKPOINTS_KIND.to_owned(),
            });
        }
        self
    }

    /// Adds the recovery extension to direct and private-capability discovery.
    #[must_use]
    pub fn with_workspace_recovery(mut self) -> Self {
        if !matches!(self.authentication, TargetAuthentication::HostedOauth) {
            self.extensions.workspace_preservation = Some(TargetWorkspaceRecoveryDiscovery {
                kind: WORKSPACE_PRESERVATION_KIND.to_owned(),
            });
            self.extensions.workspace_recovery = Some(TargetWorkspaceRecoveryDiscovery {
                kind: WORKSPACE_RECOVERY_KIND.to_owned(),
            });
        }
        self
    }

    /// Advertises validated runtime replacements for workspace recovery.
    #[must_use]
    pub fn with_resume_runtime(mut self) -> Self {
        self.extensions.resume_runtime = Some(TargetResumeRuntimeDiscovery {
            kind: RESUME_RUNTIME_KIND.to_owned(),
        });
        self
    }

    /// Advertise only when saved-profile submission expands an authorized immutable snapshot.
    #[must_use]
    pub fn with_saved_profile_imports(mut self) -> Self {
        self.extensions.saved_profile_imports = Some(TargetSavedProfileImportsDiscovery {
            kind: SAVED_PROFILE_IMPORTS_KIND.to_owned(),
        });
        self
    }

    /// Adds the per-node runtime lanes extension to discovery in every authentication mode.
    #[must_use]
    pub fn with_node_runtime_lanes(mut self) -> Self {
        self.extensions.node_runtime_lanes = Some(TargetNodeRuntimeLanesDiscovery {
            kind: NODE_RUNTIME_LANES_KIND.to_owned(),
        });
        self
    }

    /// Advertises the same enabled lanes that the host accepts during run admission.
    #[must_use]
    pub fn with_runtime_harnesses(mut self, catalog: TargetRuntimeHarnessesDiscovery) -> Self {
        self.extensions.runtime_harnesses = Some(catalog);
        self
    }

    /// Advertises generic Git source metadata and private transport credential envelopes.
    #[must_use]
    pub fn with_git_transport(mut self) -> Self {
        self.extensions.git_transport = Some(TargetGitTransportDiscovery {
            kind: GIT_TRANSPORT_KIND.to_owned(),
        });
        self
    }

    /// Adds the canonical run-history capability to a target that mounted those routes.
    #[must_use]
    pub fn with_run_history(mut self, capability: TargetRunHistoryDiscovery) -> Self {
        self.extensions.run_history_timeline = Some(capability);
        self
    }
}

/// Validates the canonical lower-case UUIDv7 spelling required at the target HTTP boundary.
#[must_use]
pub fn is_canonical_uuid_v7(run_id: &RunId) -> bool {
    let bytes = run_id.as_str().as_bytes();
    bytes.len() == 36
        && bytes.get(14) == Some(&b'7')
        && bytes
            .get(19)
            .is_some_and(|byte| matches!(byte, b'8' | b'9' | b'a' | b'b'))
        && bytes.iter().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                *byte == b'-'
            } else {
                byte.is_ascii_digit() || matches!(byte, b'a'..=b'f')
            }
        })
}

#[cfg(test)]
#[path = "native_v2_target/tests.rs"]
mod tests;

pub const REQUEST_WAIT_KIND: &str = "openengine.request-wait/v1";
pub const STEERING_KIND: &str = "openengine.steering/v1";
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetSteeringDiscovery {
    pub kind: String,
}

pub const RUN_SUSPENSION_KIND: &str = "openengine.run-suspension/v1";
pub const RUN_VECTORS_KIND: &str = "openengine.run-vectors/v1";
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetRequestWaitDiscovery {
    pub kind: String,
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetRunSuspensionDiscovery {
    pub kind: String,
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetRunVectorsDiscovery {
    pub kind: String,
}

pub const REQUEST_IDS_KIND: &str = "openengine.request-ids/v1";
pub const REQUEST_ASK_KIND: &str = "openengine.request-ask/v1";
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetRequestAskDiscovery {
    pub kind: String,
}
/// Independent extension: the original hosted route objects remain frozen.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetHostedInboxDiscovery {
    pub kind: String,
    pub route_templates: TargetHostedInboxRoutes,
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetHostedInboxRoutes {
    pub list: String,
    pub show: String,
}
pub const HOSTED_INBOX_KIND: &str = "openengine.hosted-inbox/v1";
impl TargetDiscoveryDocument {
    #[must_use]
    pub fn with_request_ask(mut self) -> Self {
        self.extensions.request_ask = Some(TargetRequestAskDiscovery {
            kind: REQUEST_ASK_KIND.to_owned(),
        });
        self
    }

    /// Advertise enriched inbox rows and selection by request ID on an ask-capable host.
    #[must_use]
    pub fn with_request_ids(mut self) -> Self {
        self.extensions.request_ids = Some(TargetRequestAskDiscovery {
            kind: REQUEST_IDS_KIND.to_owned(),
        });
        self
    }
}
