//! Pure reduction of verifier-produced full-v1 graphs. It accepts [`VerifiedGraph`] rather than
//! graph syntax or directly constructed IR; `ProductionGraphVerifier` owns shape, type, binding,
//! guard-domain, and bound proofs while reduction applies proven operations in authored order.
//!
//! The supervisor supplies a normalized, run-local execution history. Storage cursors, replay
//! records, mutation authorization, provider processes, workspaces, and scheduling stay outside
//! this module. This makes the same graph algorithm usable by the lean native-v2 run ledger.

use std::collections::{BTreeMap, BTreeSet};

mod history;
mod trace;

pub use trace::{StructuralTrace, StructuralTraceState, TracedReduction};
use trace::TraceCollector;

pub use history::{
    BranchCheckpoint, DeliveryHistory, DurableExecution, DurableExecutionState, ExecutionId,
    ExecutionVoidReason, HistoryPosition, HistoryPositionError, NodeInstanceId,
    StructuralOccurrence,
};

use openengine_cluster_protocol::{
    ArtifactPath, FieldName, ChoiceNode, ControlSelector, ControlSource, DataSelector, FieldPath,
    GraphNode, Guard, Join, EnumLabel, MapNode, NodeName, NodeOutputChannel, ParNode,
    PositiveInteger, TerminalResult, WorkerErrorCode, WorkerOutcome, WorkerRef,
};
use openengine_cluster_server::admission::VerifiedGraph;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

const INITIAL_ATTEMPT: u64 = 1;

#[derive(Clone, Debug)]
pub struct ReductionInput<'a> {
    pub initial_input: &'a Value,
    pub executions: &'a [DurableExecution],
    pub next_node_instance: u64,
    pub next_execution: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct PromotedValue {
    pub path: FieldPath,
    pub value: Value,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Dispatch {
        node_instance: NodeInstanceId,
        execution: ExecutionId,
        occurrence: StructuralOccurrence,
        attempt: PositiveInteger,
        iteration: u64,
        worker: WorkerRef,
        input: Value,
    },
    RequestArtifacts {
        execution: ExecutionId,
        paths: BTreeMap<FieldName, String>,
    },
    VoidLoser {
        execution: ExecutionId,
        reason: ExecutionVoidReason,
    },
    Continue {
        node: NodeName,
    },
    Promote {
        node: NodeName,
        map_indices: Vec<u64>,
        values: Vec<PromotedValue>,
    },
    Terminal {
        projection: TerminalResult,
    },
}

pub type TerminalProjection = TerminalResult;

/// One executable visit, or the outermost parallel/map visit containing it.
/// All dispatches inside an atomic group share this identity across concurrency batches.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ExecutionBoundary {
    pub node: NodeName,
    pub map_indices: Vec<u64>,
    pub loop_iterations: Vec<u64>,
    pub attempt: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reduction {
    /// Successful invocations in the settled, retained execution prefix.
    pub retained_handoffs: Vec<ExecutionId>,
    pub boundary: Option<ExecutionBoundary>,
    pub decisions: Vec<Decision>,
    pub terminal: Option<TerminalResult>,
    pub artifacts: BTreeMap<FieldName, String>,
}

impl Reduction {
    pub fn canonical_decision_bytes(&self) -> Result<Vec<u8>, ReducerError> {
        serde_json::to_vec(&self.decisions).map_err(|_| ReducerError::Encoding)
    }
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum ReducerError {
    #[error("durable execution history is inconsistent")]
    InconsistentHistory,
    #[error("durable identity is outside the ledger range")]
    IdentityOutOfRange,
    #[error("a proven selector did not resolve in its durable value")]
    MissingSelectedValue,
    #[error("a proven payload operation encountered an unexpected durable value")]
    InvalidDurableValue,
    #[error("a verified choice had no selected residual route")]
    MissingChoiceRoute,
    #[error("decision encoding failed")]
    Encoding,
    #[error("structural observation exceeds its bounded projection budget")]
    TraceLimit,
    #[error("history probing reached the loop-entry ceiling")]
    ProbeLoopLimit,
    #[error("node {node} exceeds run ceiling {bound} for {kind}")]
    WorkLimit {
        node: NodeName,
        bound: u64,
        kind: &'static str,
    },
}

pub struct FullV1Reducer<'a> {
    graph: &'a VerifiedGraph,
    execution_mode: ExecutionMode,
    dispatch_limit: usize,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum ExecutionMode {
    LegacyAttempts,
    NativeV2,
}

impl<'a> FullV1Reducer<'a> {
    #[must_use]
    pub const fn new(graph: &'a VerifiedGraph) -> Self {
        Self {
            graph,
            execution_mode: ExecutionMode::LegacyAttempts,
            dispatch_limit: 64,
        }
    }

    /// Native-v2 execution: retries stay within a structural visit, while a revisit starts at one.
    #[must_use]
    pub const fn native_v2(graph: &'a VerifiedGraph) -> Self {
        Self {
            graph,
            execution_mode: ExecutionMode::NativeV2,
            dispatch_limit: 64,
        }
    }

    /// Available run capacity; queued leaves remain structural occurrences without identities.
    #[must_use]
    pub const fn with_dispatch_limit(mut self, limit: usize) -> Self {
        self.dispatch_limit = limit;
        self
    }

    pub fn reduce(&self, input: ReductionInput<'_>) -> Result<Reduction, ReducerError> {
        self.evaluate(input, false).map(|result| result.reduction)
    }

    /// Observe the canonical traversal without applying any dispatch or cancellation decisions.
    /// The trace is a deterministic projection of the supplied history, not additional ledger facts.
    pub fn reduce_with_trace(
        &self,
        input: ReductionInput<'_>,
    ) -> Result<TracedReduction, ReducerError> {
        self.evaluate(input, true)
    }

    fn evaluate(
        &self,
        input: ReductionInput<'_>,
        trace: bool,
    ) -> Result<TracedReduction, ReducerError> {
        let mut initial_state = input.initial_input.clone();
        if let Some(state) = self.graph.compiled_ir.root.state() {
            state.materialize_missing_fields(&mut initial_state);
        }
        let mut engine = Engine::new(input, &self.graph.compiled_ir.root, self.execution_mode)?;
        engine.dispatch_remaining = self.dispatch_limit;
        engine.frontier_limit = if trace && self.dispatch_limit == 0 {
            1024
        } else {
            self.dispatch_limit.clamp(1, 1024)
        };
        engine.trace = trace.then(TraceCollector::default);
        let mut context = Context::new(initial_state);
        let status = engine.eval(
            &self.graph.compiled_ir.root,
            &mut context,
            Traversal::root(),
        )?;
        engine.ensure_history_consumed()?;
        engine.canonicalize_void_decisions();
        let (terminal, artifacts) = match status {
            Status::Terminal {
                mut projection,
                artifacts,
                ..
            } => {
                if let TerminalResult::Failed { context, .. } = &mut projection
                    && (!engine.loop_evidence.exhausted_loops.is_empty()
                        || engine.loop_evidence.incomplete)
                {
                    let evidence = context.get_or_insert_default();
                    evidence.exhausted_loops = engine.loop_evidence.exhausted_loops;
                    evidence.incomplete |= engine.loop_evidence.incomplete;
                }
                (Some(projection), artifacts)
            }
            Status::Continue { .. } | Status::Pending => (None, BTreeMap::new()),
        };
        if let Some(projection) = terminal.clone() {
            engine.decisions.push(Decision::Terminal { projection });
        }
        Ok(TracedReduction {
            reduction: Reduction {
                retained_handoffs: engine.retained_handoffs,
                boundary: engine.boundary,
                decisions: engine.decisions,
                terminal,
                artifacts,
            },
            evaluations: engine.trace.as_ref().map_or(0, TraceCollector::evaluations),
            trace: engine
                .trace
                .map_or_else(Vec::new, TraceCollector::into_records),
        })
    }
}

fn attempts_exhausted_reason() -> Result<EnumLabel, ReducerError> {
    EnumLabel::new("attempts_exhausted").map_err(|_| ReducerError::InconsistentHistory)
}

#[derive(Clone)]
struct Channels {
    output: Value,
    signals: BTreeMap<String, String>,
    diagnostic: Option<Value>,
}

struct GroupMutation<'a, G> {
    group: &'a G,
    context: &'a mut Context,
    traversal: Traversal<'a>,
}

#[derive(Clone)]
struct Context {
    state: Value,
    work: LoopWork,
    controls: BTreeMap<ControlKey, String>,
    channels: BTreeMap<(NodeName, Vec<u64>), Channels>,
    local_writes: BTreeSet<FieldPath>,
    completed: BTreeSet<(NodeName, Vec<u64>)>,
}

impl Context {
    fn new(state: Value) -> Self {
        Self {
            state,
            work: LoopWork::default(),
            controls: BTreeMap::new(),
            channels: BTreeMap::new(),
            local_writes: BTreeSet::new(),
            completed: BTreeSet::new(),
        }
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct ControlKey {
    node: NodeName,
    source: ControlSource,
    field: Option<String>,
    map_indices: Vec<u64>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum EvalMode {
    Decide,
    Replay,
    Probe,
}

#[derive(Clone, Copy)]
struct Traversal<'a> {
    map_indices: &'a [u64],
    loop_iterations: &'a [u64],
    boundary: Option<&'a ExecutionBoundary>,
    item: Option<&'a Value>,
    mode: EvalMode,
    cutoff: HistoryPosition,
    after: HistoryPosition,
    record_evidence: bool,
}

impl Traversal<'_> {
    fn is_open(self) -> bool {
        self.mode == EvalMode::Decide && self.cutoff == HistoryPosition::MAX
    }

    fn root() -> Self {
        Self {
            map_indices: &[],
            loop_iterations: &[],
            boundary: None,
            item: None,
            mode: EvalMode::Decide,
            cutoff: HistoryPosition::MAX,
            after: HistoryPosition::ZERO,
            record_evidence: true,
        }
    }
}

struct ExecutableSpec<'a> {
    name: &'a NodeName,
    worker: &'a WorkerRef,
    input_bindings: &'a [openengine_cluster_protocol::InputBinding],
    write_bindings: &'a [openengine_cluster_protocol::WriteBinding],
    attempt_ceiling: PositiveInteger,
    verifier: bool,
}

struct ControlUpdate<'a> {
    node: &'a NodeName,
    source: ControlSource,
    field: Option<&'a str>,
    label: &'a str,
    map_indices: &'a [u64],
}

struct GroupControlUpdate<'a> {
    node: &'a NodeName,
    field: &'a str,
    label: &'a str,
    map_indices: &'a [u64],
}

struct VoidScope<'a> {
    map_indices: &'a [u64],
    // A map terminal retains the selected item's subtree.
    excluded_scope: Option<&'a [u64]>,
    cutoff: HistoryPosition,
    reason: ExecutionVoidReason,
    mode: EvalMode,
}

struct WriteApplication<'a> {
    name: &'a NodeName,
    output: &'a Value,
    signals: Option<
        &'a BTreeMap<
            openengine_cluster_protocol::FieldName,
            openengine_cluster_protocol::EnumLabel,
        >,
    >,
    diagnostic: Option<&'a Value>,
    bindings: &'a [openengine_cluster_protocol::WriteBinding],
    map_indices: &'a [u64],
}

struct PromotionRequest<'a> {
    node: &'a NodeName,
    map_indices: &'a [u64],
    paths: &'a [FieldPath],
    optional_paths: &'a BTreeSet<FieldPath>,
    local: &'a Context,
    parent: &'a mut Context,
    mode: EvalMode,
    decisions: &'a mut Vec<Decision>,
}

#[derive(Clone)]
enum Status {
    Pending,
    Continue {
        position: HistoryPosition,
    },
    Terminal {
        position: HistoryPosition,
        projection: TerminalProjection,
        artifacts: BTreeMap<FieldName, String>,
    },
}

impl Status {
    fn continuing(position: HistoryPosition) -> Self {
        Self::Continue { position }
    }

    fn position(&self) -> HistoryPosition {
        match self {
            Self::Pending => HistoryPosition::MAX,
            Self::Continue { position } | Self::Terminal { position, .. } => *position,
        }
    }

    fn after(self, prior: HistoryPosition) -> Self {
        match self {
            Self::Terminal {
                position,
                projection,
                artifacts,
            } => Self::Terminal {
                position: position.max(prior),
                projection,
                artifacts,
            },
            Self::Continue { position } => Self::Continue {
                position: position.max(prior),
            },
            other => other,
        }
    }
}

#[derive(Clone, Copy)]
struct VoidCutoff {
    position: HistoryPosition,
    reason: ExecutionVoidReason,
}

struct Engine<'a> {
    retained_handoffs: Vec<ExecutionId>,
    boundary: Option<ExecutionBoundary>,
    dispatch_remaining: usize,
    frontier_limit: usize,
    pending_frontier: BTreeSet<(NodeName, Vec<u64>, Vec<u64>)>,
    logical_visits: u64,
    loop_entries: LoopWork,
    executions: &'a [DurableExecution],
    next_node_instance: u64,
    next_execution: u64,
    decisions: Vec<Decision>,
    map_depths: BTreeMap<NodeName, usize>,
    map_owners: BTreeMap<NodeName, NodeName>,
    error_reads: BTreeSet<NodeName>,
    by_occurrence: BTreeMap<StructuralOccurrence, Vec<&'a DurableExecution>>,
    optional_promotions: BTreeMap<NodeName, BTreeSet<FieldPath>>,
    consumed_executions: BTreeSet<ExecutionId>,
    void_cutoffs: BTreeMap<ExecutionId, VoidCutoff>,
    execution_mode: ExecutionMode,
    trace: Option<TraceCollector>,
    loop_evidence: openengine_cluster_protocol::FailureContext,
}

impl<'a> Engine<'a> {
    fn new(
        input: ReductionInput<'a>,
        root: &GraphNode,
        execution_mode: ExecutionMode,
    ) -> Result<Self, ReducerError> {
        validate_history_for_mode(input.executions, execution_mode)?;
        if input
            .executions
            .iter()
            .filter(|execution| execution.attempt.get() == 1)
            .count()
            > 65_536
        {
            return Err(ReducerError::WorkLimit {
                node: root.name().clone(),
                bound: 65_536,
                kind: "executable-node visits",
            });
        }
        let mut map_depths = BTreeMap::new();
        collect_map_depths(root, 0, &mut map_depths);
        let mut map_owners = BTreeMap::new();
        collect_map_owners(root, None, &mut map_owners);
        let mut error_reads = BTreeSet::new();
        control::collect_error_reads(root, &mut error_reads);
        let mut by_occurrence = BTreeMap::<StructuralOccurrence, Vec<&'a DurableExecution>>::new();
        for execution in input.executions {
            by_occurrence
                .entry(execution.occurrence.clone())
                .or_default()
                .push(execution);
        }
        for history in by_occurrence.values_mut() {
            history.sort_by_key(|execution| execution.dispatch_position);
        }
        let mut executable_depths = BTreeMap::new();
        collect_executable_depths(root, 0, &mut executable_depths);
        let mut optional_promotions = BTreeMap::new();
        collect_optional_promotions(root, &mut optional_promotions)?;
        if input.executions.iter().any(|execution| {
            execution.execution.get() >= input.next_execution
                || execution.node_instance.get() >= input.next_node_instance
                || executable_depths
                    .get(&execution.occurrence.node)
                    .is_none_or(|depth| *depth != execution.occurrence.map_indices.len())
        }) {
            return Err(ReducerError::InconsistentHistory);
        }
        Ok(Self {
            boundary: None,
            dispatch_remaining: 0,
            frontier_limit: 1,
            retained_handoffs: Vec::new(),
            pending_frontier: BTreeSet::new(),
            logical_visits: input
                .executions
                .iter()
                .filter(|execution| execution.attempt.get() == 1)
                .count() as u64,
            loop_entries: LoopWork::default(),
            executions: input.executions,
            next_node_instance: input.next_node_instance,
            next_execution: input.next_execution,
            decisions: Vec::new(),
            map_depths,
            map_owners,
            error_reads,
            by_occurrence,
            optional_promotions,
            consumed_executions: BTreeSet::new(),
            void_cutoffs: BTreeMap::new(),
            execution_mode,
            trace: None,
            loop_evidence: Default::default(),
        })
    }

    fn ensure_history_consumed(&self) -> Result<(), ReducerError> {
        if self.executions.iter().all(|execution| {
            self.consumed_executions.contains(&execution.execution)
                && match &execution.state {
                    DurableExecutionState::Voided { position, reason } => self
                        .void_cutoffs
                        .get(&execution.execution)
                        .is_some_and(|cutoff| {
                            *position > cutoff.position && *reason == cutoff.reason
                        }),
                    DurableExecutionState::Active | DurableExecutionState::Settled { .. } => true,
                }
        }) {
            Ok(())
        } else {
            Err(ReducerError::InconsistentHistory)
        }
    }

    fn push_void_decision(&mut self, execution: ExecutionId, reason: ExecutionVoidReason) {
        if !self.decisions.iter().any(|decision| {
            matches!(
                decision,
                Decision::VoidLoser {
                    execution: existing,
                    ..
                } if *existing == execution
            )
        }) {
            self.decisions
                .push(Decision::VoidLoser { execution, reason });
        }
    }

    fn canonicalize_void_decisions(&mut self) {
        let mut unique_voids = BTreeSet::new();
        self.decisions.retain(|decision| match decision {
            Decision::VoidLoser { execution, .. } => unique_voids.insert(*execution),
            _ => true,
        });
        let mut slots = Vec::new();
        let mut voids = Vec::new();
        for (index, decision) in self.decisions.iter().enumerate() {
            if let Decision::VoidLoser { execution, .. } = decision {
                let position = self
                    .executions
                    .iter()
                    .find(|candidate| candidate.execution == *execution)
                    .map_or(HistoryPosition::MAX, |candidate| {
                        candidate.dispatch_position
                    });
                slots.push(index);
                voids.push((position, *execution, decision.clone()));
            }
        }
        voids.sort_by_key(|(position, execution, _)| (*position, *execution));
        for (index, (_, _, decision)) in slots.into_iter().zip(voids) {
            let Some(slot) = self.decisions.get_mut(index) else {
                continue;
            };
            *slot = decision;
        }
    }

    // Executable evaluation lives in the evaluation companion module.
}

mod scheduling;
use scheduling::{collect_map_owners, LoopWork};
mod control;
mod evaluation;
mod groups;
mod values;
pub(crate) use values::{bind_payload, project_payload};
use values::*;
