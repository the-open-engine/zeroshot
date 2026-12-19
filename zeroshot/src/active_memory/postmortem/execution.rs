use std::sync::Arc;
use tokio::time::Instant;

use futures_util::{StreamExt, stream::FuturesUnordered};
use openengine_cluster_protocol::{NodeName, WorkerOutcome};
use serde_json::Value;
use tokio::sync::watch;

use super::plan::Role;
use super::proposals::ProposalContext;
use super::{PostmortemError, PostmortemReport, PostmortemRequest};
use crate::active_memory::LessonMutation;
use crate::native_v2_contract::{
    AdmittedRun, ExecutionId, ExecutionRef, NodeInstanceId, NodeInvocation,
};
use crate::native_v2_runner::{
    AttachReceiveError, DurableNodeEvent, DurableOutput, LiveOutputStream, NodeHandle,
    NodeRunRequest, NodeRunner, NodeRunnerError, AUXILIARY_EXECUTION_OFFSET, bounded_log_text,
    current_timestamp,
};
use crate::v2_run_ledger::{RunEvent, SafeLogLine, SafeLogStream, MAX_SAFE_LOG_BYTES};

pub(super) struct PostmortemExecution<'a> {
    pub(super) runner: Arc<dyn NodeRunner>,
    pub(super) plan: &'a AdmittedRun,
    pub(super) request: &'a PostmortemRequest,
    pub(super) context: &'a ProposalContext<'a>,
    pub(super) cancellation: watch::Receiver<bool>,
    pub(super) attempt: u64,
    pub(super) deadline: Instant,
}

/// One host-validated specialist transaction, sealed only after every batch completes.
pub(super) struct CompletedSpecialist {
    pub(super) mutations: Vec<LessonMutation>,
}

pub(super) async fn run(
    execution: PostmortemExecution<'_>,
) -> Result<(PostmortemReport, Vec<CompletedSpecialist>), PostmortemError> {
    let (stop, stopping) = watch::channel(false);
    let mut cancellation = execution.cancellation.clone();
    let mut work = FuturesUnordered::new();
    for (index, role) in Role::ALL.into_iter().enumerate() {
        if execution.context.role_enabled(role) && (execution.attempt == 0 || role.is_maintenance())
        {
            work.push(run_role(&execution, role, index, stopping.clone()));
        }
    }
    let deadline = tokio::time::sleep_until(execution.deadline);
    tokio::pin!(deadline);
    let mut report = PostmortemReport::default();
    let mut units = Vec::new();
    let mut cleanup_failed = false;
    while !work.is_empty() {
        tokio::select! {
            biased;
            _ = wait_cancelled(&mut cancellation), if !report.cancelled => {
                report.cancelled=true; stop.send_replace(true);
            },
            () = &mut deadline, if !report.cancelled && !report.timed_out => {
                report.timed_out=true; stop.send_replace(true);
            },
            result = work.next() => if let Some(result)=result {
                match result {
                    Ok(proposals) => {
                        report.completed_roles+=1;
                        units.push(CompletedSpecialist {mutations: proposals});
                    },
                    Err(PostmortemError::CleanupUnconfirmed) => {
                        cleanup_failed=true; stop.send_replace(true); report.failed_roles+=1;
                    },
                    Err(_) => { report.failed_roles+=1; },
                }
            },
        }
    }
    if cleanup_failed {
        return Err(PostmortemError::CleanupUnconfirmed);
    }
    if report.cancelled {
        units.clear();
    }
    Ok((report, units))
}

async fn run_role(
    execution: &PostmortemExecution<'_>,
    role: Role,
    index: usize,
    mut cancellation: watch::Receiver<bool>,
) -> Result<Vec<LessonMutation>, PostmortemError> {
    let result = run_role_batches(execution, role, index, &mut cancellation).await;
    let _ = match &result {
        Ok(_) => {
            log(
                execution.request,
                format!("Active Memory {} completed", role.name()),
            )
            .await
        }
        Err(error) => {
            log_stream(
                execution.request,
                SafeLogStream::Error,
                format!("Active Memory {} failed: {error}", role.name()),
            )
            .await
        }
    };
    result
}

struct RoleBatch<'a> {
    role: Role,
    index: usize,
    round: usize,
    input: &'a Value,
}

async fn run_role_batches(
    execution: &PostmortemExecution<'_>,
    role: Role,
    index: usize,
    cancellation: &mut watch::Receiver<bool>,
) -> Result<Vec<LessonMutation>, PostmortemError> {
    if role == Role::RepositoryMaintenance {
        let plan = super::repository_graph::build(execution.plan).await?;
        return super::repository_graph::run(execution, &plan, cancellation.clone()).await;
    }
    let inputs = execution.context.inputs(role).map_err(|()| {
        PostmortemError::Unavailable(
            "specialist input could not be prepared within the context bound",
        )
    })?;
    let mut mutations = Vec::new();
    for (round, input) in inputs.iter().enumerate() {
        if inputs.len() > 1 {
            log(
                execution.request,
                format!(
                    "Active Memory {} batch {}/{}",
                    role.name(),
                    round + 1,
                    inputs.len()
                ),
            )
            .await?;
        }
        let batch = RoleBatch {
            role,
            index,
            round,
            input,
        };
        let output = run_role_inner(execution, &batch, cancellation).await?;
        let admitted = execution
            .context
            .mutations(role, input, output)
            .map_err(|reason| PostmortemError::Detail(format!("findings rejected: {reason}")))?;
        for rejection in admitted.rejections {
            if *cancellation.borrow() || Instant::now() >= execution.deadline {
                return Err(PostmortemError::Cancelled);
            }
            log_stream(execution.request, SafeLogStream::Error, rejection).await?;
        }
        // Maintenance seals one transaction only after ALL batches validate before cutoff.
        if *cancellation.borrow() || Instant::now() >= execution.deadline {
            return Err(PostmortemError::Cancelled);
        }
        mutations.extend(admitted.mutations);
    }
    Ok(mutations)
}

async fn run_role_inner(
    execution: &PostmortemExecution<'_>,
    batch: &RoleBatch<'_>,
    cancellation: &mut watch::Receiver<bool>,
) -> Result<Value, PostmortemError> {
    if *cancellation.borrow() || Instant::now() >= execution.deadline {
        return Err(PostmortemError::Cancelled);
    }
    let invocation = invocation(execution, batch)?;
    run_invocation(execution, batch.role, invocation, cancellation.clone()).await
}

pub(super) async fn run_invocation(
    execution: &PostmortemExecution<'_>,
    role: Role,
    invocation: NodeInvocation,
    mut cancellation: watch::Receiver<bool>,
) -> Result<Value, PostmortemError> {
    log(
        execution.request,
        format!("Active Memory {} started", role.name()),
    )
    .await?;
    let mut handle = start_role(execution, invocation, &mut cancellation).await?;
    let output = initial_output(&mut handle).await?;
    let completion = observe(
        &mut handle,
        bridge(execution.request, role, output),
        &mut cancellation,
    )
    .await?;
    match completion.outcome {
        WorkerOutcome::Verifier { output, .. } => Ok(output),
        WorkerOutcome::Error { code, reason } => Err(PostmortemError::Detail(format!(
            "provider completed without an answer: {code:?} ({reason:?})"
        ))),
        _ => Err(PostmortemError::Unavailable(
            "provider returned no verifier answer",
        )),
    }
}

async fn initial_output(handle: &mut NodeHandle) -> Result<DurableOutput, PostmortemError> {
    if let Some(output) = handle.take_initial_output() {
        return Ok(output);
    }
    handle.cancel();
    match handle.completion().await {
        Err(error) => Err(error.into()),
        Ok(_) => Err(PostmortemError::Unavailable(
            "provider durable output was unavailable",
        )),
    }
}

async fn start_role(
    execution: &PostmortemExecution<'_>,
    invocation: NodeInvocation,
    cancellation: &mut watch::Receiver<bool>,
) -> Result<NodeHandle, PostmortemError> {
    let environment = tokio::select! {
        biased;
        () = wait_cancelled(cancellation) => return Err(PostmortemError::Cancelled),
        result = execution.request.environment.resolve(&invocation.binding) => result.map_err(|error| PostmortemError::Detail(format!("connection resolution failed: {error}")))?,
    };
    if *cancellation.borrow() || Instant::now() >= execution.deadline {
        return Err(PostmortemError::Cancelled);
    }
    let request = NodeRunRequest {
        delivery_state: None,
        dispatch: Default::default(),
        invocation,
        environment,
    };
    tokio::select! {
        biased;
        () = wait_cancelled(cancellation) => Err(PostmortemError::Cancelled),
        () = tokio::time::sleep_until(execution.deadline) => Err(PostmortemError::TimedOut),
        result = execution.runner.start(request) => result.map_err(PostmortemError::from),
    }
}

pub(super) fn role_slot(attempt: u64, index: usize) -> Result<u64, PostmortemError> {
    let offset = attempt
        .checked_mul(1_000_000)
        .ok_or(PostmortemError::Preparation)?;
    AUXILIARY_EXECUTION_OFFSET
        .checked_add(offset)
        .and_then(|value| value.checked_add(index as u64 + 1))
        .ok_or(PostmortemError::Preparation)
}

fn invocation(
    execution: &PostmortemExecution<'_>,
    batch: &RoleBatch<'_>,
) -> Result<NodeInvocation, PostmortemError> {
    let node = NodeName::new(batch.role.name()).map_err(|_| PostmortemError::Preparation)?;
    let binding = execution
        .plan
        .runtime
        .nodes()
        .get(&node)
        .cloned()
        .ok_or(PostmortemError::Preparation)?;
    let leaf = find_leaf(&execution.plan.graph.root, &node).ok_or(PostmortemError::Preparation)?;
    let number = role_slot(execution.attempt, batch.index)?;
    let execution_number = u64::try_from(batch.round)
        .ok()
        .and_then(|round| round.checked_mul(Role::ALL.len() as u64))
        .and_then(|offset| number.checked_add(offset))
        .ok_or(PostmortemError::Preparation)?;
    let input = serde_json::to_string(batch.input).map_err(|_| PostmortemError::Preparation)?;
    if super::context_budget::encoded_size(batch.input) > super::context_budget::MAX_INPUT_BYTES {
        return Err(PostmortemError::Unavailable(
            "specialist input exceeds the context bound",
        ));
    }
    Ok(NodeInvocation {
        reference: ExecutionRef {
            origin_run_id: None,
            public_run_id: execution.request.admitted.public_run_id.clone(),
            run_id: execution.request.run_id.clone(),
            node,
            node_instance: NodeInstanceId::new(number).map_err(|_| PostmortemError::Preparation)?,
            execution: ExecutionId::new(execution_number)
                .map_err(|_| PostmortemError::Preparation)?,
        },
        worker: leaf.worker.clone(),
        instructions: leaf.instructions.clone(),
        input: serde_json::json!({"context":input}),
        binding,
    })
}

pub(super) fn find_leaf<'a>(
    node: &'a openengine_cluster_protocol::GraphNode,
    name: &NodeName,
) -> Option<&'a openengine_cluster_protocol::VerifierNode> {
    if let openengine_cluster_protocol::GraphNode::Verifier(leaf) = node {
        if leaf.name == *name {
            return Some(leaf);
        }
    }
    openengine_cluster_server::graph_verifier::graph_node_children(node)
        .into_iter()
        .find_map(|child| find_leaf(child, name))
}

async fn observe(
    handle: &mut NodeHandle,
    events: impl std::future::Future<Output = Result<(), PostmortemError>>,
    cancellation: &mut watch::Receiver<bool>,
) -> Result<crate::native_v2_contract::NodeCompletion, PostmortemError> {
    tokio::pin!(events);
    let mut interrupted = false;
    let mut persisted = None;
    let result = loop {
        tokio::select! {
            completion=handle.completion()=>break completion,
            ()=wait_cancelled(cancellation), if !interrupted=> {interrupted=true;handle.cancel();},
            result=&mut events, if persisted.is_none()=>{
                if result.is_err(){handle.cancel();}
                persisted=Some(result);
            },
        }
    };
    let persistence = match persisted {
        Some(result) => result,
        None => events.await,
    };
    if result == Err(NodeRunnerError::CleanupUnconfirmed) {
        return Err(PostmortemError::CleanupUnconfirmed);
    }
    persistence?;
    if interrupted {
        return Err(PostmortemError::Cancelled);
    }
    result.map_err(PostmortemError::from)
}

async fn bridge(
    request: &PostmortemRequest,
    role: Role,
    mut output: DurableOutput,
) -> Result<(), PostmortemError> {
    loop {
        let event = match output.recv().await {
            Ok(event) => event,
            Err(AttachReceiveError::Closed) => return Ok(()),
            Err(AttachReceiveError::Lagged) => return Err(PostmortemError::Storage),
        };
        let event = global_event(role, event)?;
        request
            .ledger
            .append(&request.run_id, vec![event])
            .await
            .map_err(|_| PostmortemError::Storage)?;
    }
}

fn global_event(role: Role, event: DurableNodeEvent) -> Result<RunEvent, PostmortemError> {
    Ok(match event {
        DurableNodeEvent::DeliveryState(_) | DurableNodeEvent::DeliveryProgress(_) => {
            return Err(PostmortemError::Storage);
        }
        DurableNodeEvent::TokenUsage(usage) => RunEvent::RunTokenUsageObserved { usage },
        DurableNodeEvent::Output { output, timestamp } => RunEvent::SafeLog {
            execution: None,
            timestamp,
            stream: match output.stream {
                LiveOutputStream::Error => SafeLogStream::Error,
                _ => SafeLogStream::System,
            },
            line: SafeLogLine::new(bounded_log_text(
                format!("[{}] {}", role.name(), output.text),
                MAX_SAFE_LOG_BYTES,
            ))
            .map_err(|_| PostmortemError::Storage)?,
            // Auxiliary failures do not establish the primary graph's failure context.
            diagnostic: None,
        },
    })
}

pub(super) async fn log(request: &PostmortemRequest, line: String) -> Result<(), PostmortemError> {
    log_stream(request, SafeLogStream::System, line).await
}

async fn log_stream(
    request: &PostmortemRequest,
    stream: SafeLogStream,
    line: String,
) -> Result<(), PostmortemError> {
    let line = SafeLogLine::new(bounded_log_text(line, MAX_SAFE_LOG_BYTES))
        .map_err(|_| PostmortemError::Storage)?;
    request
        .ledger
        .append(
            &request.run_id,
            vec![RunEvent::SafeLog {
                execution: None,
                timestamp: current_timestamp(),
                stream,
                line,
                diagnostic: None,
            }],
        )
        .await
        .map_err(|_| PostmortemError::Storage)?;
    Ok(())
}

pub(super) async fn record_manifest(
    request: &PostmortemRequest,
    generation: u64,
    supplied: Option<&crate::active_memory::SuppliedMemoryManifest>,
) -> Result<(), PostmortemError> {
    log(request,format!("Active Memory supplied manifest: known={}, snapshot_generation={}, supplied_revisions={}",
        supplied.is_some(),generation,supplied.map_or(0,|manifest|manifest.lessons.len()))).await?;
    let Some(manifest) = supplied else {
        return Ok(());
    };
    let mut chunk = String::from("Active Memory supplied revisions: ");
    for version in &manifest.lessons {
        crate::active_memory::validate_key("supplied lesson ID", &version.id, 96)
            .map_err(|_| PostmortemError::Storage)?;
        let encoded = serde_json::to_string(version).map_err(|_| PostmortemError::Storage)?;
        if chunk.len() + encoded.len() + 1 > MAX_SAFE_LOG_BYTES {
            log(request, chunk).await?;
            chunk = String::from("Active Memory supplied revisions: ");
        }
        chunk.push_str(&encoded);
        chunk.push(' ');
    }
    if !manifest.lessons.is_empty() {
        log(request, chunk).await?;
    }
    Ok(())
}

pub(super) async fn wait_cancelled(receiver: &mut watch::Receiver<bool>) {
    while !*receiver.borrow_and_update() {
        if receiver.changed().await.is_err() {
            return;
        }
    }
}
