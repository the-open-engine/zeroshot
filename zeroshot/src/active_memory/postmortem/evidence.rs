use std::collections::{BTreeMap, BTreeSet, VecDeque};

use openengine_cluster_protocol::TerminalResult;
use serde_json::{Value, json};

use super::{MainRunFacts, PostmortemError};
use super::impact::{ImpactEvidence, main_agent_execution, main_execution};
use crate::active_memory::ToolObservation;
use crate::native_v2_contract::NodeRuntimeBinding;
use crate::native_v2_runner::bounded_log_text;
use crate::v2_run_ledger::{RunEvent, StoredRunEvent, cursor_for, cursor_sequence};

pub(super) fn public_run<'a>(request: &MainRunFacts<'a>) -> &'a openengine_cluster_protocol::RunId {
    request
        .admitted
        .public_run_id
        .as_ref()
        .unwrap_or(request.run_id)
}

pub(super) fn public_reference(request: &MainRunFacts<'_>, value: &str) -> String {
    let Some(root) = request.admitted.public_run_id.as_ref() else {
        return value.to_owned();
    };
    if value.starts_with("v2:") {
        crate::native_v2_observability::lineage::run_position(
            root,
            request.run_id,
            &openengine_cluster_protocol::Cursor::new(value),
        )
        .as_str()
        .to_owned()
    } else if value.starts_with("hook:") {
        use sha2::{Digest, Sha256};
        format!(
            "hook:{:x}",
            Sha256::digest(json!([root, request.run_id, value]).to_string().as_bytes())
        )
    } else {
        value.to_owned()
    }
}

const LOG_BUDGET: usize = 32 * 1024;

#[cfg(test)]
mod tests;

pub(super) struct FrozenEvidence {
    pub(super) document: Value,
    pub(super) references: BTreeSet<String>,
    pub(super) impact: ImpactEvidence,
}

impl FrozenEvidence {
    /// Combine already-authorized scopes using qualified positions, never worker-local counters.
    pub(super) fn merge(&mut self, next: Self) {
        self.references.extend(next.references);
        for (node, episode) in next.impact.episodes {
            let target = self.impact.episodes.entry(node).or_default();
            target
                .completion_references
                .extend(episode.completion_references);
            target.tool_references.extend(episode.tool_references);
        }
        self.impact.tools.extend(next.impact.tools);
        for field in ["records", "executions", "tool_observations"] {
            if let Some(values) = next.document[field].as_array() {
                self.document[field]
                    .as_array_mut()
                    .expect("evidence array")
                    .extend(values.iter().cloned());
            }
        }
        self.document["impact_episodes"] = json!(self.impact.episodes);
        let records = self.document["records"]
            .as_array_mut()
            .expect("evidence records");
        let mut bytes: usize = records
            .iter()
            .map(|record| record["event"].as_str().map_or(0, str::len))
            .sum();
        let mut truncated = next.document["evidence_truncated"] == true;
        while bytes > LOG_BUDGET {
            let mut sizes = BTreeMap::<String, usize>::new();
            for record in records.iter() {
                *sizes.entry(record["execution"].to_string()).or_default() +=
                    record["event"].as_str().map_or(0, str::len);
            }
            let Some((largest, _)) = sizes.into_iter().max_by_key(|(_, bytes)| *bytes) else {
                break;
            };
            let largest: Value =
                serde_json::from_str(&largest).expect("serialized execution identity");
            let Some(index) = records
                .iter()
                .position(|record| record["execution"] == largest)
            else {
                break;
            };
            bytes -= records.remove(index)["event"].as_str().map_or(0, str::len);
            truncated = true;
        }
        let executions = self.document["executions"]
            .as_array_mut()
            .expect("evidence executions");
        if executions.len() > 128 {
            executions.truncate(128);
            truncated = true;
        }
        self.document["evidence_truncated"] =
            json!(self.document["evidence_truncated"] == true || truncated);
    }
}

#[derive(Default)]
struct EvidenceTail {
    executions: BTreeMap<crate::native_v2_contract::ExecutionId, ExecutionTail>,
    bytes: usize,
    truncated: bool,
}

#[derive(Default)]
struct ExecutionTail {
    records: VecDeque<(u64, String)>,
    bytes: usize,
}

impl EvidenceTail {
    fn push_public(
        &mut self,
        request: &MainRunFacts<'_>,
        execution: crate::native_v2_contract::ExecutionId,
        stored: StoredRunEvent,
    ) -> Result<(), PostmortemError> {
        let sequence = cursor_sequence(&stored.cursor).map_err(|_| PostmortemError::Storage)?;
        let mut event =
            serde_json::to_value(&stored.event).map_err(|_| PostmortemError::Storage)?;
        if request.admitted.public_run_id.is_some() {
            let reference = request
                .snapshot
                .executions
                .get(&execution)
                .map(|node| &node.reference)
                .ok_or(PostmortemError::Storage)?;
            let public_execution = reference
                .public_execution()
                .map_err(|_| PostmortemError::Storage)?;
            match &stored.event {
                RunEvent::NodeCompleted { .. } => {
                    event["completion"]["reference"] = json!({
                    "runId":public_run(request),"node":reference.node,"execution":public_execution})
                }
                RunEvent::SafeLog { .. } => event["execution"] = json!(public_execution),
                _ => {}
            }
        }
        let text = serde_json::to_string(&event).map_err(|_| PostmortemError::Storage)?;
        self.push_text(execution, sequence, text)
    }

    #[cfg(test)]
    fn push(
        &mut self,
        execution: crate::native_v2_contract::ExecutionId,
        stored: StoredRunEvent,
    ) -> Result<(), PostmortemError> {
        let sequence = cursor_sequence(&stored.cursor).map_err(|_| PostmortemError::Storage)?;
        let text = serde_json::to_string(&stored.event).map_err(|_| PostmortemError::Storage)?;
        self.push_text(execution, sequence, text)
    }

    fn push_text(
        &mut self,
        execution: crate::native_v2_contract::ExecutionId,
        sequence: u64,
        text: String,
    ) -> Result<(), PostmortemError> {
        self.truncated |= text.len() > 1024;
        let text = bounded_log_text(text, 1024);
        self.bytes += text.len();
        let tail = self.executions.entry(execution).or_default();
        tail.bytes += text.len();
        tail.records.push_back((sequence, text));
        // A busy late reviewer must not evict every earlier worker record.
        // Reclaim from the largest consumer, retaining each execution's most recent evidence.
        while self.bytes > LOG_BUDGET {
            let Some((&largest, _)) = self.executions.iter().max_by_key(|(_, tail)| tail.bytes)
            else {
                break;
            };
            let tail = self
                .executions
                .get_mut(&largest)
                .ok_or(PostmortemError::Storage)?;
            if let Some((_, text)) = tail.records.pop_front() {
                tail.bytes -= text.len();
                self.bytes -= text.len();
                self.truncated = true;
            }
            if tail.records.is_empty() {
                self.executions.remove(&largest);
            }
        }
        Ok(())
    }

    fn records(&self) -> Vec<(String, String)> {
        let mut records = self
            .executions
            .values()
            .flat_map(|tail| tail.records.iter())
            .collect::<Vec<_>>();
        records.sort_by_key(|(sequence, _)| *sequence);
        records
            .into_iter()
            .map(|(sequence, text)| (cursor_for(*sequence).as_str().to_owned(), text.clone()))
            .collect()
    }
}

pub(super) async fn collect<'a>(
    request: impl Into<MainRunFacts<'a>>,
    observations: Vec<ToolObservation>,
) -> Result<FrozenEvidence, PostmortemError> {
    collect_inner(request.into(), observations, None)
        .await?
        .ok_or(PostmortemError::Preparation)
}

pub(super) async fn collect_cancellable(
    request: &super::PostmortemRequest,
    observations: Vec<ToolObservation>,
    cancellation: &tokio::sync::watch::Receiver<bool>,
) -> Result<Option<FrozenEvidence>, PostmortemError> {
    collect_inner(request.into(), observations, Some(cancellation)).await
}

fn collection_cancelled(cancellation: Option<&tokio::sync::watch::Receiver<bool>>) -> bool {
    cancellation.is_some_and(|receiver| *receiver.borrow() || receiver.has_changed().is_err())
}

async fn collect_inner(
    request: MainRunFacts<'_>,
    observations: Vec<ToolObservation>,
    cancellation: Option<&tokio::sync::watch::Receiver<bool>>,
) -> Result<Option<FrozenEvidence>, PostmortemError> {
    let stop = cursor_sequence(&request.snapshot.cursor).map_err(|_| PostmortemError::Storage)?;
    // Replay in bounded pages from the beginning: a global last-N window can contain
    // only reviewer deltas and omit the worker before byte budgeting even begins.
    let mut cursor = cursor_for(0);
    let mut tail = EvidenceTail::default();
    while cursor_sequence(&cursor).map_err(|_| PostmortemError::Storage)? < stop {
        // Drain at most the current bounded read; never detach a blocking SQLite operation.
        if collection_cancelled(cancellation) {
            return Ok(None);
        }
        let page = request
            .ledger
            .snapshot_and_tail(request.run_id, Some(&cursor))
            .await
            .map_err(|_| PostmortemError::Storage)?;
        let Some(next) = append_page(&request, &mut tail, page.events, stop)? else {
            break;
        };
        cursor = next;
    }
    if collection_cancelled(cancellation) {
        return Ok(None);
    }
    Ok(Some(render(
        &request,
        tail,
        ImpactEvidence::new(request, observations),
    )))
}

fn append_page(
    request: &MainRunFacts<'_>,
    tail: &mut EvidenceTail,
    events: Vec<StoredRunEvent>,
    stop: u64,
) -> Result<Option<openengine_cluster_protocol::Cursor>, PostmortemError> {
    let mut cursor = None;
    for stored in events {
        if cursor_sequence(&stored.cursor).map_err(|_| PostmortemError::Storage)? > stop {
            break;
        }
        cursor = Some(stored.cursor.clone());
        if let Some(execution) = main_event(request, &stored.event) {
            tail.push_public(request, execution, stored)?;
        }
    }
    Ok(cursor)
}

fn main_event(
    request: &MainRunFacts<'_>,
    event: &RunEvent,
) -> Option<crate::native_v2_contract::ExecutionId> {
    match event {
        RunEvent::SafeLog {
            execution: Some(execution),
            ..
        } => main_execution(request, *execution).then_some(*execution),
        RunEvent::NodeCompleted { completion } => {
            main_agent_execution(request, completion.reference.execution)
                .map(|node| node.reference.execution)
        }
        _ => None,
    }
}

fn render(
    request: &MainRunFacts<'_>,
    mut tail: EvidenceTail,
    impact: ImpactEvidence,
) -> FrozenEvidence {
    let execution_by_reference = tail
        .executions
        .iter()
        .flat_map(|(execution, tail)| {
            tail.records
                .iter()
                .map(move |(sequence, _)| (cursor_for(*sequence).as_str().to_owned(), *execution))
        })
        .collect::<BTreeMap<_, _>>();
    let records = tail.records();
    let mut references = records
        .iter()
        .map(|(reference, _)| public_reference(request, reference))
        .collect::<BTreeSet<_>>();
    references.extend(impact.references());
    let executions = request
        .snapshot
        .executions
        .values()
        .rev()
        .filter(|node| main_execution(request, node.reference.execution))
        .take(128)
        .map(|node| {
            references.insert(format!("node:{}", node.reference.node.as_str()));
            let mut entry = json!({"node":node.reference.node,"execution":node.reference.public_execution().ok(),
                "occurrence":node.occurrence,"attempt":node.attempt,"started_at":node.started_at});
            if main_agent_execution(request, node.reference.execution).is_some() {
                entry["state"] = json!(bounded_json(&node.state, 1024));
                entry["input"] = json!(bounded_json(&node.input, 512));
            }
            entry
        })
        .collect::<Vec<_>>();
    tail.truncated |= request.snapshot.executions.len() > 128;
    let mut document = json!({
        "run_id":public_run(request), "title":request.admitted.title,
        "authored_graph":request.admitted.graph, "authored_runtime":request.admitted.runtime,
        "impact_episodes":impact.episodes,"tool_observations":impact.tools.iter().map(|tool| {let mut value=json!(tool); value["reference"]=json!(public_reference(request,&format!("hook:{}",tool.seq))); value}).collect::<Vec<_>>(),
        "impact_policy":{"assessment":"specialist","provenance":"observed_main_run"},
        "executions":executions, "records":records.into_iter().map(|(reference,text)|json!({"execution":execution_by_reference.get(&reference).and_then(|execution|request.snapshot.executions.get(execution)).and_then(|node|node.reference.public_execution().ok()),"reference":public_reference(request,&reference),"event":text})).collect::<Vec<_>>(),
        "evidence_truncated":tail.truncated,
    });
    // A graph may forward private input or a script result directly to its terminal output.
    let runtime = &request.admitted.runtime;
    let nodes = runtime.nodes();
    let restrict_payloads = runtime.postmortem_runtime().is_some()
        && (!nodes
            .values()
            .any(|node| matches!(node, NodeRuntimeBinding::Agent { .. }))
            || nodes.values().any(|node| {
                matches!(
                    node,
                    NodeRuntimeBinding::Script { .. } | NodeRuntimeBinding::Request {}
                )
            }));
    if restrict_payloads {
        let status = match request.primary_terminal {
            TerminalResult::Succeeded { .. } => "succeeded",
            TerminalResult::Failed { .. } => "failed",
        };
        document["primary_terminal"] = json!({"status":status});
    } else {
        let input = request
            .admitted
            .original_input
            .as_ref()
            .unwrap_or(&request.admitted.initial_input);
        document["initial_input"] = json!(bounded_json(input, 4096));
        document["primary_terminal"] = json!(request.primary_terminal);
    }
    FrozenEvidence {
        document,
        references,
        impact,
    }
}

fn bounded_json(value: &impl serde::Serialize, budget: usize) -> String {
    bounded_log_text(
        serde_json::to_string(value).unwrap_or_else(|_| "[unavailable]".to_owned()),
        budget,
    )
}
