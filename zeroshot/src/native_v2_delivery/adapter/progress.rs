//! Public presentation of trusted delivery observations. These facts have no role in the
//! delivery decision, reconciliation, or recovery authority.
use super::*;
use openengine_cluster_protocol::{DeliveryChecks, DeliveryQueue, DeliveryReviewState, DeliveryStatus};
use crate::native_v2_runner::current_timestamp;

pub(in crate::native_v2_delivery) struct Progress {
    pub(in crate::native_v2_delivery) state: DeliveryReviewState,
    pub(in crate::native_v2_delivery) checks: Option<DeliveryChecks>,
    pub(in crate::native_v2_delivery) queue: Option<DeliveryQueue>,
}

impl Progress {
    pub(super) const fn state(state: DeliveryReviewState) -> Self {
        Self {
            state,
            checks: None,
            queue: None,
        }
    }

    pub(in crate::native_v2_delivery) fn observed(
        state: &SourceReviewState,
        queued: Option<bool>,
    ) -> Self {
        let mut progress = match state {
            SourceReviewState::Closed => Self::state(DeliveryReviewState::Closed),
            SourceReviewState::Merged { .. } => Self::state(DeliveryReviewState::Merged),
            SourceReviewState::Conflict => Self::state(DeliveryReviewState::Conflict),
            SourceReviewState::Open { checks } => Self {
                state: DeliveryReviewState::Open,
                checks: Some(match checks {
                    SourceChecks::Pending => DeliveryChecks::Pending,
                    SourceChecks::Failed { .. } => DeliveryChecks::Failed,
                    SourceChecks::Passed => DeliveryChecks::Passed,
                    SourceChecks::NotRequired => DeliveryChecks::NotRequired,
                }),
                queue: None,
            },
        };
        progress.queue = match queued {
            Some(true) if progress.state == DeliveryReviewState::Open => {
                Some(DeliveryQueue::Queued)
            }
            Some(false) => Some(DeliveryQueue::Inactive),
            _ => None,
        };
        progress
    }
}

impl NativeV2DeliveryAdapter {
    pub(in crate::native_v2_delivery) async fn report_progress(
        &self,
        control: &DriverControl,
        review: &SourceReviewReceipt,
        progress: Progress,
    ) -> Result<(), NodeRunnerError> {
        if review.repository != self.config.target.repository
            || review.target_branch != self.config.target.target_branch
            || review.head_branch != self.config.head_branch()
            || !valid_revision(&review.head_revision)
        {
            return Ok(());
        }
        let is_review = progress.state != DeliveryReviewState::Pushed;
        // Older registered authorities do not implement forge_provider. Their repository
        // belongs to the admitted forge, which can differ from the Git transport identity.
        let forge = control.delivery_forge.as_deref();
        let provider = self
            .authority
            .forge_provider()
            .or_else(|| forge.map(|identity| identity.provider.as_str()));
        let mut status = DeliveryStatus {
            provider: provider.map(str::to_owned),
            repository: if provider.is_none() {
                progress_repository(&review.repository)
            } else {
                review.repository.clone()
            },
            head_branch: review.head_branch.clone(),
            head_revision: review.head_revision.clone(),
            pull_request_id: is_review.then(|| review.review_id.clone()),
            url: None,
            state: progress.state,
            checks: progress.checks,
            merge_queue: progress.queue,
            observed_at: current_timestamp(),
        };
        if !status.is_valid() {
            return Ok(());
        }
        // A registry extension may supply links the controller has no grammar for.
        // Keep its review facts without forwarding an unverifiable URL.
        if is_review
            && let Ok(Some(links)) = self.authority.review_links(review)
            && forge.is_none_or(|identity| {
                crate::source_code_provider::adapters::core::comment_destination_for(
                    &links.url, identity,
                )
                .is_ok()
            })
        {
            status.url = Some(links.url);
            if !status.is_valid() {
                status.url = None;
            }
        }
        control.record_delivery_progress(status.clone()).await?;
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .last_progress = Some(Arc::new(status));
        Ok(())
    }

    /// An admission or a confirmed withdrawal changes queue membership, not the head's
    /// observed checks. Never carry checks over a revision or review identity change.
    pub(super) async fn report_queue(
        &self,
        control: &DriverControl,
        review: &SourceReviewReceipt,
        membership: DeliveryQueue,
    ) -> Result<(), NodeRunnerError> {
        let previous = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .last_progress
            .clone();
        let Some(previous) = previous else {
            return Ok(());
        };
        if previous.state != DeliveryReviewState::Open
            || previous.pull_request_id.as_deref() != Some(&review.review_id)
            || previous.repository != review.repository
            || previous.head_branch != review.head_branch
            || previous.head_revision != review.head_revision
            || (membership == DeliveryQueue::Inactive
                && previous.merge_queue != Some(DeliveryQueue::Queued))
        {
            return Ok(());
        }
        self.report_progress(
            control,
            review,
            Progress {
                state: DeliveryReviewState::Open,
                checks: previous.checks,
                queue: Some(membership),
            },
        )
        .await
    }

    /// Discovery does not re-evaluate CI. Keep previously observed checks for a known
    /// head and leave them unknown on first adoption or after a remote head change.
    pub(super) async fn report_discovery(
        &self,
        control: &DriverControl,
        observed: &SourceReviewObservation,
        known: Option<&SourceReviewReceipt>,
    ) -> Result<(), NodeRunnerError> {
        if known.is_some_and(|review| review.review_id != observed.review_id) {
            return Ok(());
        }
        let state = match &observed.state {
            SourceReviewState::Open { .. }
                if known.map_or(
                    self.config.local_branch.is_some() || self.config.adopt_existing_delivery,
                    |review| review.head_revision != observed.head_revision,
                ) =>
            {
                DeliveryReviewState::Open
            }
            SourceReviewState::Closed => DeliveryReviewState::Closed,
            SourceReviewState::Merged { merge_revision } if valid_revision(merge_revision) => {
                DeliveryReviewState::Merged
            }
            _ => return Ok(()),
        };
        self.report_progress(
            control,
            &preflight::receipt_from_observation(observed),
            Progress::state(state),
        )
        .await
    }
}
