//! Typed graph construction behind the native-v2 built-in template catalog.

use std::collections::BTreeMap;

use openengine_cluster_protocol::{
    ChoiceBranch, ChoiceNode, ControlSelector, ControlSource, DataSelector, EnumLabel, FieldName,
    FieldPath, GraphNode, GraphSpec, Guard, Join, LoopNode, MapNode, NodeInstructions, NodeName,
    NonEmptyEnumSet, NonEmptyVec, ParNode, PayloadType, PositiveInteger, StepNode, SucceedNode,
    VerifierNode, WorkerErrorCode, WorkerRef, WriteBinding,
};

use crate::native_v2_admission::MAX_AGENT_VERIFIER_ATTEMPTS;
use crate::native_v2_contract::{
    GIT_DELIVERY_MERGE_V3_WORKER_REF, GIT_DELIVERY_PR_V2_WORKER_REF, GIT_DELIVERY_PUSH_WORKER_REF,
};
use crate::native_v2_delivery::contract::{
    delivery_diagnostic_schema, delivery_result_schema, delivery_signal_labels,
};
use crate::native_v2_delivery::{
    DeliveryMode, DELIVERY_CI_FAILED_LABEL, DELIVERY_CONFLICT_LABEL,
    DELIVERY_REPAIR_REQUIRED_LABEL, DELIVERY_SIGNAL_FIELD,
};

#[path = "native_v2_templates/auto_research.rs"]
mod auto_research;
use auto_research::auto_research_graph;
#[path = "native_v2_templates/catalog.rs"]
mod catalog;
#[path = "native_v2_templates/code_review.rs"]
mod code_review;
#[path = "native_v2_templates/pr_review.rs"]
mod pr_review;
#[path = "native_v2_templates/review.rs"]
mod review;
pub use catalog::{BuiltinGraphTemplate, TemplateDelivery};
pub(crate) use catalog::BuiltinTemplateError;
#[path = "native_v2_templates/values.rs"]
mod values;
use values::*;

#[cfg(test)]
#[path = "native_v2_templates/tests.rs"]
mod tests;

const CHANGE_ITERATIONS: u64 = 10;
const TASK_FIELD: &str = "task";
const ACCEPTANCE_FEEDBACK_FIELD: &str = "acceptanceFeedback";
const CODE_FEEDBACK_FIELD: &str = "codeFeedback";
const DELIVERY_FEEDBACK_FIELD: &str = "deliveryFeedback";
const REVIEW_CONTEXT_FIELD: &str = "reviewContext";
const PHASE_FIELD: &str = "phase";
const CONTINUE_ITEMS_FIELD: &str = "continueItems";
const TITLE_FIELD: &str = "title";
const DESCRIPTION_FIELD: &str = "description";
const ISSUE_NUMBER_FIELD: &str = "issueNumber";
const DIAGNOSTIC_MESSAGE_FIELD: &str = "message";
const VERDICT_FIELD: &str = "verdict";
const ACCEPTED_LABEL: &str = "accepted";
const REJECTED_LABEL: &str = "rejected";
const TRUNCATED_FIELD: &str = "truncated";
/// The named review outcomes that keep the reviewed head. Each is both a `truncated` signal label
/// and the graph's failure reason, so a finished run names the same outcome as its review receipt
/// instead of the old generic `review_output_truncated`.
const TRUNCATED_LABELS: [&str; 3] = [
    "review_output_length",
    "review_output_empty",
    "review_output_unfinished",
];
const DELIVERY_NODE: &str = "deliver";
const SOFTWARE_REVIEW_GUIDANCE: &str = "Use reviewContext as setup hints, not proof. Run relevant available checks with reasonable \
     effort; report results and gaps. Reject only a material defect caused or exposed by the change, \
     or an unmet explicit requirement, supported by source or execution evidence. Give required \
     fixes with location, impact and a concrete correction. Use 'Required fixes:' only when rejecting; \
     label other notes 'Advisory:'. Unavailable checks, unrelated failures and optional improvements \
     are advisory. Reject repairs that publish outside delivery or weaken forge restrictions. \
     Verify repairs against deliveryFeedback and independently verify every reviewResponses \
     disposition, response, thread identity and version before accepting.";

fn single_worker_graph() -> Result<GraphSpec, BuiltinTemplateError> {
    let state = task_type()?;
    let worker = task_worker(
        "builtin.agent.worker@1",
        "Complete the requested task in the shared workspace. Follow repository guidance, make \
         focused changes, and run the relevant checks.",
    )?;
    let route = choice(
        "worker_result",
        state.clone(),
        vec![ChoiceBranch {
            when: executable_error_guard("worker")?,
            node: fail("worker_failed", "worker_failed")?,
        }],
        Some(succeed_null("done")?),
    )?;
    graph(
        state.clone(),
        sequence("run", state, vec![worker, route], Vec::new())?,
    )
}

fn software_change_graph(delivery: TemplateDelivery) -> Result<GraphSpec, BuiltinTemplateError> {
    graph(
        software_input_type(delivery)?,
        change_loop(software_state(delivery)?, delivery)?,
    )
}

fn software_worker(delivery: TemplateDelivery) -> Result<GraphNode, BuiltinTemplateError> {
    Ok(GraphNode::Step(StepNode {
        name: node_name("worker")?,
        worker: worker_ref("builtin.agent.software-worker@1")?,
        instructions: Some(instructions(
            "Implement the requested software change fully in the shared workspace. Follow the \
             repository's guidance, keep the change focused, and add useful regression coverage where \
             relevant. Prepare documented prerequisites and candidate builds for review; run relevant \
             checks with reasonable effort. Do not repeat unchanged setup failures. Return fresh \
             reviewContext with shared paths, completed checks and remaining gaps on every visit. \
             Delivery runs \
             `git add --all`; do not leave unrelated unignored files in the repository checkout. \
             Use current input on every visit. An empty phase means implementation; phase.after \
             accepted or rejected means repair required fixes in the latest acceptanceFeedback and \
             codeFeedback; advisory notes are optional; \
             ci_failed, conflict, or repair_required means repair deliveryFeedback. Other feedback \
             is historical. Resolve Git/CI issues without weakening the task; preserve integrated \
             upstream changes. sourceRevision is original provenance, reviewBaseRevision the \
             captured target. Do not restore files merely to match sourceRevision. Run relevant \
             checks after repairs. Delivery owns remote publication; do not push branches or weaken \
             forge restrictions. For each delivery conversation you address, return reviewResponses with \
             its exact threadId and version, disposition addressed or declined, and a concise response \
             explaining the fix or reason. Return an empty array when no conversation was addressed. \
             Both independent reviewers verify these responses before trusted delivery posts them and \
             resolves those exact unchanged threads. Never resolve threads yourself.",
        )?),
        input: software_worker_input_type(delivery)?,
        output: software_worker_output_type()?,
        input_bindings: [
            TASK_FIELD,
            PHASE_FIELD,
            ACCEPTANCE_FEEDBACK_FIELD,
            CODE_FEEDBACK_FIELD,
            DELIVERY_FEEDBACK_FIELD,
        ]
        .into_iter()
        .map(|field| state_input(field, field))
        .collect::<Result<_, _>>()?,
        write_bindings: vec![
            output_write("worker", REVIEW_CONTEXT_FIELD, REVIEW_CONTEXT_FIELD)?,
            output_write("worker", "reviewResponses", "reviewResponses")?,
        ],
        timeout_ms: None,
        attempts: positive(1)?,
    }))
}

fn worker_route(
    state: PayloadType,
    delivery: TemplateDelivery,
) -> Result<GraphNode, BuiltinTemplateError> {
    Ok(GraphNode::Choice(ChoiceNode {
        name: node_name("worker_result")?,
        state: state.clone(),
        branches: non_empty(vec![ChoiceBranch {
            when: executable_error_guard("worker")?,
            node: fail("worker_failed", "worker_failed")?,
        }])?,
        otherwise: Some(Box::new(sequence(
            "reviews",
            state.clone(),
            vec![
                parallel_reviewers(state.clone(), delivery)?,
                review_route(state, delivery)?,
            ],
            feedback_paths()?,
        )?)),
        promoted_state_paths: feedback_paths()?,
    }))
}

fn task_worker(
    worker: &str,
    authored_instructions: &str,
) -> Result<GraphNode, BuiltinTemplateError> {
    task_step("worker", worker, authored_instructions)
}

struct TaskStepContract {
    output: PayloadType,
    write_bindings: Vec<WriteBinding>,
}

fn task_step(
    name: &str,
    worker: &str,
    authored_instructions: &str,
) -> Result<GraphNode, BuiltinTemplateError> {
    task_step_with_contract(
        name,
        worker,
        authored_instructions,
        TaskStepContract {
            output: PayloadType::Null,
            write_bindings: Vec::new(),
        },
    )
}

fn task_step_with_contract(
    name: &str,
    worker: &str,
    authored_instructions: &str,
    contract: TaskStepContract,
) -> Result<GraphNode, BuiltinTemplateError> {
    Ok(GraphNode::Step(StepNode {
        name: node_name(name)?,
        worker: worker_ref(worker)?,
        instructions: Some(instructions(authored_instructions)?),
        input: task_type()?,
        output: contract.output,
        input_bindings: vec![state_input(TASK_FIELD, TASK_FIELD)?],
        write_bindings: contract.write_bindings,
        timeout_ms: None,
        attempts: positive(1)?,
    }))
}

fn change_loop(
    state: PayloadType,
    delivery: TemplateDelivery,
) -> Result<GraphNode, BuiltinTemplateError> {
    let worker = software_worker(delivery)?;
    let route = worker_route(state.clone(), delivery)?;
    let feedback_paths = feedback_paths()?;
    let body = sequence(
        "change_iteration",
        state.clone(),
        vec![worker, route],
        feedback_paths.clone(),
    )?;
    let loop_node = GraphNode::Loop(LoopNode {
        name: node_name("change_loop")?,
        state: state.clone(),
        body: Box::new(body),
        until: None,
        max_iterations: positive(CHANGE_ITERATIONS)?,
        max_iterations_input: None,
        promoted_state_paths: feedback_paths,
    });
    sequence(
        "run",
        state,
        vec![
            loop_node,
            fail("change_attempts_exhausted", "change_attempts_exhausted")?,
        ],
        Vec::new(),
    )
}

fn parallel_reviewers(
    state: PayloadType,
    delivery: TemplateDelivery,
) -> Result<GraphNode, BuiltinTemplateError> {
    let delivery_metadata = delivery_mode(delivery).is_some();
    let acceptance = review_verifier(ReviewVerifierSpec {
        name: "acceptance",
        worker: "builtin.agent.acceptance-verifier@1",
        authored_instructions: if delivery_metadata {
            "Check the explicit requested behavior independently against the implementation, \
             relevant test assertions and documentation. Provide \
             an accurate, informative prospective pull request title and description for the \
             complete change under review regardless of the verdict. Follow the repository's pull \
             request conventions, use a ready (non-draft) title of at most 255 Unicode characters, \
             and format slash-leading endpoint or command examples as literal Markdown. Keep the description focused on \
             information useful to reviewers. If mentioning validation, use only results stated \
             directly by command output and do not infer counts. Do not add issue-closing \
             references because delivery owns them."
        } else {
            "Check the explicit requested behavior independently against the implementation, \
             relevant test assertions and documentation."
        },
        feedback_target: ACCEPTANCE_FEEDBACK_FIELD,
        output: if delivery_metadata {
            change_manifest_type()?
        } else {
            PayloadType::Null
        },
        write_bindings: acceptance_write_bindings(delivery_metadata)?,
    })?;
    let code = review_verifier(ReviewVerifierSpec {
        name: "code",
        worker: "builtin.agent.code-verifier@1",
        authored_instructions: "Review the current change and affected callers independently, riskiest first. \
             Trace contracts, state, errors, trust boundaries and resource use. Construct concrete \
             failure scenarios, then try to disprove them through callers, guards and tests.",
        feedback_target: CODE_FEEDBACK_FIELD,
        output: PayloadType::Null,
        write_bindings: Vec::new(),
    })?;
    Ok(GraphNode::Par(ParNode {
        name: node_name("parallel_reviews")?,
        state,
        branches: non_empty(vec![acceptance, code])?,
        promoted_state_paths: review_promoted_paths(delivery)?,
        join: Join::All {},
    }))
}

fn acceptance_write_bindings(
    delivery_metadata: bool,
) -> Result<Vec<WriteBinding>, BuiltinTemplateError> {
    let mut bindings = vec![phase_write("acceptance", VERDICT_FIELD)?];
    if delivery_metadata {
        bindings.push(output_write("acceptance", TITLE_FIELD, TITLE_FIELD)?);
        bindings.push(output_write(
            "acceptance",
            DESCRIPTION_FIELD,
            DESCRIPTION_FIELD,
        )?);
    }
    Ok(bindings)
}

struct ReviewVerifierSpec<'a> {
    name: &'a str,
    worker: &'a str,
    authored_instructions: &'a str,
    feedback_target: &'a str,
    output: PayloadType,
    write_bindings: Vec<WriteBinding>,
}

fn review_verifier(spec: ReviewVerifierSpec<'_>) -> Result<GraphNode, BuiltinTemplateError> {
    let signals = review_signals()?;
    let mut write_bindings = spec.write_bindings;
    write_bindings.push(diagnostic_write(spec.name, spec.feedback_target)?);
    Ok(GraphNode::Verifier(VerifierNode {
        artifacts: Default::default(),
        name: node_name(spec.name)?,
        worker: worker_ref(spec.worker)?,
        input: review_input_type()?,
        output: spec.output,
        input_bindings: vec![
            state_input(TASK_FIELD, TASK_FIELD)?,
            state_input(DELIVERY_FEEDBACK_FIELD, DELIVERY_FEEDBACK_FIELD)?,
            state_input("reviewResponses", "reviewResponses")?,
            state_input(REVIEW_CONTEXT_FIELD, REVIEW_CONTEXT_FIELD)?,
            state_input("reviewScope", "reviewScope")?,
        ],
        write_bindings,
        timeout_ms: None,
        attempts: positive(MAX_AGENT_VERIFIER_ATTEMPTS)?,
        signals,
        diagnostic: review_diagnostic_type()?,
        instructions: Some(delivery_feedback_instructions(&format!(
            "{} {SOFTWARE_REVIEW_GUIDANCE}",
            spec.authored_instructions
        ))?),
    }))
}

fn review_route(
    state: PayloadType,
    delivery: TemplateDelivery,
) -> Result<GraphNode, BuiltinTemplateError> {
    Ok(GraphNode::Choice(ChoiceNode {
        name: node_name("review_result")?,
        state: state.clone(),
        branches: non_empty(vec![
            ChoiceBranch {
                when: any_executable_error_guard(&["acceptance", "code"])?,
                node: fail("review_failed", "review_failed")?,
            },
            ChoiceBranch {
                when: Guard::Any {
                    guards: non_empty(vec![
                        accepted_reviews_guard()?,
                        truncation_delivery_guard(delivery)?,
                    ])?,
                },
                node: finish_change(state.clone(), delivery)?,
            },
        ])?,
        otherwise: Some(Box::new(next_iteration("review_retry", state)?)),
        promoted_state_paths: vec![
            field_path(DELIVERY_FEEDBACK_FIELD)?,
            field_path(PHASE_FIELD)?,
        ],
    }))
}

fn next_iteration(name: &str, state: PayloadType) -> Result<GraphNode, BuiltinTemplateError> {
    // Root-owned state initializes this array to []; no node writes it. An empty map
    // completes the round without a model call or an additional repair worker.
    Ok(GraphNode::Map(MapNode {
        name: node_name(name)?,
        state,
        over: DataSelector::State {
            path: field_path(CONTINUE_ITEMS_FIELD)?,
        },
        body: Box::new(fail(&format!("{name}_invalid"), "invalid_retry_state")?),
        max_items: positive(1)?,
        promoted_state_paths: Vec::new(),
    }))
}

/// Publish accepted work, or preserve the reviewed head before reporting truncation, then finish.
fn finish_change(
    state: PayloadType,
    delivery: TemplateDelivery,
) -> Result<GraphNode, BuiltinTemplateError> {
    match delivery {
        TemplateDelivery::None => Ok(choice(
            "review_truncated",
            state,
            truncation_outcome_branches()?,
            Some(succeed_null("done")?),
        )?),
        TemplateDelivery::Push => delivery_then_finish(state, DeliveryMode::Push, "push_delivery"),
        TemplateDelivery::PullRequest => {
            delivery_then_finish(state, DeliveryMode::PullRequestV2, "pull_request_delivery")
        }
        TemplateDelivery::Merge => {
            let mut node = choice(
                "review_truncated_before_delivery",
                state.clone(),
                truncation_outcome_branches_named("before_delivery_")?,
                Some(delivery_then_finish(
                    state,
                    DeliveryMode::MergeV3,
                    "merge_delivery",
                )?),
            )?;
            if let GraphNode::Choice(choice) = &mut node {
                choice.promoted_state_paths = vec![
                    field_path(DELIVERY_FEEDBACK_FIELD)?,
                    field_path(PHASE_FIELD)?,
                ];
            }
            Ok(node)
        }
        TemplateDelivery::Comment => Err(BuiltinTemplateError::UnsupportedDelivery {
            template: "software-change",
            delivery,
        }),
    }
}

fn delivery_then_finish(
    state: PayloadType,
    mode: DeliveryMode,
    name: &str,
) -> Result<GraphNode, BuiltinTemplateError> {
    let labels = delivery_repair_labels(mode);
    let route = choice(
        "delivery_result",
        state.clone(),
        vec![
            ChoiceBranch {
                when: executable_error_guard(DELIVERY_NODE)?,
                node: fail("delivery_failed", "delivery_failed")?,
            },
            ChoiceBranch {
                when: delivery_signal_guard(&labels)?,
                node: next_iteration("delivery_retry", state.clone())?,
            },
        ],
        Some(finish_after_delivery(state.clone(), mode)?),
    )?;
    sequence(
        name,
        state,
        vec![delivery_node(mode)?, route],
        vec![
            field_path(DELIVERY_FEEDBACK_FIELD)?,
            field_path(PHASE_FIELD)?,
        ],
    )
}

fn finish_after_delivery(
    state: PayloadType,
    mode: DeliveryMode,
) -> Result<GraphNode, BuiltinTemplateError> {
    choice(
        "review_truncated",
        state,
        truncation_outcome_branches()?,
        Some(delivery_success("done", mode)?),
    )
}

/// One failure branch per named unreadable outcome, so the terminal reason is the reviewer's own
/// outcome instead of a generic truncation label. Reviewers cannot share a node, so one branch owner
/// name is enough: the outcome a reviewer reported decides which of the three ends the run.
fn truncation_outcome_branches() -> Result<Vec<ChoiceBranch>, BuiltinTemplateError> {
    truncation_outcome_branches_named("")
}

/// The same named failure branches under distinct node names, for a choice that can enclose the
/// delivery's own truncation choice. The terminal reason is still the reviewer's own outcome.
fn truncation_outcome_branches_named(
    prefix: &str,
) -> Result<Vec<ChoiceBranch>, BuiltinTemplateError> {
    let mut branches = Vec::new();
    for reason in TRUNCATED_LABELS {
        branches.push(ChoiceBranch {
            when: Guard::All {
                guards: non_empty(vec![
                    truncation_failure_guard()?,
                    Guard::Any {
                        guards: non_empty(vec![
                            signal_guard("acceptance", TRUNCATED_FIELD, &[reason])?,
                            signal_guard("code", TRUNCATED_FIELD, &[reason])?,
                        ])?,
                    },
                ])?,
            },
            node: fail(&format!("{prefix}{reason}"), reason)?,
        });
    }
    Ok(branches)
}

fn delivery_repair_labels(mode: DeliveryMode) -> Vec<&'static str> {
    match mode {
        DeliveryMode::Push => vec![DELIVERY_REPAIR_REQUIRED_LABEL],
        DeliveryMode::PullRequest => vec![DELIVERY_REPAIR_REQUIRED_LABEL],
        DeliveryMode::PullRequestV2
        | DeliveryMode::MergeV1
        | DeliveryMode::Merge
        | DeliveryMode::MergeV3 => vec![
            DELIVERY_CI_FAILED_LABEL,
            DELIVERY_CONFLICT_LABEL,
            DELIVERY_REPAIR_REQUIRED_LABEL,
        ],
    }
}

fn delivery_node(mode: DeliveryMode) -> Result<GraphNode, BuiltinTemplateError> {
    let mut node = named_delivery_node(DELIVERY_NODE, mode)?;
    if let GraphNode::Verifier(verifier) = &mut node {
        verifier
            .write_bindings
            .push(phase_write(DELIVERY_NODE, DELIVERY_SIGNAL_FIELD)?);
    }
    Ok(node)
}

fn phase_write(node: &str, signal: &str) -> Result<WriteBinding, BuiltinTemplateError> {
    let mut binding = signal_write(node, signal, PHASE_FIELD)?;
    binding.target = static_value(FieldPath::new(vec![
        field_name(PHASE_FIELD)?,
        field_name("after")?,
    ]))?;
    Ok(binding)
}

fn named_delivery_node(name: &str, mode: DeliveryMode) -> Result<GraphNode, BuiltinTemplateError> {
    let output = static_value(delivery_result_schema(mode))?;
    let write_bindings = delivery_write_bindings(name, &output)?;
    let signals = delivery_signals(mode)?;
    Ok(GraphNode::Verifier(VerifierNode {
        artifacts: Default::default(),
        name: node_name(name)?,
        worker: worker_ref(delivery_worker(mode))?,
        input: delivery_input_type()?,
        output,
        input_bindings: vec![
            state_input(TITLE_FIELD, TITLE_FIELD)?,
            state_input(DESCRIPTION_FIELD, DESCRIPTION_FIELD)?,
            state_input(ISSUE_NUMBER_FIELD, ISSUE_NUMBER_FIELD)?,
            state_input("reviewResponses", "reviewResponses")?,
        ],
        write_bindings,
        timeout_ms: None,
        attempts: positive(1)?,
        signals,
        diagnostic: static_value(delivery_diagnostic_schema())?,
        instructions: None,
    }))
}

fn delivery_write_bindings(
    name: &str,
    output: &PayloadType,
) -> Result<Vec<WriteBinding>, BuiltinTemplateError> {
    output_fields(output)?
        .into_iter()
        .map(|field| output_write(name, &field, &field))
        .chain(std::iter::once(diagnostic_write(
            name,
            DELIVERY_FEEDBACK_FIELD,
        )))
        .collect()
}

fn delivery_signals(
    mode: DeliveryMode,
) -> Result<BTreeMap<FieldName, NonEmptyEnumSet>, BuiltinTemplateError> {
    Ok(BTreeMap::from([(
        field_name(DELIVERY_SIGNAL_FIELD)?,
        static_value(delivery_signal_labels(mode))?,
    )]))
}

fn delivery_success(name: &str, mode: DeliveryMode) -> Result<GraphNode, BuiltinTemplateError> {
    let output = static_value(delivery_result_schema(mode))?;
    let bindings = output_fields(&output)?
        .into_iter()
        .map(|field| state_input(&field, &field))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(GraphNode::Succeed(SucceedNode {
        artifacts: Default::default(),
        name: node_name(name)?,
        output,
        bindings,
    }))
}

fn any_truncated_reviews_guard() -> Result<Guard, BuiltinTemplateError> {
    Ok(Guard::Any {
        guards: non_empty(vec![
            truncated_signal_guard("acceptance")?,
            truncated_signal_guard("code")?,
        ])?,
    })
}

/// Any named unreadable outcome from one reviewer, whatever its reason.
fn truncated_signal_guard(node: &str) -> Result<Guard, BuiltinTemplateError> {
    signal_guard(node, TRUNCATED_FIELD, &TRUNCATED_LABELS)
}

/// A truncated review is fatal only when no other reviewer returned a complete rejection that
/// still needs repair. Push and pull-request delivery publish the reviewed head before this guard
/// settles the run; merge delivery fails under the same named reason without delivering, because a
/// truncated verdict can never authorize a merge. A complete review that already accepted the
/// change also stays fatal, so a partial acceptance cannot hide the truncation.
fn truncation_failure_guard() -> Result<Guard, BuiltinTemplateError> {
    Ok(Guard::All {
        guards: non_empty(vec![
            any_truncated_reviews_guard()?,
            Guard::Not {
                guard: Box::new(accepted_reviews_guard()?),
            },
        ])?,
    })
}

fn truncation_delivery_guard(_delivery: TemplateDelivery) -> Result<Guard, BuiltinTemplateError> {
    // A merge run with a truncated review reaches `finish_change`, whose truncation choice fails
    // under the reviewer's own reason before any merge delivery is dispatched. A peer's complete
    // rejection still repairs first. The stub-Pi `software-change --ship` rehearsal measured the
    // difference: run 01a246c8-1a77-7da1-9ac8-31b212d8f02d (before) ended
    // `change_attempts_exhausted`, while run 01a246c5-bd93-72b0-aec7-e5bb378bd1ac (after) ended
    // `review_output_empty` with no merge delivery.
    Ok(Guard::All {
        guards: non_empty(vec![
            any_truncated_reviews_guard()?,
            Guard::Not {
                guard: Box::new(nontruncated_rejection_guard()?),
            },
        ])?,
    })
}

/// A reviewer that returned a complete rejection still needs repair; publishing the head first
/// would hide that repair behind an unreadable verdict from its peer.
fn nontruncated_rejection_guard() -> Result<Guard, BuiltinTemplateError> {
    Ok(Guard::Any {
        guards: non_empty(vec![
            Guard::All {
                guards: non_empty(vec![
                    signal_guard("acceptance", VERDICT_FIELD, &[REJECTED_LABEL])?,
                    Guard::Not {
                        guard: Box::new(truncated_signal_guard("acceptance")?),
                    },
                ])?,
            },
            Guard::All {
                guards: non_empty(vec![
                    signal_guard("code", VERDICT_FIELD, &[REJECTED_LABEL])?,
                    Guard::Not {
                        guard: Box::new(truncated_signal_guard("code")?),
                    },
                ])?,
            },
        ])?,
    })
}

fn accepted_reviews_guard() -> Result<Guard, BuiltinTemplateError> {
    Ok(Guard::All {
        guards: non_empty(vec![
            untruncated_accepted_guard("acceptance")?,
            untruncated_accepted_guard("code")?,
        ])?,
    })
}

/// A truncated provider reply can still carry an `accepted` signal from a partial verdict; that
/// signal is not a decision and must never authorize delivery or merge.
fn untruncated_accepted_guard(node: &str) -> Result<Guard, BuiltinTemplateError> {
    Ok(Guard::All {
        guards: non_empty(vec![
            signal_guard(node, VERDICT_FIELD, &[ACCEPTED_LABEL])?,
            Guard::Not {
                guard: Box::new(truncated_signal_guard(node)?),
            },
        ])?,
    })
}

fn delivery_signal_guard(labels: &[&str]) -> Result<Guard, BuiltinTemplateError> {
    named_delivery_signal_guard(DELIVERY_NODE, labels)
}

fn named_delivery_signal_guard(node: &str, labels: &[&str]) -> Result<Guard, BuiltinTemplateError> {
    signal_guard(node, DELIVERY_SIGNAL_FIELD, labels)
}

fn signal_guard(node: &str, field: &str, labels: &[&str]) -> Result<Guard, BuiltinTemplateError> {
    control_guard(node, ControlSource::Signal, Some(field), labels)
}

fn control_guard(
    node: &str,
    source: ControlSource,
    field: Option<&str>,
    labels: &[&str],
) -> Result<Guard, BuiltinTemplateError> {
    Ok(Guard::In {
        value: ControlSelector {
            name: node_name(node)?,
            source,
            field: field.map(field_name).transpose()?,
        },
        labels: enum_labels(labels)?,
    })
}

fn executable_error_guard(node: &str) -> Result<Guard, BuiltinTemplateError> {
    Ok(Guard::In {
        value: error_selector(node)?,
        labels: worker_error_labels()?,
    })
}

fn error_selector(node: &str) -> Result<ControlSelector, BuiltinTemplateError> {
    Ok(ControlSelector {
        name: node_name(node)?,
        source: ControlSource::Error,
        field: None,
    })
}

fn worker_error_labels() -> Result<NonEmptyEnumSet, BuiltinTemplateError> {
    enum_labels(&[
        WorkerErrorCode::Timeout.as_str(),
        WorkerErrorCode::Crash.as_str(),
        WorkerErrorCode::Malformed.as_str(),
        WorkerErrorCode::Refusal.as_str(),
    ])
}

fn any_executable_error_guard(nodes: &[&str]) -> Result<Guard, BuiltinTemplateError> {
    let guards = nodes
        .iter()
        .map(|name| executable_error_guard(name))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Guard::Any {
        guards: non_empty(guards)?,
    })
}

fn feedback_paths() -> Result<Vec<FieldPath>, BuiltinTemplateError> {
    let mut paths = review_feedback_paths()?;
    paths.push(field_path(DELIVERY_FEEDBACK_FIELD)?);
    Ok(paths)
}

fn review_feedback_paths() -> Result<Vec<FieldPath>, BuiltinTemplateError> {
    Ok(vec![
        field_path(ACCEPTANCE_FEEDBACK_FIELD)?,
        field_path(CODE_FEEDBACK_FIELD)?,
        field_path(PHASE_FIELD)?,
    ])
}

fn review_promoted_paths(
    delivery: TemplateDelivery,
) -> Result<Vec<FieldPath>, BuiltinTemplateError> {
    let mut paths = review_feedback_paths()?;
    if delivery_mode(delivery).is_some() {
        paths.push(field_path(TITLE_FIELD)?);
        paths.push(field_path(DESCRIPTION_FIELD)?);
    }
    Ok(paths)
}

fn review_signals() -> Result<BTreeMap<FieldName, NonEmptyEnumSet>, BuiltinTemplateError> {
    let mut truncated = vec!["false"];
    truncated.extend(TRUNCATED_LABELS);
    Ok(BTreeMap::from([
        (field_name(VERDICT_FIELD)?, verdict_labels()?),
        (field_name(TRUNCATED_FIELD)?, enum_labels(&truncated)?),
    ]))
}

fn verdict_labels() -> Result<NonEmptyEnumSet, BuiltinTemplateError> {
    enum_labels(&[ACCEPTED_LABEL, REJECTED_LABEL])
}

fn delivery_mode(delivery: TemplateDelivery) -> Option<DeliveryMode> {
    match delivery {
        TemplateDelivery::None | TemplateDelivery::Comment => None,
        TemplateDelivery::Push => Some(DeliveryMode::Push),
        TemplateDelivery::PullRequest => Some(DeliveryMode::PullRequestV2),
        TemplateDelivery::Merge => Some(DeliveryMode::MergeV3),
    }
}

fn delivery_worker(mode: DeliveryMode) -> &'static str {
    match mode {
        DeliveryMode::Push => GIT_DELIVERY_PUSH_WORKER_REF,
        DeliveryMode::PullRequestV2 => GIT_DELIVERY_PR_V2_WORKER_REF,
        DeliveryMode::MergeV3 => GIT_DELIVERY_MERGE_V3_WORKER_REF,
        DeliveryMode::PullRequest | DeliveryMode::MergeV1 | DeliveryMode::Merge => {
            unreachable!("built-in templates author only current delivery workers")
        }
    }
}

fn node_name(value: &str) -> Result<NodeName, BuiltinTemplateError> {
    static_value(NodeName::new(value))
}

fn field_name(value: &str) -> Result<FieldName, BuiltinTemplateError> {
    static_value(FieldName::new(value))
}

fn enum_label(value: &str) -> Result<EnumLabel, BuiltinTemplateError> {
    static_value(EnumLabel::new(value))
}

fn field_path(value: &str) -> Result<FieldPath, BuiltinTemplateError> {
    static_value(FieldPath::new(vec![field_name(value)?]))
}

fn worker_ref(value: &str) -> Result<WorkerRef, BuiltinTemplateError> {
    static_value(WorkerRef::new(value))
}

fn instructions(value: &str) -> Result<NodeInstructions, BuiltinTemplateError> {
    static_value(NodeInstructions::new(value))
}

fn delivery_feedback_instructions(value: &str) -> Result<NodeInstructions, BuiltinTemplateError> {
    instructions(&format!(
        "{value} Delivery feedback's sourceRevision is immutable checkout provenance. \
         When reviewBaseRevision is provided, assess the change against that captured target \
         revision and preserve integrated upstream changes. Never restore original-source files \
         solely because they differ. If the review base is unavailable, do not infer that a \
         rollback is needed."
    ))
}

fn positive(value: u64) -> Result<PositiveInteger, BuiltinTemplateError> {
    static_value(PositiveInteger::new(value))
}

fn enum_labels(values: &[&str]) -> Result<NonEmptyEnumSet, BuiltinTemplateError> {
    let labels = values
        .iter()
        .map(|value| enum_label(value))
        .collect::<Result<Vec<_>, _>>()?;
    static_value(NonEmptyEnumSet::new(labels))
}

fn non_empty<T>(values: Vec<T>) -> Result<NonEmptyVec<T>, BuiltinTemplateError> {
    static_value(NonEmptyVec::new(values))
}

fn static_value<T, E>(value: Result<T, E>) -> Result<T, BuiltinTemplateError> {
    value.map_err(|_| BuiltinTemplateError::InvalidStaticContract)
}
