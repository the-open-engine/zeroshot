use super::*;

#[derive(Clone)]
pub(super) struct PendingHead {
    pub(super) previous: SourceReviewReceipt,
    pub(super) updated: Option<SourceReviewReceipt>,
}

struct RecoveredHead {
    observed: SourceReviewReceipt,
    failure: recovery::RepairFailure,
    outcome: SourceReconciliationOutcome,
}

impl NativeV2DeliveryAdapter {
    pub(super) async fn advance_review_head(
        &self,
        drive: &mut ReviewDrive<'_, '_>,
    ) -> Result<ReviewStep, DeliveryStop> {
        emit(
            drive.control,
            "delivery: preparing required pull request update",
        )
        .await?;
        let previous_base = self.delivery_state().review_base_revision;
        self.record_review_base(None);
        let outcome = match self.request_head_update(drive).await {
            Ok(outcome) => outcome,
            Err(DeliveryStop::Repair(failure)) => {
                return self.recover_head_update(drive, failure).await;
            }
            Err(stop) => return Err(stop),
        };
        match outcome {
            SourceHeadUpdateOutcome::Updated(updated) => {
                self.adopt_updated_head(drive, updated).await
            }
            SourceHeadUpdateOutcome::Reconciled(outcome) => {
                self.state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .pending_head = None;
                self.finish_target_integration(
                    drive,
                    outcome,
                    (
                        previous_base,
                        "the required target update has merge conflicts",
                    ),
                )
                .await
            }
            SourceHeadUpdateOutcome::Pending => {
                self.record_review_base(previous_base);
                emit(
                    drive.control,
                    "delivery: pull request update is not yet available",
                )
                .await?;
                Ok(ReviewStep::Continue)
            }
            SourceHeadUpdateOutcome::Conflict => {
                self.record_review_base(previous_base);
                self.complete_conflict(
                    drive,
                    "forge authoritatively rejected branch update due to conflict",
                )
                .await
            }
        }
    }

    async fn adopt_updated_head(
        &self,
        drive: &mut ReviewDrive<'_, '_>,
        updated: SourceReviewReceipt,
    ) -> Result<ReviewStep, DeliveryStop> {
        if !valid_head_update(&drive.review, &updated) {
            return Err(DeliveryStop::Outcome(WorkerOutcome::malformed()));
        }
        let previous_revision = drive.review.head_revision.clone();
        self.record_review_base(None);
        let previous = std::mem::replace(&mut drive.review, updated);
        self.record_publication(drive.review.clone());
        // Record before an awaited log/output operation can fail or cancellation can intervene.
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pending_head = Some(PendingHead {
            previous,
            updated: Some(drive.review.clone()),
        });
        self.report_progress(
            drive.control,
            &drive.review,
            Progress::state(DeliveryReviewState::Open),
        )
        .await?;
        emit(
            drive.control,
            "delivery: forge authorized updated pull request head",
        )
        .await?;
        self.synchronize_updated_head(drive.credentials, drive.control, &drive.review.head_branch)
            .await?;
        emit(drive.control, "delivery: adopted updated pull request head").await?;
        self.review_updated_tree(
            (&previous_revision, &drive.review),
            drive.credentials,
            drive.control,
        )
        .await?;
        Ok(ReviewStep::Continue)
    }

    pub(super) async fn review_updated_tree(
        &self,
        (previous_revision, updated): (&str, &SourceReviewReceipt),
        credentials: &mut DeliveryCredentials<'_>,
        control: &DriverControl,
    ) -> Result<(), DeliveryStop> {
        let previous_tree = self
            .git
            .revision_tree(&self.config.workspace, previous_revision)
            .await
            .map_err(recovery::git_failure)?;
        let updated_tree = self
            .git
            .revision_tree(&self.config.workspace, &updated.head_revision)
            .await
            .map_err(recovery::git_failure)?;
        self.observe_review_base(credentials, control).await?;
        if updated_tree != previous_tree {
            // Keep the previous durable head until the graph returns to delivery. A successor
            // cut off before the repair settles must still detect this change.
            self.track_published(updated.clone());
            return Err(recovery::repair(
                "The published head changed the candidate tree. Review the updated workspace and preserve upstream changes before delivery.",
            )
            .with_review(updated));
        }
        self.record_published(updated.clone())
    }

    async fn synchronize_updated_head(
        &self,
        credentials: &mut DeliveryCredentials<'_>,
        control: &DriverControl,
        head_branch: &str,
    ) -> Result<(), DeliveryStop> {
        let Some(pending) = self.delivery_state().pending_head else {
            return Ok(());
        };
        let Some(updated) = &pending.updated else {
            return Ok(());
        };
        if updated.head_branch != head_branch {
            return Err(
                identity_failure(control, "pending update belongs to a different branch").await,
            );
        }
        let mut refreshed = preflight::OperationRetry::default();
        loop {
            ensure_active(control)?;
            let request = SourceHeadSynchronization {
                workspace: &self.config.workspace,
                previous: &pending.previous,
                updated,
            };
            match self
                .authority
                .synchronize_review_head(request, credentials.current())
                .await
            {
                Ok(()) => return Ok(()),
                Err(error) => self
                    .retry_operation(
                        error,
                        preflight::OperationContext {
                            credentials,
                            control,
                            retry: &mut refreshed,
                        },
                    )
                    .await
                    .map_err(|stop| stop.with_review(updated))?,
            }
        }
    }

    async fn request_head_update(
        &self,
        drive: &mut ReviewDrive<'_, '_>,
    ) -> Result<SourceHeadUpdateOutcome, DeliveryStop> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pending_head = Some(PendingHead {
            previous: drive.review.clone(),
            updated: None,
        });
        let mut refreshed = preflight::OperationRetry::default();
        loop {
            ensure_active(drive.control)?;
            match self
                .authority
                .prepare_review_head(
                    &self.config.workspace,
                    &drive.review,
                    drive.credentials.current(),
                )
                .await
            {
                Ok(outcome) => return Ok(outcome),
                // Observe an ambiguous mutation before issuing it again, even for a transport error.
                Err(error) if !error.authentication_failed() => {
                    return Err(recovery::uncertain_authority(error));
                }
                Err(error) => {
                    self.retry_operation(
                        error,
                        drive
                            .credentials
                            .operation_context(drive.control, &mut refreshed),
                    )
                    .await?
                }
            }
        }
    }

    pub(super) async fn settle_pending_head(&self) -> Result<(), NodeRunnerError> {
        let Some(mut pending) = self.delivery_state().pending_head else {
            return Ok(());
        };
        if pending.updated.is_some() {
            return Ok(());
        }
        match self
            .authority
            .settle_review_head_update(&pending.previous)
            .await
        {
            Ok(Some(updated)) if valid_head_update(&pending.previous, &updated) => {
                // A validated CAS receipt grants cleanup authority, independently of local adoption.
                self.record_publication(updated.clone());
                pending.updated = Some(updated);
                self.state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .pending_head = Some(pending);
            }
            Err(error) if error.cleanup_unconfirmed() => {
                return Err(NodeRunnerError::CleanupUnconfirmed);
            }
            // Issuance, observation and an uncertain response grant no new head authority.
            _ => {}
        }
        Ok(())
    }

    async fn observe_updated_head(
        &self,
        drive: &mut ReviewDrive<'_, '_>,
    ) -> Result<SourceDeliverySnapshot, DeliveryStop> {
        let mut retry = preflight::OperationRetry::default();
        loop {
            ensure_active(drive.control)?;
            let request = SourceDeliveryRead {
                include_terminal_reviews: true,
                target: &self.config.target,
                head_branch: &drive.review.head_branch,
                known_review: Some(&drive.review),
                include_review: true,
            };
            match self
                .authority
                .observe_delivery(request, drive.credentials.current())
                .await
            {
                Ok(snapshot) => {
                    if let Some(review) = &snapshot.review {
                        self.report_discovery(drive.control, review, Some(&drive.review))
                            .await?;
                        self.record_publication(preflight::receipt_from_observation(review));
                    }
                    return Ok(snapshot);
                }
                Err(error) => {
                    self.retry_operation(
                        error,
                        drive
                            .credentials
                            .operation_context(drive.control, &mut retry),
                    )
                    .await?
                }
            }
        }
    }

    async fn reconcile_updated_head(
        &self,
        drive: &mut ReviewDrive<'_, '_>,
        observed: &SourceReviewReceipt,
    ) -> Result<SourceReconciliationOutcome, DeliveryStop> {
        let mut retry = preflight::OperationRetry::default();
        loop {
            ensure_active(drive.control)?;
            let request = SourceHeadReconciliation {
                require_fast_forward: self.config.local_branch.is_some(),
                workspace: &self.config.workspace,
                published: &drive.review,
                observed,
                commit_message: "Preserve work before forge head reconciliation",
                authorized_update: false,
                adopting_existing: false,
            };
            let result = self
                .authority
                .reconcile_delivery_head(request, drive.credentials.current())
                .await;
            if let Some(value) = self
                .operation_result(
                    result,
                    drive
                        .credentials
                        .operation_context(drive.control, &mut retry),
                )
                .await?
            {
                return Ok(value);
            }
        }
    }

    pub(super) async fn recover_head_update(
        &self,
        drive: &mut ReviewDrive<'_, '_>,
        failure: recovery::RepairFailure,
    ) -> Result<ReviewStep, DeliveryStop> {
        let snapshot = self.observe_updated_head(drive).await?;
        let Some(review) = snapshot.review else {
            return Err(identity_failure(
                drive.control,
                &self.redact_feedback(
                    drive.credentials,
                    format!(
                        "{} disappeared during recovery",
                        review::review_identity(&drive.review)
                    ),
                ),
            )
            .await);
        };
        match &review.state {
            SourceReviewState::Merged { .. }
                if review.head_revision == drive.review.head_revision =>
            {
                return Ok(ReviewStep::Continue);
            }
            SourceReviewState::Open { .. } if snapshot.head_revision.is_some() => {}
            SourceReviewState::Closed => {
                self.refuse_delivery(
                    drive.control,
                    &review::closed_review(&preflight::receipt_from_observation(&review)),
                )
                .await?;
            }
            SourceReviewState::Merged { merge_revision } => {
                self.refuse_delivery(
                    drive.control,
                    &review::merged_review(
                        &preflight::receipt_from_observation(&review),
                        merge_revision,
                    ),
                )
                .await?;
            }
            _ => {
                self.refuse_delivery(
                    drive.control,
                    &format!(
                        "{} has lost its source branch; local work was preserved",
                        review::review_identity(&preflight::receipt_from_observation(&review))
                    ),
                )
                .await?;
            }
        }
        let observed = preflight::receipt_from_observation(&review);
        self.forget_review_base_if_head_changed(
            &observed.head_revision,
            &drive.review.head_revision,
        );
        let outcome = self.reconcile_updated_head(drive, &observed).await?;
        let outcome = recovered_outcome(
            outcome,
            observed.head_revision != drive.review.head_revision,
        );
        self.complete_head_recovery(
            drive,
            RecoveredHead {
                observed,
                failure,
                outcome,
            },
        )
        .await
    }

    async fn complete_head_recovery(
        &self,
        drive: &mut ReviewDrive<'_, '_>,
        recovery: RecoveredHead,
    ) -> Result<ReviewStep, DeliveryStop> {
        let RecoveredHead {
            observed,
            failure,
            outcome,
        } = recovery;
        let mut failure = failure;
        failure.diagnostic = self.redact_feedback(drive.credentials, &failure.diagnostic);
        match outcome {
            SourceReconciliationOutcome::NeedsWork(diagnostic) => {
                self.track_published(observed.clone());
                Err(
                    recovery::repair(format!("{}\n{diagnostic}", failure.diagnostic))
                        .with_review(&observed),
                )
            }
            SourceReconciliationOutcome::Refused(diagnostic) => {
                self.refuse_delivery(
                    drive.control,
                    &self.redact_feedback(drive.credentials, &diagnostic),
                )
                .await?;
                unreachable!("refused delivery always stops")
            }
            SourceReconciliationOutcome::Unchanged if failure.retryable => {
                emit(drive.control, &failure.diagnostic).await?;
                wait_for_poll(drive.control, self.config.poll.interval).await?;
                Ok(ReviewStep::Continue)
            }
            _ => Err(recovery::finish_uncertain_authority(failure)),
        }
    }
}

fn recovered_outcome(
    outcome: SourceReconciliationOutcome,
    head_changed: bool,
) -> SourceReconciliationOutcome {
    match outcome {
        SourceReconciliationOutcome::Adopted => SourceReconciliationOutcome::NeedsWork(
            "delivery recovered a remote transition without its mutation receipt; \
             inspect the current workspace".to_owned(),
        ),
        SourceReconciliationOutcome::Unchanged if head_changed => SourceReconciliationOutcome::NeedsWork(
            "delivery observed a changed remote head already present locally; inspect the current workspace".to_owned(),
        ),
        other => other,
    }
}

async fn identity_failure(control: &DriverControl, diagnostic: &str) -> DeliveryStop {
    let error = SourceDeliveryError::identity(diagnostic);
    match emit(control, &format!("delivery: {error}")).await {
        Ok(()) => error.into(),
        Err(error) => DeliveryStop::Runner(error),
    }
}

#[cfg(test)]
#[path = "head/tests.rs"]
mod tests;
