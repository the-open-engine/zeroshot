use super::*;

#[derive(Default)]
pub(super) struct OperationRetry {
    pub(super) attempts: usize,
    pub(super) refreshed: bool,
}

pub(super) struct OperationContext<'a, 'environment> {
    pub(super) credentials: &'a mut DeliveryCredentials<'environment>,
    pub(super) control: &'a DriverControl,
    pub(super) retry: &'a mut OperationRetry,
}

struct ObservedPreflight<'a, 'invocation, 'environment> {
    known: &'a DeliveryState,
    observed: SourceReviewReceipt,
    preparation: &'a mut DeliveryPreparation<'invocation, 'environment>,
    commit_message: &'a str,
}

impl<'environment> DeliveryCredentials<'environment> {
    pub(super) fn operation_context<'a>(
        &'a mut self,
        control: &'a DriverControl,
        retry: &'a mut OperationRetry,
    ) -> OperationContext<'a, 'environment> {
        OperationContext {
            credentials: self,
            control,
            retry,
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct DeliveryState {
    pub(super) review_binding: Option<SourceReviewReceipt>,
    pub(super) published: Option<SourceReviewReceipt>,
    // Diagnostic evidence only; never grants reconciliation or withdrawal authority.
    pub(super) publication: Option<SourceReviewReceipt>,
    pub(super) last_progress: Option<Arc<openengine_cluster_protocol::DeliveryStatus>>,
    pub(super) intended_push: Option<String>,
    // Controller-local only: resume gives the retained candidate a fresh attempt.
    pub(super) last_rejected_push: Option<(String, String, [u8; 32])>,
    pub(super) pending_head: Option<head::PendingHead>,
    pub(super) review_base_revision: Option<String>,
    pub(super) feedback_versions: BTreeMap<String, String>,
}

impl DeliveryState {
    pub(super) fn known_review(&self) -> Option<&SourceReviewReceipt> {
        self.review_binding
            .as_ref()
            .or(self.published.as_ref())
            .filter(|review| !review.review_id.is_empty())
    }
}

impl NativeV2DeliveryAdapter {
    pub(super) fn remember_push_rejection(
        &self,
        push: &SourcePushRequest,
        error: &SourceDeliveryError,
    ) -> Result<(), DeliveryStop> {
        if error.cleanup_unconfirmed()
            || error.authentication_failed()
            || error.policy_rejected()
            || error.retryable_operation()
        {
            return Ok(());
        }
        let SourceDeliveryError::Command(failure) = error else {
            return Ok(());
        };
        let Some((reason, summary)) =
            failure.push_rejection(&push.head_branch, &push.head_revision)
        else {
            return Ok(());
        };
        let rejected = (push.head_branch.clone(), push.head_revision.clone(), reason);
        let previous = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .last_rejected_push
            .replace(rejected.clone());
        if previous.as_ref() == Some(&rejected) {
            return Err(DeliveryStop::failure(
                WorkerOutcome::declared_failure(WorkerErrorCode::Refusal),
                format!(
                    "Forge rejected revision `{}` on branch `{}` twice for the same reason: \
                     \"{summary}\". Local work was preserved; resume the run once the cause is removed.\n{error}",
                    push.head_revision, push.head_branch,
                ),
            ));
        }
        Ok(())
    }

    pub(super) fn include_terminal_reviews(&self) -> bool {
        self.config.local_branch.is_none() || self.delivery_state().known_review().is_some()
    }

    pub(super) fn record_publication(&self, mut review: SourceReviewReceipt) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if review.review_id.is_empty()
            && let Some(previous) = &state.publication
            && previous.repository == review.repository
            && previous.head_branch == review.head_branch
        {
            review.review_id.clone_from(&previous.review_id);
        }
        state.publication = Some(review);
    }

    pub(super) fn delivery_state(&self) -> DeliveryState {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub(super) fn record_published(&self, review: SourceReviewReceipt) -> Result<(), DeliveryStop> {
        self.record_review_binding(&review, true)?;
        self.track_published(review);
        Ok(())
    }

    pub(super) fn track_published(&self, review: SourceReviewReceipt) {
        self.record_publication(review.clone());
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.published = Some(review);
        state.intended_push = None;
        state.pending_head = None;
    }

    fn record_review_binding(
        &self,
        review: &SourceReviewReceipt,
        published: bool,
    ) -> Result<(), DeliveryStop> {
        if !review.review_id.is_empty()
            && let Some(record) = &self.review_binding_recorder
        {
            record(review, published).map_err(|message| {
                DeliveryStop::failure(
                    WorkerOutcome::declared_failure(WorkerErrorCode::Crash),
                    format!("Cannot retain the confirmed review identity for resume: {message}"),
                )
            })?;
        }
        if !review.review_id.is_empty() {
            self.state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .review_binding = Some(review.clone());
        }
        Ok(())
    }

    pub(super) fn checkpoint_feedback(
        &self,
        feedback: SourceReviewFeedback,
    ) -> Vec<SourceReviewFeedbackItem> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut unseen = Vec::new();
        for item in feedback.items {
            let changed = state
                .feedback_versions
                .get(&item.key)
                .is_none_or(|version| version != &item.version);
            state
                .feedback_versions
                .insert(item.key.clone(), item.version.clone());
            if changed {
                unseen.push(item);
            }
        }
        unseen
    }

    pub(super) async fn preflight(
        &self,
        preparation: &mut DeliveryPreparation<'_, '_>,
        commit_message: &str,
    ) -> Result<(), DeliveryStop> {
        let branch = self.config.head_branch();
        if self.config.local_branch.is_some() {
            let current = match self.git.attached_branch(&self.config.workspace).await {
                Ok(branch) => Some(branch),
                Err(error @ git::GitError::Command(_)) if matches!(&error, git::GitError::Command(failure) if failure.cleanup_unconfirmed) =>
                {
                    return Err(recovery::git_failure(error));
                }
                Err(_) => None,
            };
            if current.as_ref() != Some(&branch) {
                return self.refuse_delivery(preparation.control, &format!(
                    "HEAD must stay attached to run branch `{branch}`; if HEAD is detached or on another branch, return with `git switch {branch}` before resuming"
                )).await;
            }
        }
        let known = self.delivery_state();
        let mode = preparation_mode(preparation)?;
        let request = SourceDeliveryRead {
            include_terminal_reviews: self.include_terminal_reviews(),
            target: &self.config.target,
            head_branch: &branch,
            known_review: known.known_review(),
            include_review: mode.creates_review(),
        };
        let snapshot = self.observe_before_delivery(request, preparation).await?;
        if let Some(review) = &snapshot.review {
            self.report_discovery(preparation.control, review, known.known_review())
                .await?;
            let review = receipt_from_observation(review);
            self.record_publication(review.clone());
            if self.config.local_branch.is_some() {
                self.record_review_binding(&review, false)?;
            }
        } else if let Some(revision) = &snapshot.head_revision {
            self.record_publication(SourceReviewReceipt {
                review_id: String::new(),
                repository: self.config.target.repository.clone(),
                target_branch: self.config.target.target_branch.clone(),
                head_branch: branch.clone(),
                head_revision: revision.clone(),
            });
        }
        self.check_terminal_review(&snapshot, preparation).await?;
        self.stage_workspace(preparation).await?;
        let Some(observed) = observed_receipt(snapshot, &self.config.target, &branch) else {
            return self.unpublished_preflight(&known, preparation).await;
        };
        self.reconcile_observed(ObservedPreflight {
            known: &known,
            observed,
            preparation,
            commit_message,
        })
        .await
    }

    async fn unpublished_preflight(
        &self,
        known: &DeliveryState,
        preparation: &mut DeliveryPreparation<'_, '_>,
    ) -> Result<(), DeliveryStop> {
        if known.published.is_some() {
            return self
                .refuse_delivery(
                    preparation.control,
                    &format!(
                        "the published run branch was deleted: branch {} in project {}; work was preserved",
                        self.config.head_branch(),
                        self.config.target.repository,
                    ),
                )
                .await;
        }
        if DeliveryMode::from_worker(&preparation.invocation.node.worker)
            == Some(DeliveryMode::Push)
        {
            return Ok(());
        }
        self.observe_base_before_publication(preparation).await
    }

    async fn reconcile_observed(
        &self,
        context: ObservedPreflight<'_, '_, '_>,
    ) -> Result<(), DeliveryStop> {
        let ObservedPreflight {
            known,
            observed,
            preparation,
            commit_message,
        } = context;
        let published = self
            .require_reconciliation_anchor(known, &observed, preparation)
            .await?;
        let authorized_update = known.pending_head.as_ref().is_some_and(|pending| {
            pending
                .updated
                .as_ref()
                .is_some_and(|updated| updated.head_revision == observed.head_revision)
        });
        let adopting_existing = self.is_adopting_existing_delivery(known);
        let request = SourceHeadReconciliation {
            require_fast_forward: self.config.local_branch.is_some(),
            workspace: &self.config.workspace,
            published: &published,
            observed: &observed,
            commit_message,
            authorized_update,
            adopting_existing,
        };
        self.forget_review_base_if_head_changed(&published.head_revision, &observed.head_revision);
        let outcome = self.reconcile_before_delivery(request, preparation).await?;
        match outcome {
            SourceReconciliationOutcome::Refused(diagnostic) => {
                self.refuse_delivery(
                    preparation.control,
                    &self.redact_feedback(preparation.credentials, &diagnostic),
                )
                .await
            }
            SourceReconciliationOutcome::NeedsWork(diagnostic) => {
                self.record_published(observed.clone())?;
                Err(recovery::repair(diagnostic).with_review(&observed))
            }
            SourceReconciliationOutcome::Unchanged | SourceReconciliationOutcome::Adopted => {
                let creates_review = preparation_mode(preparation)?.creates_review();
                if creates_review
                    && known.published.is_some()
                    && published.head_revision != observed.head_revision
                {
                    return self
                        .review_updated_tree(
                            &published.head_revision,
                            &observed,
                            preparation.credentials,
                            preparation.control,
                        )
                        .await;
                }
                // A pre-existing remote feature branch does not establish the candidate's
                // comparison base on the configured target.
                if self.config.local_branch.is_some() && known.published.is_none() && creates_review
                {
                    self.observe_base_before_publication(preparation).await?;
                }
                self.record_published(observed)?;
                Ok(())
            }
        }
    }

    fn is_adopting_existing_delivery(&self, known: &DeliveryState) -> bool {
        self.config.adopt_existing_delivery
            && known.published.is_none()
            && known.intended_push.is_none()
    }

    async fn require_reconciliation_anchor(
        &self,
        known: &DeliveryState,
        observed: &SourceReviewReceipt,
        preparation: &DeliveryPreparation<'_, '_>,
    ) -> Result<SourceReviewReceipt, DeliveryStop> {
        match reconciliation_anchor(
            known,
            observed,
            self.config.adopt_existing_delivery || self.config.local_branch.is_some(),
        ) {
            Ok(published) => Ok(published),
            Err(error) => {
                emit(
                    preparation.control,
                    &self.redact_feedback(preparation.credentials, format!("delivery: {error}")),
                )
                .await?;
                Err(error.into())
            }
        }
    }

    async fn observe_before_delivery(
        &self,
        request: SourceDeliveryRead<'_>,
        preparation: &mut DeliveryPreparation<'_, '_>,
    ) -> Result<SourceDeliverySnapshot, DeliveryStop> {
        let mut refreshed = OperationRetry::default();
        loop {
            ensure_active(preparation.control)?;
            match self
                .authority
                .observe_delivery(request, preparation.credentials.current())
                .await
            {
                Ok(snapshot) => return Ok(snapshot),
                Err(error) => {
                    self.retry_operation(
                        error,
                        preparation
                            .credentials
                            .operation_context(preparation.control, &mut refreshed),
                    )
                    .await?
                }
            }
        }
    }

    async fn reconcile_before_delivery(
        &self,
        request: SourceHeadReconciliation<'_>,
        preparation: &mut DeliveryPreparation<'_, '_>,
    ) -> Result<SourceReconciliationOutcome, DeliveryStop> {
        let before = self
            .git
            .workspace_state(&self.config.workspace)
            .await
            .map_err(recovery::git_failure)?;
        let mut refreshed = OperationRetry::default();
        loop {
            ensure_active(preparation.control)?;
            match self
                .authority
                .reconcile_delivery_head(request, preparation.credentials.current())
                .await
            {
                Ok(outcome) => return self.reconciliation_result(outcome, &before).await,
                Err(error) => {
                    self.retry_operation(
                        error,
                        preparation
                            .credentials
                            .operation_context(preparation.control, &mut refreshed),
                    )
                    .await?
                }
            }
        }
    }

    pub(super) async fn reconciliation_result(
        &self,
        outcome: SourceReconciliationOutcome,
        before: &(String, bool),
    ) -> Result<SourceReconciliationOutcome, DeliveryStop> {
        if outcome != SourceReconciliationOutcome::Unchanged {
            return Ok(outcome);
        }
        let after = self
            .git
            .workspace_state(&self.config.workspace)
            .await
            .map_err(recovery::git_failure)?;
        if before != &after {
            return Ok(SourceReconciliationOutcome::NeedsWork(format!(
                "the workspace changed during trusted reconciliation before a retry confirmed it: \
                 before head {} dirty {}; after head {} dirty {}; inspect the current workspace",
                before.0, before.1, after.0, after.1,
            )));
        }
        Ok(outcome)
    }

    async fn check_terminal_review(
        &self,
        snapshot: &SourceDeliverySnapshot,
        preparation: &DeliveryPreparation<'_, '_>,
    ) -> Result<(), DeliveryStop> {
        let Some(review) = &snapshot.review else {
            return Ok(());
        };
        match &review.state {
            SourceReviewState::Closed => {
                self.refuse_delivery(
                    preparation.control,
                    &review::closed_review(&receipt_from_observation(review)),
                )
                .await
            }
            SourceReviewState::Merged { .. } => {
                self.complete_existing_merge(review, preparation).await
            }
            _ => Ok(()),
        }
    }

    async fn complete_existing_merge(
        &self,
        review: &SourceReviewObservation,
        preparation: &DeliveryPreparation<'_, '_>,
    ) -> Result<(), DeliveryStop> {
        let SourceReviewState::Merged { merge_revision } = &review.state else {
            return Err(DeliveryStop::Outcome(WorkerOutcome::malformed()));
        };
        let (head, dirty) = self
            .git
            .workspace_state(&self.config.workspace)
            .await
            .map_err(recovery::git_failure)?;
        let mode = preparation_mode(preparation)?;
        if dirty || head != review.head_revision || !mode.is_merge() {
            return self.refuse_delivery(preparation.control,
                &format!("{} is already merged at {merge_revision}, but current local work is not confirmed delivered; work was preserved. Resume is refused because this review is merged. Resume can confirm delivery only in merge mode with a clean workspace at the exact reviewed head. Start a new run from target branch {} for remaining work.",
                    review::review_identity(&receipt_from_observation(review)), review.target_branch))
                .await;
        }
        let provenance = if self.config.local_branch.is_some() {
            self.git
                .descendant_revision(&self.config.workspace, &self.config.target.base_revision)
                .await
        } else {
            self.git
                .deliverable_revision(&self.config.workspace, &self.config.target.base_revision)
                .await
        };
        if let Err(error) = provenance {
            return self
                .refuse_delivery(
                    preparation.control,
                    &self.redact_feedback(preparation.credentials, format!(
                        "{} is already merged at {merge_revision}, but does not prove delivery of the admitted candidate: {error}. Resume requires the exact delivered candidate in merge mode with a clean workspace; otherwise start a new run from target branch {}.",
                        review::review_identity(&receipt_from_observation(review)), review.target_branch,
                    )),
                )
                .await;
        }
        let receipt = receipt_from_observation(review);
        let diagnostic = "forge confirmed the previously delivered candidate is already merged";
        emit(preparation.control, diagnostic).await?;
        let outcome = self.existing_merge_outcome(preparation, &receipt, merge_revision)?;
        Err(DeliveryStop::Outcome(outcome))
    }

    fn existing_merge_outcome(
        &self,
        preparation: &DeliveryPreparation<'_, '_>,
        review: &SourceReviewReceipt,
        merge_revision: &str,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        delivery_outcome(
            DeliveryResult {
                mode: preparation_mode(preparation)?,
                outcome: DELIVERY_MERGED_LABEL,
                review,
                merge_revision: Some(merge_revision),
                links: self.result_links(&preparation.invocation.response, review)?,
            },
            "forge confirmed the previously delivered candidate is already merged",
        )
    }

    pub(super) async fn refuse_delivery(
        &self,
        _control: &DriverControl,
        diagnostic: &str,
    ) -> Result<(), DeliveryStop> {
        let diagnostic = match &self.config.local_branch {
            Some(branch) => format!("local branch `{branch}`: {diagnostic}"),
            None => diagnostic.to_owned(),
        };
        Err(DeliveryStop::failure(
            WorkerOutcome::declared_failure(WorkerErrorCode::Refusal),
            diagnostic,
        ))
    }

    pub(super) fn retry_interval(&self, attempt: usize) -> Duration {
        self.config
            .poll
            .interval
            .saturating_mul(1 << attempt.saturating_sub(1).min(3))
            .min(Duration::from_secs(60))
    }

    async fn refresh_operation(
        &self,
        context: OperationContext<'_, '_>,
    ) -> Result<(), DeliveryStop> {
        let OperationContext {
            credentials,
            control,
            retry,
        } = context;
        match credentials.try_refresh().await {
            Ok(()) => {
                retry.refreshed = true;
                Ok(())
            }
            Err(crate::native_v2_runner::EnvironmentRefreshError::Unavailable) => {
                emit(
                    control,
                    "delivery: credential refresh is temporarily unavailable; retrying",
                )
                .await?;
                wait_for_poll(control, self.retry_interval(retry.attempts))
                    .await
                    .map_err(Into::into)
            }
            Err(error) => Err(refresh_failure(error)),
        }
    }

    pub(super) async fn operation_result<T>(
        &self,
        result: Result<T, SourceDeliveryError>,
        context: OperationContext<'_, '_>,
    ) -> Result<Option<T>, DeliveryStop> {
        match result {
            Ok(value) => Ok(Some(value)),
            Err(error) => {
                self.retry_operation(error, context).await?;
                Ok(None)
            }
        }
    }

    pub(super) async fn retry_operation(
        &self,
        error: SourceDeliveryError,
        context: OperationContext<'_, '_>,
    ) -> Result<(), DeliveryStop> {
        let OperationContext {
            credentials,
            control,
            retry,
        } = context;
        emit(
            control,
            &self.redact_feedback(credentials, format!("delivery: {error}")),
        )
        .await?;
        if self.config.local_branch.is_some()
            && !error.cleanup_unconfirmed()
            && matches!(&error, SourceDeliveryError::Command(failure) if failure.non_fast_forward())
        {
            return Err(SourceDeliveryError::identity(format!(
                "remote branch `{}` cannot be fast-forwarded; local work was preserved\n{}",
                self.config.head_branch(),
                self.redact_feedback(credentials, error.to_string()),
            ))
            .into());
        }
        let can_refresh =
            error.authentication_failed() && credentials.can_refresh() && !retry.refreshed;
        if !can_refresh && !error.retryable_operation() {
            return Err(error.into());
        }
        retry.attempts = retry.attempts.saturating_add(1);
        if !self.config.poll.has_next(retry.attempts) {
            return Err(DeliveryStop::failure(
                WorkerOutcome::declared_failure(WorkerErrorCode::Timeout),
                error
                    .with_context("Delivery operation retry limit exhausted")
                    .to_string(),
            ));
        }
        if can_refresh {
            return self
                .refresh_operation(OperationContext {
                    credentials,
                    control,
                    retry,
                })
                .await;
        }
        if error.retryable_operation() {
            emit(control, "delivery: retrying the trusted forge operation").await?;
            return wait_for_poll(control, self.retry_interval(retry.attempts))
                .await
                .map_err(Into::into);
        }
        Err(error.into())
    }
}

fn reconciliation_anchor(
    known: &DeliveryState,
    observed: &SourceReviewReceipt,
    adopt_existing_delivery: bool,
) -> Result<SourceReviewReceipt, SourceDeliveryError> {
    if let Some(published) = &known.published {
        return Ok(published.clone());
    }
    if let Some(intended) = &known.intended_push {
        let mut anchor = observed.clone();
        anchor.head_revision.clone_from(intended);
        return Ok(anchor);
    }
    if adopt_existing_delivery {
        return Ok(observed.clone());
    }
    Err(SourceDeliveryError::identity(format!(
        "unexpected existing run branch {} in project {} targeting {} at {}; no published candidate or pending push proves ownership",
        observed.head_branch, observed.repository, observed.target_branch, observed.head_revision,
    )))
}

fn observed_receipt(
    snapshot: SourceDeliverySnapshot,
    target: &DeliveryTarget,
    branch: &str,
) -> Option<SourceReviewReceipt> {
    let head_revision = snapshot.head_revision?;
    match snapshot.review {
        Some(review) => Some(receipt_from_observation(&review)),
        None => Some(SourceReviewReceipt {
            review_id: String::new(),
            repository: target.repository.clone(),
            target_branch: target.target_branch.clone(),
            head_branch: branch.to_owned(),
            head_revision,
        }),
    }
}

pub(super) fn receipt_from_observation(review: &SourceReviewObservation) -> SourceReviewReceipt {
    SourceReviewReceipt {
        review_id: review.review_id.clone(),
        repository: review.repository.clone(),
        target_branch: review.target_branch.clone(),
        head_branch: review.head_branch.clone(),
        head_revision: review.head_revision.clone(),
    }
}

#[cfg(test)]
#[path = "preflight/tests.rs"]
mod tests;

fn preparation_mode(
    preparation: &DeliveryPreparation<'_, '_>,
) -> Result<DeliveryMode, NodeRunnerError> {
    DeliveryMode::from_worker(&preparation.invocation.node.worker)
        .ok_or(NodeRunnerError::InvalidRole)
}
