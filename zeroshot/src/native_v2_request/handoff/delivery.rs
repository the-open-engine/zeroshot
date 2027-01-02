//! The normal push worker supplies the authenticated grant and validator.
//! Remote commands run only in the controller-owned repository.
use super::{
    error,
    git::{Capture, Store},
    read, save, ReturnAuthority,
};
use crate::execution::driver::DriverCancellation;
use crate::native_v2_delivery::{
    DeliveryMode, NativeV2DeliveryConfig, SourceDeliveryCredential, SourceReviewReceipt,
    source_target,
    transport::{GitTransport, GitTransportConfig},
    validation::{
        TrustedDeliveryValidator, DeliveryValidationDecision, DeliveryValidationRequest,
        DeliveryValidationStage,
    },
};
use crate::source_code_provider::adapters::core::source_remote;
use openengine_cluster_protocol::ResolvedSource;
use serde::{Serialize, Deserialize};
use std::time::Duration;

pub(crate) struct Push<'a> {
    pub config: &'a NativeV2DeliveryConfig,
    pub credentials: SourceDeliveryCredential<'a>,
    pub validator: Option<&'a TrustedDeliveryValidator>,
    pub cancellation: DriverCancellation,
    pub title: &'a str,
    pub description: &'a str,
}

#[derive(Serialize, Deserialize)]
struct Pending {
    source: ResolvedSource,
    capture: Capture,
    revision: String,
}

impl ReturnAuthority {
    pub(crate) async fn publish(&self, request: Push<'_>) -> Result<SourceReviewReceipt, String> {
        let config = request.config;
        let source = &self.source;
        let branch = source.branch.as_str();
        let base = source.revision.as_str();
        if source_target(source, DeliveryMode::Push).map_err(error)? != config.target
            || config
                .local_branch
                .as_deref()
                .is_some_and(|name| name != branch)
        {
            return Err("Git delivery does not own this visit branch".into());
        }
        let mut store = Store::new(&config.git_program, &self.storage);
        store.checkout = config.git_identity.map(|id| (config.workspace.clone(), id));
        if config.local_branch.is_some()
            && store
                .at(&config.workspace, &["symbolic-ref", "HEAD"])
                .await?
                != format!("refs/heads/{branch}")
        {
            return Err("child is no longer on its assigned hand-off branch".into());
        }
        let capture = store.capture(&config.workspace).await?;
        store.ancestor(base, &capture.head).await?;
        let git = GitTransport::new(
            GitTransportConfig {
                workspace: store.directory.clone(),
                git_program: config.git_program.clone(),
                private_directory: self.storage.clone(),
                home_directory: self.storage.clone(),
                identity: None,
                local_environment: self
                    .native
                    .clone()
                    .filter(|_| config.git_identity.is_none()),
                deadline: Duration::from_secs(600),
            },
            source_remote(source),
        )
        .with_forge_network(self.native.as_ref().unwrap_or(&Default::default()));
        let path = self.storage.join("pending.json");
        let pending = read::<Pending>(&path)?;
        let observed = git
            .read_ref(branch, request.credentials)
            .await
            .map_err(error)?
            .ok_or("assigned hand-off branch disappeared")?;
        let revision = match pending {
            Some(saved) if saved.source == *source && saved.capture == capture => saved.revision,
            _ if observed != base => {
                return Err("assigned hand-off branch advanced before validation".into());
            }
            _ if capture.tree
                == store
                    .git(&["rev-parse", &format!("{}^{{tree}}", capture.head)])
                    .await? =>
            {
                capture.head.clone()
            }
            _ => {
                store
                    .commit(&capture.tree, &capture.head, request.title)
                    .await?
            }
        };
        if observed != base && observed != revision {
            return Err("assigned hand-off branch was changed by another writer".into());
        }
        let validation = Validation {
            source,
            title: request.title,
            description: request.description,
            validator: request.validator,
            cancellation: request.cancellation.clone(),
        };
        validation.check(&store, &revision, &capture.tree).await?;
        if store.capture(&config.workspace).await? != capture {
            return Err("hand-off candidate changed during validation".into());
        }
        save(
            &path,
            &Pending {
                source: source.clone(),
                capture,
                revision: revision.clone(),
            },
        )?;
        if request.cancellation.is_cancelled() {
            return Err("hand-off push cancelled".into());
        }
        git.update_visit_ref(
            branch,
            (Some(&observed), Some(&revision)),
            request.credentials,
        )
        .await
        .map_err(error)?;
        Ok(SourceReviewReceipt {
            repository: source.repository.to_string(),
            target_branch: branch.into(),
            head_branch: branch.into(),
            head_revision: revision,
            review_id: String::new(),
        })
    }
}

pub(super) struct Validation<'a> {
    pub source: &'a ResolvedSource,
    pub validator: Option<&'a TrustedDeliveryValidator>,
    pub title: &'a str,
    pub description: &'a str,
    pub cancellation: DriverCancellation,
}

impl Validation<'_> {
    pub async fn check(&self, store: &Store<'_>, revision: &str, tree: &str) -> Result<(), String> {
        let Some(validator) = self.validator else {
            return Ok(());
        };
        // The validator sees the actual prepared candidate, never parent
        // metadata or private credential-bearing Git configuration.
        store
            .git(&["checkout", "--force", "--detach", revision])
            .await?;
        let validator = validator.for_candidate(&store.directory).map_err(error)?;
        let request = DeliveryValidationRequest {
            stage: DeliveryValidationStage::Publish,
            repository: self.source.repository.as_str(),
            target_branch: self.source.branch.as_str(),
            head_branch: self.source.branch.as_str(),
            head_revision: revision,
            tree,
            review_base_revision: Some(self.source.revision.as_str()),
            title: self.title,
            description: self.description,
            review_id: None,
        };
        let decision = validator.validate(request, self.cancellation.clone()).await;
        validator.drain().await.map_err(error)?;
        match decision.map_err(error)? {
            DeliveryValidationDecision::Accepted => {}
            DeliveryValidationDecision::Repair { reason } => return Err(reason),
            DeliveryValidationDecision::Pending => {
                return Err("hand-off validation is pending".into());
            }
        }
        if store.git(&["rev-parse", "HEAD"]).await? != revision
            || store.tree(&store.directory, revision).await? != tree
        {
            return Err("trusted validation changed the hand-off candidate".into());
        }
        Ok(())
    }
}
