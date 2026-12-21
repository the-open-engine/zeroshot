//! PR conversations reuse the standalone actor/marker publisher with one store slot per visit.
use super::*;
use crate::native_v2_comment_delivery::{
    CommentPublicationStore, NativeV2CommentDeliveryAdapter, NativeV2CommentDeliveryConfig,
    PublicationRecord, PublicationStoreError,
};
use crate::source_code_provider::SourceCommentDestination;
use super::store::IssuePublication;

struct Slot {
    store: Arc<dyn IssuePublicationStore>,
    key: String,
}
#[async_trait]
impl CommentPublicationStore for Slot {
    async fn load(&self) -> Result<Option<PublicationRecord>, PublicationStoreError> {
        match self
            .store
            .load(&self.key)
            .await
            .map_err(PublicationStoreError::Unavailable)?
        {
            None => Ok(None),
            Some(IssuePublication::Comment(record)) => Ok(Some(*record)),
            _ => Err(PublicationStoreError::InvalidRecord),
        }
    }
    async fn compare_and_set(
        &self,
        expected: Option<&PublicationRecord>,
        next: &PublicationRecord,
    ) -> Result<(), PublicationStoreError> {
        next.validate()?;
        self.store
            .compare_and_set(
                &self.key,
                expected
                    .cloned()
                    .map(Box::new)
                    .map(IssuePublication::Comment)
                    .as_ref(),
                Some(&IssuePublication::Comment(Box::new(next.clone()))),
            )
            .await
            .map_err(PublicationStoreError::Unavailable)
    }
}
impl IssueDeliveryAdapter {
    pub(super) async fn publish_discussion(
        &self,
        dest: &SourceCommentDestination,
        entry: (&IssueEntry, usize),
        execution: (&DriverInvocation, &DriverControl),
    ) -> Result<String, IssueFailure> {
        let (invocation, control) = execution;
        let authority = self.api.comment_authority(dest)?;
        let reference = &invocation.node.reference;
        for (position, body) in entry.0.comments.iter().flatten().enumerate() {
            // The reducer keeps node_instance on retry and allocates a fresh one for each map/loop visit.
            let key = digest(&json!([
                "pull-comment",
                reference.node,
                reference.node_instance,
                entry.1,
                position
            ]));
            let publisher = NativeV2CommentDeliveryAdapter::new(
                NativeV2CommentDeliveryConfig {
                    delivery_run_id: self.lineage.clone(),
                    expected_url: dest.url.clone(),
                    expected_review_scope: None,
                    source_revision: None,
                },
                authority.clone(),
                Arc::new(Slot {
                    store: self.store.clone(),
                    key: key.clone(),
                }),
            );
            publisher
                .publish_note(body, (&invocation.environment, &key), control)
                .await
                .map_err(|e| IssueFailure::unavailable(e.to_string()))?;
        }
        self.log(control, &dest.url).await?;
        Ok(dest.url.clone())
    }
}
