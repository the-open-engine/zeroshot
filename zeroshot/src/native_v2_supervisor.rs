//! Lean native-v2 run supervision.
//!
//! One supervisor owns one admitted run. It repeatedly folds durable execution history through
//! the full-v1 reducer, records reducer-authorized dispatches before starting them, settles the
//! resulting node completions, and reduces again until terminal. Provider details and credential
//! values remain behind the injected environment and runner ports.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::FutureExt;
use openengine_cluster_protocol::{
    EnumLabel, GraphNode, NodeInstructions, NodeName, RunId, TerminalResult, WorkerErrorCode,
    WorkerOutcome,
};
use openengine_cluster_server::admission::VerifiedGraph;
use serde_json::Value;
use thiserror::Error;
use tokio::sync::{oneshot, watch, Mutex};
use tokio::task::JoinSet;

use crate::full_v1_reducer::{
    Decision, DurableExecution, DurableExecutionState, ExecutionId, ExecutionVoidReason,
    FullV1Reducer, HistoryPosition, ReducerError, ReductionInput,
};
use crate::native_v2_admission::{DeliveryPolicy, sole_delivery_node, writer_nodes};
use crate::native_v2_contract::{AdmittedRun, ExecutionRef, NodeCompletion, NodeInvocation};
use crate::native_v2_delivery::is_matching_success_receipt;
use crate::native_v2_runner::{
    DurableNodeEvent, LiveOutputSource, LiveOutputStream, NodeHandle, NodeRunRequest, NodeRunner,
    NodeRunnerError,
};
#[cfg(test)]
use crate::native_v2_runner::ResolvedEnvironment;
use crate::v2_run_ledger::{
    NodeSnapshot, NodeState, RunEvent, RunLedger, RunLedgerError, RunPhase, RunSnapshot,
    SafeLogLine, SafeLogStream, StoredRun, cursor_sequence,
};

#[cfg(test)]
#[path = "native_v2_supervisor/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "native_v2_supervisor/tests/suspension/publication_store.rs"]
pub(crate) mod publication_test_store;

#[path = "native_v2_checkpoints.rs"]
pub mod checkpoints;
mod inbox;
mod publication;

pub(crate) fn pending_file_publication(
    stored: &StoredRun,
) -> Result<Option<crate::native_v2_files::publication::FilePublication>, NativeV2SupervisorError> {
    use crate::native_v2_files::{FilePublicationOwner, publication::FilePublication};
    let snapshot = &stored.snapshot;
    if snapshot.force_stop_requested
        || snapshot.phase != RunPhase::Running
        || snapshot.primary_graph.is_some()
    {
        return Ok(None);
    }
    let (owner, paths) = if let Some(pending) = &snapshot.pending_request {
        let openengine_cluster_protocol::RunSuspension::Request { request, .. } =
            &pending.suspension
        else {
            return Err(NativeV2SupervisorError::InvalidState);
        };
        (
            FilePublicationOwner::Request {
                run_id: snapshot.run_id.clone(),
                request: openengine_cluster_protocol::IdempotencyKey::new(request.id.as_str())
                    .map_err(|_| NativeV2SupervisorError::InvalidState)?,
            },
            pending.paths.clone(),
        )
    } else {
        if snapshot.active_executions().next().is_some() {
            return Ok(None);
        }
        let reduced = reduce(&stored.admitted, snapshot)?;
        if !matches!(reduced.terminal, Some(TerminalResult::Succeeded { .. })) {
            return Ok(None);
        }
        (
            FilePublicationOwner::Final {
                run_id: snapshot.run_id.clone(),
            },
            reduced.artifacts,
        )
    };
    if paths.is_empty() {
        return Ok(None);
    }
    let (_, cancellation) = watch::channel(false);
    Ok(Some(FilePublication {
        public_run_id: stored.admitted.public_run_id.clone(),
        owner,
        paths,
        inputs: Vec::new(), // A receipt lookup never opens a path.
        now: crate::native_v2_runner::current_timestamp(),
        cancellation: crate::execution::driver::DriverCancellation::new(cancellation),
        preflight: Arc::new(|_| Ok(())), // Receipt lookup only; replay installs the actual envelopes.
    }))
}

const FIRST_IDENTITY: u64 = 1;
pub(crate) const SUSPENSION_STEER_RETRY: &str =
    "run suspension handoff has started; send the steer again shortly";

/// Optional live-observation seam. The supervisor retains cancellation and completion ownership;
/// a registration grants read-only subscription and is closed after durable output is drained.
#[async_trait]
pub trait LiveOutputRegistrar: Send + Sync {
    async fn register(
        &self,
        reference: &ExecutionRef,
        source: LiveOutputSource,
    ) -> Result<Box<dyn LiveOutputRegistration>, LiveOutputUnavailable>;
}

#[async_trait]
pub trait LiveOutputRegistration: Send {
    async fn close(self: Box<Self>);
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
#[error("live output registration is unavailable")]
pub struct LiveOutputUnavailable;

/// Why the run-local runtime is being destroyed before durable terminal truth is written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunRuntimeExit {
    Completed,
    Failed,
    ForceStopped,
    RuntimeLost,
    Suspended,
}

/// Optional runtime cleanup seam used by the platform controller.
///
/// Returning success is an acknowledgement that the disposable runtime is gone. The supervisor
/// never appends a terminal event before this acknowledgement.
#[async_trait]
pub trait RunRuntimeCleanup: Send + Sync {
    async fn cleanup(&self, exit: RunRuntimeExit) -> Result<(), RuntimeCleanupUnavailable>;
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
#[error("run runtime cleanup could not be confirmed")]
pub struct RuntimeCleanupUnavailable;

#[derive(Debug, Error)]
pub enum NativeV2SupervisorError {
    #[error("file publication is unavailable on this host")]
    FilePublicationUnavailable,
    #[error("file publication failed: {0}")]
    FilePublication(std::io::Error),
    #[error(transparent)]
    InboxSync(#[from] crate::native_v2_request::inbox::InboxWaitSyncError),
    #[error("run is suspended")]
    Suspended,
    #[error("run was not found")]
    RunNotFound,
    #[error("durable run state is inconsistent with the active supervisor")]
    InvalidState,
    #[error("provider process cleanup could not be confirmed")]
    CleanupUnconfirmed,
    #[error("a supervisor task failed")]
    Task,
    #[error("supervisor task panicked")]
    TaskPanicked,
    #[error(transparent)]
    RuntimeCleanup(#[from] RuntimeCleanupUnavailable),
    #[error(transparent)]
    Checkpoint(#[from] checkpoints::CheckpointError),
    #[error(transparent)]
    Ledger(#[from] RunLedgerError),
    #[error(transparent)]
    Reducer(#[from] ReducerError),
}

/// A single-run controller. Calls to `drive` are serialized, while `force_stop` remains able to
/// interrupt an in-flight drive.
#[derive(Clone)]
pub struct NativeV2Supervisor {
    run_id: RunId,
    ledger: Arc<dyn RunLedger>,
    runner: Arc<dyn NodeRunner>,
    environment: Arc<RunEnvironment>,
    delivery_policy: DeliveryPolicy,
    live_output: Option<Arc<dyn LiveOutputRegistrar>>,
    runtime_cleanup: Option<Arc<dyn RunRuntimeCleanup>>,
    file_publisher: Option<Arc<dyn crate::native_v2_files::publication::RunFilePublisher>>,
    checkpoints: Option<Arc<dyn checkpoints::RunCheckpointStore>>,
    postmortem: Option<Arc<dyn crate::active_memory::postmortem::RunPostmortem>>,
    runtime_lost: Arc<AtomicBool>,
    force_requested: Arc<AtomicBool>,
    suspending: Arc<AtomicBool>,
    resolution_stop: watch::Sender<bool>,
    version_initialized: Arc<Mutex<bool>>,
    conversations_initialized: Arc<Mutex<bool>>,
    conversation_notices: Arc<Mutex<BTreeSet<(NodeName, &'static str)>>>,
    drive_turn: Arc<Mutex<()>>,
    branch_turn: Arc<Mutex<AdmittedAnswers>>,
    branch_changed: Arc<tokio::sync::Notify>,
    suspend_turn: Arc<Mutex<()>>,
    steering_closed: Arc<Mutex<bool>>,
    run_started: watch::Sender<bool>,
    suspend_signal: watch::Sender<bool>,
    wall_clock: crate::native_v2_wait::WallClock,
    wait_threshold: Option<Duration>,
    request_grace: Duration,
    request_inbox: Option<Arc<dyn crate::native_v2_hosting::HostedWorkspaceStorage>>,
}

impl NativeV2Supervisor {
    #[must_use]
    pub fn new(
        run_id: RunId,
        ledger: Arc<dyn RunLedger>,
        runner: Arc<dyn NodeRunner>,
        environment: Arc<RunEnvironment>,
    ) -> Self {
        Self {
            run_id,
            ledger,
            runner,
            environment,
            delivery_policy: DeliveryPolicy::Optional,
            live_output: None,
            runtime_cleanup: None,
            file_publisher: None,
            checkpoints: None,
            postmortem: None,
            runtime_lost: Arc::new(AtomicBool::new(false)),
            force_requested: Arc::new(AtomicBool::new(false)),
            suspending: Arc::new(AtomicBool::new(false)),
            resolution_stop: watch::channel(false).0,
            conversations_initialized: Arc::default(),
            conversation_notices: Arc::default(),
            version_initialized: Arc::new(Mutex::new(false)),
            drive_turn: Arc::new(Mutex::new(())),
            branch_turn: Default::default(),
            branch_changed: Default::default(),
            suspend_turn: Arc::new(Mutex::new(())),
            steering_closed: Arc::new(Mutex::new(false)),
            run_started: watch::channel(false).0,
            suspend_signal: watch::channel(false).0,
            wall_clock: Arc::new(crate::native_v2_runner::current_timestamp),
            wait_threshold: None,
            request_grace: Duration::ZERO,
            request_inbox: None,
        }
    }

    #[must_use]
    pub fn with_delivery_policy(mut self, policy: DeliveryPolicy) -> Self {
        self.delivery_policy = policy;
        self
    }

    #[must_use]
    pub fn with_live_output(mut self, registrar: Arc<dyn LiveOutputRegistrar>) -> Self {
        self.live_output = Some(registrar);
        self
    }

    #[must_use]
    pub fn with_file_publisher(
        mut self,
        publisher: Option<Arc<dyn crate::native_v2_files::publication::RunFilePublisher>>,
    ) -> Self {
        self.file_publisher = publisher;
        self
    }

    async fn publish_files(
        &self,
        owner: crate::native_v2_files::FilePublicationOwner,
        paths: BTreeMap<openengine_cluster_protocol::FieldName, String>,
        preflight: crate::native_v2_files::publication::PublicationPreflight,
    ) -> Result<openengine_cluster_protocol::PublishedFiles, NativeV2SupervisorError> {
        if paths.is_empty() {
            preflight(&Default::default()).map_err(NativeV2SupervisorError::FilePublication)?;
            return Ok(Default::default());
        }
        if self.force_requested.load(Ordering::Acquire) {
            return Err(NativeV2SupervisorError::FilePublication(
                std::io::Error::from(std::io::ErrorKind::Interrupted),
            ));
        }
        let public_run_id = self
            .ledger
            .get(&self.run_id)
            .await?
            .ok_or(NativeV2SupervisorError::InvalidState)?
            .admitted
            .public_run_id;
        let files = self
            .file_publisher
            .as_ref()
            .ok_or(NativeV2SupervisorError::FilePublicationUnavailable)?
            .publish(crate::native_v2_files::publication::FilePublication {
                public_run_id,
                owner,
                paths,
                inputs: self.runner.file_inputs(),
                now: (self.wall_clock)(),
                cancellation: crate::execution::driver::DriverCancellation::new(
                    self.resolution_stop.subscribe(),
                ),
                preflight: preflight.clone(),
            })
            .await
            .map_err(NativeV2SupervisorError::FilePublication)?;
        preflight(&files).map_err(NativeV2SupervisorError::FilePublication)?;
        Ok(files)
    }

    pub fn with_runtime_cleanup(mut self, cleanup: Arc<dyn RunRuntimeCleanup>) -> Self {
        self.runtime_cleanup = Some(cleanup);
        self
    }

    #[must_use]
    pub fn with_checkpoints(
        mut self,
        store: Option<Arc<dyn checkpoints::RunCheckpointStore>>,
    ) -> Self {
        if let Some(store) = &store {
            store.set_run_log(self.run_id.clone(), self.ledger.clone());
        }
        self.checkpoints = store;
        self
    }

    #[must_use]
    pub fn with_postmortem(
        mut self,
        postmortem: Option<Arc<dyn crate::active_memory::postmortem::RunPostmortem>>,
    ) -> Self {
        self.postmortem = postmortem;
        self
    }

    /// Configures the host's in-place wait threshold; no threshold means all waits stay in place.
    #[must_use]
    pub fn with_wait_threshold(mut self, threshold: Option<Duration>) -> Self {
        self.wait_threshold = threshold;
        self
    }

    #[must_use]
    pub(crate) fn with_request_grace(mut self, grace: Duration) -> Self {
        self.request_grace = grace;
        self
    }

    #[must_use]
    pub fn with_wall_clock(mut self, clock: crate::native_v2_wait::WallClock) -> Self {
        self.wall_clock = clock;
        self
    }

    pub async fn suspend(&self) -> Result<(), NativeV2SupervisorError> {
        let _turn = self.suspend_turn.lock().await;
        self.ledger.request_suspend(&self.run_id).await?;
        self.suspend_signal.send_replace(true);
        Ok(())
    }

    /// Drives the attempt until durable terminal completion or suspension.
    pub async fn drive(&self) -> Result<TerminalResult, NativeV2SupervisorError> {
        let _turn = self.drive_turn.lock().await;
        if let Some(hooks) = self.runner.delivery_hooks() {
            hooks.bind_ledger(self.run_id.clone(), self.ledger.clone());
        }
        match self.initialize().await? {
            Initialization::Terminal(terminal) => Ok(terminal),
            Initialization::Program(program) => {
                if let Some(hooks) = self.runner.delivery_hooks() {
                    hooks.configure_networks(&program.admitted.graph.networks);
                }
                self.drive_program(program).await
            }
        }
    }

    async fn initialize(&self) -> Result<Initialization, NativeV2SupervisorError> {
        let mut stored = match self.initialize_version().await? {
            Some(stored) => stored,
            None => self.load().await?,
        };
        if let Some(terminal) = self.initialized_terminal(&stored).await? {
            return Ok(Initialization::Terminal(terminal));
        }
        if stored.snapshot.phase == RunPhase::Admitted {
            stored.snapshot = self
                .ledger
                .append(&self.run_id, vec![RunEvent::RunStarted])
                .await?
                .snapshot;
            if let Some(store) = self
                .checkpoints
                .as_ref()
                .filter(|s| s.capture_root_on_start())
            {
                match store.prepared_root(&stored.admitted).await {
                    Err(error) if error.was_stopped() => self.force_stop().await?,
                    result => result?,
                }
            }
        }
        if stored.snapshot.phase == RunPhase::Suspended {
            return Err(NativeV2SupervisorError::Suspended);
        }
        if stored.snapshot.phase != RunPhase::Running {
            return Err(NativeV2SupervisorError::InvalidState);
        }
        self.run_started.send_replace(true);
        {
            let mut initialized = self.conversations_initialized.lock().await;
            if !*initialized {
                if let Some(store) = &self.checkpoints {
                    self.runner
                        .restore_conversations(
                            &stored.snapshot.execution_seed,
                            store.restored_conversations().await,
                        )
                        .await;
                }
                *initialized = true;
            }
        }
        let catalog = execution_catalog(&stored.admitted.graph.root);
        Ok(Initialization::Program(Box::new(RunProgram {
            timeouts: catalog.timeouts,
            instructions: catalog.instructions,
            admitted: stored.admitted,
        })))
    }

    async fn initialize_version(&self) -> Result<Option<StoredRun>, NativeV2SupervisorError> {
        // Drive and force-stop can both reach an empty ledger before either appends its version.
        let mut initialized = self.version_initialized.lock().await;
        if *initialized {
            // Later force-stops must reach persistence without depending on ledger reads.
            return Ok(None);
        }
        let mut stored = self.load().await?;
        logging::record_run_version(self.ledger.as_ref(), &mut stored).await?;
        if stored.snapshot.terminal.is_none()
            && let Some(reason) = self
                .postmortem
                .as_ref()
                .and_then(|work| work.initialization_error())
        {
            stored.snapshot = self
                .ledger
                .append(
                    &self.run_id,
                    vec![logging::error_log(None, reason.to_owned(), None)?],
                )
                .await?
                .snapshot;
        }
        *initialized = true;
        Ok(Some(stored))
    }

    async fn initialized_terminal(
        &self,
        stored: &StoredRun,
    ) -> Result<Option<TerminalResult>, NativeV2SupervisorError> {
        if let Some(terminal) = stored.snapshot.terminal.clone() {
            return Ok(Some(terminal));
        }
        if let Some(primary) = &stored.snapshot.primary_graph {
            return self
                .finish_reduction(&stored.admitted, &stored.snapshot, primary.result.clone())
                .await
                .map(Some);
        }
        if self.force_requested.load(Ordering::Acquire)
            || stored.snapshot.force_stop_requested
            || stored.snapshot.phase == RunPhase::Stopping
        {
            return self.terminalize_force(&mut JoinSet::new()).await.map(Some);
        }
        if let Some(pending) = stored.snapshot.pending_request.clone() {
            self.publish_pending_request(pending).await?;
            if stored.snapshot.active_executions().next().is_none() {
                return Ok(None);
            }
        }
        if stored.snapshot.active_executions().next().is_some() {
            return self.terminalize_lost(&mut JoinSet::new()).await.map(Some);
        }
        Ok(None)
    }

    async fn drive_program(
        &self,
        program: Box<RunProgram>,
    ) -> Result<TerminalResult, NativeV2SupervisorError> {
        let mut active = ActiveDispatches::default();
        // Retain task ownership across unwinding so peer output drains before failure is settled.
        // No provider values or panic payloads are copied into diagnostics.
        let result = std::panic::AssertUnwindSafe(self.drive_active_program(&program, &mut active))
            .catch_unwind()
            .await
            .unwrap_or(Err(NativeV2SupervisorError::TaskPanicked));
        if result.is_err() && !matches!(result, Err(NativeV2SupervisorError::Suspended)) {
            self.resolution_stop.send_replace(true);
            self.runner.close_run(&self.run_id).await;
            // Keep ownership until every task has stopped, even when another output append failed.
            self.drain_failed_tasks(&mut active.tasks).await;
        }
        result
    }

    async fn drive_active_program(
        &self,
        program: &RunProgram,
        active: &mut ActiveDispatches,
    ) -> Result<TerminalResult, NativeV2SupervisorError> {
        loop {
            match self.advance(program, active).await {
                Ok(Some(terminal)) => return Ok(terminal),
                Ok(None) => {}
                Err(NativeV2SupervisorError::Checkpoint(error)) if error.was_stopped() => {
                    // Checkpoint operations drain their native processes before acknowledging a
                    // stop. Latch the same intent even if the process listener won the race with
                    // the server's force request, then let the ordinary stop path settle it.
                    self.force_stop().await?;
                }
                Err(NativeV2SupervisorError::Ledger(
                    error @ RunLedgerError::NodeInputTooLarge { .. },
                )) => {
                    return self
                        .terminalize_input_failure(&mut active.tasks, &error.to_string())
                        .await;
                }
                Err(NativeV2SupervisorError::FilePublication(error))
                    if error.kind() == std::io::ErrorKind::Interrupted
                        && self.force_requested.load(Ordering::Acquire) => {}
                Err(error) => return Err(error),
            }
        }
    }

    async fn advance(
        &self,
        program: &RunProgram,
        active: &mut ActiveDispatches,
    ) -> Result<Option<TerminalResult>, NativeV2SupervisorError> {
        // Read and act on one frontier while answers are serialized. A waiting controller
        // releases the turn so an answer can advance its own branch.
        let turn = self.branch_turn.lock().await;
        let snapshot = &self.snapshot().await?;
        if let Some(terminal) = &snapshot.terminal {
            drop(turn);
            self.resolution_stop.send_replace(true);
            self.runner.close_run(&self.run_id).await;
            return Ok(Some(terminal.clone()));
        }
        if self.runtime_lost.load(Ordering::Acquire) {
            drop(turn);
            return self.terminalize_lost(&mut active.tasks).await.map(Some);
        }
        if self.force_requested.load(Ordering::Acquire) || snapshot.force_stop_requested {
            drop(turn);
            return self.terminalize_force(&mut active.tasks).await.map(Some);
        }
        if self.sync_inbox_frontier(snapshot, false).await? {
            return Ok(None);
        }
        let reduction = reduce(&program.admitted, snapshot)?;
        let voids = void_decisions(&reduction.decisions);
        if !voids.is_empty() {
            self.cancel_voids(voids, active).await?;
            return Ok(None);
        }
        if let Some(terminal) = reduction.terminal {
            if !active.is_quiescent(snapshot) {
                return Err(NativeV2SupervisorError::InvalidState);
            }
            return self
                .finish_reduction(&program.admitted, snapshot, terminal)
                .await
                .map(Some);
        }
        if active.is_quiescent(snapshot)
            && let Some(boundary) = &reduction.boundary
        {
            if !continues_group(snapshot, boundary) {
                self.checkpoint_boundary(&program.admitted, boundary)
                    .await?;
                if active.boundary.as_ref() != Some(boundary) {
                    self.check_suspension_at(boundary).await?;
                }
            }
            active.boundary = Some(boundary.clone());
        }
        if !self.dispatch_frontier(program, reduction, active).await? {
            if snapshot.branches.values().any(|b| b.suspension.is_some()) {
                self.await_branches(snapshot, active, turn).await?;
            } else {
                drop(turn);
                self.await_completion(active).await?;
            }
        }
        Ok(None)
    }

    async fn capture_conversations(
        &self,
        store: &dyn checkpoints::RunCheckpointStore,
    ) -> Result<(), NativeV2SupervisorError> {
        let captured = self
            .runner
            .capture_conversations_until_stopped(
                &self.run_id,
                crate::execution::driver::DriverCancellation::new(self.resolution_stop.subscribe()),
            )
            .await;
        let mut notices = self.conversation_notices.lock().await;
        let mut events = Vec::new();
        for (node, reason) in captured.notices {
            if notices.insert((node.clone(), reason)) {
                events.push(RunEvent::SafeLog {
                    execution: None,
                    timestamp: (self.wall_clock)(),
                    stream: SafeLogStream::System,
                    line: SafeLogLine::new(format!(
                        "node {} conversation was not saved: {reason}",
                        node.as_str()
                    ))?,
                    diagnostic: None,
                });
            }
        }
        if !events.is_empty() {
            self.ledger.append(&self.run_id, events).await?;
        }
        // Storage implementations may predate this payload. Capture never fails the checkpoint.
        let _ = store.retain_conversations(captured.files).await;
        Ok(())
    }

    async fn checkpoint_boundary(
        &self,
        admitted: &AdmittedRun,
        boundary: &crate::full_v1_reducer::ExecutionBoundary,
    ) -> Result<(), NativeV2SupervisorError> {
        if let Some(store) = &self.checkpoints {
            if admitted.runtime.workspace_checkpoints {
                self.capture_conversations(store.as_ref()).await?;
            }
            // Conversation capture may append a diagnostic. Freeze the actual ledger prefix
            // after capture, so retained evidence and structural replay share the same cut.
            let snapshot = self.snapshot().await?;
            store
                .enter_settled(checkpoints::SettledCheckpoint {
                    run_id: &self.run_id,
                    through_cursor: &snapshot.cursor,
                    boundary,
                    history: &durable_history(&snapshot)?,
                })
                .await?;
        }
        Ok(())
    }

    async fn check_suspension_at(
        &self,
        boundary: &crate::full_v1_reducer::ExecutionBoundary,
    ) -> Result<(), NativeV2SupervisorError> {
        if self.snapshot().await?.suspend_requested {
            self.suspend_at(openengine_cluster_protocol::RunSuspension::Command {
                node: boundary.node.clone(),
                created_at: (self.wall_clock)(),
            })
            .await?;
        }
        Ok(())
    }

    async fn finish_reduction(
        &self,
        admitted: &AdmittedRun,
        snapshot: &RunSnapshot,
        terminal: TerminalResult,
    ) -> Result<TerminalResult, NativeV2SupervisorError> {
        let terminal = self
            .latch_primary_graph(admitted, snapshot, terminal)
            .await?;
        let succeeded = matches!(terminal, TerminalResult::Succeeded { .. });
        if !succeeded
            && admitted.runtime.workspace_checkpoints
            && let Some(store) = &self.checkpoints
        {
            self.capture_conversations(store.as_ref()).await?;
        }
        self.runner.close_run(&self.run_id).await;
        self.finish_failed_checkpoints(succeeded, snapshot).await?;
        let exit = if succeeded {
            RunRuntimeExit::Completed
        } else {
            RunRuntimeExit::Failed
        };
        self.cleanup_runtime(exit).await?;
        let terminal = self.append_terminal(terminal).await?;
        self.discard_successful_checkpoints(succeeded).await;
        Ok(terminal)
    }

    async fn latch_primary_graph(
        &self,
        admitted: &AdmittedRun,
        snapshot: &RunSnapshot,
        terminal: TerminalResult,
    ) -> Result<TerminalResult, NativeV2SupervisorError> {
        let terminal = if let Some(primary) = &snapshot.primary_graph {
            // Retrying finalization never starts optional model work a second time.
            if primary.auxiliary_pending {
                self.ledger
                    .append(
                        &self.run_id,
                        vec![RunEvent::RunTokenUsageObserved { usage: None }],
                    )
                    .await?;
            }
            primary.result.clone()
        } else {
            let mut terminal =
                enforce_delivery_terminal(self.delivery_policy, admitted, snapshot, terminal)?;
            terminal.auxiliary_pending = self.enabled_postmortem(admitted, snapshot).is_some();
            let mut events = Vec::new();
            if matches!(terminal.result, TerminalResult::Succeeded { .. }) {
                let reduced = reduce(admitted, snapshot)?;
                let artifacts = self
                    .publish_files(
                        crate::native_v2_files::FilePublicationOwner::Final {
                            run_id: self.run_id.clone(),
                        },
                        reduced.artifacts,
                        publication::final_preflight(snapshot, &terminal)?,
                    )
                    .await?;
                if self.force_requested.load(Ordering::Acquire) {
                    return Err(NativeV2SupervisorError::FilePublication(
                        std::io::Error::from(std::io::ErrorKind::Interrupted),
                    ));
                }
                if !artifacts.is_empty() {
                    events.push(RunEvent::FinalArtifactsPublished { artifacts });
                }
            }
            events.extend(logging::primary_graph_events(terminal)?);
            let latched = self.ledger.append(&self.run_id, events).await?;
            let terminal = latched
                .snapshot
                .primary_graph
                .ok_or(NativeV2SupervisorError::InvalidState)?
                .result;
            self.run_postmortem(admitted, snapshot, &terminal).await?;
            terminal
        };
        Ok(terminal)
    }

    async fn finish_failed_checkpoints(
        &self,
        succeeded: bool,
        snapshot: &RunSnapshot,
    ) -> Result<(), NativeV2SupervisorError> {
        if !succeeded && let Some(store) = &self.checkpoints {
            match store.finish(&durable_history(snapshot)?).await {
                Err(error) if error.was_stopped() => {}
                result => result?,
            }
        }
        Ok(())
    }

    async fn discard_successful_checkpoints(&self, succeeded: bool) {
        if succeeded && let Some(store) = &self.checkpoints {
            // Checkpoint garbage collection is post-terminal and best effort by design.
            let _ = store.discard().await;
        }
    }

    async fn await_completion(
        &self,
        active: &mut ActiveDispatches,
    ) -> Result<(), NativeV2SupervisorError> {
        let finished = Self::next_finished(active).await?;
        self.settle(finished, &mut active.pending_voids).await
    }

    async fn next_finished(
        active: &mut ActiveDispatches,
    ) -> Result<FinishedDispatch, NativeV2SupervisorError> {
        let finished = active
            .tasks
            .join_next()
            .await
            .ok_or(NativeV2SupervisorError::InvalidState)?
            .map_err(supervisor_task_error)?;
        active.cancellations.remove(&finished.execution);
        Ok(finished)
    }

    /// Stops live work before waiting for persistence. Local intent prevents interrupted work
    /// from becoming a retryable crash while the durable force request is pending.
    /// True once the runtime was disposed for a suspension: no work is left for a stop signal.
    pub(crate) fn suspending(&self) -> bool {
        self.suspending.load(Ordering::Acquire)
    }

    pub async fn force_stop(&self) -> Result<(), NativeV2SupervisorError> {
        self.force_requested.store(true, Ordering::Release);
        self.resolution_stop.send_replace(true);
        self.runner.close_run(&self.run_id).await;
        self.initialize_version().await?;
        self.ledger.request_force_stop(&self.run_id).await?;
        Ok(())
    }

    /// Declares the one disposable runtime lost and wakes any in-flight node through runner
    /// closure. The driving turn owns durable crash settlement and terminalization.
    pub async fn runtime_lost(&self) {
        self.runtime_lost.store(true, Ordering::Release);
        self.resolution_stop.send_replace(true);
        self.runner.close_run(&self.run_id).await;
    }

    /// Publishes stopped-runtime failure after confirmed cleanup, before attempting persistence.
    /// The driving turn remains owned through both publication and the durable append. The fatal
    /// cause is logged first, so unconfirmed cleanup or a lost terminal append cannot erase it.
    pub(crate) async fn fail_runtime(
        &self,
        cause: &str,
        on_stopped: impl FnOnce(),
    ) -> Result<(), NativeV2SupervisorError> {
        let _turn = self.drive_turn.lock().await;
        if let Ok(log) = logging::runtime_failure_log(cause) {
            self.record_failure_logs(vec![log]).await;
        }
        self.runner.close_run(&self.run_id).await;
        self.cleanup_runtime(RunRuntimeExit::RuntimeLost).await?;
        on_stopped();
        self.append_runtime_failure("runtime_failed", Vec::new())
            .await
            .map(|_| ())
    }

    async fn cleanup_runtime(&self, exit: RunRuntimeExit) -> Result<(), NativeV2SupervisorError> {
        if self.request_inbox.is_some() && exit != RunRuntimeExit::Suspended {
            let snapshot = self.snapshot().await?;
            if snapshot.inbox_frontier_cut.is_some()
                && !snapshot.inbox_retired
                && snapshot.terminal.is_none()
            {
                self.ledger
                    .append(&self.run_id, vec![RunEvent::InboxFrontierRetired])
                    .await?;
            }
            loop {
                match self.publish_inbox_frontier().await {
                    // The host has already fenced this generation. It cannot acknowledge a
                    // predecessor's new cut, and that predecessor must still release its runtime.
                    Err(NativeV2SupervisorError::InboxSync(
                        crate::native_v2_request::inbox::InboxWaitSyncError::ObsoleteWriter,
                    )) => break,
                    result => {
                        result?;
                    }
                }
                let snapshot = self.snapshot().await?;
                if snapshot.inbox_frontier_cut == snapshot.inbox_acknowledged_cut {
                    break;
                }
            }
        }
        match &self.runtime_cleanup {
            Some(cleanup) => cleanup.cleanup(exit).await.map_err(Into::into),
            None => Ok(()),
        }
    }

    async fn load(&self) -> Result<StoredRun, NativeV2SupervisorError> {
        self.ledger
            .get(&self.run_id)
            .await?
            .ok_or(NativeV2SupervisorError::RunNotFound)
    }

    async fn snapshot(&self) -> Result<RunSnapshot, NativeV2SupervisorError> {
        Ok(self.load().await?.snapshot)
    }

    // Dispatch and terminalization are kept in the controller companion module.
}

fn supervisor_task_error(error: tokio::task::JoinError) -> NativeV2SupervisorError {
    if error.is_panic() {
        NativeV2SupervisorError::TaskPanicked
    } else {
        NativeV2SupervisorError::Task
    }
}

fn enforce_delivery_terminal(
    policy: DeliveryPolicy,
    admitted: &AdmittedRun,
    snapshot: &RunSnapshot,
    terminal: TerminalResult,
) -> Result<crate::v2_run_ledger::PrimaryGraphCompletion, NativeV2SupervisorError> {
    let delivery_execution = confirmed_delivery_execution(admitted, snapshot);
    let requires_delivery_execution = policy == DeliveryPolicy::Required
        || sole_delivery_node(admitted).is_some()
        || crate::native_v2_admission::comment_node(&admitted.graph.root).is_some();
    let accepted = match &terminal {
        TerminalResult::Succeeded { .. } if requires_delivery_execution => {
            delivery_execution.is_some()
        }
        TerminalResult::Succeeded { .. } | TerminalResult::Failed { .. } => true,
    };
    let result = if accepted {
        terminal
    } else {
        TerminalResult::Failed {
            context: None,
            reason: EnumLabel::new("delivery_unconfirmed")
                .map_err(|_| NativeV2SupervisorError::InvalidState)?,
        }
    };
    Ok(crate::v2_run_ledger::PrimaryGraphCompletion {
        result,
        auxiliary_pending: false,
        delivery_execution,
    })
}

fn confirmed_delivery_execution(
    admitted: &AdmittedRun,
    snapshot: &RunSnapshot,
) -> Option<ExecutionId> {
    let node = sole_delivery_node(admitted)
        .map(|(node, _)| node)
        .or_else(|| {
            crate::native_v2_admission::comment_node(&admitted.graph.root)
                .map(|node| node.name.clone())
        });
    let node = node?;
    let writers = writer_nodes(admitted);
    let history = durable_history(snapshot).ok()?;
    let last_writer = history
        .iter()
        .filter(|execution| writers.contains(&execution.occurrence.node))
        .filter_map(|execution| match &execution.state {
            DurableExecutionState::Settled { position, .. } => Some((position, execution)),
            DurableExecutionState::Active | DurableExecutionState::Voided { .. } => None,
        })
        .max_by_key(|(position, _)| *position)
        .map(|(_, execution)| execution)?;
    if last_writer.occurrence.node != node {
        return None;
    }
    let DurableExecutionState::Settled {
        outcome: WorkerOutcome::Verifier { output, .. },
        ..
    } = &last_writer.state
    else {
        return None;
    };
    // A receipt certifies the candidate only after every other writer has stopped mutating it,
    // including prerequisite executions restored with a workspace checkpoint.
    let writers_settled = history.iter().all(|execution| {
        if execution.execution == last_writer.execution
            || !writers.contains(&execution.occurrence.node)
        {
            return true;
        }
        match &execution.state {
            DurableExecutionState::Settled { position, .. }
            | DurableExecutionState::Voided { position, .. } => {
                *position < last_writer.dispatch_position
            }
            DurableExecutionState::Active => false,
        }
    });
    (writers_settled && receipt_matches_admission(admitted, output))
        .then_some(last_writer.execution)
}

fn receipt_matches_admission(admitted: &AdmittedRun, output: &Value) -> bool {
    if let Some((_, mode)) = sole_delivery_node(admitted) {
        return admitted
            .source
            .as_ref()
            .and_then(|source| crate::native_v2_delivery::source_target(source, mode).ok())
            .is_some_and(|target| is_matching_success_receipt(output, mode, &target));
    }
    if crate::native_v2_admission::named_comment(&admitted.runtime).unwrap_or(false) {
        return crate::native_v2_admission::comment_target(
            &admitted.graph.root,
            &admitted.initial_input,
        )
        .ok()
        .flatten()
        .is_some_and(|target| {
            crate::native_v2_comment_delivery::matches_named_receipt(
                output,
                target.url,
                admitted.source.as_ref().map(|s| s.revision.as_str()),
            )
        });
    }
    let Ok(Some(comment)) = crate::native_v2_admission::admitted_comment_input(admitted) else {
        return false;
    };
    crate::native_v2_comment_delivery::is_matching_success_receipt_for(
        output,
        &comment.destination,
        admitted
            .source
            .as_ref()
            .map(|source| source.revision.as_str()),
    )
}

mod controller;
mod environment;
mod failure;
pub(crate) mod logging;
mod postmortem;
mod runtime;
// Read-only observation shares the supervisor's exact ledger-to-reducer normalization.
pub(crate) use runtime::{
    request_history, continuation_history, durable_history, next_execution, next_node_instance_for,
};
pub use environment::{RunEnvironment, RunEnvironmentError};
pub(crate) use environment::{ConnectionResolutionError, DynamicConnectionPlan, RunConnectionResolver};
use runtime::*;

// While a host retries an accepted answer, the original capsule still owns its delivery.
pub(crate) type AdmittedAnswers = BTreeSet<openengine_cluster_protocol::VectorId>;

mod branches;
pub(crate) use branches::branch_answer_events;
mod suspension;
