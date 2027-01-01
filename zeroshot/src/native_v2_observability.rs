//! Ledger-backed native-v2 status, watch, logs, and live read-only attach.
//!
//! Durable history is reconstructed from the lean run ledger. A stopped runtime retains a minimal
//! in-memory failure status when persistence fails, without fabricating history. Live attach is a
//! deliberately separate, active-execution-only stream: it has no cursor, stores no history, and
//! cannot signal or cancel an execution when a viewer disconnects.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::FutureExt;
use openengine_cluster_protocol::{
    ActiveExecution, AgentAttachEvent, BoundedAssistantOutput, BoundedLogMessage, BoundedLogTarget,
    Cursor, ExecutionRef as PublicExecutionRef, LogLevel, LogRecord, RunAttachEventNotification,
    RunAttachParams, RunAttachResult, RunId, RunLogEventNotification, RunLogsParams, RunLogsResult,
    RunMetadata, RunStatus, RunStatusParams, RunStatusResult, RunWatchEventNotification,
    RunWatchParams, RunWatchResult, SubscriptionId, TokenUsage,
};
use thiserror::Error;

use crate::full_v1_reducer::ExecutionId;
use crate::native_v2_contract::{ExecutionRef, visible_text};
use crate::native_v2_runner::{AttachReceiveError, LiveOutputSource, ReadOnlyAttach};
use crate::native_v2_supervisor::{LiveOutputRegistrar, LiveOutputRegistration, LiveOutputUnavailable};
use crate::v2_run_ledger::{
    apply_stored_event, cursor_sequence, initial_cursor, NodeState, RunEvent, RunLedger,
    RunLedgerError, RunPhase, RunSnapshot, SafeLogStream, StoredRunEvent,
};

const POLL_INTERVAL: Duration = Duration::from_millis(25);
const LOG_TARGET: &str = "agent";

mod follow;
pub mod history;
pub(crate) mod lineage;
pub(crate) mod log_selection;
pub use lineage::{run_position, valid_run_position};
use follow::RunFollow;

mod runtime;
use runtime::RuntimeObservation;

mod projection;
pub(crate) use projection::public_suspension;
use projection::{
    bounded_attach_output, changes_public_status, log_notification, opaque_execution,
    require_active_reference, resolve_public_execution, run_metadata, status_from_snapshot,
    status_result,
};

#[cfg(test)]
#[path = "native_v2_observability/tests.rs"]
mod tests;

#[derive(Clone)]
pub struct NativeV2Observability {
    ledger: Arc<dyn RunLedger>,
    recovery: Option<Arc<dyn crate::native_v2_platform::CapsuleAllocator>>,
    history_control: history::control::ControlCache,
    live: LiveRegistry,
    runtime: RuntimeObservation,
    next_subscription: Arc<AtomicU64>,
}

impl NativeV2Observability {
    #[must_use]
    pub fn new(ledger: Arc<dyn RunLedger>) -> Self {
        Self {
            ledger,
            recovery: None,
            history_control: history::control::ControlCache::default(),
            live: LiveRegistry::default(),
            runtime: RuntimeObservation::default(),
            next_subscription: Arc::new(AtomicU64::new(1)),
        }
    }

    pub(crate) fn with_workspace_recovery(
        mut self,
        allocator: Arc<dyn crate::native_v2_platform::CapsuleAllocator>,
    ) -> Self {
        self.recovery = Some(allocator);
        self
    }

    /// Shares the existing ledger and projector; never initializes or recovers a controller.
    #[must_use]
    pub fn history(&self) -> history::RunHistoryService {
        history::RunHistoryService::with_sources(
            self.ledger.clone(),
            self.history_control.clone(),
            Some(history::status::RuntimeStatusReader::Target(self.clone())),
        )
    }

    pub(crate) async fn history_timeline(
        &self,
        family: &lineage::RunLineage,
        unrecorded: lineage::UnrecordedCut,
    ) -> Result<history::timeline::RunHistoryTimeline, RunLedgerError> {
        family
            .timeline(unrecorded, |id| {
                lineage::timeline_part(self.ledger.as_ref(), id, family.root(), unrecorded)
            })
            .await
            .map_err(|error| match error {
                lineage::LineageError::Read(error) => error,
                lineage::LineageError::Cycle => RunLedgerError::Corrupt,
            })
    }

    pub async fn status(
        &self,
        params: RunStatusParams,
    ) -> Result<RunStatusResult, NativeV2ObservationError> {
        if let Some(mut failure) = self.runtime.failure(&params.run_id) {
            // Retained failure status must remain observable while its ledger is stalled.
            if let Ok(Ok(steering)) = tokio::time::timeout(
                POLL_INTERVAL,
                crate::v2_run_ledger::steering::status(self.ledger.as_ref(), &params.run_id),
            )
            .await
            {
                failure.steering = steering;
            }
            return Ok(failure);
        }
        let result = match self.ledger.get(&params.run_id).await {
            Ok(Some(stored)) => self.runtime.observe(&stored.snapshot),
            Ok(None) => Err(NativeV2ObservationError::RunNotFound),
            Err(error) => Err(error.into()),
        };
        let mut result =
            result.or_else(|error| self.runtime.failure(&params.run_id).ok_or(error))?;
        if let Some(allocator) = &self.recovery {
            result.workspace_recovery = allocator.workspace_recovery(&params.run_id).await;
        }
        result.steering =
            crate::v2_run_ledger::steering::status(self.ledger.as_ref(), &params.run_id).await?;
        Ok(result)
    }

    pub(crate) async fn watch_part(
        &self,
        params: RunWatchParams,
        previous_usage: Option<TokenUsage>,
        follow: Option<RunFollow>,
    ) -> Result<(RunWatchResult, RunWatchSubscription), NativeV2ObservationError> {
        let start = params.from_cursor.unwrap_or_else(initial_cursor);
        let subscription_id = self.subscription_id("watch");
        let mut complete = self.ledger.snapshot_and_tail(&params.run_id, None).await?;
        subscriptions::clip_tail(follow.as_ref(), &params.run_id, &mut complete)?;
        self.runtime.observe(&complete.snapshot)?;
        let start_sequence = cursor_sequence(&start)?;
        if start_sequence > cursor_sequence(&complete.snapshot.cursor)? {
            return Err(RunLedgerError::CursorAhead.into());
        }
        let scanned_through = complete
            .events
            .last()
            .map_or_else(initial_cursor, |event| event.cursor.clone());
        let result = RunWatchResult {
            subscription_id: subscription_id.clone(),
            run_id: params.run_id.clone(),
            at_cursor: start.clone(),
        };
        let mut subscription = RunWatchSubscription {
            follow,
            ledger: self.ledger.clone(),
            runtime: self.runtime.clone(),
            subscription_id,
            run_id: params.run_id,
            scanned_through,
            after: start_sequence,
            projection: complete.snapshot.replay_seed(),
            previous_usage,
            pending: VecDeque::new(),
        };
        subscription.enqueue(&complete.events)?;
        Ok((result, subscription))
    }

    pub(crate) async fn logs_part(
        &self,
        params: RunLogsParams,
        follow: Option<RunFollow>,
    ) -> Result<(RunLogsResult, RunLogsSubscription), NativeV2ObservationError> {
        let start = params.from_cursor.unwrap_or_else(initial_cursor);
        let mut tail = self
            .ledger
            .snapshot_and_tail(&params.run_id, Some(&start))
            .await?;
        subscriptions::clip_tail(follow.as_ref(), &params.run_id, &mut tail)?;
        self.runtime.observe(&tail.snapshot)?;
        let execution = params
            .execution
            .as_ref()
            .map(|public| resolve_public_execution(&tail.snapshot, public))
            .transpose()?;
        let subscription_id = self.subscription_id("logs");
        let result = RunLogsResult {
            through_cursor: params.through_cursor.clone(),
            subscription_id: subscription_id.clone(),
            run_id: params.run_id.clone(),
            at_cursor: start.clone(),
        };
        if let Some(through) = &params.through_cursor {
            let upper = cursor_sequence(through)?;
            tail.events
                .retain(|event| cursor_sequence(&event.cursor).is_ok_and(|at| at <= upper));
        }
        let pending = tail
            .events
            .iter()
            .filter_map(|stored| {
                log_notification(&subscription_id, &tail.snapshot, execution, stored).transpose()
            })
            .collect::<Result<VecDeque<_>, _>>()?;
        let scanned_through = tail
            .events
            .last()
            .map_or_else(|| start.clone(), |event| event.cursor.clone());
        let subscription = RunLogsSubscription {
            follow,
            ledger: self.ledger.clone(),
            runtime: self.runtime.clone(),
            subscription_id,
            run_id: params.run_id,
            execution,
            through: params.through_cursor,
            scanned_through,
            pending,
        };
        Ok((result, subscription))
    }

    /// Registers one active runner output source for live read-only attach.
    ///
    /// Durable output remains owned by the supervisor and run ledger. The returned registration
    /// is explicitly closed after completion; neither it nor any attached viewer owns execution.
    pub async fn register_live_execution(
        &self,
        reference: &ExecutionRef,
        source: LiveOutputSource,
    ) -> Result<LiveExecutionRegistration, NativeV2ObservationError> {
        let stored = self
            .ledger
            .get(&reference.run_id)
            .await?
            .ok_or(NativeV2ObservationError::RunNotFound)?;
        self.runtime.observe(&stored.snapshot)?;
        require_active_reference(&stored.snapshot, reference)?;
        let public_execution = opaque_execution(reference)?;
        let key = self
            .live
            .register(reference.run_id.clone(), public_execution.clone(), source)
            .await?;
        Ok(LiveExecutionRegistration {
            registry: self.live.clone(),
            key: Some(key),
            public_execution,
        })
    }

    pub async fn attach(
        &self,
        params: RunAttachParams,
    ) -> Result<(RunAttachResult, RunAttachSubscription), NativeV2ObservationError> {
        let stored = self
            .ledger
            .get(&params.run_id)
            .await?
            .ok_or(NativeV2ObservationError::RunNotFound)?;
        let execution = resolve_public_execution(&stored.snapshot, &params.execution)?;
        let node = stored
            .snapshot
            .executions
            .get(&execution)
            .ok_or(NativeV2ObservationError::ExecutionNotFound)?;
        if !matches!(node.state, NodeState::Active) {
            return Err(NativeV2ObservationError::ExecutionNotActive);
        }
        let receiver = self
            .live
            .subscribe(&params.run_id, &params.execution)
            .await
            .ok_or(NativeV2ObservationError::ExecutionNotLive)?;
        let subscription_id = self.subscription_id("attach");
        let result = RunAttachResult {
            subscription_id: subscription_id.clone(),
            part_id: params.run_id.clone(),
            run_id: params.run_id.clone(),
            execution: params.execution.clone(),
        };
        let subscription = RunAttachSubscription {
            subscription_id,
            run_id: params.run_id,
            execution: params.execution,
            initial_working: true,
            settled: false,
            receiver,
        };
        Ok((result, subscription))
    }

    pub(crate) fn track_runtime(
        &self,
        snapshot: &RunSnapshot,
        admitted: Option<&crate::native_v2_contract::AdmittedRun>,
    ) -> Result<(), NativeV2ObservationError> {
        self.runtime.track(snapshot, admitted)
    }

    pub(crate) fn public_runtime_failures(
        &self,
        root: &RunId,
    ) -> Vec<(RunStatusResult, runtime::PublicRuntime)> {
        self.runtime.public_failures(root)
    }

    pub(crate) fn runtime_failed(&self, run_id: &RunId) {
        self.runtime.fail(run_id, None);
    }

    pub(crate) fn runtime_failed_with_cause(&self, run_id: &RunId, cause: &str) {
        self.runtime.fail(run_id, Some(cause));
    }

    pub(crate) async fn refresh_runtime(&self, run_id: &RunId) {
        let refreshed = std::panic::AssertUnwindSafe(self.ledger.get(run_id))
            .catch_unwind()
            .await;
        if let Ok(Ok(Some(stored))) = refreshed {
            let _ = self.runtime.observe(&stored.snapshot);
        }
    }

    pub(crate) fn runtime_finished(&self, run_id: &RunId) {
        self.runtime.finish(run_id);
    }

    fn subscription_id(&self, kind: &str) -> SubscriptionId {
        let sequence = self.next_subscription.fetch_add(1, Ordering::Relaxed);
        SubscriptionId::new(format!("v2-{kind}-{sequence}"))
    }
}

#[derive(Debug, Error)]
pub enum NativeV2ObservationError {
    #[error(
        "invalid log selection: --tail must be between 1 and 10000; throughCursor requires noFollow"
    )]
    InvalidLogSelection,
    #[error("run was not found")]
    RunNotFound,
    #[error("execution selector was not found in the run")]
    ExecutionNotFound,
    #[error("execution is not active")]
    ExecutionNotActive,
    #[error("execution has no live attach source")]
    ExecutionNotLive,
    #[error("live execution is already registered")]
    AlreadyLive,
    #[error("live attach fell behind; reconnect through durable logs")]
    AttachLagged,
    #[error("live attach is closed")]
    AttachClosed,
    #[error("durable run state is inconsistent")]
    InvalidState,
    #[error("run history was rewound; reload the run without the previous cursor")]
    HistoryReset,
    #[error(transparent)]
    Ledger(#[from] RunLedgerError),
}

pub struct LiveExecutionRegistration {
    registry: LiveRegistry,
    key: Option<LiveKey>,
    public_execution: PublicExecutionRef,
}

impl LiveExecutionRegistration {
    #[must_use]
    pub fn public_execution(&self) -> &PublicExecutionRef {
        &self.public_execution
    }

    pub async fn close(mut self) {
        if let Some(key) = self.key.take() {
            self.registry.remove(&key);
        }
    }
}

impl Drop for LiveExecutionRegistration {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            self.registry.remove(&key);
        }
    }
}

#[async_trait]
impl LiveOutputRegistrar for NativeV2Observability {
    async fn register(
        &self,
        reference: &ExecutionRef,
        source: LiveOutputSource,
    ) -> Result<Box<dyn LiveOutputRegistration>, LiveOutputUnavailable> {
        NativeV2Observability::register_live_execution(self, reference, source)
            .await
            .map(|registration| Box::new(registration) as Box<dyn LiveOutputRegistration>)
            .map_err(|_| LiveOutputUnavailable)
    }
}

#[async_trait]
impl LiveOutputRegistration for LiveExecutionRegistration {
    async fn close(self: Box<Self>) {
        LiveExecutionRegistration::close(*self).await;
    }
}

mod subscriptions;
pub use subscriptions::{RunAttachSubscription, RunLogsSubscription, RunWatchSubscription};
#[derive(Clone, Default)]
struct LiveRegistry {
    entries: Arc<Mutex<BTreeMap<LiveKey, LiveOutputSource>>>,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct LiveKey {
    run_id: RunId,
    execution: PublicExecutionRef,
}

impl LiveRegistry {
    async fn register(
        &self,
        run_id: RunId,
        execution: PublicExecutionRef,
        source: LiveOutputSource,
    ) -> Result<LiveKey, NativeV2ObservationError> {
        let key = LiveKey { run_id, execution };
        let mut entries = self.entries();
        if entries.contains_key(&key) {
            return Err(NativeV2ObservationError::AlreadyLive);
        }
        entries.insert(key.clone(), source);
        Ok(key)
    }

    async fn subscribe(
        &self,
        run_id: &RunId,
        execution: &PublicExecutionRef,
    ) -> Option<ReadOnlyAttach> {
        self.entries()
            .get(&LiveKey {
                run_id: run_id.clone(),
                execution: execution.clone(),
            })
            .map(LiveOutputSource::subscribe)
    }

    fn remove(&self, key: &LiveKey) {
        self.entries().remove(key);
    }

    fn entries(&self) -> MutexGuard<'_, BTreeMap<LiveKey, LiveOutputSource>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl RunWatchSubscription {
    fn enqueue(&mut self, events: &[StoredRunEvent]) -> Result<(), NativeV2ObservationError> {
        for stored in events {
            let sequence = cursor_sequence(&stored.cursor)?;
            apply_stored_event(&mut self.projection, stored)?;
            if sequence > self.after && changes_public_status(&stored.event) {
                let mut status = status_from_snapshot(&self.projection)?;
                if let RunStatus::Finished { metadata, .. }
                | RunStatus::Suspended { metadata, .. } = &mut status
                {
                    crate::v2_run_ledger::merge_usage(
                        &mut metadata.token_usage,
                        self.previous_usage.as_ref(),
                    )?;
                }
                self.pending.push_back(RunWatchEventNotification {
                    recorded_at: stored.recorded_at,
                    subscription_id: self.subscription_id.clone(),
                    part_id: self.projection.run_id.clone(),
                    run_id: self.projection.run_id.clone(),
                    title: self.projection.title.clone(),
                    source: self.projection.source.clone(),
                    workspace: self.projection.workspace.clone(),
                    context_sources: self.projection.context_sources.clone(),
                    size: self.projection.size.clone(),
                    cursor: stored.cursor.clone(),
                    delivery_status: self.projection.delivery_status(),
                    status,
                });
            }
        }
        Ok(())
    }
}
