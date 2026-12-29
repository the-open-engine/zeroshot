//! Provider-neutral trusted-delivery contracts. Git transport and forge effects are supplied
//! by registered adapters; private credential capabilities live only for each invocation.
use std::fmt;
use std::path::PathBuf;
use async_trait::async_trait;
use super::SourceDeliveryError;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeliveryTarget {
    pub repository: String,
    pub target_branch: String,
    pub base_revision: String,
}

impl DeliveryTarget {
    pub fn new(
        repository: impl Into<String>,
        target_branch: impl Into<String>,
        base_revision: impl Into<String>,
    ) -> Result<Self, DeliveryConfigError> {
        let target = Self {
            repository: repository.into(),
            target_branch: target_branch.into(),
            base_revision: base_revision.into(),
        };
        if !valid_delivery_repository(&target.repository) {
            return Err(DeliveryConfigError::Repository);
        }
        if !valid_git_branch(&target.target_branch) {
            return Err(DeliveryConfigError::Branch);
        }
        if !valid_git_revision(&target.base_revision) {
            return Err(DeliveryConfigError::Revision);
        }
        Ok(target)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum DeliveryConfigError {
    #[error("repository identity must be bounded, nonempty text")]
    Repository,
    #[error("target branch is not a bounded Git branch name")]
    Branch,
    #[error("base revision must be a lowercase 40- or 64-character Git revision")]
    Revision,
    #[error("delivery polling requires at least one observation")]
    PollAttempts,
}

/// Borrowed credential authority. It is intentionally neither serializable nor printable.
#[derive(Clone, Copy)]
pub struct SourceDeliveryCredential<'a> {
    token: &'a str,
    github_git_token: Option<&'a str>,
    git: Option<SourceGitCredential<'a>>,
    diagnostic_secrets: &'a [String],
}

/// Borrowed private Git authority; it is never part of a request, receipt, or stored identity.
#[derive(Clone, Copy)]
pub enum SourceGitCredential<'a> {
    Https {
        username: &'a str,
        password: &'a str,
    },
    Ssh {
        private_key: &'a str,
        known_hosts: &'a str,
    },
}

impl fmt::Debug for SourceGitCredential<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SourceGitCredential([REDACTED])")
    }
}

impl<'a> SourceDeliveryCredential<'a> {
    #[must_use]
    pub const fn token(token: &'a str) -> Self {
        Self {
            token,
            git: None,
            github_git_token: None,
            diagnostic_secrets: &[],
        }
    }

    #[must_use]
    pub const fn with_forge_token(mut self, token: &'a str) -> Self {
        self.token = token;
        self
    }

    /// Legacy GitHub Git authority remains separate from another forge's API token.
    #[must_use]
    pub const fn with_github_git_token(mut self, token: &'a str) -> Self {
        self.github_git_token = Some(token);
        self
    }

    #[must_use]
    pub const fn github_git_token(self) -> Option<&'a str> {
        self.github_git_token
    }

    #[must_use]
    pub const fn with_git(mut self, credential: SourceGitCredential<'a>) -> Self {
        self.git = Some(credential);
        self
    }

    #[must_use]
    pub const fn git(self) -> Option<SourceGitCredential<'a>> {
        self.git
    }

    /// Redaction-only material from the host; never executable authentication authority.
    pub(crate) const fn with_diagnostic_secrets(mut self, secrets: &'a [String]) -> Self {
        self.diagnostic_secrets = secrets;
        self
    }

    pub(crate) const fn diagnostic_secrets(self) -> &'a [String] {
        self.diagnostic_secrets
    }

    #[must_use]
    pub fn expose(self) -> &'a str {
        self.token
    }
}

impl fmt::Debug for SourceDeliveryCredential<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SourceDeliveryCredential([REDACTED])")
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourcePushRequest {
    pub workspace: PathBuf,
    pub target: DeliveryTarget,
    pub head_branch: String,
    pub head_revision: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceReviewRequest {
    /// An owned review is refreshed by identity rather than rediscovered from branch history.
    pub known_review: Option<SourceReviewReceipt>,
    /// Unbound lineage recovery may discover terminal reviews; fresh local runs select active ones.
    pub include_terminal_reviews: bool,
    pub target: DeliveryTarget,
    pub head_branch: String,
    pub head_revision: String,
    pub title: String,
    pub description: String,
    pub source_issue: Option<SourceDeliveryIssue>,
    /// Delivery-generated lines linking an issue outside `source_issue`, placed after the
    /// description in the generated section, for example `Closes acme/api#12` or `Issue: <url>`.
    pub issue_link: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceDeliveryIssue {
    pub number: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceReviewReceipt {
    pub review_id: String,
    pub repository: String,
    pub target_branch: String,
    pub head_branch: String,
    pub head_revision: String,
}

/// Canonical, adapter-owned links for an identity-validated review.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceReviewLinks {
    pub url: String,
    pub commit_url: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SourceChecks {
    NotRequired,
    Pending,
    Passed,
    Failed { diagnostic: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SourceReviewState {
    Open { checks: SourceChecks },
    Merged { merge_revision: String },
    Conflict,
    Closed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceReviewObservation {
    pub review_id: String,
    pub repository: String,
    pub target_branch: String,
    pub head_branch: String,
    pub head_revision: String,
    pub state: SourceReviewState,
    pub pull_request_ready: bool,
    /// Fresh forge policy requires a branch update independently of the current head's CI.
    pub head_update_required: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceReviewFeedback {
    pub items: Vec<SourceReviewFeedbackItem>,
    /// Unresolved conversations, including those that cannot authorize agent repair.
    pub conversations: Vec<SourceReviewConversation>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceReviewConversation {
    pub id: String,
    pub version: String,
    pub authorized: bool,
}

/// Worker-authored dispositions passed to delivery only after independent review.
#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SourceReviewResponse {
    pub thread_id: String,
    pub version: String,
    pub disposition: SourceReviewDisposition,
    pub response: String,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceReviewDisposition {
    Addressed,
    Declined,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceReviewResolution {
    Resolved,
    Changed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceReviewFeedbackItem {
    pub key: String,
    pub version: String,
    pub author: String,
    pub location: Option<String>,
    pub body: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceConflictRequest {
    pub workspace: PathBuf,
    pub review: SourceReviewReceipt,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceConflictMaterialization {
    pub target_revision: String,
    pub conflicted_paths: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SourceConflictOutcome {
    Materialized(SourceConflictMaterialization),
    Integrated {
        target_revision: String,
        diagnostic: String,
    },
    ObservationChanged,
}

/// Host-owned durable receipt writer. An acknowledged return permits the next forge effect.
/// This capability is never exposed to agent output or forge credentials.
#[async_trait]
pub trait SourceReviewCheckpoint: Send + Sync {
    async fn retain(&self, state: serde_json::Value) -> Result<(), SourceDeliveryError>;
}

pub struct SourceReviewResolutionRequest<'a> {
    pub review: &'a SourceReviewReceipt,
    pub response: &'a SourceReviewResponse,
    pub checkpoint: &'a dyn SourceReviewCheckpoint,
}

#[cfg(test)]
#[path = "delivery_tests.rs"]
mod tests;
#[cfg(test)]
pub(crate) use tests::{TestReviewCheckpoint, RefuseReviewCheckpoint, RecordingReviewCheckpoint};

/// Target-owned, bounded source-provider effects. Implementations must bound every network operation.
#[async_trait]
pub trait SourceDeliveryAuthority: Send + Sync {
    /// One read-only authenticated observation of project access and supported server version.
    /// A stop request ends it early after confirming cleanup of any process it started. A stopped
    /// observation is an error and never proves access.
    async fn check_access(
        &self,
        _repository: &str,
        _credential: SourceDeliveryCredential<'_>,
        _stopping: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Result<(), SourceDeliveryError> {
        Err(SourceDeliveryError::Unavailable)
    }

    /// Export owned, credential-free conversation receipts for the existing execution checkpoint.
    async fn review_conversation_state(
        &self,
    ) -> Result<Option<serde_json::Value>, SourceDeliveryError> {
        Ok(None)
    }

    /// Restore only host-recorded state, independently of current worker review responses.
    async fn restore_review_conversation_state(
        &self,
        _state: serde_json::Value,
    ) -> Result<(), SourceDeliveryError> {
        Err(SourceDeliveryError::Rejected)
    }

    /// Pure provider-owned formatting before a generated title becomes a delivery commit message.
    fn prepare_commit_message(&self, title: &str) -> String {
        title.to_owned()
    }

    /// Whether a review on this forge can close a GitHub.com issue with `Closes owner/repo#n`.
    fn links_github_com_issues(&self) -> bool {
        false
    }

    /// Pure presentation of a review already bound to this scoped authority.
    fn review_links(
        &self,
        _review: &SourceReviewReceipt,
    ) -> Result<Option<SourceReviewLinks>, SourceDeliveryError> {
        Ok(None)
    }

    /// Registry identity for public delivery observations. Plain Git has no forge.
    fn forge_provider(&self) -> Option<&'static str> {
        None
    }

    /// One provider-owned API credential field. Git-only providers require no forge credential.
    fn forge_credential_field(&self) -> Option<&'static str> {
        None
    }

    /// Observes the bound PR and branch without committing, pushing, or changing metadata.
    async fn observe_delivery(
        &self,
        request: SourceDeliveryRead<'_>,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceDeliverySnapshot, SourceDeliveryError>;

    /// Observes the authenticated target and finds its unique comparison base with the
    /// candidate. This may fetch objects but cannot change the branch, index, or worktree.
    async fn observe_review_base(
        &self,
        workspace: &std::path::Path,
        target: &DeliveryTarget,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<Option<String>, SourceDeliveryError>;

    /// Fetches the observed head and preserves local work while reconciling its published ancestry.
    async fn reconcile_delivery_head(
        &self,
        request: SourceHeadReconciliation<'_>,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReconciliationOutcome, SourceDeliveryError>;

    async fn push_branch(
        &self,
        request: &SourcePushRequest,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<(), SourceDeliveryError>;

    /// Opens the review or updates the existing run-stable review after an authored loop revisit.
    async fn open_or_update_review(
        &self,
        request: &SourceReviewRequest,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReviewReceipt, SourceDeliveryError>;

    async fn inspect_review(
        &self,
        review: &SourceReviewReceipt,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReviewObservation, SourceDeliveryError>;

    /// Queue membership sampled alongside the review for this exact head, when known.
    /// A pending check or a project with a merge queue enabled does not establish membership.
    async fn inspect_review_with_queue(
        &self,
        review: &SourceReviewReceipt,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<(SourceReviewObservation, Option<bool>), SourceDeliveryError> {
        self.inspect_review(review, credential)
            .await
            .map(|observation| (observation, None))
    }

    /// Reads every actionable review surface behind one stable review/head identity fence.
    /// Return only feedback authorized by the forge on the bound repository.
    /// Authorization is provider-owned and rechecked per inspection, with stable author identity.
    /// Confirmed insufficient access is ignored; incomplete or failed lookups fail the read.
    /// Acknowledge changed retained conversation receipts before returning, including partial
    /// settlement on a forge error; failed acknowledgement prevents delivery from continuing.
    async fn inspect_review_feedback(
        &self,
        _review: &SourceReviewReceipt,
        _credential: SourceDeliveryCredential<'_>,
        _checkpoint: &dyn crate::source_code_provider::SourceReviewCheckpoint,
    ) -> Result<SourceReviewFeedback, SourceDeliveryError> {
        Ok(SourceReviewFeedback {
            items: Vec::new(),
            conversations: Vec::new(),
        })
    }

    /// Responds to and resolves exactly one verified, unchanged, authorized conversation.
    /// Await the host checkpoint after recording the exact posted reply and before resolution;
    /// checkpoint settlement before allowing delivery to continue.
    /// Recheck identity/revision before publication and confirm resolution with the forge.
    /// Retain pending effects across interrupted calls; retries must reconcile their exact
    /// reply and revision even when the conversation already reports resolved. Feedback and
    /// merge reads must recheck retained revisions, including confirmed resolutions from earlier
    /// repairs, independently of the latest response array before omitting a resolved conversation.
    async fn resolve_review_conversation(
        &self,
        _request: SourceReviewResolutionRequest<'_>,
        _credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReviewResolution, SourceDeliveryError> {
        Err(SourceDeliveryError::Rejected)
    }

    /// Requests provider-native integration after the provider reports its merge policy ready.
    /// Acceptance is not proof; only a later merged observation confirms success.
    /// Acknowledge conversation reconciliation before requesting any merge effect.
    async fn request_merge(
        &self,
        review: &SourceReviewReceipt,
        credential: SourceDeliveryCredential<'_>,
        _checkpoint: &dyn crate::source_code_provider::SourceReviewCheckpoint,
    ) -> Result<SourceMergeRequestOutcome, SourceDeliveryError>;

    /// Reports a confirmed queue admission separately from generic merge acceptance.
    /// A false flag gives no evidence about queue membership.
    async fn request_merge_with_queue(
        &self,
        review: &SourceReviewReceipt,
        credential: SourceDeliveryCredential<'_>,
        checkpoint: &dyn crate::source_code_provider::SourceReviewCheckpoint,
    ) -> Result<(SourceMergeRequestOutcome, bool), SourceDeliveryError> {
        self.request_merge(review, credential, checkpoint)
            .await
            .map(|outcome| (outcome, false))
    }

    /// Confirms that no deferred merge can race a repair/error handoff, or reports an exact merge.
    /// The default is valid only for authorities that never leave autonomous merge effects.
    /// Authorities with queues or deferred auto-merge must override and confirm withdrawal.
    async fn withdraw_merge_request(
        &self,
        _review: &SourceReviewReceipt,
        _credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceMergeWithdrawal, SourceDeliveryError> {
        Ok(SourceMergeWithdrawal::Withdrawn)
    }

    /// Advances a stale non-queue review head through one provider-authorized CAS transition.
    async fn update_review_head(
        &self,
        _workspace: &std::path::Path,
        _review: &SourceReviewReceipt,
        _credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceHeadUpdateOutcome, SourceDeliveryError> {
        Ok(SourceHeadUpdateOutcome::Pending)
    }

    /// Prepares a forge-required update. Providers that can authenticate the target and
    /// integrate it in the workspace should return that result before any source-ref update.
    async fn prepare_review_head(
        &self,
        workspace: &std::path::Path,
        review: &SourceReviewReceipt,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceHeadUpdateOutcome, SourceDeliveryError> {
        self.update_review_head(workspace, review, credential).await
    }

    /// Settles only a previously dispatched head mutation, without starting a new update.
    /// Only its validated CAS receipt may grant withdrawal authority for a different head.
    async fn settle_review_head_update(
        &self,
        _previous: &SourceReviewReceipt,
    ) -> Result<Option<SourceReviewReceipt>, SourceDeliveryError> {
        Ok(None)
    }

    /// Adopts one provider-authorized review-head transition in the local workspace.
    /// Existing authorities that adopt before returning `Updated` may use this no-op default.
    async fn synchronize_review_head(
        &self,
        _request: SourceHeadSynchronization<'_>,
        _credential: SourceDeliveryCredential<'_>,
    ) -> Result<(), SourceDeliveryError> {
        Ok(())
    }

    /// Fetches and integrates the exact current target revision without exposing credentials to
    /// an agent. A materialized conflict must remain in the workspace; a changed observation must
    /// leave the original review head clean so delivery can re-observe GitHub.
    async fn materialize_merge_conflict(
        &self,
        _request: &SourceConflictRequest,
        _credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceConflictOutcome, SourceDeliveryError> {
        Err(SourceDeliveryError::Rejected)
    }
}

#[derive(Clone, Copy)]
pub struct SourceHeadSynchronization<'a> {
    pub workspace: &'a std::path::Path,
    pub previous: &'a SourceReviewReceipt,
    pub updated: &'a SourceReviewReceipt,
}

impl SourceReviewReceipt {
    pub(crate) fn observation(&self, state: SourceReviewState) -> SourceReviewObservation {
        self.observation_with_readiness(state, false, false)
    }

    pub(crate) fn observation_with_readiness(
        &self,
        state: SourceReviewState,
        pull_request_ready: bool,
        head_update_required: bool,
    ) -> SourceReviewObservation {
        SourceReviewObservation {
            review_id: self.review_id.clone(),
            repository: self.repository.clone(),
            target_branch: self.target_branch.clone(),
            head_branch: self.head_branch.clone(),
            head_revision: self.head_revision.clone(),
            state,
            pull_request_ready,
            head_update_required,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SourceMergeRequestOutcome {
    /// A fresh authoritative read confirmed an unresolved review conversation.
    ReviewBlocked,
    Accepted,
    Pending,
    HeadUpdateRequired,
    Conflict,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SourceMergeWithdrawal {
    Withdrawn,
    Merged { merge_revision: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SourceHeadUpdateOutcome {
    Updated(SourceReviewReceipt),
    Reconciled(SourceConflictOutcome),
    Pending,
    Conflict,
}

/// Identity-constrained read before any delivery mutation.
#[derive(Clone, Copy)]
pub struct SourceDeliveryRead<'a> {
    pub include_terminal_reviews: bool,
    pub target: &'a DeliveryTarget,
    pub head_branch: &'a str,
    pub known_review: Option<&'a SourceReviewReceipt>,
    pub include_review: bool,
}

impl SourceReviewRequest {
    pub(crate) fn review_read(&self) -> SourceDeliveryRead<'_> {
        SourceDeliveryRead {
            target: &self.target,
            head_branch: &self.head_branch,
            known_review: self.known_review.as_ref(),
            include_review: true,
            include_terminal_reviews: self.include_terminal_reviews,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceDeliverySnapshot {
    pub review: Option<SourceReviewObservation>,
    pub head_revision: Option<String>,
}

#[derive(Clone, Copy)]
pub struct SourceHeadReconciliation<'a> {
    /// Local delivery may publish only a fast-forward of the existing remote branch.
    pub require_fast_forward: bool,
    pub workspace: &'a std::path::Path,
    pub published: &'a SourceReviewReceipt,
    pub observed: &'a SourceReviewReceipt,
    pub commit_message: &'a str,
    pub authorized_update: bool,
    pub adopting_existing: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SourceReconciliationOutcome {
    Unchanged,
    Adopted,
    NeedsWork(String),
    Refused(String),
}

pub(crate) fn valid_delivery_repository(value: &str) -> bool {
    !value.is_empty() && value.len() <= 2048 && !value.chars().any(char::is_control)
}

pub(crate) fn valid_git_branch(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value.starts_with('-')
        && !value.contains("..")
        && !value.ends_with('.')
        && !value.ends_with('/')
        && !value.bytes().any(|byte| {
            byte.is_ascii_control()
                || byte.is_ascii_whitespace()
                || matches!(byte, b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\')
        })
}

pub(crate) fn valid_git_revision(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

pub(crate) const DELIVERY_GENERATED_BODY_START: &str =
    "<!-- zeroshot-delivery:generated:v1:start -->";
pub(crate) const DELIVERY_GENERATED_BODY_END: &str = "<!-- zeroshot-delivery:generated:v1:end -->";

pub(crate) fn valid_delivery_description(description: &str) -> bool {
    !description.contains(DELIVERY_GENERATED_BODY_START)
        && !description.contains(DELIVERY_GENERATED_BODY_END)
}

impl SourceReviewReceipt {
    /// Build the returned identity only after the provider allocates or rediscovers a review ID.
    #[must_use]
    pub fn for_request(request: &SourceReviewRequest, review_id: impl Into<String>) -> Self {
        Self {
            review_id: review_id.into(),
            repository: request.target.repository.clone(),
            target_branch: request.target.target_branch.clone(),
            head_branch: request.head_branch.clone(),
            head_revision: request.head_revision.clone(),
        }
    }
}
