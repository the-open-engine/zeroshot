//! The repository-maintenance transaction: deterministic code, then a native mapped verifier.
//! Its reduction history is private auxiliary state, never main-run/checkpoint history.
use std::collections::BTreeMap;

use futures_util::{StreamExt, stream::FuturesUnordered};
use openengine_cluster_protocol::{NodeName, WorkerOutcome};
use openengine_cluster_server::admission::VerifiedGraph;
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::time::Instant;

use super::execution::{PostmortemExecution, role_slot, run_invocation};
use super::plan::{self, Role};
use super::PostmortemError;
use crate::active_memory::LessonMutation;
use crate::full_v1_reducer::{
    Decision, DurableExecution, DurableExecutionState, FullV1Reducer, HistoryPosition,
    ReductionInput,
};
use crate::native_v2_contract::{
    AdmittedRun, ExecutionId, ExecutionRef, NodeInstanceId, NodeInvocation,
};

const GROUP: &str = "active_memory_repository_batches";

pub(super) async fn build(main: &AdmittedRun) -> Result<AdmittedRun, PostmortemError> {
    let role = Role::RepositoryMaintenance;
    let mut runtime = main.runtime.clone();
    runtime
        .nodes_mut()
        .retain(|name, _| name.as_str() == role.name());
    runtime.nodes_mut().insert(
        NodeName::new(GROUP).map_err(|_| PostmortemError::Preparation)?,
        serde_json::from_value(
            json!({"kind":"script","command":["builtin.active-memory.repository-batches"]}),
        )
        .map_err(|_| PostmortemError::Preparation)?,
    );
    let state = json!({"kind":"record","fields":{"batches":{"required":true,"type":{"kind":"array","items":plan::input_type()}}}});
    let graph = serde_json::from_value(json!({
        "profile":"openengine.graph.full/v1", "initialInput":state,
        "policy":{"policy":"policy.native-v2@1","default":"deny"},
        "root":{"kind":"seq","name":"active_memory_repository_root","state":state,"promotedStatePaths":[],"children":[
            {"kind":"step","name":GROUP,"worker":"worker.active_memory_repository_batches@1",
                "input":{"kind":"null"},"output":state,"inputBindings":[],
                "writeBindings":[{"target":["batches"],"value":{"node":GROUP,"channel":"out","path":["batches"]}}],"attempts":1},
            {"kind":"map","name":"active_memory_repository_map","state":state,
                "over":{"source":"state","path":["batches"]},"maxItems":runtime.effective_max_concurrency(),"promotedStatePaths":[],
                "body":{"kind":"verifier","name":role.name(),"worker":format!("worker.{}@1",role.name()),
                    "instructions":plan::specialist_instruction(role),"input":plan::input_type(),"output":plan::output_type(role),
                    "inputBindings":[{"target":["context"],"value":{"source":"item","path":["context"]}}],
                    "writeBindings":[],"attempts":1,"signals":{},"diagnostic":{"kind":"null"}}},
            {"kind":"succeed","name":"active_memory_repository_complete","output":{"kind":"null"},"bindings":[]}
        ]}
    })).map_err(|_| PostmortemError::Preparation)?;
    plan::admit(main, graph, runtime, json!({"batches":[]})).await
}

struct Review {
    history: Vec<DurableExecution>,
    next: u64,
    position: u64,
    remaining: std::collections::BTreeSet<String>,
    proposals: BTreeMap<String, LessonMutation>,
}

impl Review {
    fn position(&mut self) -> Result<HistoryPosition, PostmortemError> {
        self.position += 1;
        HistoryPosition::new(self.position).map_err(|_| PostmortemError::Preparation)
    }

    fn dispatch(
        &mut self,
        decision: Decision,
    ) -> Result<Option<DurableExecution>, PostmortemError> {
        let Decision::Dispatch {
            node_instance,
            execution,
            occurrence,
            attempt,
            input,
            ..
        } = decision
        else {
            return Ok(None);
        };
        self.next = self
            .next
            .max(execution.get() + 1)
            .max(node_instance.get() + 1);
        Ok(Some(DurableExecution {
            origin_run_id: None,
            branch: None,
            delivery_state: None,
            dispatch_position: self.position()?,
            node_instance,
            execution,
            occurrence,
            attempt,
            input,
            state: DurableExecutionState::Active,
        }))
    }

    fn group(
        &mut self,
        execution: &PostmortemExecution<'_>,
        fact: &mut DurableExecution,
    ) -> Result<(), PostmortemError> {
        let inputs = execution
            .context
            .inputs(Role::RepositoryMaintenance)
            .map_err(|()| PostmortemError::Preparation)?;
        for input in &inputs {
            for id in assigned_ids(input)? {
                if !self.remaining.insert(id) {
                    return Err(PostmortemError::Preparation);
                }
            }
        }
        if self.remaining != execution.context.supplied_ids(Role::RepositoryMaintenance) {
            return Err(PostmortemError::Preparation);
        }
        let batches = inputs
            .into_iter()
            .map(|input| json!({"context":input.to_string()}))
            .collect::<Vec<_>>();
        fact.state = DurableExecutionState::Settled {
            position: self.position()?,
            outcome: WorkerOutcome::Verified {
                output: json!({"batches": batches}),
                artifacts: Vec::new(),
            },
        };
        Ok(())
    }

    fn complete(
        &mut self,
        execution: &PostmortemExecution<'_>,
        id: ExecutionId,
        output: Value,
    ) -> Result<String, PostmortemError> {
        let index = self
            .history
            .iter()
            .position(|fact| fact.execution == id)
            .ok_or(PostmortemError::Preparation)?;
        let input: Value = serde_json::from_str(
            self.history[index].input["context"]
                .as_str()
                .ok_or(PostmortemError::Preparation)?,
        )
        .map_err(|_| PostmortemError::Preparation)?;
        let admitted = execution
            .context
            .mutations(Role::RepositoryMaintenance, &input, output.clone())
            .map_err(|reason| PostmortemError::Detail(format!("findings rejected: {reason}")))?;
        for id in assigned_ids(&input)? {
            if !self.remaining.remove(&id) {
                return Err(PostmortemError::Preparation);
            }
        }
        for mutation in admitted.mutations {
            if self
                .proposals
                .insert(mutation.id().to_owned(), mutation)
                .is_some()
            {
                return Err(PostmortemError::Preparation);
            }
        }
        self.history[index].state = DurableExecutionState::Settled {
            position: self.position()?,
            outcome: WorkerOutcome::Verifier {
                output,
                signals: BTreeMap::new(),
                diagnostic: Value::Null,
                artifacts: Vec::new(),
            },
        };
        Ok(format!(
            "Active Memory {} batch {}/{} completed",
            Role::RepositoryMaintenance.name(),
            input["maintenance_batch"]["index"],
            input["maintenance_batch"]["total"],
        ))
    }
}

fn assigned_ids(input: &Value) -> Result<Vec<String>, PostmortemError> {
    Ok(input["supplied_lessons"]
        .as_object()
        .ok_or(PostmortemError::Preparation)?
        .keys()
        .cloned()
        .collect())
}

pub(super) async fn run(
    execution: &PostmortemExecution<'_>,
    plan: &AdmittedRun,
    mut cancellation: watch::Receiver<bool>,
) -> Result<Vec<LessonMutation>, PostmortemError> {
    let (stop, stopping) = watch::channel(false);
    let verified = VerifiedGraph {
        compiled_ir: plan.graph.clone(),
        diagnostics: Vec::new(),
    };
    let mut review = Review {
        history: Vec::new(),
        next: 1,
        position: 0,
        remaining: Default::default(),
        proposals: BTreeMap::new(),
    };
    let mut pending = FuturesUnordered::new();
    let mut failure = None;
    loop {
        if failure.is_none() && (*cancellation.borrow() || Instant::now() >= execution.deadline) {
            failure = Some(PostmortemError::Cancelled);
        }
        if failure.is_none() {
            let reduction = FullV1Reducer::native_v2(&verified)
                .with_dispatch_limit(
                    (plan.runtime.effective_max_concurrency() as usize)
                        .saturating_sub(pending.len()),
                )
                .reduce(ReductionInput {
                    initial_input: &plan.initial_input,
                    executions: &review.history,
                    next_node_instance: review.next,
                    next_execution: review.next,
                });
            match reduction {
                Ok(reduction) => {
                    if let Some(terminal) = reduction.terminal {
                        if matches!(
                            terminal,
                            openengine_cluster_protocol::TerminalResult::Succeeded { .. }
                        ) && pending.is_empty()
                            && review.remaining.is_empty()
                        {
                            return Ok(review.proposals.into_values().collect());
                        }
                        failure = Some(PostmortemError::Preparation);
                    }
                    for decision in reduction.decisions {
                        let prepared = prepare_dispatch(execution, plan, &mut review, decision);
                        match prepared {
                            Ok(Some((id, invocation))) => {
                                let stopping = stopping.clone();
                                pending.push(async move {
                                    (
                                        id,
                                        run_invocation(
                                            execution,
                                            Role::RepositoryMaintenance,
                                            invocation,
                                            stopping,
                                        )
                                        .await,
                                    )
                                });
                            }
                            Ok(None) => {}
                            Err(error) => {
                                failure = Some(error);
                                break;
                            }
                        }
                    }
                }
                Err(_) => failure = Some(PostmortemError::Preparation),
            }
        }
        if failure.is_some() {
            stop.send_replace(true);
        }
        if pending.is_empty() {
            if let Some(error) = failure {
                return Err(error);
            }
            continue; // The code step settled; reduce its output into the map.
        }
        tokio::select! {
            biased;
            () = super::execution::wait_cancelled(&mut cancellation), if failure.is_none() => failure = Some(PostmortemError::Cancelled),
            result = pending.next() => if let Some((id, result)) = result {
                let result = match result {
                    Ok(output) if failure.is_none() => match review.complete(execution, id, output) {
                        Ok(line) => super::execution::log(execution.request, line).await,
                        Err(error) => Err(error),
                    },
                    Ok(_) => Ok(()),
                    Err(error) => Err(error),
                };
                match result {
                    Err(PostmortemError::CleanupUnconfirmed) => failure = Some(PostmortemError::CleanupUnconfirmed),
                    Err(error) if failure.is_none() => failure = Some(error),
                    _ => {},
                }
            }
        }
    }
}

fn prepare_dispatch(
    execution: &PostmortemExecution<'_>,
    plan: &AdmittedRun,
    review: &mut Review,
    decision: Decision,
) -> Result<Option<(ExecutionId, NodeInvocation)>, PostmortemError> {
    let Some(mut fact) = review.dispatch(decision)? else {
        return Ok(None);
    };
    let invocation = if fact.occurrence.node.as_str() == GROUP {
        review.group(execution, &mut fact)?;
        None
    } else {
        Some((fact.execution, mapped_invocation(execution, plan, &fact)?))
    };
    review.history.push(fact);
    Ok(invocation)
}

fn mapped_invocation(
    execution: &PostmortemExecution<'_>,
    plan: &AdmittedRun,
    fact: &DurableExecution,
) -> Result<NodeInvocation, PostmortemError> {
    let node = &fact.occurrence.node;
    let leaf =
        super::execution::find_leaf(&plan.graph.root, node).ok_or(PostmortemError::Preparation)?;
    // Interleave auxiliary role namespaces, but assign every map item a fresh provider identity.
    let number = fact
        .execution
        .get()
        .checked_mul(Role::ALL.len() as u64)
        .and_then(|offset| role_slot(execution.attempt, 1).ok()?.checked_add(offset))
        .ok_or(PostmortemError::Preparation)?;
    Ok(NodeInvocation {
        reference: ExecutionRef {
            origin_run_id: None,
            public_run_id: execution.request.admitted.public_run_id.clone(),
            run_id: execution.request.run_id.clone(),
            node: node.clone(),
            node_instance: NodeInstanceId::new(number).map_err(|_| PostmortemError::Preparation)?,
            execution: ExecutionId::new(number).map_err(|_| PostmortemError::Preparation)?,
        },
        worker: leaf.worker.clone(),
        instructions: leaf.instructions.clone(),
        input: fact.input.clone(),
        binding: plan
            .runtime
            .nodes()
            .get(node)
            .cloned()
            .ok_or(PostmortemError::Preparation)?,
    })
}
