//! Native-v2 named-target connector.
//!
//! The CLI owns the local name/origin/access profile. A target control authority owns
//! discovery, explicit hosted/direct access, submission, and run-scoped OECP sessions. Runtime
//! credentials cross only in the ephemeral per-run request. Keyed standalone profile retries
//! retain a private graph/runtime snapshot, bound to the complete target record.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroshot_engine::native_v2_cli::oecp::{BoxedSubscription, TargetConnector};
use zeroshot_engine::native_v2_cli::{
    CliRunForceResult, CliRunListResult, CliRunStatusResult, CliRunWatchEventNotification,
    NativeV2CliError, PreparedStackRequest, PreparedRunRequest, TargetAdd,
};
use openengine_cluster_protocol::{
    ConnectionDeleteRequest, ConnectionDeleteResult, ConnectionListRequest, ConnectionListResult,
    ConnectionMutationResult, ConnectionSetRequest, Stack, StackId, StackSubmitRequest,
};
use openengine_cluster_protocol::{
    IdempotencyKey, RunConnectionRequirements, RunForceParams, HostedRunListPageParams,
    RunLogEventNotification, RunLogsParams, RunResumeParams, RunStatusParams, RunSubmission,
    RunSubmitResult, RunWatchParams,
};
use openengine_cluster_protocol::{
    RunProfile, RunProfileDefaultRequest, RunProfileDefaultResult, RunProfileDeleteResult,
    RunProfileListRequest, RunProfileListResult, RunProfileMutationResult, RunProfileRunRequest,
    RunProfileSelector, RunProfileSetRequest, TargetOecpSessionRequest, TargetRunRequest,
};

mod access;
mod authority;
mod authority_error;
mod contract;
mod controller_authority;
mod endpoint;
pub use endpoint::TargetEndpoint;
pub mod files;
mod oecp;
pub(crate) mod queue;
mod registry;
#[cfg(unix)]
pub(crate) use registry::seed_registered_cli;
mod serve;

use contract::{prepare_target, validate_bearer_token, validate_target_name};
pub(crate) use oecp::upgrade as upgrade_websocket;
pub use oecp::{TargetOecpDialer, TargetOecpWebSocketDialer};
pub use registry::{
    FileTargetRegistry, TargetRegistry, RecoveryConnectionAuthorization,
    default_target_registry_path,
};
pub use controller_authority::TargetHttpControlAuthority;
#[cfg(feature = "world")]
pub use controller_authority::{
    HostedFactoriesSnapshot, HostedFactoryExecution, HostedFactoryRecord, HostedFactoryWorkspace,
    HostedRepositoryWorkspace,
};
#[cfg(all(feature = "world", test))]
pub use controller_authority::{
    HostedFactoryConfiguration, HostedFactoryProfileRef, HostedRepositoryRef,
    HostedRepositorySelection,
};
#[cfg(feature = "ui")]
pub use controller_authority::TargetRunHistoryTransport;
pub use serve::{TargetServeError, serve_direct_target};
pub use access::{TargetAccess, TargetOecpAccess};
pub use authority::TargetControlAuthority;
pub use authority_error::TargetAuthorityError;

#[cfg(test)]
use contract::normalize_origin;
#[cfg(test)]
#[path = "native_v2_target/tests.rs"]
mod tests;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TargetRecord {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_offline: bool,
    pub id: String,
    pub name: String,
    pub origin: String,
    pub access: TargetAccess,
}

impl<'de> Deserialize<'de> for TargetRecord {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields, rename_all = "camelCase")]
        struct StoredTarget {
            #[serde(default)]
            allow_offline: bool,
            id: String,
            name: String,
            origin: String,
            access: TargetAccess,
            #[serde(default)]
            repository: Option<String>,
            #[serde(default)]
            default_branch: Option<String>,
        }
        let stored = StoredTarget::deserialize(deserializer)?;
        let _ = (stored.repository, stored.default_branch);
        Ok(Self {
            allow_offline: stored.allow_offline,
            id: stored.id,
            name: stored.name,
            origin: stored.origin,
            access: stored.access,
        })
    }
}

#[derive(Debug, Error)]
pub enum TargetConnectorError {
    #[error("target name must be 1-64 ASCII alphanumeric/hyphen characters")]
    InvalidName,
    #[error("target URL must be an HTTPS origin (literal loopback HTTP is allowed)")]
    InvalidOrigin,
    #[error("target {0:?} already exists")]
    AlreadyExists(String),
    #[error("target {0:?} not found")]
    NotFound(String),
    #[error("target registration changed; select the target again")]
    RegistrationChanged,
    #[error("built-in target \"platform\" cannot be removed")]
    BuiltinTarget,
    #[error(
        "check the local queue with `zeroshot target queue list` and resolve its entries before removing this target"
    )]
    PendingQueue,
    #[error("target registry path cannot be resolved: {0}")]
    RegistryPath(&'static str),
    #[error("target registry I/O failed: {0}")]
    RegistryIo(#[source] std::io::Error),
    #[error("target registry {path} is malformed: {1}", path = .0.display())]
    RegistryJson(std::path::PathBuf, #[source] serde_json::Error),
    #[error("target registry {path} exceeds 1 MiB", path = .0.display())]
    RegistryTooLarge(std::path::PathBuf),
    #[error("local workspace-recovery authorization is unavailable")]
    RecoveryAuthorizationUnavailable,
    #[error("workspace-recovery connection requirements do not match the original run")]
    RecoveryAuthorizationMismatch,
    #[error("local workspace-recovery authorization is malformed")]
    RecoveryAuthorizationInvalid,
    #[error("secure randomness is unavailable")]
    Randomness,
    #[error("target control authority failed: {0}")]
    Authority(#[from] TargetAuthorityError),
    #[error("target OECP endpoint is invalid")]
    InvalidOecpEndpoint,
    #[error("target OECP bearer token is invalid")]
    InvalidBearerToken,
    #[error("target OECP connection failed: {0}")]
    OecpConnection(String),
}

impl TargetConnectorError {
    pub(super) fn to_cli_error(&self) -> NativeV2CliError {
        match self {
            Self::NotFound(_)
            | Self::RegistrationChanged
            | Self::PendingQueue
            | Self::BuiltinTarget
            | Self::RecoveryAuthorizationUnavailable
            | Self::RecoveryAuthorizationMismatch
            | Self::RecoveryAuthorizationInvalid => {
                NativeV2CliError::Usage(format!("target operation failed: {self}"))
            }
            _ => NativeV2CliError::Target(self.to_string()),
        }
    }
}

/// Waits before each identical replay of a run submission whose receipt was lost.
const SUBMISSION_REPLAY_DELAYS: [Duration; 2] =
    [Duration::from_millis(500), Duration::from_secs(2)];

pub struct NativeV2TargetConnector<R, A, D> {
    registry: R,
    authority: A,
    dialer: D,
}

#[derive(Clone, Copy)]
enum TargetSessionPurpose {
    Steering,
    General,
    WorkspaceRecovery,
    RunSuspension,
    RequestAsk,
    RunVectors,
    LogSelection,
    WorkspaceCheckpoints,
}

impl<R, A, D> NativeV2TargetConnector<R, A, D> {
    #[must_use]
    pub const fn new(registry: R, authority: A, dialer: D) -> Self {
        Self {
            registry,
            authority,
            dialer,
        }
    }
}

#[async_trait]
impl<R, A, D> TargetConnector for NativeV2TargetConnector<R, A, D>
where
    R: TargetRegistry,
    A: TargetControlAuthority,
    D: TargetOecpDialer,
{
    type Transport = D::Transport;

    async fn release_staged_uploads(
        &self,
        name: &str,
        uploads: &[zeroshot_engine::native_v2_files::FilePin],
    ) -> Result<(), NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .release_staged_uploads(&target, uploads)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn profile_retry_namespace(
        &self,
        name: &str,
    ) -> Result<Option<String>, NativeV2CliError> {
        use sha2::{Digest, Sha256};
        let target = self.target(name)?;
        if !matches!(target.access, TargetAccess::Direct) {
            return Ok(None);
        }
        let bytes = serde_json::to_vec(&target)
            .map_err(|_| NativeV2CliError::Target("profile retry authority is invalid".into()))?;
        Ok(Some(format!("{:x}", Sha256::digest(bytes))))
    }

    async fn review_cache_namespace(
        &self,
        name: &str,
        github_token: Option<&str>,
    ) -> Result<Option<String>, NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .review_cache_namespace(&target, github_token)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn resolve_resource(
        &self,
        name: &str,
        request: openengine_cluster_protocol::ResourceRequest,
        runtime: &openengine_cluster_protocol::RuntimePlan,
    ) -> Result<Option<openengine_cluster_protocol::PreparedResource>, NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .resolve_resource(&target, request, runtime)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn resolve_review(
        &self,
        name: &str,
        request: zeroshot_engine::native_v2_review::ReviewResolutionRequest,
        access: zeroshot_engine::native_v2_review::ReviewResolutionAccess<'_>,
    ) -> Result<zeroshot_engine::native_v2_review::PreparedReview, NativeV2CliError> {
        validate_target_name(name).map_err(cli_target_error)?;
        let target = self.registry.get(name).map_err(cli_target_error)?;
        self.authority
            .resolve_review(&target, request, access)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn add(&self, request: TargetAdd) -> Result<(), NativeV2CliError> {
        let target = prepare_target(request).map_err(cli_target_error)?;
        self.authority
            .discover(&target)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))?;
        self.registry.insert(target).map_err(cli_target_error)
    }

    async fn login(&self, name: &str) -> Result<(), NativeV2CliError> {
        validate_target_name(name).map_err(cli_target_error)?;
        let target = self.registry.get(name).map_err(cli_target_error)?;
        self.registry
            .login(&target, &self.authority)
            .await
            .map_err(|error| match error {
                TargetConnectorError::Authority(error) => {
                    self.authority.redact_error(error).into_cli(&target)
                }
                error => cli_target_error(error),
            })
    }

    async fn list(
        &self,
    ) -> Result<Vec<zeroshot_engine::native_v2_cli::NamedTarget>, NativeV2CliError> {
        use zeroshot_engine::native_v2_cli::{NamedTarget, NamedTargetKind};
        self.registry
            .list()
            .map_err(cli_target_error)
            .map(|targets| {
                targets
                    .into_iter()
                    .map(|target| NamedTarget {
                        name: target.name,
                        origin: target.origin,
                        kind: match target.access {
                            TargetAccess::Hosted { .. } => NamedTargetKind::Hosted,
                            TargetAccess::Direct => NamedTargetKind::Direct,
                        },
                    })
                    .collect()
            })
    }

    async fn remove(
        &self,
        name: &str,
    ) -> Result<zeroshot_engine::native_v2_cli::TargetRemoveResult, NativeV2CliError> {
        validate_target_name(name).map_err(cli_target_error)?;
        self.registry
            .remove(name, &self.authority)
            .await
            .map_err(cli_target_error)?;
        Ok(zeroshot_engine::native_v2_cli::TargetRemoveResult {
            name: name.to_owned(),
            removed: true,
        })
    }

    async fn sizes(
        &self,
        name: &str,
    ) -> Result<openengine_cluster_protocol::TargetRunSizesDiscovery, NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .run_sizes(&target)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn default_resource_scope(
        &self,
        name: &str,
    ) -> Result<openengine_cluster_protocol::ConnectionScope, NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .default_resource_scope(&target)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn management(
        &self,
        name: &str,
        request: zeroshot_engine::native_v2_cli::ManagementRequest,
    ) -> Result<zeroshot_engine::native_v2_cli::ManagementResponse, NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .management(&target, request)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn delegation(
        &self,
        command: zeroshot_engine::native_v2_cli::DelegationCommand,
    ) -> Result<zeroshot_engine::native_v2_cli::DelegationResult, NativeV2CliError> {
        let target = self.target(&command.target)?;
        self.authority
            .delegation(&target, command.action)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn connection_list(
        &self,
        name: &str,
        request: ConnectionListRequest,
    ) -> Result<ConnectionListResult, NativeV2CliError> {
        validate_target_name(name).map_err(cli_target_error)?;
        let target = self.registry.get(name).map_err(cli_target_error)?;
        self.authority
            .connection_list(&target, request)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn connection_set(
        &self,
        name: &str,
        request: ConnectionSetRequest,
    ) -> Result<ConnectionMutationResult, NativeV2CliError> {
        validate_target_name(name).map_err(cli_target_error)?;
        let target = self.registry.get(name).map_err(cli_target_error)?;
        self.authority
            .connection_set(&target, request)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn connection_delete(
        &self,
        name: &str,
        request: ConnectionDeleteRequest,
    ) -> Result<ConnectionDeleteResult, NativeV2CliError> {
        validate_target_name(name).map_err(cli_target_error)?;
        let target = self.registry.get(name).map_err(cli_target_error)?;
        self.authority
            .connection_delete(&target, request)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn memory_export(
        &self,
        name: &str,
        request: openengine_cluster_protocol::MemoryExportRequest,
    ) -> Result<openengine_cluster_protocol::MemoryExportResponse, NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .memory_export(&target, request)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn profile_list(
        &self,
        name: &str,
        request: RunProfileListRequest,
    ) -> Result<RunProfileListResult, NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .profile_list(&target, request)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn defers_provider_access(&self, name: &str) -> Result<bool, NativeV2CliError> {
        let target = self.target(name)?;
        if matches!(target.access, TargetAccess::Direct) {
            return Ok(false);
        }
        self.authority
            .defers_provider_access(&target)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn validate_runtime_capabilities(
        &self,
        name: &str,
        runtime: &openengine_cluster_protocol::RuntimePlan,
    ) -> Result<(), NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .validate_runtime_capabilities(&target, runtime)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn validate_profile_imports(&self, name: &str) -> Result<(), NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .validate_profile_imports(&target)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn profile_show(
        &self,
        name: &str,
        selector: RunProfileSelector,
    ) -> Result<RunProfile, NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .profile_show(&target, selector)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn profile_set(
        &self,
        name: &str,
        request: RunProfileSetRequest,
    ) -> Result<RunProfileMutationResult, NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .profile_set(&target, request)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn profile_delete(
        &self,
        name: &str,
        selector: RunProfileSelector,
    ) -> Result<RunProfileDeleteResult, NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .profile_delete(&target, selector)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn profile_default(
        &self,
        name: &str,
        request: RunProfileDefaultRequest,
    ) -> Result<RunProfileDefaultResult, NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .profile_default(&target, request)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn stack_submit(
        &self,
        name: &str,
        request: PreparedStackRequest,
    ) -> Result<Stack, NativeV2CliError> {
        let target = self.target(name)?;
        if matches!(target.access, TargetAccess::Direct) {
            return Err(NativeV2CliError::Target(
                "direct target does not support hosted stacks".to_owned(),
            ));
        }
        self.authority
            .stack_submit(
                &target,
                &StackSubmitRequest {
                    submission_key: request.submission_key,
                    title: request.title,
                    expires_at: request.expires_at,
                    delivery: request.delivery,
                    source: request.source,
                    profile: request.profile,
                    runs: request.runs,
                    environment: request.environment,
                    connections: request.connections,
                    github_token: request.github_token,
                },
            )
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn stack_status(&self, name: &str, stack_id: StackId) -> Result<Stack, NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .stack_status(&target, &stack_id)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn stack_force(&self, name: &str, stack_id: StackId) -> Result<Stack, NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .stack_force(&target, &stack_id)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn submit_once(
        &self,
        name: &str,
        request: &TargetRunRequest,
    ) -> Result<RunSubmitResult, NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .submit(&target, request)
            .await
            .map_err(|error| {
                let error = self.authority.redact_error(error);
                if error.is_unconfirmed_submission() {
                    error.into_unconfirmed_submission(&target, &request.submission.submission_key)
                } else {
                    error.into_cli(&target)
                }
            })
    }

    async fn submit(
        &self,
        name: &str,
        request: PreparedRunRequest,
    ) -> Result<RunSubmitResult, NativeV2CliError> {
        validate_target_name(name).map_err(cli_target_error)?;
        let target = self.registry.get(name).map_err(cli_target_error)?;
        let source = request
            .source
            .as_ref()
            .map(|source| source.resolved.clone());
        if source.is_none() && request.intent.workspace.is_none() {
            return Err(NativeV2CliError::Usage(
                "named target submission requires a resolved worktree source".into(),
            ));
        }
        if request.profile.is_some()
            && controller_authority::graph_has_worker(
                &request.intent.graph.root,
                zeroshot_engine::native_v2_request::inbox::INBOX_WORKER_REF,
            )
        {
            self.authority
                .validate_request_inbox(&target)
                .await
                .map_err(|error| self.authority.redact_error(error).into_cli(&target))?;
        }
        let recovery_requirements =
            self.record_initial_recovery_authorization(&target, &request)?;
        let scoped = request
            .environment_ref
            .map(|environment| self.authority.with_saved_environment(environment))
            .transpose()
            .map_err(|error| error.into_cli(&target))?;
        let authority = scoped.as_ref().unwrap_or(&self.authority);
        let receipt = if let Some(profile) = request.profile {
            let request = RunProfileRunRequest {
                requests: request.requests,
                profile_name: request.intent.profile_name,
                environment_name: request.intent.environment_name,
                run_id: request.run_id,
                profile,
                environment: request.intent.environment,
                title: request.intent.title,
                initial_input: request.intent.initial_input,
                workspace: request.intent.workspace,
                source,
                context_sources: request.context_sources,
                submission_key: request.intent.submission_key,
                connections: request.connections,
                github_token: request.github_token,
                git_credentials: request.git_credentials,
            };
            self.submit_with_replays(&target, &request.submission_key, || {
                authority.profile_run(&target, &request)
            })
            .await?
        } else {
            let request = TargetRunRequest {
                checkout_connection: None,
                upstream_proxy: None,
                github_token_checkout_only: false,
                requests: request.requests,
                run_id: request.run_id,
                submission: RunSubmission {
                    profile_name: request.intent.profile_name.clone(),
                    environment_name: request.intent.environment_name.clone(),
                    title: request.intent.title,
                    graph: request.intent.graph,
                    initial_input: request.intent.initial_input,
                    runtime: request.intent.runtime,
                    environment: request.intent.environment,
                    source,
                    workspace: request.intent.workspace,
                    context_sources: request.context_sources,
                    submission_key: request.intent.submission_key,
                },
                connections: request.connections,
                connection_resolver: None,
                github_token: request.github_token,
                commit_identity: None,
                commit_co_author: None,
                git_credentials: request.git_credentials,
            };
            let result = self
                .submit_with_replays(&target, &request.submission.submission_key, || {
                    authority.submit(&target, &request)
                })
                .await;
            match result {
                Ok(receipt) => receipt,
                Err(error)
                    if scoped.is_none()
                        && self.registry.local_queue_enabled()
                        && matches!(target.access, TargetAccess::Direct) =>
                {
                    return Err(queue::after_failure(&target, request, error));
                }
                Err(error) => return Err(error),
            }
        };
        self.record_receipt_recovery_authorization(
            &target,
            &receipt.run_id,
            recovery_requirements.as_ref(),
        )?;
        Ok(receipt)
    }

    async fn connect(
        &self,
        name: &str,
        run_id: Option<openengine_cluster_protocol::RunId>,
    ) -> Result<Arc<Self::Transport>, NativeV2CliError> {
        self.connect_session(name, run_id, TargetSessionPurpose::General)
            .await
    }

    async fn connect_workspace_recovery(
        &self,
        name: &str,
        run_id: openengine_cluster_protocol::RunId,
    ) -> Result<Arc<Self::Transport>, NativeV2CliError> {
        self.connect_session(name, Some(run_id), TargetSessionPurpose::WorkspaceRecovery)
            .await
    }

    async fn validate_run_suspension(&self, name: &str) -> Result<(), NativeV2CliError> {
        let target = self.registry.get(name).map_err(cli_target_error)?;
        self.authority
            .validate_run_suspension(&target)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn validate_request_ask(&self, name: &str) -> Result<(), NativeV2CliError> {
        let target = self.registry.get(name).map_err(cli_target_error)?;
        self.authority
            .validate_request_ask(&target)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn connect_steering(
        &self,
        name: &str,
        run_id: openengine_cluster_protocol::RunId,
    ) -> Result<Arc<Self::Transport>, NativeV2CliError> {
        self.connect_session(name, Some(run_id), TargetSessionPurpose::Steering)
            .await
    }

    async fn connect_run_suspension(
        &self,
        name: &str,
        run_id: openengine_cluster_protocol::RunId,
    ) -> Result<Arc<Self::Transport>, NativeV2CliError> {
        self.connect_session(name, Some(run_id), TargetSessionPurpose::RunSuspension)
            .await
    }

    async fn connect_request_ask(
        &self,
        name: &str,
        run_id: Option<openengine_cluster_protocol::RunId>,
    ) -> Result<Arc<Self::Transport>, NativeV2CliError> {
        self.connect_session(name, run_id, TargetSessionPurpose::RequestAsk)
            .await
    }

    async fn connect_log_selection(
        &self,
        name: &str,
        run_id: openengine_cluster_protocol::RunId,
    ) -> Result<Arc<Self::Transport>, NativeV2CliError> {
        self.connect_session(name, Some(run_id), TargetSessionPurpose::LogSelection)
            .await
    }

    async fn connect_run_vectors(
        &self,
        name: &str,
        run_id: openengine_cluster_protocol::RunId,
    ) -> Result<Arc<Self::Transport>, NativeV2CliError> {
        self.connect_session(name, Some(run_id), TargetSessionPurpose::RunVectors)
            .await
    }

    async fn connect_workspace_checkpoints(
        &self,
        name: &str,
        run_id: openengine_cluster_protocol::RunId,
    ) -> Result<Arc<Self::Transport>, NativeV2CliError> {
        self.connect_session(
            name,
            Some(run_id),
            TargetSessionPurpose::WorkspaceCheckpoints,
        )
        .await
    }

    fn authorize_workspace_recovery_requirements(
        &self,
        name: &str,
        run_id: &openengine_cluster_protocol::RunId,
        requirements: RunConnectionRequirements,
    ) -> Result<RunConnectionRequirements, NativeV2CliError> {
        let target = self.target(name)?;
        if !matches!(target.access, TargetAccess::Direct) {
            // Platform resolves the admitted connection references with fresh hosted credentials.
            return Ok(RunConnectionRequirements::new());
        }
        self.registry
            .reconcile_recovery_connections(&target.id, run_id, &requirements)
            .map_err(cli_target_error)
    }

    async fn validate_resume_runtime(
        &self,
        name: &str,
        runtime: &openengine_cluster_protocol::RunResumeRuntime,
    ) -> Result<(), NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .validate_resume_runtime(&target, runtime)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn replacement_workspace_recovery_requirements(
        &self,
        name: &str,
        run_id: &openengine_cluster_protocol::RunId,
        runtime: &openengine_cluster_protocol::RunResumeRuntime,
    ) -> Result<RunConnectionRequirements, NativeV2CliError> {
        let target = self.target(name)?;
        if !matches!(target.access, TargetAccess::Direct) {
            return Ok(RunConnectionRequirements::new());
        }
        let trusted = self
            .registry
            .recovery_authorization_with_source(&target.id, run_id)
            .map_err(cli_target_error)?;
        let transport = self
            .connect_workspace_recovery(name, run_id.clone())
            .await?;
        let fixed = openengine_cluster_client::ClusterClient::new(transport.as_ref())
            .run_resume_requirements(openengine_cluster_protocol::RunResumeRequirementsParams {
                part_id: Some(run_id.clone()),
                run_id: run_id.clone(),
                runtime: runtime.clone(),
            })
            .await
            .map_err(|_| {
                NativeV2CliError::Target(
                    "target runtime replacement requirements are unavailable".to_owned(),
                )
            })?
            .connections;
        let mut allowed = zeroshot_engine::native_v2_cli::merge_resume_requirements(
            &trusted.connections,
            runtime,
        );
        // Uniform plans restore canonical forge connection names. A renamed connection may
        // forward only a token field already authorized for this target, never a new secret.
        use zeroshot_engine::source_code_provider::adapters::core;
        for provider in [
            core::GITHUB_PROVIDER_ID,
            core::GITLAB_PROVIDER_ID,
            core::AZURE_DEVOPS_PROVIDER_ID,
        ] {
            let Some((key, field)) =
                core::forge_connection_requirement(provider).map_err(|_| {
                    cli_target_error(TargetConnectorError::RecoveryAuthorizationMismatch)
                })?
            else {
                continue;
            };
            if let Some(field) = trusted
                .connections
                .values()
                .flatten()
                .find(|authorized| authorized.as_str() == field)
            {
                let key = openengine_cluster_protocol::ConnectionKey::new(key).map_err(|_| {
                    cli_target_error(TargetConnectorError::RecoveryAuthorizationMismatch)
                })?;
                let fields = allowed.entry(key).or_default();
                if !fields.contains(field) {
                    fields.push(field.clone());
                }
            }
        }
        if !fixed.iter().all(|(key, fields)| {
            allowed
                .get(key)
                .is_some_and(|all| fields.iter().all(|field| all.contains(field)))
        }) || !trusted.source_connections.iter().all(|(key, fields)| {
            fixed
                .get(key)
                .is_some_and(|all| fields.iter().all(|field| all.contains(field)))
        }) {
            return Err(cli_target_error(
                TargetConnectorError::RecoveryAuthorizationMismatch,
            ));
        }
        Ok(fixed)
    }

    async fn prepare_workspace_recovery_resume(
        &self,
        name: &str,
        params: &RunResumeParams,
    ) -> Result<Option<RunConnectionRequirements>, NativeV2CliError> {
        let target = self.direct_recovery_target(name)?;
        // An addressed answer without new credentials uses the existing authority. A parked
        // answer may need fresh authorized credentials; the server decides its live state.
        if params
            .from
            .as_ref()
            .and_then(openengine_cluster_protocol::RunResumeFrom::request_id)
            .is_some()
            && !params.has_successor_configuration()
        {
            return Ok(None);
        }
        let mut trusted = self
            .registry
            .recovery_authorization_with_source(&target.id, &params.run_id)
            .map_err(cli_target_error)?;
        let previous_connections = params.runtime.as_ref().map(|_| trusted.connections.clone());
        if let Some(runtime) = &params.runtime {
            trusted.connections = self
                .replacement_workspace_recovery_requirements(name, &params.run_id, runtime)
                .await?;
        }
        if params.connection_resolver.is_some()
            || !connection_values_match_requirements(&params.connections, &trusted.connections)
            || !git_credentials_match_source_authority(
                params.git_credentials.as_ref(),
                &params.connections,
                &trusted,
            )
        {
            return Err(cli_target_error(
                TargetConnectorError::RecoveryAuthorizationMismatch,
            ));
        }
        if let Some(previous) = &previous_connections {
            self.registry
                .stage_recovery_connections(
                    &target.id,
                    &params.run_id,
                    (previous, &trusted.connections),
                )
                .map_err(cli_target_error)?;
        }
        Ok(previous_connections)
    }

    async fn workspace_recovery_resumed(
        &self,
        name: &str,
        params: &RunResumeParams,
        previous_connections: Option<RunConnectionRequirements>,
    ) -> Result<(), NativeV2CliError> {
        let Some(previous) = previous_connections else {
            return Ok(());
        };
        let target = self.direct_recovery_target(name)?;
        let replacement = params
            .connections
            .iter()
            .map(|(key, values)| (key.clone(), values.field_names()))
            .collect();
        self.registry
            .replace_recovery_connections(&target.id, &params.run_id, (&previous, &replacement))
            .map_err(cli_target_error)
    }

    fn revoke_workspace_recovery(
        &self,
        name: &str,
        run_id: &openengine_cluster_protocol::RunId,
    ) -> Result<(), NativeV2CliError> {
        let target = self.target(name)?;
        if !matches!(target.access, TargetAccess::Direct) {
            return Ok(());
        }
        self.registry
            .remove_recovery_authorization(&target.id, run_id)
            .map_err(cli_target_error)
    }

    async fn workspace_preservation(&self, name: &str) -> Result<bool, NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .workspace_preservation(&target)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn hosted_recovery_version(
        &self,
        name: &str,
    ) -> Result<Option<openengine_cluster_protocol::HostedRecoveryVersion>, NativeV2CliError> {
        let target = self.target(name)?;
        if matches!(target.access, TargetAccess::Direct) {
            return Ok(None);
        }
        self.authority
            .hosted_recovery_version(&target)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }
    async fn hosted_resume_v2(
        &self,
        name: &str,
        params: openengine_cluster_protocol::HostedRunResumeParams,
    ) -> Result<openengine_cluster_protocol::HostedRunResumeResult, NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .hosted_resume_v2(&target, params)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }
    async fn hosted_checkpoints_v2(
        &self,
        name: &str,
        params: openengine_cluster_protocol::RunCheckpointsParams,
    ) -> Result<openengine_cluster_protocol::HostedRunCheckpointsResult, NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .hosted_checkpoints_v2(&target, params)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }
    async fn hosted_run_resume(
        &self,
        name: &str,
        params: openengine_cluster_protocol::RunResumeParams,
    ) -> Result<Option<openengine_cluster_protocol::RunResumeResult>, NativeV2CliError> {
        let target = self.target(name)?;
        if matches!(target.access, TargetAccess::Direct) {
            return Ok(None);
        }
        self.authority
            .hosted_run_resume(&target, params)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
            .map(Some)
    }

    async fn hosted_run_export_workspace(
        &self,
        name: &str,
        params: openengine_cluster_protocol::RunExportWorkspaceParams,
    ) -> Result<zeroshot_engine::native_v2_cli::WorkspaceExportStream, NativeV2CliError> {
        let target = self.target(name)?;
        self.authority
            .hosted_run_export_workspace(&target, params)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn hosted_run_suspend(
        &self,
        name: &str,
        params: openengine_cluster_protocol::RunSuspendParams,
    ) -> Result<Option<CliRunStatusResult>, NativeV2CliError> {
        let target = self.target(name)?;
        if matches!(target.access, TargetAccess::Direct) {
            return Ok(None);
        }
        self.authority
            .hosted_run_suspend(&target, params)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn hosted_run_vectors(
        &self,
        name: &str,
        params: openengine_cluster_protocol::RunVectorsParams,
    ) -> Result<Option<openengine_cluster_protocol::RunVectorsResult>, NativeV2CliError> {
        let target = self.target(name)?;
        if matches!(target.access, TargetAccess::Direct) {
            return Ok(None);
        }
        self.authority
            .hosted_run_vectors(&target, params)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn hosted_inbox_show(
        &self,
        name: &str,
        params: openengine_cluster_protocol::InboxShowParams,
    ) -> Result<Option<openengine_cluster_protocol::InboxShowResult>, NativeV2CliError> {
        let target = self.target(name)?;
        if matches!(target.access, TargetAccess::Direct) {
            return Ok(None);
        }
        self.authority
            .hosted_inbox_show(&target, params)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn hosted_inbox_list(
        &self,
        name: &str,
        params: openengine_cluster_protocol::InboxListParams,
    ) -> Result<Option<openengine_cluster_protocol::InboxListResult>, NativeV2CliError> {
        let target = self.target(name)?;
        if matches!(target.access, TargetAccess::Direct) {
            return Ok(None);
        }
        self.authority
            .hosted_inbox_list(&target, params)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn hosted_run_vector(
        &self,
        name: &str,
        params: openengine_cluster_protocol::RunVectorParams,
    ) -> Result<Option<openengine_cluster_protocol::RunVectorResult>, NativeV2CliError> {
        let target = self.target(name)?;
        if matches!(target.access, TargetAccess::Direct) {
            return Ok(None);
        }
        self.authority
            .hosted_run_vector(&target, params)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
    }

    async fn hosted_run_checkpoints(
        &self,
        name: &str,
        params: openengine_cluster_protocol::RunCheckpointsParams,
    ) -> Result<Option<openengine_cluster_protocol::RunCheckpointsResult>, NativeV2CliError> {
        let target = self.target(name)?;
        if matches!(target.access, TargetAccess::Direct) {
            return Ok(None);
        }
        self.authority
            .hosted_run_checkpoints(&target, params)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
            .map(Some)
    }

    async fn hosted_run_discard_workspace(
        &self,
        name: &str,
        params: openengine_cluster_protocol::RunDiscardWorkspaceParams,
    ) -> Result<Option<openengine_cluster_protocol::RunDiscardWorkspaceResult>, NativeV2CliError>
    {
        let target = self.target(name)?;
        if matches!(target.access, TargetAccess::Direct) {
            return Ok(None);
        }
        self.authority
            .hosted_run_discard_workspace(&target, params)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
            .map(Some)
    }

    async fn hosted_run_list(
        &self,
        name: &str,
        params: HostedRunListPageParams,
    ) -> Result<Option<CliRunListResult>, NativeV2CliError> {
        let target = self.target(name)?;
        if matches!(target.access, TargetAccess::Direct) {
            return Ok(None);
        }
        self.authority
            .hosted_run_list(&target, params)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
            .map(Some)
    }

    async fn hosted_run_status(
        &self,
        name: &str,
        params: RunStatusParams,
    ) -> Result<Option<CliRunStatusResult>, NativeV2CliError> {
        let target = self.target(name)?;
        if matches!(target.access, TargetAccess::Direct) {
            return Ok(None);
        }
        self.authority
            .hosted_run_status(&target, params)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
            .map(Some)
    }

    async fn hosted_run_watch(
        &self,
        name: &str,
        params: RunWatchParams,
    ) -> Result<Option<BoxedSubscription<CliRunWatchEventNotification>>, NativeV2CliError> {
        let target = self.target(name)?;
        if matches!(target.access, TargetAccess::Direct) {
            return Ok(None);
        }
        self.authority
            .hosted_run_watch(&target, params)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
            .map(Some)
    }

    async fn hosted_run_logs(
        &self,
        name: &str,
        params: RunLogsParams,
    ) -> Result<Option<BoxedSubscription<RunLogEventNotification>>, NativeV2CliError> {
        let target = self.target(name)?;
        if matches!(target.access, TargetAccess::Direct) {
            return Ok(None);
        }
        self.authority
            .hosted_run_logs(&target, params)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
            .map(Some)
    }

    async fn hosted_run_force(
        &self,
        name: &str,
        params: RunForceParams,
    ) -> Result<Option<CliRunForceResult>, NativeV2CliError> {
        let target = self.target(name)?;
        if matches!(target.access, TargetAccess::Direct) {
            return Ok(None);
        }
        self.authority
            .hosted_run_force(&target, params)
            .await
            .map_err(|error| self.authority.redact_error(error).into_cli(&target))
            .map(Some)
    }
}

impl<R, A, D> NativeV2TargetConnector<R, A, D>
where
    R: TargetRegistry,
    A: TargetControlAuthority,
    D: TargetOecpDialer,
{
    async fn connect_session(
        &self,
        name: &str,
        run_id: Option<openengine_cluster_protocol::RunId>,
        purpose: TargetSessionPurpose,
    ) -> Result<Arc<D::Transport>, NativeV2CliError> {
        validate_target_name(name).map_err(cli_target_error)?;
        let target = self.registry.get(name).map_err(cli_target_error)?;
        let request = TargetOecpSessionRequest { run_id };
        let session = match purpose {
            TargetSessionPurpose::Steering => {
                self.authority.steering_session(&target, &request).await
            }
            TargetSessionPurpose::General => self.authority.oecp_session(&target, &request).await,
            TargetSessionPurpose::WorkspaceRecovery => {
                self.authority
                    .workspace_recovery_session(&target, &request)
                    .await
            }
            TargetSessionPurpose::RunSuspension => {
                self.authority
                    .run_suspension_session(&target, &request)
                    .await
            }
            TargetSessionPurpose::RequestAsk => {
                self.authority.request_ask_session(&target, &request).await
            }
            TargetSessionPurpose::LogSelection => {
                self.authority
                    .log_selection_session(&target, &request)
                    .await
            }
            TargetSessionPurpose::RunVectors => {
                self.authority.run_vectors_session(&target, &request).await
            }
            TargetSessionPurpose::WorkspaceCheckpoints => {
                self.authority
                    .workspace_checkpoints_session(&target, &request)
                    .await
            }
        }
        .map_err(|error| self.authority.redact_error(error).into_cli(&target))?;
        self.dialer
            .dial(&target, session)
            .await
            .map_err(|error| cli_connector_error(&target, error))
    }

    /// Submits a run. When the target may have admitted it but no receipt arrived, the identical
    /// request is replayed with the same submission key, for which targets return the admitted
    /// run. A submission that stays unconfirmed reports an unknown outcome with that key.
    async fn submit_with_replays<F, S>(
        &self,
        target: &TargetRecord,
        submission_key: &IdempotencyKey,
        submit: F,
    ) -> Result<RunSubmitResult, NativeV2CliError>
    where
        F: Fn() -> S + Send,
        S: Future<Output = Result<RunSubmitResult, TargetAuthorityError>> + Send,
    {
        let unconfirmed = match submit().await {
            Ok(receipt) => return Ok(receipt),
            Err(error) if error.is_unconfirmed_submission() => error,
            Err(error) => return Err(self.authority.redact_error(error).into_cli(target)),
        };
        for delay in SUBMISSION_REPLAY_DELAYS {
            tokio::time::sleep(delay).await;
            match submit().await {
                Ok(receipt) => return Ok(receipt),
                // Only transport failures are replayed; a target answer or local error ends them.
                Err(error) if error.is_transport_failure() => {}
                Err(_) => break,
            }
        }
        Err(self
            .authority
            .redact_error(unconfirmed)
            .into_unconfirmed_submission(target, submission_key))
    }
}

impl<R, A, D> NativeV2TargetConnector<R, A, D>
where
    R: TargetRegistry,
{
    fn record_initial_recovery_authorization(
        &self,
        target: &TargetRecord,
        request: &PreparedRunRequest,
    ) -> Result<Option<RecoveryConnectionAuthorization>, NativeV2CliError> {
        if !matches!(target.access, TargetAccess::Direct) {
            return Ok(None);
        }
        let requirements = prepared_recovery_authorization(request);
        if !git_credentials_match_source_authority(
            request.git_credentials.as_ref(),
            &request.connections,
            &requirements,
        ) {
            return Err(cli_target_error(
                TargetConnectorError::RecoveryAuthorizationMismatch,
            ));
        }
        self.registry
            .record_recovery_authorization_with_source(&target.id, &request.run_id, &requirements)
            .map_err(cli_target_error)?;
        Ok(Some(requirements))
    }

    fn record_receipt_recovery_authorization(
        &self,
        target: &TargetRecord,
        run_id: &openengine_cluster_protocol::RunId,
        requirements: Option<&RecoveryConnectionAuthorization>,
    ) -> Result<(), NativeV2CliError> {
        let Some(requirements) = requirements else {
            return Ok(());
        };
        match self.registry.record_recovery_authorization_with_source(
            &target.id,
            run_id,
            requirements,
        ) {
            // An admitted run still has a receipt, but removal must revoke its local permissions.
            Err(TargetConnectorError::RegistrationChanged) => Ok(()),
            result => result.map_err(cli_target_error),
        }
    }

    fn target(&self, name: &str) -> Result<TargetRecord, NativeV2CliError> {
        validate_target_name(name).map_err(cli_target_error)?;
        self.registry.get(name).map_err(cli_target_error)
    }

    fn direct_recovery_target(&self, name: &str) -> Result<TargetRecord, NativeV2CliError> {
        let target = self.target(name)?;
        if !matches!(target.access, TargetAccess::Direct) {
            return Err(NativeV2CliError::Target(
                "target does not advertise workspace recovery".to_owned(),
            ));
        }
        Ok(target)
    }
}

fn prepared_recovery_authorization(
    request: &PreparedRunRequest,
) -> RecoveryConnectionAuthorization {
    let source_connections: RunConnectionRequirements = request
        .source
        .as_ref()
        .and_then(|source| source.resolved.remote.as_ref())
        .map(|remote| {
            remote
                .connection_requirements()
                .into_iter()
                .map(|(key, fields)| (key, fields.into_iter().collect()))
                .collect()
        })
        .unwrap_or_default();
    let connections = openengine_cluster_protocol::run_connection_requirements_with_source(
        &request.intent.runtime,
        request.intent.environment.as_ref(),
        request.source.as_ref().map(|source| &source.resolved),
    )
    .into_iter()
    .map(|(key, fields)| (key, fields.into_iter().collect()))
    .collect();
    RecoveryConnectionAuthorization {
        connections,
        source_connections,
    }
}

fn git_credentials_match_source_authority(
    credentials: Option<&openengine_cluster_protocol::GitTransportCredentials>,
    connections: &openengine_cluster_protocol::RunConnectionValues,
    authorization: &RecoveryConnectionAuthorization,
) -> bool {
    let Some(credentials) = credentials else {
        return true;
    };
    let Ok(values) = credentials.connection_values() else {
        return false;
    };
    authorization
        .source_connections
        .iter()
        .any(|(key, fields)| {
            values.field_names() == *fields
                && connections.get(key).is_some_and(|supplied| {
                    fields
                        .iter()
                        .all(|field| supplied.as_map().get(field) == values.as_map().get(field))
                })
        })
}

fn connection_values_match_requirements(
    values: &openengine_cluster_protocol::RunConnectionValues,
    requirements: &RunConnectionRequirements,
) -> bool {
    values.iter().all(|(key, values)| {
        requirements
            .get(key)
            .is_some_and(|fields| values.as_map().keys().all(|name| fields.contains(name)))
    })
}

fn cli_target_error(error: TargetConnectorError) -> NativeV2CliError {
    error.to_cli_error()
}

fn cli_connector_error(target: &TargetRecord, error: TargetConnectorError) -> NativeV2CliError {
    match error {
        TargetConnectorError::OecpConnection(_) => {
            TargetAuthorityError::disconnected("WebSocket connection failed").into_cli(target)
        }
        error => cli_target_error(error),
    }
}
