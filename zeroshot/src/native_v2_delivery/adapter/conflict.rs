use super::*;

impl NativeV2DeliveryAdapter {
    pub(super) async fn complete_conflict(
        &self,
        drive: &mut ReviewDrive<'_, '_>,
        authority_diagnostic: &str,
    ) -> Result<ReviewStep, DeliveryStop> {
        emit(
            drive.control,
            "delivery: checking required target integration",
        )
        .await?;
        let request = SourceConflictRequest {
            workspace: self.config.workspace.clone(),
            review: drive.review.clone(),
        };
        let previous_base = self.delivery_state().review_base_revision;
        // Materialization can mutate the workspace before its result becomes observable.
        self.record_review_base(None);
        let outcome = self
            .materialize_conflict(&request, drive.credentials, drive.control)
            .await?;
        self.finish_target_integration(drive, outcome, (previous_base, authority_diagnostic))
            .await
    }

    pub(super) async fn finish_target_integration(
        &self,
        drive: &mut ReviewDrive<'_, '_>,
        outcome: SourceConflictOutcome,
        (previous_base, authority_diagnostic): (Option<String>, &str),
    ) -> Result<ReviewStep, DeliveryStop> {
        let materialization = match outcome {
            SourceConflictOutcome::Integrated {
                target_revision,
                diagnostic,
            } => {
                if !valid_revision(&target_revision) {
                    return Err(DeliveryStop::Outcome(WorkerOutcome::malformed()));
                }
                self.record_review_base(Some(target_revision));
                return Err(recovery::repair(diagnostic).with_review(&drive.review));
            }
            SourceConflictOutcome::ObservationChanged => {
                // ObservationChanged confirms the original clean review head was restored.
                self.record_review_base(previous_base);
                emit(
                    drive.control,
                    "delivery: target integration is no longer confirmed; rechecking forge",
                )
                .await?;
                return Ok(ReviewStep::Continue);
            }
            SourceConflictOutcome::Materialized(materialization) => materialization,
        };
        let diagnostic = conflict_diagnostic(authority_diagnostic, &materialization)
            .ok_or_else(|| DeliveryStop::Outcome(WorkerOutcome::malformed()))?;
        self.report_progress(
            drive.control,
            &drive.review,
            Progress::state(DeliveryReviewState::Conflict),
        )
        .await?;
        self.record_review_base(Some(materialization.target_revision));
        review_completion(drive, DELIVERY_CONFLICT_LABEL, &diagnostic, None).await
    }

    async fn materialize_conflict(
        &self,
        request: &SourceConflictRequest,
        credentials: &mut DeliveryCredentials<'_>,
        control: &DriverControl,
    ) -> Result<SourceConflictOutcome, DeliveryStop> {
        let mut retry = preflight::OperationRetry::default();
        loop {
            ensure_active(control)?;
            match self
                .authority
                .materialize_merge_conflict(request, credentials.current())
                .await
            {
                Ok(materialization) => return Ok(materialization),
                Err(error) => {
                    self.retry_operation(
                        error,
                        preflight::OperationContext {
                            credentials,
                            control,
                            retry: &mut retry,
                        },
                    )
                    .await?
                }
            }
        }
    }
}
