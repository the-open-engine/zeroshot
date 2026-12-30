//! Capture a comparison base without changing the reviewed candidate.
use super::*;

impl NativeV2DeliveryAdapter {
    pub(super) fn record_review_base(&self, revision: Option<String>) {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .review_base_revision = revision;
    }

    pub(super) fn forget_review_base_if_head_changed(&self, before: &str, after: &str) {
        if before != after {
            self.record_review_base(None);
        }
    }

    pub(super) async fn observe_base_before_publication(
        &self,
        preparation: &mut DeliveryPreparation<'_, '_>,
    ) -> Result<(), DeliveryStop> {
        self.observe_review_base(preparation.credentials, preparation.control)
            .await
    }

    pub(super) async fn observe_review_base(
        &self,
        credentials: &mut DeliveryCredentials<'_>,
        control: &DriverControl,
    ) -> Result<(), DeliveryStop> {
        let mut retry = preflight::OperationRetry::default();
        loop {
            ensure_active(control)?;
            match self
                .authority
                .observe_review_base(
                    &self.config.workspace,
                    &self.config.target,
                    credentials.current(),
                )
                .await
            {
                Ok(base) => {
                    if base
                        .as_deref()
                        .is_some_and(|revision| !valid_revision(revision))
                    {
                        return Err(DeliveryStop::Outcome(WorkerOutcome::malformed()));
                    }
                    self.record_review_base(base);
                    return Ok(());
                }
                Err(error) => {
                    self.record_review_base(None);
                    self.retry_operation(error, credentials.operation_context(control, &mut retry))
                        .await?;
                }
            }
        }
    }
}
