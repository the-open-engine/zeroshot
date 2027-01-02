use super::*;

impl NativeV2Supervisor {
    pub(super) async fn require_finished_cleanup(
        &self,
        finished: &FinishedDispatch,
    ) -> Result<(), NativeV2SupervisorError> {
        if !finished.result.cleanup_unconfirmed() {
            return Ok(());
        }
        // Logging cannot replace the cleanup failure or wait indefinitely for broken storage.
        // Leave the execution active: an error log is not proof that its processes stopped.
        if let Ok(Some(log)) = finished.failure_log() {
            self.record_failure_logs(vec![log]).await;
        }
        Err(NativeV2SupervisorError::CleanupUnconfirmed)
    }

    pub(super) async fn preserve_terminalization_logs(
        &self,
        logs: Vec<RunEvent>,
        result: Result<TerminalResult, NativeV2SupervisorError>,
    ) -> Result<TerminalResult, NativeV2SupervisorError> {
        if result.is_err() {
            self.record_failure_logs(logs).await;
        }
        result
    }

    pub(super) async fn record_failure_logs(&self, logs: Vec<RunEvent>) {
        if logs.is_empty() {
            return;
        }
        let _ = tokio::time::timeout(Duration::from_secs(1), async {
            self.ledger.append(&self.run_id, logs).await
        })
        .await;
    }

    pub(super) async fn drain_failed_tasks(&self, tasks: &mut JoinSet<FinishedDispatch>) {
        let mut logs = Vec::new();
        // Every peer still drains, including after task panics and failed output persistence.
        while let Some(finished) = tasks.join_next().await {
            if let Ok(finished) = finished {
                if let Ok(Some(log)) = finished.failure_log() {
                    logs.push(log);
                }
            }
        }
        self.record_failure_logs(logs).await;
    }

    pub(super) async fn drain_terminalizing_tasks(
        &self,
        tasks: &mut JoinSet<FinishedDispatch>,
    ) -> Result<Vec<RunEvent>, NativeV2SupervisorError> {
        let mut logs = Vec::new();
        while let Some(finished) = tasks.join_next().await {
            let result = match finished {
                Ok(finished) => {
                    if let Some(log) = finished.failure_log()? {
                        logs.push(log);
                    }
                    terminal_drain_result(finished.result)
                }
                Err(error) => Err(supervisor_task_error(error)),
            };
            if let Err(error) = result {
                self.record_failure_logs(logs).await;
                return Err(error);
            }
        }
        Ok(logs)
    }
}

fn terminal_drain_result(result: DispatchResult) -> Result<(), NativeV2SupervisorError> {
    if result.cleanup_unconfirmed() {
        return Err(NativeV2SupervisorError::CleanupUnconfirmed);
    }
    match result {
        DispatchResult::DurableEventFailure(error) => Err(error.into()),
        DispatchResult::StartFailure(error) => Err(error),
        _ => Ok(()),
    }
}

pub(super) enum Initialization {
    Terminal(TerminalResult),
    Program(Box<RunProgram>),
}

pub(super) struct RunProgram {
    pub(super) admitted: AdmittedRun,
    pub(super) timeouts: BTreeMap<NodeName, Option<Duration>>,
    pub(super) instructions: BTreeMap<NodeName, Option<NodeInstructions>>,
}

#[derive(Default)]
pub(super) struct ActiveDispatches {
    pub(super) boundary: Option<crate::full_v1_reducer::ExecutionBoundary>,
    pub(super) tasks: JoinSet<FinishedDispatch>,
    pub(super) cancellations: BTreeMap<ExecutionId, oneshot::Sender<ExecutionInterrupt>>,
    pub(super) pending_voids: BTreeMap<ExecutionId, ExecutionVoidReason>,
}

impl ActiveDispatches {
    pub(super) fn is_quiescent(&self, snapshot: &RunSnapshot) -> bool {
        self.tasks.is_empty() && snapshot.active_executions().next().is_none()
    }
}

pub(super) struct Dispatch {
    pub(super) reference: ExecutionRef,
    pub(super) occurrence: crate::full_v1_reducer::StructuralOccurrence,
    pub(super) attempt: openengine_cluster_protocol::PositiveInteger,
    pub(super) iteration: u64,
    pub(super) worker: openengine_cluster_protocol::WorkerRef,
    pub(super) input: serde_json::Value,
}

pub(super) fn void_decisions(decisions: &[Decision]) -> Vec<(ExecutionId, ExecutionVoidReason)> {
    decisions
        .iter()
        .filter_map(|decision| match decision {
            Decision::VoidLoser { execution, reason } => Some((*execution, *reason)),
            _ => None,
        })
        .collect()
}

pub(super) fn dispatch_decisions(
    run_id: &RunId,
    decisions: Vec<Decision>,
    artifacts: &mut BTreeMap<ExecutionId, BTreeMap<openengine_cluster_protocol::FieldName, String>>,
) -> Vec<Dispatch> {
    decisions
        .into_iter()
        .filter_map(|decision| match decision {
            Decision::Dispatch {
                node_instance,
                execution,
                occurrence,
                attempt,
                iteration,
                worker,
                input,
            } => Some(Dispatch {
                reference: ExecutionRef {
                    origin_run_id: None,
                    public_run_id: None,
                    run_id: run_id.clone(),
                    node: occurrence.node.clone(),
                    node_instance,
                    execution,
                },
                occurrence,
                attempt,
                iteration,
                worker,
                input,
            }),
            Decision::RequestArtifacts { execution, paths } => {
                artifacts.insert(execution, paths);
                None
            }
            Decision::VoidLoser { .. }
            | Decision::Continue { .. }
            | Decision::Promote { .. }
            | Decision::Terminal { .. } => None,
        })
        .collect()
}

#[derive(Clone, Copy)]
pub(super) enum ExecutionInterrupt {
    Void,
}

pub(super) enum DispatchResult {
    Completed(Result<NodeCompletion, NodeRunnerError>),
    TimedOut,
    Interrupted,
    DurableEventFailure(RunLedgerError),
    StartFailure(NativeV2SupervisorError),
}

impl DispatchResult {
    pub(super) fn cleanup_unconfirmed(&self) -> bool {
        matches!(
            self,
            Self::Completed(Err(NodeRunnerError::CleanupUnconfirmed))
        )
    }
}

pub(super) struct FinishedDispatch {
    pub(super) execution: ExecutionId,
    pub(super) reference: ExecutionRef,
    pub(super) result: DispatchResult,
    pub(super) elapsed: Duration,
}

pub(super) struct DispatchTask {
    pub(super) handle: NodeHandle,
    pub(super) timeout: Option<Duration>,
    pub(super) cancel: oneshot::Receiver<ExecutionInterrupt>,
    pub(super) ledger: Arc<dyn RunLedger>,
    pub(super) run_id: RunId,
    pub(super) registration: Option<Box<dyn LiveOutputRegistration>>,
    pub(super) output: crate::native_v2_runner::DurableOutput,
}

pub(super) async fn run_dispatch(task: DispatchTask) -> FinishedDispatch {
    let DispatchTask {
        mut handle,
        timeout,
        cancel,
        ledger,
        run_id,
        registration,
        output,
    } = task;
    let started = tokio::time::Instant::now();
    let reference = handle.reference().clone();
    let execution = reference.execution;
    let events = bridge_durable_events(ledger, run_id, execution, output);
    let result = observe_dispatch(&mut handle, events, timeout, cancel).await;
    if let Some(registration) = registration {
        registration.close().await;
    }
    FinishedDispatch {
        elapsed: started.elapsed(),
        execution,
        reference,
        result,
    }
}

async fn observe_dispatch(
    handle: &mut NodeHandle,
    events: impl std::future::Future<Output = Result<(), RunLedgerError>>,
    timeout: Option<Duration>,
    cancel: oneshot::Receiver<ExecutionInterrupt>,
) -> DispatchResult {
    let interrupt = async {
        tokio::select! {
            _ = crate::execution::process::wait_for_deadline(
                timeout.map(|duration| tokio::time::Instant::now() + duration),
            ) => DispatchResult::TimedOut,
            _ = cancel => DispatchResult::Interrupted,
        }
    };
    tokio::pin!(interrupt, events);
    let mut interrupted = None;
    let mut output_result = None;
    let result = loop {
        tokio::select! {
            completion = handle.completion() => break DispatchResult::Completed(completion),
            interrupt = &mut interrupt, if interrupted.is_none() => {
                handle.cancel();
                interrupted = Some(interrupt);
            }
            persisted = &mut events, if output_result.is_none() => {
                let failed = persisted.is_err();
                output_result = Some(persisted);
                if failed {
                    // Persistence owns failure now. A silent provider may never emit again, so
                    // cancel immediately. Keep polling completion and output together so cancellation
                    // cannot deadlock a provider that emits final usage through a bounded queue.
                    handle.cancel();
                }
            }
        }
    };
    let output_result = match output_result {
        Some(result) => result,
        None => events.await,
    };
    if result.cleanup_unconfirmed() {
        return result;
    }
    match output_result {
        Ok(()) => super::failure::preserve_interrupted_failure(interrupted, result),
        Err(error) => DispatchResult::DurableEventFailure(error),
    }
}

/// Only observations from the admitted delivery binding may enter the public projection.
/// The capsule is a transport. It cannot select a different repository or review URL.
fn validate_delivery_status(
    source: Option<&crate::native_v2_contract::ResolvedSource>,
    status: &openengine_cluster_protocol::DeliveryStatus,
) -> bool {
    use crate::source_code_provider::{SourceDiscussionKind, adapters::core};
    let Some(source) = source else { return false };
    if !status.is_valid() {
        return false;
    }
    let Some(provider) = status.provider.as_deref() else {
        return status.repository
            == crate::native_v2_delivery::progress_repository(source.repository.as_str());
    };
    let Some(forge) = core::source_forge(source) else {
        return false;
    };
    if provider != forge.provider.as_str() || status.repository != forge.repository.as_str() {
        return false;
    }
    status.url.as_deref().is_none_or(|url| {
        core::comment_destination_for(url, &forge).is_ok_and(|destination| {
            destination.kind == SourceDiscussionKind::PullRequest
                && destination.repository == status.repository
                && Some(destination.discussion_id.as_str()) == status.pull_request_id.as_deref()
        })
    })
}

// A retry can confirm the same push again before it reaches the forge. That says
// nothing new about an already observed PR, including a failure being repaired.
fn redundant_progress(
    previous: &mut openengine_cluster_protocol::DeliveryStatus,
    next: &openengine_cluster_protocol::DeliveryStatus,
) -> bool {
    use openengine_cluster_protocol::DeliveryReviewState;
    if previous.repository != next.repository
        || previous.head_branch != next.head_branch
        || previous.head_revision != next.head_revision
    {
        return false;
    }
    if previous.pull_request_id.is_some() && next.state == DeliveryReviewState::Pushed {
        return true;
    }
    if previous.state == DeliveryReviewState::Open
        && next.state == DeliveryReviewState::Open
        && previous.pull_request_id == next.pull_request_id
        && next.checks.is_none()
        && next.merge_queue.is_none()
        && (previous.checks.is_some() || previous.merge_queue.is_some())
    {
        return true;
    }
    // The cached value is local to the bridge. Keep the original timestamp in the ledger.
    previous.observed_at = next.observed_at;
    previous == next
}

async fn delivery_owner(
    ledger: &dyn RunLedger,
    run_id: &RunId,
    execution: ExecutionId,
) -> Result<StoredRun, RunLedgerError> {
    let stored = ledger
        .get(run_id)
        .await?
        .ok_or(RunLedgerError::InvalidEvent("missing delivery run"))?;
    let node = stored
        .snapshot
        .executions
        .get(&execution)
        .ok_or(RunLedgerError::InvalidEvent("missing delivery execution"))?;
    if !matches!(
        stored.admitted.runtime.nodes().get(&node.reference.node),
        Some(crate::native_v2_contract::NodeRuntimeBinding::GitDelivery { .. })
    ) {
        return Err(RunLedgerError::InvalidEvent(
            "delivery state requires a Git delivery node",
        ));
    }
    Ok(stored)
}

pub(super) async fn bridge_durable_events(
    ledger: Arc<dyn RunLedger>,
    run_id: RunId,
    execution: ExecutionId,
    mut output: crate::native_v2_runner::DurableOutput,
) -> Result<(), RunLedgerError> {
    const BATCH_SIZE: usize = 64;

    let mut queued = Vec::with_capacity(BATCH_SIZE);
    let mut progress = None;
    loop {
        queued.clear();
        if output.recv_many(&mut queued, BATCH_SIZE).await == 0 {
            break;
        }
        let mut events = Vec::with_capacity(queued.len());
        let mut delivery_generation = None;
        for event in queued.drain(..) {
            events.push(match event {
                DurableNodeEvent::Output { output, timestamp } => RunEvent::SafeLog {
                    execution: Some(execution),
                    timestamp,
                    stream: output.stream.into(),
                    line: SafeLogLine::new(output.text)?,
                    diagnostic: output.diagnostic,
                },
                DurableNodeEvent::DeliveryProgress(status) => {
                    // Delivery has exclusive writer access. Cache only this invocation's source
                    // and last published facts, never a full ledger or the private checkpoint.
                    if progress.is_none() {
                        let stored = delivery_owner(ledger.as_ref(), &run_id, execution).await?;
                        progress =
                            Some((stored.admitted.source, stored.snapshot.delivery_status()));
                    }
                    let (source, previous) = progress
                        .as_mut()
                        .ok_or(RunLedgerError::InvalidEvent("missing delivery owner"))?;
                    if !validate_delivery_status(source.as_ref(), &status) {
                        return Err(RunLedgerError::InvalidEvent("invalid delivery observation"));
                    }
                    if previous
                        .as_mut()
                        .is_some_and(|last| redundant_progress(last, &status))
                    {
                        continue;
                    }
                    *previous = Some(status.clone());
                    RunEvent::DeliveryProgress { execution, status }
                }
                DurableNodeEvent::DeliveryState(state) => {
                    delivery_generation = Some(
                        delivery_generation.map_or(state.generation.get(), |previous: u64| {
                            previous.max(state.generation.get())
                        }),
                    );
                    delivery_owner(ledger.as_ref(), &run_id, execution).await?;
                    RunEvent::DeliveryState { execution, state }
                }
                DurableNodeEvent::TokenUsage(usage) => {
                    RunEvent::TokenUsageObserved { execution, usage }
                }
            });
        }
        if !events.is_empty() {
            ledger.append(&run_id, events).await?;
        }
        if let Some(generation) = delivery_generation {
            output
                .acknowledge_delivery_state(generation)
                .map_err(|_| RunLedgerError::InvalidEvent("invalid delivery acknowledgement"))?;
        }
    }
    Ok(())
}

impl From<LiveOutputStream> for SafeLogStream {
    fn from(stream: LiveOutputStream) -> Self {
        match stream {
            LiveOutputStream::Output => SafeLogStream::Output,
            LiveOutputStream::Error => SafeLogStream::Error,
            LiveOutputStream::System => SafeLogStream::System,
            LiveOutputStream::ProviderRetry(at) => SafeLogStream::ProviderRetry(at),
        }
    }
}

pub(super) fn continues_group(
    snapshot: &RunSnapshot,
    boundary: &crate::full_v1_reducer::ExecutionBoundary,
) -> bool {
    snapshot.branches.values().any(|b| &b.boundary == boundary)
        || snapshot.execution_seed.iter().any(|prior| {
            prior
                .branch
                .as_ref()
                .is_some_and(|b| &b.boundary == boundary)
        })
}

pub(crate) fn reduce(
    admitted: &AdmittedRun,
    snapshot: &RunSnapshot,
) -> Result<crate::full_v1_reducer::Reduction, NativeV2SupervisorError> {
    let executions = durable_history(snapshot)?;
    let verified = VerifiedGraph {
        compiled_ir: admitted.graph.clone(),
        diagnostics: Vec::new(),
    };
    let available = admitted
        .runtime
        .effective_max_concurrency()
        .saturating_sub(snapshot.active_executions().count() as u64);
    Ok(FullV1Reducer::native_v2(&verified)
        .with_dispatch_limit(available as usize)
        .reduce(ReductionInput {
            initial_input: &admitted.initial_input,
            executions: &executions,
            next_node_instance: next_node_instance_for(snapshot, &executions)?,
            next_execution: next_execution(&executions)?,
        })?)
}

pub(crate) fn durable_history(
    snapshot: &RunSnapshot,
) -> Result<Vec<DurableExecution>, NativeV2SupervisorError> {
    let offset = snapshot
        .execution_seed
        .iter()
        .fold(0, |maximum, execution| {
            let end = match &execution.state {
                DurableExecutionState::Settled { position, .. }
                | DurableExecutionState::Voided { position, .. } => position.get(),
                DurableExecutionState::Active => execution.dispatch_position.get(),
            };
            maximum.max(end).max(execution.dispatch_position.get())
        });
    let seeds: BTreeMap<_, _> = snapshot
        .execution_seed
        .iter()
        .map(|prior| (prior.execution, prior))
        .collect();
    let mut executions = snapshot
        .executions
        .values()
        .map(|node| {
            let mut execution = durable_execution(node)?;
            execution.branch = snapshot.branches.get(&execution.execution).cloned();
            execution.dispatch_position = match seeds.get(&execution.execution) {
                Some(prior) => prior.dispatch_position,
                None => offset_position(execution.dispatch_position, offset)?,
            };
            match &mut execution.state {
                DurableExecutionState::Settled { position, .. }
                | DurableExecutionState::Voided { position, .. } => {
                    *position = offset_position(*position, offset)?;
                }
                DurableExecutionState::Active => {}
            }
            Ok(execution)
        })
        .collect::<Result<Vec<_>, NativeV2SupervisorError>>()?;
    executions.extend(
        snapshot
            .execution_seed
            .iter()
            .filter(|prior| !snapshot.executions.contains_key(&prior.execution))
            .cloned(),
    );
    executions.sort_by_key(|execution| (execution.dispatch_position, execution.execution));
    Ok(executions)
}

/// Build the conditional seed for a suspended attempt. The caller must enforce its due time
/// before consuming this seed; the predecessor retains the wait as deferred, without an outcome.
pub(crate) fn continuation_history(
    snapshot: &RunSnapshot,
) -> Result<Vec<DurableExecution>, NativeV2SupervisorError> {
    let mut continuation = snapshot.clone();
    for node in continuation.executions.values_mut() {
        if !snapshot.branches.contains_key(&node.reference.execution)
            && let NodeState::SuspendedWait { at } = &node.state
        {
            node.state = NodeState::Completed {
                at: at.clone(),
                outcome: crate::native_v2_wait::elapsed()
                    .map_err(|_| NativeV2SupervisorError::InvalidState)?,
            };
        }
    }
    durable_history(&continuation)
}

fn offset_position(
    position: HistoryPosition,
    offset: u64,
) -> Result<HistoryPosition, NativeV2SupervisorError> {
    position
        .get()
        .checked_add(offset)
        .and_then(|value| HistoryPosition::new(value).ok())
        .ok_or(NativeV2SupervisorError::InvalidState)
}

pub(super) fn durable_execution(
    node: &NodeSnapshot,
) -> Result<DurableExecution, NativeV2SupervisorError> {
    let state = match &node.state {
        NodeState::Active
        | NodeState::SuspendedWait { .. }
        | NodeState::SuspendedHandoff { .. }
        | NodeState::SuspendedInbox { .. }
        | NodeState::SuspendedRequest { .. } => DurableExecutionState::Active,
        NodeState::Completed { at, outcome } => DurableExecutionState::Settled {
            position: history_position(at)?,
            outcome: outcome.clone(),
        },
        NodeState::Voided { at, reason } => DurableExecutionState::Voided {
            position: history_position(at)?,
            reason: *reason,
        },
    };
    Ok(DurableExecution {
        origin_run_id: Some(
            node.reference
                .origin_run_id
                .as_ref()
                .unwrap_or(&node.reference.run_id)
                .clone(),
        ),
        branch: None,
        delivery_state: match &node.delivery_progress {
            Some(status) => Some(crate::full_v1_reducer::DeliveryHistory::Observed {
                checkpoint: node.delivery_state.clone(),
                status: status.clone(),
            }),
            None => node
                .delivery_state
                .clone()
                .map(crate::full_v1_reducer::DeliveryHistory::Acknowledged),
        },
        dispatch_position: history_position(&node.started_at)?,
        node_instance: node.reference.node_instance,
        execution: node.reference.execution,
        occurrence: node.occurrence.clone(),
        attempt: node.attempt,
        input: node.input.clone(),
        state,
    })
}

pub(super) fn history_position(
    cursor: &openengine_cluster_protocol::Cursor,
) -> Result<HistoryPosition, NativeV2SupervisorError> {
    HistoryPosition::new(cursor_sequence(cursor)?)
        .map_err(|_| NativeV2SupervisorError::InvalidState)
}

pub(crate) fn next_node_instance_for(
    snapshot: &RunSnapshot,
    executions: &[DurableExecution],
) -> Result<u64, NativeV2SupervisorError> {
    let next = snapshot
        .node_instance_floor
        .checked_add(1)
        .ok_or(NativeV2SupervisorError::InvalidState)?;
    Ok(next_node_instance(executions)?.max(next))
}

pub(crate) fn next_node_instance(
    executions: &[DurableExecution],
) -> Result<u64, NativeV2SupervisorError> {
    executions
        .iter()
        .map(|execution| execution.node_instance.get())
        .max()
        .unwrap_or(FIRST_IDENTITY - 1)
        .checked_add(1)
        .ok_or(NativeV2SupervisorError::InvalidState)
}

pub(crate) fn next_execution(
    executions: &[DurableExecution],
) -> Result<u64, NativeV2SupervisorError> {
    executions
        .iter()
        .map(|execution| execution.execution.get())
        .max()
        .unwrap_or(FIRST_IDENTITY - 1)
        .checked_add(1)
        .ok_or(NativeV2SupervisorError::InvalidState)
}

pub(super) struct ExecutionCatalog {
    pub(super) timeouts: BTreeMap<NodeName, Option<Duration>>,
    pub(super) instructions: BTreeMap<NodeName, Option<NodeInstructions>>,
}

pub(super) fn execution_catalog(root: &GraphNode) -> ExecutionCatalog {
    let mut catalog = ExecutionCatalog {
        timeouts: BTreeMap::new(),
        instructions: BTreeMap::new(),
    };
    collect_execution_metadata(root, &mut catalog);
    catalog
}

fn collect_execution_metadata(node: &GraphNode, catalog: &mut ExecutionCatalog) {
    match node {
        GraphNode::Step(node) => record_execution_metadata(
            catalog,
            &node.name,
            node.timeout_ms.map(|value| value.get()),
            &node.instructions,
        ),
        GraphNode::Verifier(node) => record_execution_metadata(
            catalog,
            &node.name,
            node.timeout_ms.map(|value| value.get()),
            &node.instructions,
        ),
        _ => {
            for child in openengine_cluster_server::graph_verifier::graph_node_children(node) {
                collect_execution_metadata(child, catalog);
            }
        }
    }
}

fn record_execution_metadata(
    catalog: &mut ExecutionCatalog,
    name: &NodeName,
    timeout_ms: Option<u64>,
    instructions: &Option<NodeInstructions>,
) {
    catalog
        .timeouts
        .insert(name.clone(), timeout_ms.map(Duration::from_millis));
    catalog
        .instructions
        .insert(name.clone(), instructions.clone());
}

pub(super) fn runner_failure(error: &NodeRunnerError) -> WorkerOutcome {
    let code = match error {
        NodeRunnerError::AuthenticationRequired(_) => {
            return WorkerOutcome::authentication_refusal();
        }
        NodeRunnerError::ModelUnavailable(_) => return WorkerOutcome::model_refusal(),
        NodeRunnerError::ProviderFailure(..)
        | NodeRunnerError::QuotaExhausted(_)
        | NodeRunnerError::Cancelled
        | NodeRunnerError::RunClosed => WorkerErrorCode::Refusal,
        NodeRunnerError::InvalidRole
        | NodeRunnerError::SessionOpen
        | NodeRunnerError::SessionLost
        | NodeRunnerError::Driver
        | NodeRunnerError::DriverDetail(_)
        | NodeRunnerError::ConnectionLost
        | NodeRunnerError::CleanupUnconfirmed
        | NodeRunnerError::UnsafeOutput
        | NodeRunnerError::DurableOutputClosed
        | NodeRunnerError::CompletionClosed
        | NodeRunnerError::ExecutionActive => WorkerErrorCode::Crash,
    };
    WorkerOutcome::declared_failure(code)
}

pub(super) fn settled_outcome(
    reference: &ExecutionRef,
    result: DispatchResult,
    force: bool,
) -> Result<WorkerOutcome, NativeV2SupervisorError> {
    if force {
        return Ok(WorkerOutcome::stopped());
    }
    match result {
        DispatchResult::Completed(Ok(completion)) if completion.reference == *reference => {
            Ok(completion.outcome)
        }
        DispatchResult::Completed(Ok(_)) => Err(NativeV2SupervisorError::InvalidState),
        DispatchResult::Completed(Err(error)) => Ok(runner_failure(&error)),
        DispatchResult::TimedOut => Ok(WorkerOutcome::declared_failure(WorkerErrorCode::Timeout)),
        DispatchResult::Interrupted => Ok(WorkerOutcome::declared_failure(WorkerErrorCode::Crash)),
        DispatchResult::DurableEventFailure(error) => Err(error.into()),
        DispatchResult::StartFailure(error) => Err(error),
    }
}
pub(super) fn settled_failure_cause(result: &DispatchResult, force: bool) -> Option<String> {
    if force {
        return None;
    }
    match result {
        DispatchResult::Completed(Err(error)) => Some(error.to_string()),
        _ => None,
    }
}

/// Settle exactly the request held by this attempt, retaining execution and loop identity.
pub(crate) fn request_history(
    snapshot: &RunSnapshot,
    resolution: &openengine_cluster_protocol::RequestResolution,
) -> Result<Vec<DurableExecution>, NativeV2SupervisorError> {
    use crate::native_v2_request::RequestOutcome;
    let hold = crate::native_v2_request::selected(snapshot, resolution.request_id())
        .map_err(|_| NativeV2SupervisorError::InvalidState)?;
    let node = crate::native_v2_request::pending_execution(snapshot, hold)
        .ok_or(NativeV2SupervisorError::InvalidState)?;
    let mut history = durable_history(snapshot)?;
    let position = history
        .iter()
        .map(|execution| match execution.state {
            DurableExecutionState::Settled { position, .. }
            | DurableExecutionState::Voided { position, .. } => position,
            DurableExecutionState::Active => execution.dispatch_position,
        })
        .max()
        .unwrap_or_default();
    let entry = history
        .iter_mut()
        .find(|entry| entry.execution == node.reference.execution)
        .ok_or(NativeV2SupervisorError::InvalidState)?;
    if let Some(branch) = &mut entry.branch {
        crate::native_v2_request::settle_branch(branch, Some(&resolution.outcome()));
    }
    entry.state = DurableExecutionState::Settled {
        position: offset_position(position, 1)?,
        outcome: resolution.outcome(),
    };
    Ok(history)
}
