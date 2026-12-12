//! Typed, transport-neutral native-v2 run surface.
//!
//! Subscription sources are backend-owned so the Zeroshot product can expose its durable ledger
//! streams directly without copying them into a second protocol store. Dropping a stream only
//! detaches that observer.

use async_trait::async_trait;
use openengine_cluster_protocol::{
    RunCheckpointsParams, RunCheckpointsResult, RunDiscardWorkspaceParams,
    RunDiscardWorkspaceResult, RunAttachEventNotification, RunAttachParams, RunAttachResult,
    RunForceParams, RunForceResult, RunListParams, RunListResult, RunLogEventNotification,
    RunLogsParams, RunLogsResult, RunResumeParams, RunResumeResult, RunStatusParams,
    RunStatusResult, RunSubmitParams, RunSubmitResult, RunWatchEventNotification, RunWatchParams,
    RunWatchResult, SubscriptionCloseReason,
};

use crate::{BackendError, ClusterBackend, Dispatcher};

/// One item supplied by a native-v2 observation backend.
#[derive(Clone, Debug, PartialEq)]
pub enum RunSubscriptionItem<E> {
    Event(E),
    Closed { reason: SubscriptionCloseReason },
}

/// Minimal adapter seam for product-owned durable or live subscriptions.
///
/// A source emits one [`RunSubscriptionItem::Closed`] before returning `None`; the stream wrapper
/// enforces that close as terminal. Dropping the source remains observation-only.
#[async_trait]
pub trait RunSubscriptionSource<E>: Send {
    async fn next(&mut self) -> Option<RunSubscriptionItem<E>>;
}

/// Type-erased subscription returned through [`ClusterBackend`].
pub struct RunSubscriptionStream<E> {
    source: Box<dyn RunSubscriptionSource<E>>,
    closed: bool,
}

impl<E> RunSubscriptionStream<E> {
    #[must_use]
    pub fn new(source: impl RunSubscriptionSource<E> + 'static) -> Self {
        Self {
            source: Box::new(source),
            closed: false,
        }
    }

    pub async fn next(&mut self) -> Option<RunSubscriptionItem<E>> {
        if self.closed {
            return None;
        }
        let item = self.source.next().await;
        if matches!(item, Some(RunSubscriptionItem::Closed { .. }) | None) {
            self.closed = true;
        }
        item
    }
}

pub type RunWatchEventStream = RunSubscriptionStream<RunWatchEventNotification>;
pub type RunLogEventStream = RunSubscriptionStream<RunLogEventNotification>;
pub type RunAttachEventStream = RunSubscriptionStream<RunAttachEventNotification>;

impl<B> Dispatcher<B>
where
    B: ClusterBackend,
{
    pub async fn run_submit(
        &self,
        params: RunSubmitParams,
    ) -> Result<RunSubmitResult, BackendError> {
        self.backend().run_submit(self.context(), params).await
    }

    pub async fn run_list(&self, params: RunListParams) -> Result<RunListResult, BackendError> {
        self.backend().run_list(self.context(), params).await
    }

    pub async fn run_status(
        &self,
        params: RunStatusParams,
    ) -> Result<RunStatusResult, BackendError> {
        self.backend().run_status(self.context(), params).await
    }

    pub async fn run_watch(
        &self,
        params: RunWatchParams,
    ) -> Result<(RunWatchResult, RunWatchEventStream), BackendError> {
        self.require_initialized()?;
        self.backend().run_watch(self.context(), params).await
    }

    pub async fn run_logs(
        &self,
        params: RunLogsParams,
    ) -> Result<(RunLogsResult, RunLogEventStream), BackendError> {
        self.require_initialized()?;
        self.backend().run_logs(self.context(), params).await
    }

    pub async fn run_attach(
        &self,
        params: RunAttachParams,
    ) -> Result<(RunAttachResult, RunAttachEventStream), BackendError> {
        self.require_initialized()?;
        self.backend().run_attach(self.context(), params).await
    }

    pub async fn run_force(&self, params: RunForceParams) -> Result<RunForceResult, BackendError> {
        self.backend().run_force(self.context(), params).await
    }

    pub async fn run_steer(
        &self,
        params: openengine_cluster_protocol::RunSteerParams,
    ) -> Result<openengine_cluster_protocol::RunSteerResult, BackendError> {
        self.backend().run_steer(self.context(), params).await
    }

    pub async fn run_suspend(
        &self,
        params: openengine_cluster_protocol::RunSuspendParams,
    ) -> Result<openengine_cluster_protocol::RunSuspendResult, BackendError> {
        self.backend().run_suspend(self.context(), params).await
    }

    pub async fn run_vectors(
        &self,
        params: openengine_cluster_protocol::RunVectorsParams,
    ) -> Result<openengine_cluster_protocol::RunVectorsResult, BackendError> {
        self.backend().run_vectors(self.context(), params).await
    }

    pub async fn inbox_show(
        &self,
        params: openengine_cluster_protocol::InboxShowParams,
    ) -> Result<openengine_cluster_protocol::InboxShowResult, BackendError> {
        self.backend().inbox_show(self.context(), params).await
    }

    pub async fn inbox_list(
        &self,
        params: openengine_cluster_protocol::InboxListParams,
    ) -> Result<openengine_cluster_protocol::InboxListResult, BackendError> {
        self.backend().inbox_list(self.context(), params).await
    }

    pub async fn run_vector(
        &self,
        params: openengine_cluster_protocol::RunVectorParams,
    ) -> Result<openengine_cluster_protocol::RunVectorResult, BackendError> {
        self.backend().run_vector(self.context(), params).await
    }

    pub async fn run_checkpoints(
        &self,
        params: RunCheckpointsParams,
    ) -> Result<RunCheckpointsResult, BackendError> {
        params.validate().map_err(|error| {
            BackendError::invalid_params(
                openengine_cluster_protocol::SCHEMA_VIOLATION,
                error.to_string(),
                None,
            )
        })?;
        self.backend().run_checkpoints(self.context(), params).await
    }

    pub async fn run_resume_requirements(
        &self,
        params: openengine_cluster_protocol::RunResumeRequirementsParams,
    ) -> Result<openengine_cluster_protocol::RunResumeRequirementsResult, BackendError> {
        self.backend()
            .run_resume_requirements(self.context(), params)
            .await
    }

    pub async fn run_resume(
        &self,
        params: RunResumeParams,
    ) -> Result<RunResumeResult, BackendError> {
        if matches!(
            &params.from,
            Some(
                openengine_cluster_protocol::RunResumeFrom::Answer {
                    request_id: None,
                    ..
                } | openengine_cluster_protocol::RunResumeFrom::Expiry { request_id: None }
            )
        ) {
            return Err(BackendError::invalid_params(
                openengine_cluster_protocol::SCHEMA_VIOLATION,
                "Answer and expiry operations require the original requestId".to_owned(),
                None,
            ));
        }
        self.backend().run_resume(self.context(), params).await
    }

    pub async fn run_discard_workspace(
        &self,
        params: RunDiscardWorkspaceParams,
    ) -> Result<RunDiscardWorkspaceResult, BackendError> {
        self.backend()
            .run_discard_workspace(self.context(), params)
            .await
    }
}
