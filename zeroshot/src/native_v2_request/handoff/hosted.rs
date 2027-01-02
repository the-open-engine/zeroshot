//! Supervisor-only protocol for reserving one handoff commit before publication.
//! The deployment owns the repository selection, branch, acceptance and receipt.
use crate::native_v2_request::launch::{LaunchVisit, LaunchError};
use openengine_cluster_protocol::{ResolvedSource, SourceBranchId, SourceRevisionId};
use serde::{Deserialize, Serialize};
pub use super::reconciliation::AppliedReturns;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub enum GitLaunchRequest {
    Child,
    Visit {
        visit: Box<LaunchVisit>,
        revision: Option<SourceRevisionId>,
    },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GitLaunchState {
    pub source: Option<ResolvedSource>,
    pub accepted: bool,
    pub receipt: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub checkout_only: bool,
}

impl GitLaunchState {
    fn release_after(&self, visit: &LaunchVisit, answer: &LaunchReply) -> bool {
        match answer {
            LaunchReply::Refused { .. } => !self.accepted,
            LaunchReply::Failed { .. } => {
                self.checkout_only || visit.launch.workspace.returns_changes()
            }
            LaunchReply::Succeeded { .. } => self.checkout_only,
            _ => false,
        }
    }
}

#[async_trait::async_trait]
pub trait GitLaunchPort: Send + Sync {
    async fn exchange(&self, request: &GitLaunchRequest) -> Result<GitLaunchState, LaunchError>;
}

pub fn visit_branch(visit: &LaunchVisit) -> Result<SourceBranchId, String> {
    SourceBranchId::new(format!("zeroshot/visit-{}", super::digest(visit)?)).map_err(super::error)
}

/// A child starting from the parent's checkout must distinguish an ordinary
/// push from a controller-authorized return to the reserved visit branch.
#[must_use]
pub fn requires_child_grant(root: &openengine_cluster_protocol::GraphNode) -> bool {
    crate::native_v2_admission::delivery_mode(root)
        == Some(crate::native_v2_delivery::DeliveryMode::Push)
}

/// Never release a branch that can become an independent publication or a PR base.
pub fn checkout_only(visit: &LaunchVisit, graph: &openengine_cluster_protocol::GraphSpec) -> bool {
    matches!(
        visit.launch.workspace,
        LaunchWorkspace::ParentCheckout {
            return_changes: false
        }
    ) && crate::native_v2_admission::delivery_mode(&graph.root).is_none()
}

use super::{LocalTransfer, digest, platform};
use crate::{
    native_v2_contract::AdmittedRun,
    native_v2_delivery::validation::TrustedDeliveryValidator,
    native_v2_request::launch::{LaunchReply, RunLaunchController},
    native_v2_runner::NodeRunner,
    native_v2_supervisor::RunEnvironment,
};
use openengine_cluster_protocol::{GitTransportCredentials, LaunchWorkspace};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) type RepairRunner =
    dyn Fn(&AdmittedRun, &Path) -> Result<Arc<dyn NodeRunner>, String> + Send + Sync;

pub(crate) struct Containment {
    pub identity: crate::execution::process::HostedProcessIdentity,
    pub repair: Box<RepairRunner>,
    pub restore_writer: Box<dyn Fn() -> Result<(), LaunchError> + Send + Sync>,
}

pub(crate) struct GitController {
    pub inner: Arc<dyn RunLaunchController>,
    pub port: Arc<dyn GitLaunchPort>,
    pub attempt: openengine_cluster_protocol::RunId,
    pub admitted: AdmittedRun,
    pub environment: RunEnvironment,
    pub workspace: PathBuf,
    pub storage: PathBuf,
    pub git: PathBuf,
    pub containment: Option<Containment>,
    pub network: BTreeMap<String, String>,
    pub token: Option<String>,
    pub credentials: Option<GitTransportCredentials>,
    pub validator: Option<TrustedDeliveryValidator>,
}

impl GitController {
    fn transfer(&self, visit: &LaunchVisit) -> Result<LocalTransfer<'_>, LaunchError> {
        platform::ensure_private_directory(&self.storage).map_err(|_| LaunchError::Unsupported)?;
        let state = self
            .storage
            .join(digest(visit).map_err(|_| LaunchError::Unsupported)?);
        let mut transfer = LocalTransfer::new(
            (&self.admitted, &self.workspace, &self.network),
            &self.git,
            &state,
        )
        .with_authority(
            self.token.as_deref(),
            self.credentials.as_ref(),
            self.validator.as_ref(),
        );
        transfer.attempt = Some(&self.attempt);
        if let Some(contained) = &self.containment {
            transfer.repair = Some(&contained.repair);
            transfer.store.checkout = Some((self.workspace.clone(), contained.identity));
        }
        Ok(transfer)
    }

    async fn state(
        &self,
        visit: &LaunchVisit,
        revision: Option<SourceRevisionId>,
    ) -> Result<GitLaunchState, LaunchError> {
        self.port
            .exchange(&GitLaunchRequest::Visit {
                visit: Box::new(visit.clone()),
                revision,
            })
            .await
    }

    async fn returned(&self, visit: &LaunchVisit) -> Result<LocalTransfer<'_>, LaunchError> {
        let transfer = self.transfer(visit)?;
        let state = self.state(visit, None).await?;
        let (true, Some(source), Some(receipt)) = (state.accepted, state.source, state.receipt)
        else {
            return Err(LaunchError::Unsupported);
        };
        transfer
            .restore(visit, &source, true)
            .await
            .map_err(|_| LaunchError::Unsupported)?;
        transfer
            .verify_return(&source, &receipt)
            .await
            .map_err(|_| LaunchError::Unsupported)?;
        Ok(transfer)
    }
}

#[async_trait::async_trait]
impl RunLaunchController for GitController {
    fn registered_files(&self) -> Option<&dyn crate::native_v2_files::launch::RegisteredFiles> {
        self.inner.registered_files()
    }

    async fn sync(&self, visit: &LaunchVisit) -> Result<LaunchReply, LaunchError> {
        if !matches!(
            visit.launch.workspace,
            LaunchWorkspace::ParentCheckout { .. }
        ) {
            return self.inner.sync(visit).await;
        }
        let transfer = self.transfer(visit)?;
        let mut state = self.state(visit, None).await?;
        if state.source.is_none() {
            let intent = match transfer.prepare_intent(visit).await {
                Ok(intent) => intent,
                Err(_) => {
                    return Ok(LaunchReply::Refused {
                        reason: "Cannot capture the parent Git workspace.".into(),
                    });
                }
            };
            state = self.state(visit, Some(intent.source.revision)).await?;
        }
        let Some(source) = state.source.as_ref() else {
            return Err(LaunchError::Obsolete);
        };
        if transfer
            .restore(visit, source, state.accepted)
            .await
            .is_err()
        {
            return Ok(LaunchReply::Refused {
                reason: "Cannot confirm the reserved Git branch.".into(),
            });
        }
        let answer = self.inner.sync(visit).await?;
        if state.release_after(visit, &answer) {
            let _ = transfer.cleanup().await;
        }
        if visit.launch.workspace.returns_changes()
            && matches!(answer, LaunchReply::Succeeded { .. })
        {
            self.returned(visit).await?;
        }
        Ok(answer)
    }

    async fn reconcile(
        &self,
        retained: &[LaunchVisit],
        cancellation: tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), LaunchError> {
        if retained.is_empty() {
            return Ok(());
        }
        let applied =
            super::reconciliation::applied(&self.storage).map_err(|_| LaunchError::Unsupported)?;
        let mut transfers = Vec::new();
        for visit in retained {
            if !applied.contains(&visit.execution) {
                transfers.push(self.returned(visit).await?);
            }
        }
        if transfers.is_empty() {
            return Ok(());
        }
        let result =
            super::reconcile(&transfers, &self.environment, &self.storage, cancellation).await;
        if let Some(contained) = &self.containment {
            (contained.restore_writer)()?;
        }
        result.map_err(|_| LaunchError::Reconciliation)
    }

    async fn abandon(&self, visit: &LaunchVisit) -> Result<(), LaunchError> {
        self.inner.abandon(visit).await?;
        if visit.launch.workspace.returns_changes() {
            let _ = self.transfer(visit)?.cleanup().await;
        }
        Ok(())
    }
}
