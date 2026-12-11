//! Host-owned human requests. No provider, session, timer or separate inbox storage.
use openengine_cluster_protocol::{
    ContractValueError, FieldName, PayloadType, RecordField, RequestAnswer, RequestResolution,
    RunResumeFrom, RunSuspension, UnixTimestampMillis, WorkerErrorCode, WorkerOutcome,
};
use serde_json::json;

pub const ASK_WORKER_REF: &str = "builtin.request.ask@1";
pub const DEFAULT_DEADLINE_MILLIS: u64 = 7 * 24 * 60 * 60 * 1000;
pub const MAX_DEADLINE_MILLIS: u64 = 30 * 24 * 60 * 60 * 1000;

pub fn input_schema() -> Result<PayloadType, ContractValueError> {
    Ok(PayloadType::Record {
        fields: [(
            FieldName::new("text")?,
            RecordField {
                value_type: PayloadType::String,
                required: true,
            },
        )]
        .into_iter()
        .collect(),
    })
}

pub(crate) fn has_live_file_answers(root: &openengine_cluster_protocol::GraphNode) -> bool {
    use openengine_cluster_protocol::GraphNode;
    fn visit(node: &GraphNode, parallel: bool) -> bool {
        if let GraphNode::Verifier(verifier) = node {
            return parallel
                && verifier.worker.as_str() == ASK_WORKER_REF
                && matches!(&verifier.output, PayloadType::Record { fields }
                    if fields.values().any(|field| field.value_type == PayloadType::Filepath));
        }
        let parallel = parallel || matches!(node, GraphNode::Par(_) | GraphNode::Map(_));
        openengine_cluster_server::graph_verifier::graph_node_children(node)
            .into_iter()
            .any(|child| visit(child, parallel))
    }
    visit(root, false)
}

pub fn valid_output(output: &PayloadType) -> bool {
    matches!(output, PayloadType::Record { fields } if fields.values().all(|field| matches!(field.value_type,
        PayloadType::Boolean | PayloadType::Integer | PayloadType::Number | PayloadType::String | PayloadType::Filepath | PayloadType::Enum { .. })))
}

pub fn deadline(
    now: UnixTimestampMillis,
    timeout: Option<u64>,
) -> Result<UnixTimestampMillis, String> {
    let duration = timeout.unwrap_or(DEFAULT_DEADLINE_MILLIS);
    if duration == 0 || duration > MAX_DEADLINE_MILLIS {
        return Err("request timeoutMs must be at most 30 days".to_owned());
    }
    now.get()
        .checked_add(duration)
        .and_then(|value| UnixTimestampMillis::new(value).ok())
        .ok_or_else(|| "request deadline overflow".to_owned())
}

/// Parse a file result with stable JSON paths for every structural refusal.
pub(crate) fn parse_answer(bytes: &[u8]) -> Result<RequestAnswer, String> {
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|error| format!("$: {error}"))?;
    let object = value.as_object().ok_or("$: answer must be an object")?;
    for name in object.keys() {
        if name != "signals" && name != "output" {
            return Err(format!("$.{name} is undeclared"));
        }
    }
    let signals = object
        .get("signals")
        .and_then(serde_json::Value::as_object)
        .ok_or("$.signals must be an object")?;
    let signals = signals
        .iter()
        .map(|(name, label)| {
            let path = format!("$.signals.{name}");
            let key = FieldName::new(name).map_err(|error| format!("{path}: {error}"))?;
            let label = label
                .as_str()
                .ok_or_else(|| format!("{path} must be a label string"))?;
            let label = openengine_cluster_protocol::EnumLabel::new(label)
                .map_err(|error| format!("{path}: {error}"))?;
            Ok((key, label))
        })
        .collect::<Result<_, String>>()?;
    let output = object
        .get("output")
        .cloned()
        .ok_or("$.output is required")?;
    Ok(RequestAnswer { signals, output })
}

/// Validate before resolving credentials or allocating a successor. Deadline precedes shape.
/// Answer callers report an expired resolution as a refusal after admitting its successor.
pub fn resolve(
    suspension: &RunSuspension,
    from: Option<&RunResumeFrom>,
    now: UnixTimestampMillis,
) -> Result<RequestResolution, String> {
    let RunSuspension::Request { request, .. } = suspension else {
        return Err(format!(
            "answer requires a request suspension; run is suspended for {}",
            if suspension.due_at().is_some() {
                "wait"
            } else {
                "command"
            }
        ));
    };
    let request_id = from.and_then(RunResumeFrom::request_id).cloned();
    if request_id.as_ref().is_some_and(|id| id != &request.id) {
        return Err("unknown pending request ID".into());
    }
    if !matches!(
        from,
        Some(RunResumeFrom::Answer { .. } | RunResumeFrom::Expiry { .. })
    ) {
        return Err("request suspension requires zeroshot answer RUN_ID --input FILE".to_owned());
    }
    if now >= request.expires_at {
        return Ok(RequestResolution::Expiry { request_id });
    }
    let Some(RunResumeFrom::Answer {
        signals, output, ..
    }) = from
    else {
        return Err("request has not expired".to_owned());
    };
    for (name, labels) in &request.signals {
        let label = signals
            .get(name)
            .ok_or_else(|| format!("$.signals.{} is required", name.as_str()))?;
        if !labels.values().contains(label) {
            return Err(format!(
                "$.signals.{} has an undeclared label",
                name.as_str()
            ));
        }
    }
    for name in signals.keys() {
        if !request.signals.contains_key(name) {
            return Err(format!("$.signals.{} is undeclared", name.as_str()));
        }
    }
    crate::native_v2_files::inputs::validate_input(&request.output, output)
        .map_err(|error| format!("$.output: {error}"))?;
    let resolution = RequestResolution::Answer {
        request_id,
        answer_vector_id: None,
        answer: RequestAnswer {
            signals: signals.clone(),
            output: output.clone(),
        },
    };
    resolution
        .outcome()
        .validate()
        .map_err(|error| format!("$: {error}"))?;
    Ok(resolution)
}

impl RequestOutcome for RequestResolution {
    fn outcome(&self) -> WorkerOutcome {
        match self {
            Self::Answer { answer, .. } => WorkerOutcome::Verifier {
                signals: answer.signals.clone(),
                output: answer.output.clone(),
                diagnostic: json!({"message":"request answered"}),
                artifacts: Vec::new(),
            },
            Self::Expiry { .. } => WorkerOutcome::declared_failure(WorkerErrorCode::Timeout),
        }
    }
}

pub(crate) trait RequestOutcome {
    fn outcome(&self) -> WorkerOutcome;
}

pub(crate) fn find<'a>(
    root: &'a openengine_cluster_protocol::GraphNode,
    name: &openengine_cluster_protocol::NodeName,
) -> Option<&'a openengine_cluster_protocol::VerifierNode> {
    if let openengine_cluster_protocol::GraphNode::Verifier(node) = root
        && &node.name == name
    {
        return Some(node);
    }
    openengine_cluster_server::graph_verifier::graph_node_children(root)
        .into_iter()
        .find_map(|child| find(child, name))
}

pub(crate) fn resolution_vector(
    request: &openengine_cluster_protocol::RunRequest,
    resolution: &RequestResolution,
) -> openengine_cluster_protocol::RunVectorContent {
    match resolution {
        RequestResolution::Answer { answer, .. } => {
            openengine_cluster_protocol::RunVectorContent::Answer {
                request_id: request.id.clone(),
                answer: answer.clone(),
            }
        }
        RequestResolution::Expiry { .. } => openengine_cluster_protocol::RunVectorContent::Expiry {
            request_id: request.id.clone(),
        },
    }
}

pub(crate) fn resolution_event(
    run_id: &openengine_cluster_protocol::RunId,
    request: &openengine_cluster_protocol::RunRequest,
    resolution: &RequestResolution,
) -> Result<crate::v2_run_ledger::RunEvent, crate::v2_run_ledger::RunLedgerError> {
    let content = resolution_vector(request, resolution);
    match resolution.answer_vector_id() {
        Some(id) => Ok(crate::v2_run_ledger::vector_event_with_id(
            run_id,
            content,
            id.clone(),
        )),
        None => crate::v2_run_ledger::vector_event(run_id, content),
    }
}

/// Resolve a request against the live frontier. Old single-request ledgers use their run suspension.
pub(crate) fn selected<'a>(
    snapshot: &'a crate::v2_run_ledger::RunSnapshot,
    id: Option<&openengine_cluster_protocol::VectorId>,
) -> Result<&'a RunSuspension, String> {
    let mut pending =
        crate::v2_run_ledger::inbox::branch_holds(snapshot).filter(|hold| match hold {
            RunSuspension::Request { request, .. } => id.is_none_or(|id| id == &request.id),
            _ => false,
        });
    if let Some(hold) = pending.next() {
        if pending.next().is_some() {
            return Err("several requests are pending; select a request ID".into());
        }
        return Ok(hold);
    }
    snapshot
        .suspension
        .as_ref()
        .filter(|hold| {
            id.is_none_or(
                |id| matches!(hold, RunSuspension::Request {request,..} if id==&request.id),
            )
        })
        .ok_or_else(|| {
            if id.is_some() {
                "unknown pending request ID"
            } else {
                "run has no request"
            }
            .into()
        })
}

/// Record workspace input changes before dropping the settled execution's suspension.
pub(crate) fn settle_branch(
    branch: &mut crate::full_v1_reducer::BranchCheckpoint,
    outcome: Option<&WorkerOutcome>,
) {
    if let (
        Some(RunSuspension::Request { request, .. }),
        Some(WorkerOutcome::Verifier { output, .. }),
    ) = (branch.suspension.take(), outcome)
    {
        branch.received_files =
            crate::native_v2_files::inputs::has_file_inputs(&request.output, output);
    }
}

pub(crate) fn pending_execution<'a>(
    snapshot: &'a crate::v2_run_ledger::RunSnapshot,
    hold: &RunSuspension,
) -> Option<&'a crate::v2_run_ledger::NodeSnapshot> {
    snapshot.executions.values().find(|node| {
        matches!(
            node.state,
            crate::v2_run_ledger::NodeState::SuspendedRequest { .. }
        ) && node.reference.node == *hold.node()
            && snapshot
                .branches
                .get(&node.reference.execution)
                .is_none_or(|b| b.suspension.as_ref() == Some(hold))
    })
}

/// Check the same durable result envelope used by executable nodes before claiming a successor.
pub(crate) fn validate_resolution(
    snapshot: &crate::v2_run_ledger::RunSnapshot,
    successor_run_id: &openengine_cluster_protocol::RunId,
    resolution: &RequestResolution,
) -> Result<(), String> {
    use crate::native_v2_contract::NodeCompletion;
    use crate::v2_run_ledger::RunEvent;
    let hold = selected(snapshot, resolution.request_id())?;
    let pending = pending_execution(snapshot, hold).ok_or("request has no pending execution")?;
    let mut reference = pending.reference.clone();
    reference.run_id = successor_run_id.clone();
    let completion = RunEvent::NodeCompleted {
        completion: NodeCompletion {
            reference,
            outcome: resolution.outcome(),
        },
    };
    crate::v2_run_ledger::validate_event(&completion)
        .map_err(|error| format!("$.output: {error}"))?;
    let RunSuspension::Request { request, .. } = hold else {
        return Err("run has no request".to_owned());
    };
    let vector = resolution_event(successor_run_id, request, resolution)
        .map_err(|error| format!("$.output: {error}"))?;
    crate::v2_run_ledger::validate_event(&vector).map_err(|error| format!("$.output: {error}"))
}

#[cfg(test)]
mod tests;
