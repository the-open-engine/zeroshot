//! Azure DevOps Services Git delivery authority.
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};
use async_trait::async_trait;
use openengine_cluster_protocol::SourceForgeBaseUrl;
use crate::native_v2_delivery::transport::{self, GitTransport};
use crate::source_code_provider::*;
use super::network::ForgeNetwork;

pub(crate) mod api;
pub(crate) mod comments;
mod feedback;
mod permissions;
mod policy;
mod review;
pub(crate) mod urls;
use api::{Api, ApiRequest};

#[derive(serde::Deserialize)]
pub(super) struct List<T> {
    pub(super) value: Vec<T>,
}

#[derive(Clone)]
pub struct AzureDevOpsAuthority {
    base_url: SourceForgeBaseUrl,
    api: Api,
    transport: Option<GitTransport>,
    effects: Arc<Mutex<BTreeSet<String>>>,
    resolutions: feedback::Resolutions,
}

impl AzureDevOpsAuthority {
    pub(crate) fn new(
        base_url: SourceForgeBaseUrl,
        transport: Option<GitTransport>,
        network: ForgeNetwork,
    ) -> Result<Self, SourceDeliveryError> {
        let api = Api::new(&base_url, network)?;
        Ok(Self {
            base_url,
            api,
            transport,
            effects: Default::default(),
            resolutions: Default::default(),
        })
    }
    fn git(&self) -> Result<&GitTransport, SourceDeliveryError> {
        self.transport.as_ref().ok_or_else(|| {
            SourceDeliveryError::identity(
                "Azure Repos delivery requires the admitted Git transport",
            )
        })
    }
    async fn authenticated_user(
        &self,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<String, SourceDeliveryError> {
        let connection: serde_json::Value = self
            .api
            .json(
                ApiRequest::get(&["_apis", "connectionData"]).version("7.1-preview.1"),
                cred,
            )
            .await?;
        active_actor(&connection["authenticatedUser"])
            .map(str::to_owned)
            .ok_or_else(|| {
                SourceDeliveryError::api(
                    Some(401),
                    "Azure credential did not identify an authenticated active user",
                )
            })
    }
    fn claim(&self, key: &str) -> Result<bool, SourceDeliveryError> {
        Ok(self
            .effects
            .lock()
            .map_err(|_| SourceDeliveryError::Unavailable)?
            .insert(key.into()))
    }
    fn release(&self, key: &str) -> Result<(), SourceDeliveryError> {
        self.effects
            .lock()
            .map_err(|_| SourceDeliveryError::Unavailable)?
            .remove(key);
        Ok(())
    }
    async fn target_revision(
        &self,
        repo: &str,
        branch: &str,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<String, SourceDeliveryError> {
        self.branch_revision(repo, branch, cred)
            .await?
            .ok_or_else(|| SourceDeliveryError::identity("Azure target branch is absent"))
    }
}

fn active_actor(user: &serde_json::Value) -> Option<&str> {
    // Public projects return an active UUID even to anonymous readers.
    let descriptor = user["descriptor"].as_str()?;
    let id = user["id"].as_str()?;
    (user["isActive"] == true
        && !descriptor.is_empty()
        && !descriptor.starts_with("System:PublicAccess;")
        && !uuid::Uuid::parse_str(id).ok()?.is_nil())
    .then_some(id)
}

#[async_trait]
impl SourceDeliveryAuthority for AzureDevOpsAuthority {
    async fn check_access(
        &self,
        repository: &str,
        cred: SourceDeliveryCredential<'_>,
        stopping: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Result<(), SourceDeliveryError> {
        let read = async {
            self.authenticated_user(cred).await?;
            self.repository(repository, cred).await.map(|_| ())
        };
        tokio::select! {
            biased;
            () = crate::execution::process::wait_for_stop_request(stopping) => {
                Err(SourceDeliveryError::api(None, "Azure repository access check was stopped"))
            }
            result = read => result,
        }
    }
    fn forge_provider(&self) -> Option<&'static str> {
        Some(super::AZURE_DEVOPS_PROVIDER_ID)
    }

    fn forge_credential_field(&self) -> Option<&'static str> {
        Some("AZURE_DEVOPS_TOKEN")
    }
    async fn observe_delivery(
        &self,
        req: SourceDeliveryRead<'_>,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<SourceDeliverySnapshot, SourceDeliveryError> {
        self.observe(req, cred).await
    }
    async fn observe_review_base(
        &self,
        workspace: &std::path::Path,
        target: &DeliveryTarget,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<Option<String>, SourceDeliveryError> {
        let sha = self
            .target_revision(&target.repository, &target.target_branch, cred)
            .await?;
        transport::observe_review_base(self.git()?, workspace, &sha, cred).await
    }
    async fn reconcile_delivery_head(
        &self,
        req: SourceHeadReconciliation<'_>,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReconciliationOutcome, SourceDeliveryError> {
        transport::reconcile_head(self.git()?, req, cred).await
    }
    async fn push_branch(
        &self,
        req: &SourcePushRequest,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<(), SourceDeliveryError> {
        self.repository(&req.target.repository, cred).await?;
        self.git()?
            .push(&req.head_branch, &req.head_revision, cred)
            .await
    }
    async fn open_or_update_review(
        &self,
        req: &SourceReviewRequest,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReviewReceipt, SourceDeliveryError> {
        self.open_or_update(req, cred).await
    }
    async fn inspect_review(
        &self,
        r: &SourceReviewReceipt,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReviewObservation, SourceDeliveryError> {
        self.inspect(r, cred).await
    }
    async fn inspect_review_feedback(
        &self,
        r: &SourceReviewReceipt,
        cred: SourceDeliveryCredential<'_>,
        checkpoint: &dyn SourceReviewCheckpoint,
    ) -> Result<SourceReviewFeedback, SourceDeliveryError> {
        feedback::inspect(self, r, cred, checkpoint).await
    }
    async fn review_conversation_state(
        &self,
    ) -> Result<Option<serde_json::Value>, SourceDeliveryError> {
        self.resolutions.checkpoint().await
    }
    async fn restore_review_conversation_state(
        &self,
        state: serde_json::Value,
    ) -> Result<(), SourceDeliveryError> {
        self.resolutions.restore(state).await
    }
    async fn resolve_review_conversation(
        &self,
        req: SourceReviewResolutionRequest<'_>,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReviewResolution, SourceDeliveryError> {
        feedback::resolve(self, req, cred).await
    }
    async fn request_merge(
        &self,
        r: &SourceReviewReceipt,
        cred: SourceDeliveryCredential<'_>,
        checkpoint: &dyn SourceReviewCheckpoint,
    ) -> Result<SourceMergeRequestOutcome, SourceDeliveryError> {
        self.merge(r, cred, checkpoint).await
    }
    async fn withdraw_merge_request(
        &self,
        r: &SourceReviewReceipt,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<SourceMergeWithdrawal, SourceDeliveryError> {
        self.withdraw(r, cred).await
    }
    async fn materialize_merge_conflict(
        &self,
        req: &SourceConflictRequest,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<SourceConflictOutcome, SourceDeliveryError> {
        self.pull(&req.review, cred).await?;
        let sha = self
            .target_revision(&req.review.repository, &req.review.target_branch, cred)
            .await?;
        transport::materialize_conflict(self.git()?, req, &sha, cred).await
    }
    fn review_links(
        &self,
        r: &SourceReviewReceipt,
    ) -> Result<Option<SourceReviewLinks>, SourceDeliveryError> {
        let (p, name) = review::split(&r.repository)?;
        review::id(&r.review_id)?;
        if !valid_git_revision(&r.head_revision) {
            return Err(SourceDeliveryError::Rejected);
        }
        let link = |kind, id: &str| {
            urls::web_url(&self.base_url, &[p, "_git", name, kind, id])
                .map(String::from)
                .ok_or(SourceDeliveryError::Rejected)
        };
        Ok(Some(SourceReviewLinks {
            url: link("pullrequest", &r.review_id)?,
            commit_url: link("commit", &r.head_revision)?,
        }))
    }
}
