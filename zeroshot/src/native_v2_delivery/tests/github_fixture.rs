use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use async_trait::async_trait;
use openengine_cluster_testkit::assertions::AssertValue;

use super::*;

#[derive(Clone, Copy, Debug)]
pub(in crate::native_v2_delivery) enum Script {
    NoCi,
    Queued,
    QueuedWithdrawalFails,
    QueuedFeedbackWithdrawalFails,
    QueuedMergeRace,
    QueuedWithdrawalCleanup,
    QueuedWithdrawalCredentialExpires,
    QueuedInvalidMergeRevision,
    Feedback,
    FeedbackReadTransient,
    FeedbackTooLarge,
    PushRejected,
    PushNonFastForward,
    PolicyForbidden,
    PolicySchemaInvalid,
    PreflightClosed,
    HistoricalClosed,
    PreflightMerged,
    PreflightRefusedAfterTransientRead,
    InspectFailed,
    MergeFailed,
    CiFailed,
    ReconcileCompletesThenUnavailable,
    TargetIntegrationResponseLost,
    TargetDeferred,
    TargetUnavailable,
    TargetIntegrationThenDeferred,
    LaterTargetIntegrationFails,
    ConflictMaterializationFailsAfterMutation,
    LargeCiDiagnostic,
    Conflict,
    ConflictAtMerge,
    RegistrationRace,
    MultipleRegistrationWaves,
    DeferredMerge,
    StrictBehind,
    HeadAdoptionRace,
    HeadAdoptionAfterRepair,
    HeadAdoptionRejected,
    HeadAdoptionUnavailable,
    HeadRecoveryClosed,
    HeadRecoveryMerged,
    HeadRecoveryReviewMissing,
    HeadUpdateConflict,
    HeadUpdateIdentityMismatch,
    HeadUpdatePending,
    HeadUpdateResponseLost,
    HeadUpdateUnavailable,
    HeadUpdatePermanentFailure,
    RepeatedBehind,
    ProtectedBranch,
    ReviewSyncRace,
    CiFailsThenMerges,
    ConversationThenCiRepair,
    ConflictThenMerges,
    StaleConflictThenMerges,
    NeverConfirmsMerge,
    InvalidReviewObservation,
    PendingReadiness,
    ReviewIdentityMismatch,
    TerminalClosed,
    CredentialExpires,
    ReviewSyncCredentialExpires,
}

pub(in crate::native_v2_delivery) struct FakeGitHub {
    pub(super) commit_message_authority: Option<Arc<dyn SourceDeliveryAuthority>>,
    pub(super) feedback_authority: Option<(tokio::sync::Mutex<GhCliDeliveryAuthority>, PathBuf)>,
    pub(super) policy_authority: Option<GhCliDeliveryAuthority>,
    pub(super) observation_authority: Option<GhCliDeliveryAuthority>,
    pub(super) head_update_authority: Option<GhCliDeliveryAuthority>,
    pub(super) review_sync_authority: Option<GhCliDeliveryAuthority>,
    remote: PathBuf,
    script: Script,
    pub(super) pushed: AtomicBool,
    pub(super) closed: AtomicBool,
    merge_requested: AtomicBool,
    pub(super) merge_requests: AtomicUsize,
    pub(in crate::native_v2_delivery) queue_live: AtomicBool,
    pub(super) withdrawal_allowed: AtomicBool,
    pub(in crate::native_v2_delivery) withdrawn_reviews: Mutex<Vec<SourceReviewReceipt>>,
    pub(super) head_updates: AtomicUsize,
    pub(super) head_sync_attempts: AtomicUsize,
    pub(super) inspections: AtomicUsize,
    pub(super) feedback_reads: AtomicUsize,
    pub(super) delivery_reads: AtomicUsize,
    pub(super) delivery_read_branches: Mutex<Vec<String>>,
    pub(super) delivery_read_reviews: Mutex<Vec<Option<String>>>,
    pub(super) reviews: Mutex<Vec<SourceReviewRequest>>,
    pub(super) review_sync_attempts: AtomicUsize,
    pub(super) reject_review_sync: AtomicBool,
    pub(super) conflict_materializations: AtomicUsize,
    pub(super) target_reconciliations: AtomicUsize,
}

impl FakeGitHub {
    pub(in crate::native_v2_delivery) fn new(remote: PathBuf, script: Script) -> Self {
        Self {
            commit_message_authority: None,
            feedback_authority: None,
            policy_authority: None,
            observation_authority: None,
            head_update_authority: None,
            review_sync_authority: None,
            remote,
            script,
            pushed: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            merge_requested: AtomicBool::new(false),
            merge_requests: AtomicUsize::new(0),
            queue_live: AtomicBool::new(false),
            withdrawal_allowed: AtomicBool::new(!matches!(
                script,
                Script::QueuedWithdrawalFails | Script::QueuedFeedbackWithdrawalFails
            )),
            withdrawn_reviews: Mutex::new(Vec::new()),
            head_updates: AtomicUsize::new(0),
            head_sync_attempts: AtomicUsize::new(0),
            inspections: AtomicUsize::new(0),
            feedback_reads: AtomicUsize::new(0),
            delivery_reads: AtomicUsize::new(0),
            delivery_read_branches: Mutex::new(Vec::new()),
            delivery_read_reviews: Mutex::new(Vec::new()),
            reviews: Mutex::new(Vec::new()),
            review_sync_attempts: AtomicUsize::new(0),
            reject_review_sync: AtomicBool::new(false),
            conflict_materializations: AtomicUsize::new(0),
            target_reconciliations: AtomicUsize::new(0),
        }
    }

    fn review_state(&self, inspection: usize) -> SourceReviewState {
        match self.script {
            Script::NoCi
            | Script::Queued
            | Script::QueuedFeedbackWithdrawalFails
            | Script::QueuedWithdrawalFails
            | Script::QueuedMergeRace
            | Script::QueuedWithdrawalCleanup
            | Script::QueuedWithdrawalCredentialExpires
            | Script::QueuedInvalidMergeRevision
            | Script::Feedback
            | Script::FeedbackReadTransient
            | Script::FeedbackTooLarge
            | Script::TargetIntegrationResponseLost
            | Script::TargetDeferred
            | Script::TargetIntegrationThenDeferred
            | Script::LaterTargetIntegrationFails
            | Script::CredentialExpires
            | Script::ReviewSyncRace
            | Script::PolicyForbidden
            | Script::PolicySchemaInvalid
            | Script::PreflightClosed
            | Script::HistoricalClosed
            | Script::PreflightMerged
            | Script::PreflightRefusedAfterTransientRead
            | Script::InspectFailed
            | Script::InvalidReviewObservation
            | Script::MergeFailed
            | Script::ReviewIdentityMismatch => self.no_ci_state(),
            Script::ReviewSyncCredentialExpires => self.no_ci_state(),
            Script::RegistrationRace => self.registration_race_state(inspection),
            Script::MultipleRegistrationWaves => self.multiple_registration_waves_state(inspection),
            Script::CiFailsThenMerges => self.ci_repair_state(inspection),
            Script::ConversationThenCiRepair => self.ci_repair_state(inspection.saturating_sub(1)),
            Script::ConflictThenMerges | Script::StaleConflictThenMerges => {
                self.conflict_repair_state()
            }
            Script::PendingReadiness => open_review(SourceChecks::Pending),
            Script::TerminalClosed => SourceReviewState::Closed,
            _ => self.static_review_state(),
        }
    }

    fn static_review_state(&self) -> SourceReviewState {
        if self.exercises_head_update() || matches!(self.script, Script::RepeatedBehind) {
            return self.no_ci_state();
        }
        match self.script {
            Script::CiFailed | Script::ReconcileCompletesThenUnavailable => {
                open_review(failed_checks())
            }
            Script::LargeCiDiagnostic => open_review(SourceChecks::Failed {
                diagnostic: "failed check: build\n".to_owned() + &"λ🦀".repeat(20_000),
            }),
            Script::Conflict | Script::ConflictMaterializationFailsAfterMutation => {
                SourceReviewState::Conflict
            }
            Script::ConflictAtMerge => open_review(SourceChecks::NotRequired),
            Script::DeferredMerge => self.no_ci_state(),
            Script::ProtectedBranch | Script::NeverConfirmsMerge => {
                open_review(SourceChecks::Passed)
            }
            _ => open_review(SourceChecks::Pending),
        }
    }

    fn queues_merge(&self) -> bool {
        matches!(
            self.script,
            Script::Queued
                | Script::QueuedWithdrawalFails
                | Script::QueuedFeedbackWithdrawalFails
                | Script::QueuedMergeRace
                | Script::QueuedWithdrawalCleanup
                | Script::QueuedWithdrawalCredentialExpires
                | Script::QueuedInvalidMergeRevision
        )
    }

    fn no_ci_state(&self) -> SourceReviewState {
        if self.queues_merge() {
            return open_review(if self.queue_live.load(Ordering::SeqCst) {
                SourceChecks::Pending
            } else {
                SourceChecks::NotRequired
            });
        }
        if self.merge_requested.load(Ordering::SeqCst) {
            merged_review()
        } else {
            open_review(SourceChecks::NotRequired)
        }
    }

    fn ci_repair_state(&self, inspection: usize) -> SourceReviewState {
        if inspection == 1 {
            return open_review(failed_checks());
        }
        if self.merge_requested.load(Ordering::SeqCst) {
            merged_review()
        } else {
            open_review(SourceChecks::Passed)
        }
    }

    fn conflict_repair_state(&self) -> SourceReviewState {
        if self.conflict_materializations.load(Ordering::SeqCst) == 0 {
            SourceReviewState::Conflict
        } else {
            self.no_ci_state()
        }
    }

    fn registration_race_state(&self, inspection: usize) -> SourceReviewState {
        if self.merge_requested.load(Ordering::SeqCst) {
            merged_review()
        } else if inspection == 1 {
            open_review(SourceChecks::NotRequired)
        } else {
            open_review(SourceChecks::Passed)
        }
    }

    fn multiple_registration_waves_state(&self, inspection: usize) -> SourceReviewState {
        if self.merge_requested.load(Ordering::SeqCst) {
            merged_review()
        } else if matches!(inspection, 2 | 4) {
            open_review(SourceChecks::Pending)
        } else {
            open_review(SourceChecks::Passed)
        }
    }

    fn merge_is_pending(&self) -> bool {
        let requests = self.merge_requests.load(Ordering::SeqCst);
        match self.script {
            Script::ProtectedBranch => true,
            Script::DeferredMerge => requests <= 4,
            Script::RegistrationRace => requests == 1,
            Script::MultipleRegistrationWaves => requests <= 2,
            _ => false,
        }
    }

    fn uses_refreshed_credential(&self) -> bool {
        matches!(
            self.script,
            Script::CredentialExpires | Script::ReviewSyncCredentialExpires
        )
    }

    fn exercises_head_update(&self) -> bool {
        matches!(
            self.script,
            Script::StrictBehind
                | Script::HeadAdoptionRace
                | Script::HeadAdoptionAfterRepair
                | Script::HeadAdoptionRejected
                | Script::HeadAdoptionUnavailable
                | Script::HeadRecoveryClosed
                | Script::HeadRecoveryMerged
                | Script::HeadRecoveryReviewMissing
                | Script::HeadUpdateConflict
                | Script::HeadUpdateIdentityMismatch
                | Script::HeadUpdatePending
                | Script::HeadUpdateResponseLost
                | Script::HeadUpdateUnavailable
                | Script::HeadUpdatePermanentFailure
        )
    }

    fn immediate_head_update_outcome(
        &self,
    ) -> Option<Result<SourceHeadUpdateOutcome, SourceDeliveryError>> {
        match self.script {
            Script::HeadUpdatePending => Some(Ok(SourceHeadUpdateOutcome::Pending)),
            Script::HeadUpdatePermanentFailure => Some(Err(SourceDeliveryError::api(
                Some(422),
                format!(
                    "branch update rejected test-token {}",
                    git_auth::encode_basic_credential("test-token")
                ),
            ))),
            Script::HeadUpdateConflict => Some(Ok(SourceHeadUpdateOutcome::Conflict)),
            Script::HeadUpdateUnavailable
            | Script::HeadRecoveryReviewMissing
            | Script::HeadRecoveryClosed
            | Script::HeadRecoveryMerged => Some(Err(SourceDeliveryError::Unavailable)),
            _ => None,
        }
    }

    pub(super) fn review_requests(&self) -> MutexGuard<'_, Vec<SourceReviewRequest>> {
        self.reviews.lock().assert_value_with("review request lock")
    }
}

pub(super) fn delivery_harness(script: Script) -> (TempRepo, Arc<FakeGitHub>) {
    let repo = TempRepo::delivery();
    let authority = Arc::new(FakeGitHub::new(repo.remote.clone(), script));
    (repo, authority)
}

fn advance_conflicting_target(remote: &Path) {
    let root = remote.parent().assert_value();
    let target = root.join("conflicting-target");
    git(
        root,
        &[
            "clone",
            remote.to_str().assert_value(),
            target.to_str().assert_value(),
        ],
    );
    fs::write(target.join("result.txt"), "target\n").assert_value();
    git(&target, &["add", "result.txt"]);
    git(
        &target,
        &[
            "-c",
            "user.name=Target",
            "-c",
            "user.email=target@example.invalid",
            "commit",
            "--no-verify",
            "--message",
            "advance target",
        ],
    );
    git(&target, &["push", "origin", "main"]);
}

fn merged_review() -> SourceReviewState {
    SourceReviewState::Merged {
        merge_revision: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned(),
    }
}

fn open_review(checks: SourceChecks) -> SourceReviewState {
    SourceReviewState::Open { checks }
}

fn failed_checks() -> SourceChecks {
    SourceChecks::Failed {
        diagnostic: "Required CI checks failed:\n- hidden policy concluded failure".to_owned(),
    }
}

#[async_trait]
impl SourceDeliveryAuthority for FakeGitHub {
    fn forge_provider(&self) -> Option<&'static str> {
        Some(crate::source_code_provider::adapters::core::GITHUB_PROVIDER_ID)
    }

    async fn review_conversation_state(&self) -> Result<Option<Value>, SourceDeliveryError> {
        match &self.feedback_authority {
            Some((authority, _)) => authority.lock().await.review_conversation_state().await,
            None => Ok(None),
        }
    }
    async fn restore_review_conversation_state(
        &self,
        state: Value,
    ) -> Result<(), SourceDeliveryError> {
        self.feedback_authority
            .as_ref()
            .ok_or(SourceDeliveryError::Rejected)?
            .0
            .lock()
            .await
            .restore_review_conversation_state(state)
            .await
    }

    fn prepare_commit_message(&self, title: &str) -> String {
        self.commit_message_authority.as_ref().map_or_else(
            || title.to_owned(),
            |authority| authority.prepare_commit_message(title),
        )
    }

    fn forge_credential_field(&self) -> Option<&'static str> {
        Some(GITHUB_TOKEN_ENV)
    }
    async fn observe_delivery(
        &self,
        request: SourceDeliveryRead<'_>,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceDeliverySnapshot, SourceDeliveryError> {
        let read = self.delivery_reads.fetch_add(1, Ordering::SeqCst);
        self.delivery_read_reviews
            .lock()
            .assert_value()
            .push(request.known_review.map(|review| review.review_id.clone()));
        self.delivery_read_branches
            .lock()
            .assert_value()
            .push(request.head_branch.to_owned());
        if let Some(authority) = &self.observation_authority {
            return authority.observe_delivery(request, credential).await;
        }
        if matches!(self.script, Script::PreflightRefusedAfterTransientRead) && read == 0 {
            return Err(SourceDeliveryError::Unavailable);
        }
        let output = tokio::process::Command::new("/usr/bin/git")
            .arg("-C")
            .arg(&self.remote)
            .args([
                "rev-parse",
                "--verify",
                &format!("refs/heads/{}", request.head_branch),
            ])
            .output()
            .await
            .assert_value();
        let head_revision = output.status.success().then(|| {
            String::from_utf8(output.stdout)
                .assert_value()
                .trim()
                .to_owned()
        });
        let historical = matches!(self.script, Script::HistoricalClosed)
            && request.include_review
            && (request.known_review.is_none() && request.include_terminal_reviews
                || request
                    .known_review
                    .is_some_and(|review| review.review_id == "1"));
        let review = head_revision.as_ref().and_then(|head| {
            if historical {
                return Some(
                    SourceReviewReceipt {
                        review_id: "1".to_owned(),
                        repository: request.target.repository.clone(),
                        target_branch: request.target.target_branch.clone(),
                        head_branch: request.head_branch.to_owned(),
                        head_revision: head.clone(),
                    }
                    .observation(SourceReviewState::Closed),
                );
            }
            if matches!(self.script, Script::HeadRecoveryReviewMissing) {
                return None;
            }
            let reviews = self.reviews.lock().assert_value();
            if self.closed.load(Ordering::SeqCst)
                && !request.include_terminal_reviews
                && request.known_review.is_none()
            {
                return None;
            }
            let request = reviews.last()?;
            let state = if self.closed.load(Ordering::SeqCst) {
                SourceReviewState::Closed
            } else {
                match self.script {
                    Script::HeadRecoveryClosed => SourceReviewState::Closed,
                    Script::HeadRecoveryMerged => merged_review(),
                    Script::PreflightClosed => SourceReviewState::Closed,
                    Script::PreflightMerged => merged_review(),
                    _ => self.no_ci_state(),
                }
            };
            Some(
                SourceReviewReceipt {
                    review_id: "17".to_owned(),
                    repository: request.target.repository.clone(),
                    target_branch: request.target.target_branch.clone(),
                    head_branch: request.head_branch.clone(),
                    head_revision: head.clone(),
                }
                .observation(state),
            )
        });
        Ok(SourceDeliverySnapshot {
            review,
            head_revision,
        })
    }

    async fn reconcile_delivery_target(
        &self,
        request: SourceTargetReconciliation<'_>,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceTargetIntegration, SourceDeliveryError> {
        let attempt = self.target_reconciliations.fetch_add(1, Ordering::SeqCst);
        if matches!(self.script, Script::TargetUnavailable) {
            return Err(SourceDeliveryError::Unavailable);
        }
        if matches!(self.script, Script::TargetDeferred)
            || matches!(self.script, Script::TargetIntegrationThenDeferred) && attempt > 0
        {
            return Ok(SourceTargetIntegration::Deferred);
        }
        let authority = crate::native_v2_candidate::test_support::local_delivery_authority(
            request.workspace,
            &self.remote,
        );
        let result = authority
            .reconcile_delivery_target(request, credential)
            .await?;
        if matches!(
            self.script,
            Script::TargetIntegrationResponseLost | Script::TargetIntegrationThenDeferred
        ) && attempt == 0
        {
            assert!(matches!(
                result,
                SourceTargetIntegration::Integrated {
                    outcome: SourceReconciliationOutcome::NeedsWork(_),
                    ..
                }
            ));
            return Err(SourceDeliveryError::api(
                Some(503),
                "target integration completed but confirmation was unavailable",
            ));
        }
        if matches!(self.script, Script::LaterTargetIntegrationFails) && attempt == 1 {
            assert!(matches!(
                result,
                SourceTargetIntegration::Integrated {
                    outcome: SourceReconciliationOutcome::NeedsWork(_),
                    ..
                }
            ));
            return Err(SourceDeliveryError::repairable(
                "target integration completed but its response was malformed",
            ));
        }
        Ok(result)
    }

    async fn reconcile_delivery_head(
        &self,
        request: SourceHeadReconciliation<'_>,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReconciliationOutcome, SourceDeliveryError> {
        if matches!(self.script, Script::PreflightRefusedAfterTransientRead)
            && request.published.head_revision != request.observed.head_revision
        {
            return Ok(SourceReconciliationOutcome::Refused(
                "the remote branch no longer has lineage-owned ancestry".to_owned(),
            ));
        }
        if matches!(self.script, Script::ReconcileCompletesThenUnavailable)
            && request.published.head_revision != request.observed.head_revision
        {
            let attempt = self.head_sync_attempts.fetch_add(1, Ordering::SeqCst);
            if attempt == 0 {
                git(
                    request.workspace,
                    &[
                        "fetch",
                        self.remote.to_str().assert_value(),
                        &request.observed.head_revision,
                    ],
                );
                git(
                    request.workspace,
                    &["merge", "--ff-only", &request.observed.head_revision],
                );
                return Err(SourceDeliveryError::api(
                    Some(503),
                    "operation completed but confirmation was unavailable",
                ));
            }
            return Ok(SourceReconciliationOutcome::Unchanged);
        }
        if request.published.head_revision == request.observed.head_revision {
            return Ok(SourceReconciliationOutcome::Unchanged);
        }
        self.synchronize_review_head(
            SourceHeadSynchronization {
                workspace: request.workspace,
                previous: request.published,
                updated: request.observed,
            },
            credential,
        )
        .await?;
        Ok(if request.authorized_update {
            SourceReconciliationOutcome::Adopted
        } else {
            SourceReconciliationOutcome::NeedsWork(
                "reconciled an observed remote update".to_owned(),
            )
        })
    }

    async fn push_branch(
        &self,
        request: &SourcePushRequest,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<(), SourceDeliveryError> {
        assert_eq!(credential.expose(), "test-token");
        if matches!(self.script, Script::PushNonFastForward) {
            let mut command = tokio::process::Command::new("/bin/sh");
            command.args(["-c", "printf '!\\tHEAD:refs/heads/feature/refused\\t[rejected] (fetch first)\\n'; exit 1"]);
            return Err(crate::native_v2_delivery::command::capture(
                &mut command,
                Duration::from_secs(1),
            )
            .await
            .and_then(GitCommandFailure::require_success)
            .expect_err("non-fast-forward")
            .into());
        }
        if matches!(self.script, Script::PushRejected) {
            let mut command = tokio::process::Command::new("/bin/sh");
            command.args([
                "-c",
                "printf '%s\\n' 'unfamiliar remote refusal: uploaded pack rejected' >&2; exit 1",
            ]);
            let failure = crate::native_v2_delivery::command::capture(
                &mut command,
                std::time::Duration::from_secs(1),
            )
            .await
            .and_then(GitCommandFailure::require_success)
            .expect_err("explicit Git command failure");
            return Err(failure.into());
        }
        if !push_succeeded(request, &self.remote).await {
            return Err(SourceDeliveryError::Rejected);
        }
        self.pushed.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn open_or_update_review(
        &self,
        request: &SourceReviewRequest,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReviewReceipt, SourceDeliveryError> {
        assert!(self.pushed.load(Ordering::SeqCst));
        if let Some(authority) = &self.review_sync_authority {
            return authority.open_or_update_review(request, credential).await;
        }
        let attempt = self.review_sync_attempts.fetch_add(1, Ordering::SeqCst) + 1;
        if self.reject_review_sync.load(Ordering::SeqCst) {
            return Err(SourceDeliveryError::api(
                Some(403),
                "Review update refused test-token",
            ));
        }
        if matches!(self.script, Script::ReviewSyncCredentialExpires)
            && credential.expose() == "test-token"
        {
            return Err(SourceDeliveryError::api(
                Some(401),
                "HTTP 401: bad credentials",
            ));
        }
        let expected = if matches!(self.script, Script::ReviewSyncCredentialExpires) {
            "refreshed-token"
        } else {
            "test-token"
        };
        assert_eq!(credential.expose(), expected);
        if matches!(self.script, Script::ReviewSyncRace) && attempt == 1 {
            return Err(SourceDeliveryError::api(
                Some(422),
                concat!(
                    "HTTP 422: validation failed; PullRequest head invalid ",
                    "pull request head revision is not visible"
                ),
            ));
        }
        self.reviews
            .lock()
            .assert_value_with("review request lock")
            .push(request.clone());
        let mut receipt = SourceReviewReceipt::for_request(request, "17");
        if matches!(self.script, Script::ReviewIdentityMismatch) {
            receipt.repository = "other/project".to_owned();
        }
        Ok(receipt)
    }

    async fn inspect_review(
        &self,
        review: &SourceReviewReceipt,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReviewObservation, SourceDeliveryError> {
        if let Some(authority) = &self.policy_authority {
            return authority.inspect_review(review, credential).await;
        }
        if matches!(self.script, Script::PolicyForbidden) {
            return Err(SourceDeliveryError::api(
                Some(403),
                "GraphQL: Resource not accessible by integration (HTTP 403)",
            ));
        }
        if matches!(self.script, Script::PolicySchemaInvalid) {
            return Err(SourceDeliveryError::api(
                None,
                "GitHub returned an invalid policy response: missing field `repository`",
            ));
        }
        if matches!(self.script, Script::InspectFailed) {
            return Err(SourceDeliveryError::api(
                Some(503),
                "remote inspection service returned an unfamiliar error",
            ));
        }
        let inspection = self.inspections.fetch_add(1, Ordering::SeqCst) + 1;
        if matches!(self.script, Script::CredentialExpires) && credential.expose() == "test-token" {
            return Err(SourceDeliveryError::api(Some(401), "Bad credentials"));
        }
        let expected = if self.uses_refreshed_credential() {
            "refreshed-token"
        } else {
            "test-token"
        };
        assert_eq!(credential.expose(), expected);
        let state = self.review_state(inspection);
        let mut observation = review.observation(state);
        if matches!(self.script, Script::InvalidReviewObservation) {
            observation.head_branch = "zeroshot/unowned-head".to_owned();
        }
        Ok(observation)
    }

    async fn inspect_review_with_queue(
        &self,
        review: &SourceReviewReceipt,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<(SourceReviewObservation, Option<bool>), SourceDeliveryError> {
        if let Some(authority) = &self.policy_authority {
            return authority
                .inspect_review_with_queue(review, credential)
                .await;
        }
        let observed = self.inspect_review(review, credential).await?;
        Ok((observed, Some(self.queue_live.load(Ordering::SeqCst))))
    }

    async fn inspect_review_feedback(
        &self,
        review: &SourceReviewReceipt,
        credential: SourceDeliveryCredential<'_>,
        checkpoint: &dyn crate::source_code_provider::SourceReviewCheckpoint,
    ) -> Result<SourceReviewFeedback, SourceDeliveryError> {
        let read = self.feedback_reads.fetch_add(1, Ordering::SeqCst);
        if let Some((authority, program)) = &self.feedback_authority {
            fs::write(format!("{}.review", program.display()), json!({
                "number":17,
                "base":{"ref":review.target_branch,"sha":"a".repeat(40),"repo":{"full_name":review.repository}},
                "head":{"ref":review.head_branch,"sha":review.head_revision,"repo":{"full_name":review.repository}},
            }).to_string()).assert_value();
            fs::write(format!("{}.conversations", program.display()), json!([{"data":{"repository":{
                "nameWithOwner":review.repository,"pullRequest":{
                    "number":17,"baseRefName":review.target_branch,"headRefName":review.head_branch,"headRefOid":review.head_revision,
                    "reviewThreads":{"totalCount":0,"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[]}
                }
            }}}]).to_string()).assert_value();
            return authority
                .lock()
                .await
                .inspect_review_feedback(review, credential, checkpoint)
                .await;
        }
        if matches!(self.script, Script::FeedbackReadTransient) && read == 0 {
            return Err(SourceDeliveryError::Unavailable);
        }
        let late_feedback = matches!(self.script, Script::QueuedFeedbackWithdrawalFails)
            && self.queue_live.load(Ordering::SeqCst);
        let items = (late_feedback
            || matches!(self.script, Script::Feedback | Script::FeedbackTooLarge))
        .then(|| SourceReviewFeedbackItem {
            key: "review_comment:41".to_owned(),
            version: "v1".to_owned(),
            author: "review-bot".to_owned(),
            location: Some("path=src/lib.rs line=7".to_owned()),
            body: if matches!(self.script, Script::FeedbackTooLarge) {
                "x".repeat(4 * 1024 * 1024 + 1)
            } else {
                "Handle the empty input before returning.".to_owned()
            },
        })
        .into_iter()
        .collect();
        Ok(SourceReviewFeedback {
            items,
            conversations: Vec::new(),
        })
    }

    async fn resolve_review_conversation(
        &self,
        request: SourceReviewResolutionRequest<'_>,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReviewResolution, SourceDeliveryError> {
        self.feedback_authority
            .as_ref()
            .ok_or(SourceDeliveryError::Rejected)?
            .0
            .lock()
            .await
            .resolve_review_conversation(request, credential)
            .await
    }

    async fn request_merge(
        &self,
        review: &SourceReviewReceipt,
        credential: SourceDeliveryCredential<'_>,
        checkpoint: &dyn crate::source_code_provider::SourceReviewCheckpoint,
    ) -> Result<SourceMergeRequestOutcome, SourceDeliveryError> {
        if let Some(authority) = &self.policy_authority {
            return authority
                .request_merge(review, credential, checkpoint)
                .await;
        }
        if matches!(self.script, Script::MergeFailed) {
            return Err(SourceDeliveryError::api(
                None,
                "remote merge service connection reset",
            ));
        }
        let expected = if self.uses_refreshed_credential() {
            "refreshed-token"
        } else {
            "test-token"
        };
        assert_eq!(credential.expose(), expected);
        self.merge_requests.fetch_add(1, Ordering::SeqCst);
        if matches!(self.script, Script::ConflictAtMerge) {
            return Ok(SourceMergeRequestOutcome::Conflict);
        }
        let updates = self.head_updates.load(Ordering::SeqCst);
        if (self.exercises_head_update() && updates == 0)
            || (matches!(self.script, Script::RepeatedBehind) && updates < 2)
        {
            return Ok(SourceMergeRequestOutcome::HeadUpdateRequired);
        }
        if self.merge_is_pending() {
            return Ok(SourceMergeRequestOutcome::Pending);
        }
        self.merge_requested.store(true, Ordering::SeqCst);
        if self.queues_merge() {
            self.queue_live.store(true, Ordering::SeqCst);
        }
        Ok(SourceMergeRequestOutcome::Accepted)
    }

    async fn request_merge_with_queue(
        &self,
        review: &SourceReviewReceipt,
        credential: SourceDeliveryCredential<'_>,
        checkpoint: &dyn crate::source_code_provider::SourceReviewCheckpoint,
    ) -> Result<(SourceMergeRequestOutcome, bool), SourceDeliveryError> {
        match self.policy_authority.as_ref() {
            Some(github) => {
                github
                    .request_merge_with_queue(review, credential, checkpoint)
                    .await
            }
            None => {
                let outcome = self.request_merge(review, credential, checkpoint).await?;
                Ok((outcome, self.queue_live.load(Ordering::SeqCst)))
            }
        }
    }

    async fn withdraw_merge_request(
        &self,
        review: &SourceReviewReceipt,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceMergeWithdrawal, SourceDeliveryError> {
        self.withdrawn_reviews.lock().unwrap().push(review.clone());
        if let Some(authority) = &self.policy_authority {
            return authority.withdraw_merge_request(review, credential).await;
        }
        if matches!(self.script, Script::PreflightMerged) {
            return Ok(SourceMergeWithdrawal::Merged {
                merge_revision: "c".repeat(40),
            });
        }
        if !self.queue_live.load(Ordering::SeqCst) {
            return Ok(SourceMergeWithdrawal::Withdrawn);
        }
        if matches!(self.script, Script::QueuedWithdrawalCredentialExpires)
            && credential.expose() != "refreshed-token"
        {
            return Err(SourceDeliveryError::api(Some(401), "expired test-token"));
        }
        if !self.withdrawal_allowed.load(Ordering::SeqCst) {
            return Err(SourceDeliveryError::api(
                Some(403),
                "Queue withdrawal rejected for test-token",
            ));
        }
        if matches!(self.script, Script::QueuedWithdrawalCleanup) {
            return Err(SourceDeliveryError::Command(Box::new(GitCommandFailure {
                command: "queue withdrawal".into(),
                working_directory: "private".into(),
                exit_status: None,
                stdout: String::new(),
                stderr: String::new(),
                stdout_truncated: false,
                stderr_truncated: false,
                context: "process cleanup is unconfirmed".into(),
                timed_out: false,
                cleanup_unconfirmed: true,
                classification: None,
            })));
        }
        self.queue_live.store(false, Ordering::SeqCst);
        if matches!(
            self.script,
            Script::QueuedMergeRace | Script::QueuedInvalidMergeRevision
        ) {
            return Ok(SourceMergeWithdrawal::Merged {
                merge_revision: if matches!(self.script, Script::QueuedInvalidMergeRevision) {
                    "invalid-remote-revision".to_owned()
                } else {
                    "c".repeat(40)
                },
            });
        }
        Ok(SourceMergeWithdrawal::Withdrawn)
    }

    async fn update_review_head(
        &self,
        workspace: &Path,
        review: &SourceReviewReceipt,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceHeadUpdateOutcome, SourceDeliveryError> {
        assert_eq!(credential.expose(), "test-token");
        if let Some(authority) = &self.head_update_authority {
            return authority
                .update_review_head(workspace, review, credential)
                .await;
        }
        if let Some(outcome) = self.immediate_head_update_outcome() {
            return outcome;
        }
        if !self.exercises_head_update() && !matches!(self.script, Script::RepeatedBehind) {
            return Ok(SourceHeadUpdateOutcome::Pending);
        }
        let status = tokio::process::Command::new("/usr/bin/git")
            .arg("-C")
            .arg(workspace)
            .args([
                "-c",
                "user.name=GitHub",
                "-c",
                "user.email=noreply@github.com",
                "commit",
                "--allow-empty",
                "--no-verify",
                "--message",
                "Merge branch 'main' into delivery branch",
            ])
            .status()
            .await
            .assert_value();
        if !status.success() {
            return Err(SourceDeliveryError::Rejected);
        }
        let output = tokio::process::Command::new("/usr/bin/git")
            .arg("-C")
            .arg(workspace)
            .args(["rev-parse", "HEAD"])
            .output()
            .await
            .assert_value();
        let head_revision = String::from_utf8(output.stdout)
            .assert_value()
            .trim()
            .to_owned();
        let status = tokio::process::Command::new("/usr/bin/git")
            .arg("-C")
            .arg(workspace)
            .arg("push")
            .arg(&self.remote)
            .arg(format!("HEAD:refs/heads/{}", review.head_branch))
            .status()
            .await
            .assert_value();
        if !status.success() {
            return Err(SourceDeliveryError::Rejected);
        }
        self.head_updates.fetch_add(1, Ordering::SeqCst);
        let mut updated = review.clone();
        updated.head_revision = head_revision;
        if matches!(self.script, Script::HeadUpdateIdentityMismatch) {
            updated.head_branch = "zeroshot/unowned-head".to_owned();
        }
        if matches!(self.script, Script::HeadUpdateResponseLost) {
            return Err(SourceDeliveryError::api(
                Some(503),
                "head update completed but its response was lost",
            ));
        }
        if matches!(self.script, Script::HeadAdoptionAfterRepair) {
            git(workspace, &["reset", "--hard", &review.head_revision]);
        }
        Ok(SourceHeadUpdateOutcome::Updated(updated))
    }

    async fn synchronize_review_head(
        &self,
        request: SourceHeadSynchronization<'_>,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<(), SourceDeliveryError> {
        assert_eq!(credential.expose(), "test-token");
        let attempt = self.head_sync_attempts.fetch_add(1, Ordering::SeqCst) + 1;
        if matches!(self.script, Script::HeadAdoptionAfterRepair) {
            if attempt == 1 {
                return Err(SourceDeliveryError::api(
                    None,
                    "local fetch failed before adoption",
                ));
            }
            git(
                request.workspace,
                &["merge", "--ff-only", &request.updated.head_revision],
            );
        }
        if matches!(self.script, Script::HeadAdoptionRace) && attempt == 1 {
            return Err(SourceDeliveryError::Unavailable);
        }
        if matches!(self.script, Script::HeadAdoptionRejected) {
            return Err(SourceDeliveryError::Rejected);
        }
        if matches!(self.script, Script::HeadAdoptionUnavailable) {
            return Err(SourceDeliveryError::Unavailable);
        }
        Ok(())
    }

    async fn materialize_merge_conflict(
        &self,
        request: &SourceConflictRequest,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceConflictOutcome, SourceDeliveryError> {
        assert_eq!(credential.expose(), "test-token");
        self.conflict_materializations
            .fetch_add(1, Ordering::SeqCst);
        if matches!(self.script, Script::StaleConflictThenMerges) {
            return Ok(SourceConflictOutcome::ObservationChanged);
        }
        advance_conflicting_target(&self.remote);
        let target_revision = git_output(&self.remote, &["rev-parse", "refs/heads/main"]);
        let fetch = std::process::Command::new("/usr/bin/git")
            .arg("-C")
            .arg(&request.workspace)
            .args(["fetch", "--no-tags", "--quiet"])
            .arg(&self.remote)
            .arg(&target_revision)
            .status()
            .assert_value();
        if !fetch.success() {
            return Err(SourceDeliveryError::Rejected);
        }
        let merge = std::process::Command::new("/usr/bin/git")
            .arg("-C")
            .arg(&request.workspace)
            .args([
                "-c",
                "rerere.enabled=false",
                "-c",
                "user.name=Zeroshot",
                "-c",
                "user.email=delivery@zeroshot.invalid",
                "merge",
                "--no-commit",
                "--no-ff",
                "--no-edit",
                &target_revision,
            ])
            .status()
            .assert_value();
        if merge.code() != Some(1) {
            return Err(SourceDeliveryError::Rejected);
        }
        if matches!(
            self.script,
            Script::ConflictMaterializationFailsAfterMutation
        ) {
            return Err(SourceDeliveryError::repairable(
                "conflict inspection failed after integrating a newer target",
            ));
        }
        let paths = std::process::Command::new("/usr/bin/git")
            .arg("-C")
            .arg(&request.workspace)
            .args(["diff", "--name-only", "--diff-filter=U", "-z"])
            .output()
            .assert_value();
        if !paths.status.success() {
            return Err(SourceDeliveryError::Rejected);
        }
        let conflicted_paths = String::from_utf8(paths.stdout)
            .assert_value()
            .split_terminator('\0')
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if conflicted_paths.is_empty() {
            return Err(SourceDeliveryError::Rejected);
        }
        Ok(SourceConflictOutcome::Materialized(
            SourceConflictMaterialization {
                target_revision,
                conflicted_paths,
            },
        ))
    }
}

async fn push_succeeded(request: &SourcePushRequest, remote: &Path) -> bool {
    let mut command = tokio::process::Command::new("/usr/bin/git");
    command
        .arg("-C")
        .arg(&request.workspace)
        .arg("push")
        .arg(remote)
        .arg(format!("HEAD:refs/heads/{}", request.head_branch));
    command.status().await.assert_value().success()
}

pub(super) fn write_executable(directory: &Path, name: &str, contents: &str) -> PathBuf {
    let path = directory.join(name);
    openengine_cluster_testkit::fixture::write_executable(&path, contents, 0o700)
        .assert_value_with("write test executable");
    path
}

pub(super) fn argument_lines(capture: &str) -> String {
    capture
        .lines()
        .filter(|line| line.starts_with("arg="))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) const GH_SCRIPT: &str = r#"#!/bin/sh
set -eu
capture="${0}.capture"
{
  /usr/bin/printf '%s\n' '---'
  /usr/bin/printf 'token=%s\n' "${GH_TOKEN-unset}"
  /usr/bin/printf 'host=%s\n' "${GH_HOST-unset}"
  /usr/bin/printf 'home=%s\n' "${HOME-unset}"
  /usr/bin/printf 'path=%s\n' "${PATH-unset}"
  for argument in "$@"; do /usr/bin/printf 'arg=%s\n' "$argument"; done
} >> "$capture"
endpoint=$2
method=GET
previous=
for argument in "$@"; do
  if [ "$previous" = "--method" ]; then method=$argument; fi
  previous=$argument
done
print_review() {
  /usr/bin/printf '%s%s%s%s%s%s%s%s\n' \
    '{"number":17,"title":"fix: repair checkout",' \
    '"body":"<!-- zeroshot-delivery:generated:v1:start -->\n' \
    'Repair the checkout flow.\n\nCloses #208\n' \
    '<!-- zeroshot-delivery:generated:v1:end -->",' \
    '"state":"open","merged":false,"merge_commit_sha":null,"base":' \
    '{"ref":"main","sha":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","repo":{"full_name":"acme/project"}},' \
    '"head":{"ref":"zeroshot/v2-test","sha":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",' \
    '"repo":{"full_name":"acme/project"}}}'
}
case "$endpoint:$method" in
  repos/acme/project/git/ref/heads/zeroshot/v2-test:GET)
    /usr/bin/printf '%s%s\n' \
      '{"ref":"refs/heads/zeroshot/v2-test","object":{"sha":' \
      '"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","type":"commit"}}'
    ;;
  repos/acme/project/pulls:GET)
    /usr/bin/printf '%s\n' '[]'
    ;;
  repos/acme/project/pulls:POST)
    print_review
    ;;
  repos/acme/project/pulls/17:GET)
    print_review
    ;;
  repos/acme/project/pulls/17:PATCH)
    print_review
    ;;
  repos/acme/project/issues/208:GET)
    /usr/bin/printf '%s\n' '{"comments":0}'
    ;;
  repos/acme/project/issues/208/comments:GET)
    /usr/bin/printf '%s\n' '[]'
    ;;
  repos/acme/project/issues/208/comments:POST)
    /usr/bin/printf '%s\n' '{"id":71}'
    ;;
  'repos/acme/project/rules/branches/main?per_page=100:GET')
    /usr/bin/printf '%s\n' '[[]]'
    ;;
  graphql:GET)
    /usr/bin/printf '%s%s%s%s%s%s\n' \
      '[{"data":{"repository":{"nameWithOwner":"acme/project","mergeCommitAllowed":true,' \
      '"squashMergeAllowed":true,"rebaseMergeAllowed":true,"pullRequest":{' \
      '"id":"PR_node_17","number":17,"state":"OPEN","merged":false,"mergeCommit":null,' \
      '"mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","isDraft":false,' \
      '"isInMergeQueue":false,"isMergeQueueEnabled":false,"baseRefName":"main",' \
      '"baseRef":{"name":"main","target":{"oid":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},' \
      '"compare":{"behindBy":0,"baseTarget":{"oid":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},' \
      '"headTarget":{"oid":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}},"branchProtectionRule":null,' \
      '"rules":{"totalCount":0,"nodes":[],"pageInfo":{"hasNextPage":false,"endCursor":null}},' \
      '"refUpdateRule":{"requiredApprovingReviewCount":0,' \
      '"requiredStatusCheckContexts":[],' \
      '"requiresCodeOwnerReviews":false,"requiresConversationResolution":false,' \
      '"requiresLinearHistory":false,"requiresSignatures":false}},' \
      '"headRefName":"zeroshot/v2-test",' \
      '"headRefOid":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","commits":{"nodes":[{' \
      '"commit":{"statusCheckRollup":null}}]}}}}}]'
    ;;
  repos/acme/project/commits/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb/check-runs:GET)
    /usr/bin/printf '%s\n' '{"total_count":0,"check_runs":[]}'
    ;;
  repos/acme/project/commits/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb/status:GET)
    /usr/bin/printf '%s\n' '{"state":"pending","statuses":[]}'
    ;;
  repos/acme/project/pulls/17/merge:PUT)
    /usr/bin/printf '%s\n' '{"merged":true,"sha":"cccccccccccccccccccccccccccccccccccccccc"}'
    ;;
  merge:GET)
    ;;
  *) exit 19 ;;
esac
"#;

pub(super) const GIT_SCRIPT: &str = r#"#!/bin/sh
set -eu
capture="${0}.capture"
{
  /usr/bin/printf '%s\n' '---'
  /usr/bin/printf 'token=%s\n' "${GH_TOKEN-unset}"
  /usr/bin/printf 'home=%s\n' "${HOME-unset}"
  /usr/bin/printf 'path=%s\n' "${PATH-unset}"
  /usr/bin/printf 'config_count=%s\n' "${GIT_CONFIG_COUNT-unset}"
  /usr/bin/printf 'config_key_1=%s\n' "${GIT_CONFIG_KEY_1-unset}"
  /usr/bin/printf 'config_value_1=%s\n' "${GIT_CONFIG_VALUE_1-unset}"
  /usr/bin/printf 'config_key_2=%s\n' "${GIT_CONFIG_KEY_2-unset}"
  /usr/bin/printf 'config_value_2=%s\n' "${GIT_CONFIG_VALUE_2-unset}"
  for argument in "$@"; do /usr/bin/printf 'arg=%s\n' "$argument"; done
} >> "$capture"
case " $* " in
  *" ls-remote "*)
    for reference in "$@"; do
      case "$reference" in
        refs/heads/*)
          /usr/bin/printf 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\t%s\n' "$reference" ;;
      esac
    done ;;
esac
"#;
