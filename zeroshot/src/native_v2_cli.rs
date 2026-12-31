//! Command contract for the shipped CLI.
//!
//! Parsing and local file validation happen before a local controller or named target is
//! contacted. Named runs resolve an immutable source from the invoking Git worktree before the
//! sourceful submission is sent to the target.

use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;

use async_trait::async_trait;
use openengine_cluster_protocol::{
    GitRemoteUrl, GitTransportCredentials, CheckpointId, RunCheckpointsParams,
    RunCheckpointsResult, RunResumeFrom, ConnectionDeleteRequest, ConnectionDeleteResult,
    ConnectionKey, ConnectionListRequest, ConnectionListResult, ConnectionMutationResult,
    ConnectionScope, ConnectionSetRequest, Cursor, EnvironmentVariableName, ExecutionRef,
    IdempotencyKey, Stack, StackDelivery, StackId, StackRunRequest, StackSource,
    RunAttachEventNotification, RunAttachParams, RunConnectionRequirements, RunConnectionValues,
    RunForceParams, RunId, HostedRunListPageParams, RunLogEventNotification, RunLogsParams,
    RunProfile, RunProfileDefaultRequest, RunProfileDefaultResult, RunProfileDeleteResult,
    RunProfileListRequest, RunProfileListResult, RunProfileMutationResult, RunProfileName,
    RunProfileSelector, RunProfileSetRequest, RunStatusParams, RunTitle, RunWatchParams,
    ResolvedSource, SourceBranchId, SourceForgeBaseUrl, SourceForgeProviderId, SourceRepositoryId,
    SourceRevisionId, SubscriptionCloseReason,
};
use thiserror::Error;

/// Process entry point for the product-owned native memory callback.
#[doc(hidden)]
pub use crate::active_memory::hooks::run_hook_helper as run_active_memory_hook;
pub use crate::native_v2_contract::RunSubmissionIntent as TargetRunIntent;
use crate::native_v2_admission::NativeV2AdmissionError;
use crate::native_v2_supervisor::RunEnvironmentError;

#[path = "native_v2_templates.rs"]
mod templates;
pub use templates::{BuiltinGraphTemplate, TemplateDelivery};

#[path = "process.rs"]
mod process;
pub(crate) use process::native_v2_target;
#[doc(hidden)]
pub use process::run_process;

#[path = "native_v2_cli/oecp.rs"]
pub mod oecp;

#[path = "native_v2_cli/lifecycle.rs"]
mod lifecycle;
pub use lifecycle::{
    CliRunForceResult, CliRunListResult, CliRunStatus, CliRunStatusResult,
    CliRunWatchEventNotification,
};

#[path = "native_v2_cli/local.rs"]
pub mod local;

#[path = "native_v2_cli/execution.rs"]
pub(crate) mod execution;

#[path = "native_v2_cli/diagnostic.rs"]
mod diagnostic;
pub use diagnostic::{ERROR_FORMAT_ENV, JSON_ERROR_FORMAT, NativeV2CliDiagnostic};

mod definition;
pub use definition::DefinitionErrors;

#[path = "native_v2_cli/parser.rs"]
mod parser;
mod registration;
pub use registration::{OptionalCapability, RunnerPolicy};

pub mod files;
pub use files::{FileCommand, FileCommandTransfer};
mod environments;
mod management;
mod runners;
pub use environments::EnvironmentCommand;
pub use management::{ManagementOptions, ManagementRequest, ManagementResponse};
pub use runners::RunnerCommand;
mod delegations;
mod profiles;
pub use delegations::{DelegationAction, DelegationCommand, DelegationResult};
pub(crate) use profiles::LocalRunProfileStore;
#[cfg(unix)]
pub(crate) use profiles::secure_existing_profile_store;
#[cfg(feature = "ui")]
pub(crate) use profiles::{profile_revision, ProfileSaveConflict};

mod profile_contract;
pub use profile_contract::*;

pub(crate) mod snapshot;
mod support;
use support::{absolute_user_path, nonempty_environment};
pub(crate) use support::default_local_state_root;
pub use support::VERSION;

#[path = "native_v2_cli/update.rs"]
mod update;

pub use execution::{
    RunFailure, execute_native_v2_cli, try_execute_native_v2_preflight,
    try_execute_native_v2_static, try_execute_native_v2_static_with_terminal,
};
pub use parser::{Cli, WorldRenderArgs, parse_native_v2_args};

mod acp;
pub use acp::{AcpServeError, serve_local_acp};

#[cfg(test)]
#[path = "native_v2_cli/tests.rs"]
mod tests;

/// Whether an implicit image login can satisfy this lane without overriding
/// an authored harness configuration or a declared credential.
#[must_use]
pub fn image_login_compatible(
    binding: &openengine_cluster_protocol::NodeRuntimeBinding,
    default: &openengine_cluster_protocol::RuntimeLane,
) -> bool {
    let openengine_cluster_protocol::NodeRuntimeBinding::Agent {
        lane,
        connections,
        harness_config,
        ..
    } = binding
    else {
        return false;
    };
    let effective = lane.as_ref().unwrap_or(default);
    effective.harness_name() == "codex"
        && effective.provider_name() == "openai"
        && harness_config.is_none()
        && !connections
            .environment_names()
            .any(|field| crate::native_v2_codex::auth_conflict(field.as_str()))
}

#[derive(Clone, Debug, Eq, PartialEq, clap::Subcommand)]
pub enum TargetQueueCommand {
    /// List pending submissions and restart the local dispatcher if needed.
    List,
    /// Cancel one pending submission by its run ID.
    Cancel {
        run_id: String,
        /// Clear a stopping entry only after verifying the attempt cannot start or still be running.
        #[arg(long)]
        confirmed_stopped: bool,
    },
    #[command(hide = true)]
    Dispatch,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TargetAdd {
    pub allow_offline: bool,
    pub name: String,
    pub url: String,
    pub direct: bool,
}

/// Public inventory of local target registrations; never contains authentication material.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NamedTarget {
    pub name: String,
    pub origin: String,
    pub kind: NamedTargetKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NamedTargetKind {
    Hosted,
    Direct,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetRemoveResult {
    pub name: String,
    pub removed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TargetServe {
    pub listen: SocketAddr,
    pub public_origin: String,
    pub storage: PathBuf,
    pub operator_diagnostics_json: bool,
    pub bootstrap_key_file: Option<PathBuf>,
    pub reverse: Option<ReverseTargetConfig>,
}

/// A one-use credential. Never include the argument value in command diagnostics.
#[derive(Clone, Eq, PartialEq)]
pub struct EnrollmentCode(std::ffi::OsString);

impl From<std::ffi::OsString> for EnrollmentCode {
    fn from(value: std::ffi::OsString) -> Self {
        Self(value)
    }
}

impl fmt::Debug for EnrollmentCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReverseTargetConfig {
    pub registration: Option<uuid::Uuid>,
    pub enrollment_code: Option<EnrollmentCode>,
    pub policy: RunnerPolicy,
    pub origin: String,
    pub enrollment_file: Option<PathBuf>,
    pub contained: bool,
    pub rotate: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConnectionRoute {
    pub target: Option<String>,
    pub scope: Option<ConnectionScope>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConnectionInput {
    Prompt(Vec<EnvironmentVariableName>),
    JsonStdin,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConnectionSetCommand {
    pub route: ConnectionRoute,
    pub key: ConnectionKey,
    pub input: ConnectionInput,
}

/// Starting commit for an explicitly isolated local run.
#[derive(Clone, Copy, Debug, Eq, PartialEq, clap::ValueEnum, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LocalWorktreeBase {
    Local,
    Remote,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunCommand {
    pub requests: Option<openengine_cluster_protocol::RunRequests>,
    pub controller: local::LocalControllerMode,
    pub target: Option<String>,
    pub cwd: Option<PathBuf>,
    pub worktree: Option<LocalWorktreeBase>,
    pub source_connection: Option<ConnectionKey>,
    pub source_forge: Option<RunSourceForge>,
    pub title: RunTitle,
    pub selection: RunSelection,
    pub environment: Option<RunEnvironmentInput>,
    pub input: RunInput,
    pub repository: Option<RunRepository>,
    pub branch: Option<SourceBranchId>,
    pub revision: Option<SourceRevisionId>,
    pub detach: bool,
    pub validate_only: bool,
    pub submission_key: Option<IdempotencyKey>,
    /// Send the caller's `GH_TOKEN` with a named-target submission.
    pub forward_github_token: bool,
    pub workspace: Option<openengine_cluster_protocol::RunWorkspace>,
}

/// Explicit instance selection for a credential-free Git remote.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunSourceForge {
    pub provider: SourceForgeProviderId,
    pub base_url: SourceForgeBaseUrl,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RunInput {
    File(PathBuf),
    TaskFrom {
        url: String,
        input: Option<PathBuf>,
        connection: Option<ConnectionKey>,
    },
}

impl From<PathBuf> for RunInput {
    fn from(path: PathBuf) -> Self {
        Self::File(path)
    }
}
impl From<&str> for RunInput {
    fn from(path: &str) -> Self {
        Self::File(path.into())
    }
}
impl From<String> for RunInput {
    fn from(path: String) -> Self {
        Self::File(path.into())
    }
}

/// An explicit CLI source locator, before assigning a bounded repository identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RunRepository {
    GitHub(SourceRepositoryId),
    Git(GitRemoteUrl),
}

impl RunRepository {
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::GitHub(repository) => repository.as_str(),
            Self::Git(remote) => remote.as_str(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RunEnvironmentInput {
    Saved(SavedEnvironment),
    File(PathBuf),
    Empty,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct SavedEnvironment {
    scope: openengine_cluster_protocol::RunProfileScope,
    id: String,
}

impl SavedEnvironment {
    pub fn scope(&self) -> openengine_cluster_protocol::RunProfileScope {
        self.scope
    }

    pub fn id(&self) -> &str {
        &self.id
    }
}

impl std::str::FromStr for SavedEnvironment {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        use openengine_cluster_protocol::RunProfileScope;
        const FORMAT: &str = "expected user:UUID or org:UUID";
        let (scope, id) = value.split_once(':').ok_or(FORMAT)?;
        let scope = match scope {
            "org" => RunProfileScope::Org,
            "user" => RunProfileScope::User,
            _ => return Err(FORMAT),
        };
        let id = uuid::Uuid::parse_str(id).map_err(|_| FORMAT)?.to_string();
        Ok(Self { scope, id })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RunRuntime {
    Exact(PathBuf),
    Uniform(PathBuf),
    /// Typed definition retained by offline preflight, including stream-backed inputs.
    Parsed(Box<openengine_cluster_protocol::RunResumeRuntime>),
}

/// CLI-materialized input before a named target resolves its exact source revision.
///
/// This is not a wire value. Named targets convert it to the shared sourceful
/// [`openengine_cluster_protocol::TargetRunRequest`]; local runs snapshot the current workspace.
#[derive(Clone, PartialEq)]
pub struct PreparedRunRequest {
    pub environment_ref: Option<SavedEnvironment>,
    pub requests: Option<openengine_cluster_protocol::RunRequests>,
    pub run_id: RunId,
    pub intent: TargetRunIntent,
    pub connections: RunConnectionValues,
    pub github_token: Option<String>,
    pub git_credentials: Option<GitTransportCredentials>,
    pub cwd: Option<PathBuf>,
    pub worktree: Option<LocalWorktreeBase>,
    pub source_connection: Option<ConnectionKey>,
    pub source: Option<NamedRunSource>,
    pub context_sources: Vec<ResolvedSource>,
    /// Remote selector retained so the hosted target can resolve the profile atomically.
    pub profile: Option<RunProfileSelector>,
}

impl fmt::Debug for PreparedRunRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PreparedRunRequest")
            .field("run_id", &self.run_id)
            .field("intent", &self.intent)
            .field("connections", &self.connections.keys().collect::<Vec<_>>())
            .field("connection_values", &"[REDACTED]")
            .field(
                "github_token",
                &self.github_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("git_credentials", &self.git_credentials)
            .field("cwd", &self.cwd)
            .field("worktree", &self.worktree)
            .field("source_connection", &self.source_connection)
            .field("source", &self.source)
            .field("profile", &self.profile)
            .finish()
    }
}

/// CLI-materialized hosted stack with an explicit unresolved source selector.
#[derive(Clone, PartialEq)]
pub struct PreparedStackRequest {
    pub submission_key: IdempotencyKey,
    pub title: RunTitle,
    pub expires_at: String,
    pub delivery: StackDelivery,
    pub source: StackSource,
    pub profile: RunProfileSelector,
    pub runs: Vec<StackRunRequest>,
    pub environment: Option<openengine_cluster_protocol::RuntimeEnvironment>,
    pub connections: RunConnectionValues,
    pub github_token: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StackSubmitCommand {
    pub target: String,
    pub file: PathBuf,
    pub detach: bool,
    pub submission_key: IdempotencyKey,
    /// Send the caller's `GH_TOKEN` with the stack submission.
    pub forward_github_token: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StackSelector {
    pub target: String,
    pub stack_id: StackId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NamedRunSource {
    pub resolved: ResolvedSource,
    pub dirty: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RunGraph {
    File(PathBuf),
    /// Typed file definition retained by offline preflight.
    Parsed(Box<openengine_cluster_protocol::GraphSpec>),
    Template {
        template: BuiltinGraphTemplate,
        delivery: TemplateDelivery,
        ignore_pr_feedback: bool,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunSelector {
    pub part_id: Option<openengine_cluster_protocol::RunId>,
    pub controller: local::LocalControllerMode,
    pub target: Option<String>,
    pub run_id: openengine_cluster_protocol::RunId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SteerText {
    Text(String),
    File(PathBuf),
    Stdin,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunResumeCommand {
    /// An SDK-observed head guards native/v1 recovery, but is not an explicit v2 pin.
    pub api_observed_part: Option<openengine_cluster_protocol::RunId>,
    /// The SDK must retain an explicit v2 key before starting its native subprocess.
    pub api_require_operation_key: bool,
    pub operation_key: Option<openengine_cluster_protocol::RecoveryOperationKey>,
    pub runtime: Option<RunRuntime>,
    pub run: RunSelector,
    pub from: Option<RunResumeFrom>,
    /// Preserve API omission semantics for SDK callers instead of the CLI checkpoint default.
    /// Allow a local resume to replace the user-owned checkout with a checkpoint snapshot.
    pub discard_workspace_changes: bool,
    /// Send the caller's `GH_TOKEN` with a named-target resume.
    pub forward_github_token: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunExportWorkspaceCommand {
    pub target: String,
    pub params: openengine_cluster_protocol::RunExportWorkspaceParams,
    pub output: PathBuf,
}

/// Dropping the stream cancels the HTTP transfer; only EOF proves successful completion.
pub type WorkspaceExportStream =
    std::pin::Pin<Box<dyn futures_util::Stream<Item = Result<Vec<u8>, NativeV2CliError>> + Send>>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunVectorsCommand {
    pub run: RunSelector,
    pub after: Option<openengine_cluster_protocol::VectorId>,
    pub limit: Option<u32>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunCheckpointsCommand {
    pub run: RunSelector,
    pub after: Option<CheckpointId>,
    pub limit: Option<u32>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunWatchCommand {
    pub follow: bool,
    pub run: RunSelector,
    pub after: Option<Cursor>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunLogsCommand {
    pub no_follow: bool,
    pub tail: Option<u32>,
    pub run: RunSelector,
    pub after: Option<Cursor>,
    pub execution: Option<ExecutionRef>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunHistoryCommand {
    pub run: RunSelector,
    pub after: Option<Cursor>,
    pub definition: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, clap::Subcommand)]
pub enum EffectCommand {
    /// Atomically import existing reservations from a versioned JSON manifest before handing off execution.
    ImportHolds { namespace: String, file: PathBuf },
    /// Look up a script effect and its input fingerprint in this host's journal.
    Status { namespace: String, key: String },
    /// Record a provider-verified receipt for an existing reservation. Never schedules the script.
    Confirm {
        namespace: String,
        key: String,
        #[arg(long)]
        fingerprint: String,
        /// File containing exactly the step's JSON output.
        #[arg(long)]
        receipt: PathBuf,
        /// Provider evidence for this reconciliation, excluding credentials.
        #[arg(long)]
        evidence: String,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, clap::Subcommand)]
pub enum SchemaCommand {
    /// Print JSON Schema for the graph accepted by --graph.
    ///
    /// Structural schema validation does not replace admission checks.
    Graph,
    /// Print JSON Schema for the exact runtime accepted by --runtime-config.
    ///
    /// This is separate from the --uniform-runtime-config format. Structural schema validation
    /// does not replace admission checks.
    Runtime,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NativeV2CliCommand {
    File(FileCommand),
    Memory(MemoryCommand),
    Help(String),
    Version,
    Acp {
        profile: RunProfileName,
    },
    Update,
    TargetAdd(TargetAdd),
    TargetQueue(TargetQueueCommand),
    TargetList {
        json: bool,
    },
    TargetRemove {
        name: String,
        json: bool,
    },
    TargetLogin {
        name: String,
    },
    TargetServe(TargetServe),
    TargetSizes {
        name: String,
        json: bool,
    },
    Runner(RunnerCommand),
    Environment(EnvironmentCommand),
    Delegation(DelegationCommand),
    WorldRender(WorldRenderArgs),
    World {
        /// None with `all == true` means explicit broad discovery; None with `all == false`
        /// means hosted/feed-only mode (e.g. `zeroshot world --target platform`).
        path: Option<PathBuf>,
        all: bool,
        include_agents: bool,
        no_open: bool,
        port: Option<u16>,
        factory_feeds: Vec<String>,
        agent_feeds: Vec<String>,
        target: Option<String>,
    },
    Ui {
        listen: SocketAddr,
        target: Option<String>,
    },
    ConnectionList(ConnectionRoute),
    ConnectionSet(ConnectionSetCommand),
    ConnectionDelete {
        route: ConnectionRoute,
        key: ConnectionKey,
    },
    ProfileList(ProfileRoute),
    ProfileSet(ProfileSetCommand),
    ProfileShow {
        route: ProfileRoute,
        name: RunProfileName,
    },
    ProfileRemove {
        route: ProfileRoute,
        name: RunProfileName,
    },
    ProfileDefault {
        route: ProfileRoute,
        name: Option<RunProfileName>,
    },
    TemplateList,
    Schema(SchemaCommand),
    Effect(EffectCommand),
    TemplateShow {
        template: BuiltinGraphTemplate,
        delivery: TemplateDelivery,
        json: bool,
    },
    StackValidate {
        file: PathBuf,
    },
    StackSubmit(StackSubmitCommand),
    StackStatus(StackSelector),
    StackWatch(StackSelector),
    StackForceStop(StackSelector),
    Run(Box<RunCommand>),
    List {
        target: Option<String>,
        params: HostedRunListPageParams,
    },
    Status(RunSelector),
    History(RunHistoryCommand),
    Watch(RunWatchCommand),
    Logs(RunLogsCommand),
    Attach {
        run: RunSelector,
        execution: ExecutionRef,
    },
    Suspend(RunSelector),
    Steer {
        run: RunSelector,
        text: SteerText,
        node: Option<openengine_cluster_protocol::NodeName>,
        networks: Vec<openengine_cluster_protocol::NodeName>,
        mode: openengine_cluster_protocol::SteeringMode,
    },
    Answer {
        request_id: Option<openengine_cluster_protocol::VectorId>,
        run: RunSelector,
        input: PathBuf,
        forward_github_token: bool,
    },
    InboxList {
        target: Option<String>,
        params: openengine_cluster_protocol::InboxListParams,
    },
    InboxShow(RunSelector, Option<openengine_cluster_protocol::VectorId>),
    Vectors(RunVectorsCommand),
    Vector {
        run: RunSelector,
        id: openengine_cluster_protocol::VectorId,
    },
    ForceStop(RunSelector),
    Resume(RunResumeCommand),
    ResumeDue {
        target: Option<String>,
        controller: local::LocalControllerMode,
        forward_github_token: bool,
    },
    Checkpoints(RunCheckpointsCommand),
    ExportWorkspace(RunExportWorkspaceCommand),
    DiscardWorkspace(RunSelector),
}

impl NativeV2CliCommand {
    /// Launch policy for this invocation only; recovery metadata never changes it.
    pub fn local_controller_mode(&self) -> local::LocalControllerMode {
        match self {
            Self::Run(run) => run.controller,
            Self::Resume(command) => command.run.controller,
            Self::ResumeDue { controller, .. } => *controller,
            Self::Answer { run, .. } => run.controller,
            _ => local::LocalControllerMode::Detached,
        }
    }

    fn is_management_operation(&self) -> bool {
        self.is_connection_operation()
            || self.is_profile_operation()
            || self.is_target_operation()
            || matches!(
                self,
                Self::Delegation(_) | Self::Runner(_) | Self::Environment(_) | Self::Memory(_)
            )
    }

    fn product_info(&self) -> Option<&str> {
        match self {
            Self::Help(help) => Some(help),
            Self::Version => Some(VERSION),
            _ => None,
        }
    }

    fn is_stack_operation(&self) -> bool {
        matches!(
            self,
            Self::StackSubmit(_)
                | Self::StackStatus(_)
                | Self::StackWatch(_)
                | Self::StackForceStop(_)
        )
    }

    fn is_connection_operation(&self) -> bool {
        matches!(
            self,
            Self::ConnectionList(_) | Self::ConnectionSet(_) | Self::ConnectionDelete { .. }
        )
    }

    fn is_profile_operation(&self) -> bool {
        matches!(
            self,
            Self::ProfileList(_)
                | Self::ProfileSet(_)
                | Self::ProfileShow { .. }
                | Self::ProfileRemove { .. }
                | Self::ProfileDefault { .. }
        )
    }

    fn is_target_operation(&self) -> bool {
        matches!(
            self,
            Self::TargetAdd(_)
                | Self::TargetLogin { .. }
                | Self::TargetSizes { .. }
                | Self::TargetList { .. }
                | Self::TargetRemove { .. }
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CliOutcome {
    Completed,
    Finished,
    Failed,
    Detached,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CliSubscriptionItem<E> {
    Event(E),
    Closed { reason: SubscriptionCloseReason },
}

#[derive(Debug, Error)]
pub enum NativeV2CliError {
    #[error("{0}")]
    Usage(String),
    #[error("target serve is owned by the zeroshot process entrypoint")]
    ProcessCommand,
    #[error("update failed: {0}")]
    Update(String),
    #[error("could not read {kind} file {path}: {source}")]
    Read {
        kind: &'static str,
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{kind} file {path} is not valid JSON: {source}")]
    Json {
        kind: &'static str,
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("{0}")]
    Definition(#[from] DefinitionErrors),
    #[error("initial input does not match GraphSpec.initialInput: {0}")]
    InitialInput(String),
    #[error("run validation failed: {0}")]
    InvalidRun(#[source] NativeV2AdmissionError),
    #[error("declared environment variable {0} is unavailable or is not valid UTF-8")]
    Environment(EnvironmentVariableName),
    #[error(transparent)]
    RunEnvironment(#[from] RunEnvironmentError),
    #[error("submission identity randomness is unavailable")]
    Randomness,
    #[error("GH_TOKEN is not a valid bounded GitHub credential")]
    GitHubToken,
    #[error("run {} queued locally", .run_id.as_str())]
    QueuedLocally { run_id: RunId },
    #[error("target operation failed: {0}")]
    Target(String),
    #[error("local controller operation failed: {0}")]
    Local(String),
    #[error(transparent)]
    Ledger(#[from] crate::v2_run_ledger::RunLedgerError),
    #[error(transparent)]
    History(#[from] crate::native_v2_observability::history::HistoryError),
    #[error("{0}")]
    LocalRequestTimeout(String),
    #[error("Zeroshot OECP request failed: {0}")]
    Protocol(String),
    #[error(
        "run history was rewound; discard the observed history and reload the run without --after"
    )]
    HistoryReset,
    #[error("remote operation failed with {code}: {message}")]
    Remote {
        code: String,
        message: String,
        details: Option<serde_json::Value>,
    },
    #[error("run {run_id} was not found")]
    RunNotFound { run_id: String },
    #[error("submission key already identifies a different admitted run ({existing_run_id})")]
    SubmissionConflict { existing_run_id: String },
    #[error("Zeroshot observation transport disconnected")]
    Disconnected,
    #[error(
        "could not reconnect to target {target:?} for 10 minutes: {source}. \
         The run continues there; pick it up with `zeroshot watch {run_id} --target {target}`"
    )]
    FollowConnectionLost {
        target: String,
        run_id: String,
        source: Box<NativeV2CliError>,
    },
    #[error(
        "cannot communicate with target {name:?} at {origin}: {message}. \
         Check the target address and that the server is running; \
         for Docker targets, check Docker and the target container"
    )]
    TargetTransport {
        name: String,
        origin: String,
        message: String,
    },
    #[error(
        "submission outcome unknown on target {name:?} at {origin}: {message}. \
         The target may have admitted the run; check `zeroshot list --target {name}`, \
         or rerun the same command with `--submission-key {submission_key}` \
         to get that run instead of starting another"
    )]
    SubmissionOutcomeUnknown {
        name: String,
        origin: String,
        submission_key: String,
        message: String,
    },
    #[error("{0}")]
    RunFailed(Box<RunFailure>),
    #[error("stack finished unsuccessfully")]
    StackFailed,
    #[error("could not write CLI output: {0}")]
    Output(#[from] std::io::Error),
    #[error("could not encode CLI output: {0}")]
    OutputJson(#[from] serde_json::Error),
}

impl NativeV2CliError {
    /// The executor declined admission because its single slot is occupied.
    #[must_use]
    pub fn is_target_busy(&self) -> bool {
        matches!(self, Self::Remote { code, details: Some(details), .. }
            if code == "target.busy" && details["httpStatus"] == 409)
    }

    /// The target explicitly declined this submission before admission. Generic
    /// HTTP errors may come from a relay after the target accepted the request.
    #[must_use]
    pub fn is_run_rejected(&self) -> bool {
        matches!(self, Self::Remote { code, details: Some(details), .. }
            if code == openengine_cluster_protocol::TARGET_RUN_REJECTED_CODE && details["httpStatus"] == 400)
    }

    /// True for explicit run-status absence. A missing HTTP route or a failed
    /// transport is not evidence that an earlier submission was rejected.
    #[must_use]
    pub fn is_run_not_found(&self) -> bool {
        matches!(self, Self::RunNotFound { .. })
            || matches!(self, Self::Remote { code, details, .. }
                if code == openengine_cluster_protocol::NOT_FOUND &&
                    details.as_ref().and_then(|value| value.get("httpStatus")).is_none())
    }
}

#[async_trait]
pub trait CliSubscription<E>: Send {
    fn log_replay(&self) -> Option<openengine_cluster_protocol::RunLogsResult> {
        None
    }
    async fn next(&mut self) -> Result<Option<CliSubscriptionItem<E>>, NativeV2CliError>;
}

#[async_trait]
pub trait DetachSignal: Send {
    async fn wait(&mut self);
}

pub struct CtrlCDetachSignal;

#[async_trait]
impl DetachSignal for CtrlCDetachSignal {
    async fn wait(&mut self) {
        let _ = tokio::signal::ctrl_c().await;
    }
}

pub struct NeverDetach;

#[async_trait]
impl DetachSignal for NeverDetach {
    async fn wait(&mut self) {
        std::future::pending::<()>().await;
    }
}

#[async_trait]
pub trait NativeV2CliBackend: Send + Sync {
    async fn memory_export(
        &self,
        _target: Option<&str>,
        _request: openengine_cluster_protocol::MemoryExportRequest,
    ) -> Result<openengine_cluster_protocol::MemoryExportResponse, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise openengine.memory-export/v1".into(),
        ))
    }

    type Watch: CliSubscription<CliRunWatchEventNotification>;
    type Logs: CliSubscription<RunLogEventNotification>;
    type Attach: CliSubscription<RunAttachEventNotification>;

    async fn target_add(&self, request: TargetAdd) -> Result<(), NativeV2CliError>;
    async fn target_login(&self, name: &str) -> Result<(), NativeV2CliError>;

    async fn target_list(&self) -> Result<Vec<NamedTarget>, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target inventory is unavailable".to_owned(),
        ))
    }

    async fn target_remove(&self, _name: &str) -> Result<TargetRemoveResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target removal is unavailable".to_owned(),
        ))
    }

    async fn target_sizes(
        &self,
        _name: &str,
    ) -> Result<openengine_cluster_protocol::TargetRunSizesDiscovery, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise run sizes".to_owned(),
        ))
    }

    /// Stable standalone authority for keyed profile preparation. Unsupported backends stay uncached.
    async fn profile_retry_namespace(
        &self,
        _target: &str,
    ) -> Result<Option<String>, NativeV2CliError> {
        Ok(None)
    }

    /// A secret-free namespace separating retry snapshots by execution authority.
    /// Backends without a stable identity leave snapshots uncached.
    async fn review_cache_namespace(
        &self,
        target: Option<&str>,
        _github_token: Option<&str>,
    ) -> Result<Option<String>, NativeV2CliError> {
        Ok(target.is_none().then(|| "local".to_owned()))
    }

    async fn resolve_resource(
        &self,
        _target: Option<&str>,
        _request: openengine_cluster_protocol::ResourceRequest,
        _runtime: &openengine_cluster_protocol::RuntimePlan,
    ) -> Result<Option<openengine_cluster_protocol::PreparedResource>, NativeV2CliError> {
        Ok(None)
    }

    async fn resolve_review(
        &self,
        _target: Option<&str>,
        _request: crate::native_v2_review::ReviewResolutionRequest,
        _access: crate::native_v2_review::ReviewResolutionAccess<'_>,
    ) -> Result<crate::native_v2_review::PreparedReview, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise task resolution".to_owned(),
        ))
    }

    async fn default_resource_scope(
        &self,
        _target: Option<&str>,
    ) -> Result<ConnectionScope, NativeV2CliError> {
        Ok(ConnectionScope::User)
    }

    async fn management(
        &self,
        _target: &str,
        _request: ManagementRequest,
    ) -> Result<ManagementResponse, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not support this management operation".to_owned(),
        ))
    }

    async fn delegation(
        &self,
        _command: DelegationCommand,
    ) -> Result<DelegationResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise delegation management".to_owned(),
        ))
    }

    async fn connection_list(
        &self,
        _target: Option<&str>,
        _request: ConnectionListRequest,
    ) -> Result<ConnectionListResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise connection management".to_owned(),
        ))
    }

    async fn connection_set(
        &self,
        _target: Option<&str>,
        _request: ConnectionSetRequest,
    ) -> Result<ConnectionMutationResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise connection management".to_owned(),
        ))
    }

    async fn connection_delete(
        &self,
        _target: Option<&str>,
        _request: ConnectionDeleteRequest,
    ) -> Result<ConnectionDeleteResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise connection management".to_owned(),
        ))
    }

    async fn profile_list(
        &self,
        _target: Option<&str>,
        _request: RunProfileListRequest,
    ) -> Result<RunProfileListResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise profile management".to_owned(),
        ))
    }

    /// CLI presentation may carry local diagnostics without extending target protocol responses.
    async fn profile_list_with_problems(
        &self,
        target: Option<&str>,
        request: RunProfileListRequest,
    ) -> Result<CliProfileListResult, NativeV2CliError> {
        self.profile_list(target, request).await.map(Into::into)
    }

    async fn defers_provider_access(&self, _target: &str) -> Result<bool, NativeV2CliError> {
        Ok(false)
    }

    async fn validate_runtime_capabilities(
        &self,
        _target: &str,
        runtime: &openengine_cluster_protocol::RuntimePlan,
    ) -> Result<(), NativeV2CliError> {
        Err(unsupported_runtime(runtime))
    }

    async fn validate_profile_imports(&self, _target: &str) -> Result<(), NativeV2CliError> {
        Err(NativeV2CliError::Usage("profile imports require a local run or a target advertising openengine.saved-profile-imports/v1".into()))
    }

    async fn profile_show(
        &self,
        _target: Option<&str>,
        _selector: RunProfileSelector,
    ) -> Result<RunProfile, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise profile management".to_owned(),
        ))
    }

    async fn profile_set(
        &self,
        _target: Option<&str>,
        _request: RunProfileSetRequest,
    ) -> Result<RunProfileMutationResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise profile management".to_owned(),
        ))
    }

    async fn profile_delete(
        &self,
        _target: Option<&str>,
        _selector: RunProfileSelector,
    ) -> Result<RunProfileDeleteResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise profile management".to_owned(),
        ))
    }

    async fn profile_default(
        &self,
        _target: Option<&str>,
        _request: RunProfileDefaultRequest,
    ) -> Result<RunProfileDefaultResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise profile management".to_owned(),
        ))
    }

    async fn stack_submit(
        &self,
        _target: &str,
        _request: PreparedStackRequest,
    ) -> Result<Stack, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise stacks".to_owned(),
        ))
    }

    async fn stack_status(
        &self,
        _target: &str,
        _stack_id: StackId,
    ) -> Result<Stack, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise stacks".to_owned(),
        ))
    }

    async fn stack_force(
        &self,
        _target: &str,
        _stack_id: StackId,
    ) -> Result<Stack, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise stacks".to_owned(),
        ))
    }

    async fn run_submit(
        &self,
        target: Option<&str>,
        request: PreparedRunRequest,
    ) -> Result<openengine_cluster_protocol::RunSubmitResult, NativeV2CliError>;
    async fn run_list(
        &self,
        target: Option<&str>,
        params: HostedRunListPageParams,
    ) -> Result<CliRunListResult, NativeV2CliError>;
    async fn run_status(
        &self,
        target: Option<&str>,
        params: RunStatusParams,
    ) -> Result<CliRunStatusResult, NativeV2CliError>;

    /// Local retained history only; named targets must never fall back to local storage.
    async fn run_history(
        &self,
        _command: RunHistoryCommand,
    ) -> Result<serde_json::Value, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "this command cannot read private history from named targets; use a local run"
                .to_owned(),
        ))
    }
    async fn resume_workspace_choice(
        &self,
        _target: Option<&str>,
        discard: bool,
        _continuation: bool,
    ) -> Result<Option<bool>, NativeV2CliError> {
        Ok(Some(discard))
    }

    async fn hosted_recovery_version(
        &self,
        _target: Option<&str>,
    ) -> Result<Option<openengine_cluster_protocol::HostedRecoveryVersion>, NativeV2CliError> {
        Ok(None)
    }
    async fn hosted_resume_v2(
        &self,
        _target: Option<&str>,
        _params: openengine_cluster_protocol::HostedRunResumeParams,
    ) -> Result<openengine_cluster_protocol::HostedRunResumeResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise hosted recovery v2".into(),
        ))
    }
    async fn hosted_checkpoints_v2(
        &self,
        _target: Option<&str>,
        _params: openengine_cluster_protocol::RunCheckpointsParams,
    ) -> Result<openengine_cluster_protocol::HostedRunCheckpointsResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise hosted recovery v2".into(),
        ))
    }
    /// Explicit resume may confirm local controller loss before reading interrupted storage.
    async fn run_resume_status(
        &self,
        target: Option<&str>,
        params: RunStatusParams,
    ) -> Result<CliRunStatusResult, NativeV2CliError> {
        self.run_status(target, params).await
    }
    async fn run_watch(
        &self,
        target: Option<&str>,
        params: RunWatchParams,
    ) -> Result<Self::Watch, NativeV2CliError>;
    async fn run_logs(
        &self,
        target: Option<&str>,
        params: RunLogsParams,
    ) -> Result<Self::Logs, NativeV2CliError>;
    async fn run_attach(
        &self,
        target: Option<&str>,
        params: RunAttachParams,
    ) -> Result<Self::Attach, NativeV2CliError>;
    async fn run_force(
        &self,
        target: Option<&str>,
        params: RunForceParams,
    ) -> Result<CliRunForceResult, NativeV2CliError>;
    /// Reject unsupported recovery selections before reading caller credentials.
    async fn validate_resume_selection(
        &self,
        _command: &RunResumeCommand,
    ) -> Result<(), NativeV2CliError> {
        Ok(())
    }
    async fn validate_resume_runtime(
        &self,
        _run: &RunSelector,
        _runtime: &openengine_cluster_protocol::RunResumeRuntime,
        _github_token: bool,
    ) -> Result<(), NativeV2CliError> {
        Ok(())
    }
    async fn authorize_resume_connection_requirements(
        &self,
        target: Option<&str>,
        _run_id: &RunId,
        requirements: RunConnectionRequirements,
    ) -> Result<RunConnectionRequirements, NativeV2CliError> {
        if target.is_some() {
            return Err(NativeV2CliError::Target(
                "local authorization for workspace recovery is unavailable".to_owned(),
            ));
        }
        Ok(requirements)
    }
    async fn replacement_resume_requirements(
        &self,
        _run: &RunSelector,
        runtime: &openengine_cluster_protocol::RunResumeRuntime,
        _github_token: bool,
    ) -> Result<RunConnectionRequirements, NativeV2CliError> {
        Ok(crate::native_v2_runtime_config::requirements(runtime))
    }
    async fn run_export_workspace(
        &self,
        _target: &str,
        _params: openengine_cluster_protocol::RunExportWorkspaceParams,
    ) -> Result<WorkspaceExportStream, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise workspace export".to_owned(),
        ))
    }
    async fn run_steer(
        &self,
        _target: Option<&str>,
        _params: openengine_cluster_protocol::RunSteerParams,
    ) -> Result<openengine_cluster_protocol::RunSteerResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not advertise steering".into(),
        ))
    }

    async fn run_suspend(
        &self,
        _target: Option<&str>,
        _params: openengine_cluster_protocol::RunSuspendParams,
    ) -> Result<CliRunStatusResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not support suspend".to_owned(),
        ))
    }

    async fn validate_request_ask(&self, _target: Option<&str>) -> Result<(), NativeV2CliError> {
        Ok(())
    }
    async fn selected_request_schema(
        &self,
        run: &RunSelector,
        request_id: Option<&openengine_cluster_protocol::VectorId>,
    ) -> Result<openengine_cluster_protocol::PayloadType, NativeV2CliError> {
        let request = self
            .inbox_show(
                run.target.as_deref(),
                openengine_cluster_protocol::InboxShowParams {
                    request_id: request_id.cloned(),
                    run_id: run.run_id.clone(),
                    part_id: run.part_id.clone(),
                },
            )
            .await?;
        Ok(request.request.output)
    }
    /// Reclaim staged selections when CLI answer preflight refuses before resume dispatch.
    async fn release_rejected_answer_uploads(
        &self,
        _run: &RunSelector,
        _request_id: Option<&openengine_cluster_protocol::VectorId>,
        _output: &serde_json::Value,
    ) -> Result<(), NativeV2CliError> {
        Ok(())
    }
    async fn inbox_list(
        &self,
        _target: Option<&str>,
        _params: openengine_cluster_protocol::InboxListParams,
    ) -> Result<openengine_cluster_protocol::InboxListResult, NativeV2CliError> {
        Err(NativeV2CliError::Usage("inbox is unavailable".to_owned()))
    }
    async fn inbox_show(
        &self,
        _target: Option<&str>,
        _params: openengine_cluster_protocol::InboxShowParams,
    ) -> Result<openengine_cluster_protocol::InboxShowResult, NativeV2CliError> {
        Err(NativeV2CliError::Usage("inbox is unavailable".to_owned()))
    }

    async fn run_vectors(
        &self,
        _target: Option<&str>,
        _params: openengine_cluster_protocol::RunVectorsParams,
    ) -> Result<openengine_cluster_protocol::RunVectorsResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not support vectors".to_owned(),
        ))
    }

    async fn run_vector(
        &self,
        _target: Option<&str>,
        _params: openengine_cluster_protocol::RunVectorParams,
    ) -> Result<openengine_cluster_protocol::RunVectorResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not support vector".to_owned(),
        ))
    }

    async fn run_checkpoints(
        &self,
        _target: Option<&str>,
        _params: RunCheckpointsParams,
    ) -> Result<RunCheckpointsResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not support workspace checkpoints".to_owned(),
        ))
    }
    /// `discard_workspace_changes` is local consent to replace the user-owned checkout. Named
    /// targets restore only their own retained copies, so the parser never sets it for them.
    async fn run_resume(
        &self,
        _target: Option<&str>,
        _params: openengine_cluster_protocol::RunResumeParams,
        _discard_workspace_changes: bool,
    ) -> Result<openengine_cluster_protocol::RunResumeResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not support workspace recovery".to_owned(),
        ))
    }
    async fn run_discard_workspace(
        &self,
        _target: Option<&str>,
        _params: openengine_cluster_protocol::RunDiscardWorkspaceParams,
    ) -> Result<openengine_cluster_protocol::RunDiscardWorkspaceResult, NativeV2CliError> {
        Err(NativeV2CliError::Target(
            "target does not support workspace recovery".to_owned(),
        ))
    }
}

fn unsupported_runtime(runtime: &openengine_cluster_protocol::RuntimePlan) -> NativeV2CliError {
    let kind = if runtime.global_agents().postmortem.runtime.is_some() {
        openengine_cluster_protocol::POSTMORTEM_RUNTIME_KIND
    } else {
        openengine_cluster_protocol::SCRIPT_BINDINGS_KIND
    };
    NativeV2CliError::Target(format!("target does not advertise {kind}"))
}

impl NativeV2CliError {
    pub(crate) fn is_disconnected(&self) -> bool {
        matches!(self, Self::Disconnected | Self::TargetTransport { .. })
    }
}

mod memory;
pub use memory::MemoryCommand;

#[doc(hidden)]
pub fn merge_resume_requirements(
    base: &RunConnectionRequirements,
    runtime: &openengine_cluster_protocol::RunResumeRuntime,
) -> RunConnectionRequirements {
    crate::native_v2_runtime_config::merge_requirements(base, runtime)
}

#[cfg(test)]
impl RunCommand {
    fn fixture(title: RunTitle, selection: RunSelection) -> RunCommand {
        RunCommand {
            requests: None,
            workspace: None,
            controller: Default::default(),
            environment: None,
            target: None,
            cwd: None,
            worktree: None,
            source_connection: None,
            source_forge: None,
            title,
            input: "input.json".into(),
            selection,
            repository: None,
            branch: None,
            revision: None,
            detach: false,
            validate_only: false,
            submission_key: None,
            forward_github_token: false,
        }
    }
}

#[cfg(test)]
impl PreparedRunRequest {
    fn fixture(run_id: RunId, intent: TargetRunIntent) -> Self {
        Self {
            environment_ref: None,
            run_id,
            intent,
            requests: None,
            connections: Default::default(),
            github_token: None,
            git_credentials: None,
            cwd: None,
            worktree: None,
            source_connection: None,
            source: None,
            context_sources: Vec::new(),
            profile: None,
        }
    }
}
