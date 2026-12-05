use std::collections::BTreeSet;

use openengine_cluster_protocol::{IdempotencyKey, RunSubmission, RunTitle, RuntimePlan, WorkerOutcome};
use openengine_cluster_server::admission::VerifiedGraph;
use openengine_cluster_testkit::assertions::{AssertError, AssertValue};
use serde_json::{Value, json};

use crate::native_v2_admission::{DeliveryPolicy, NativeV2Admission};
use crate::native_v2_contract::RunSubmissionIntent;
use crate::native_v2_delivery::{DELIVERY_MERGED_LABEL, DELIVERY_PUSHED_LABEL, DELIVERY_READY_LABEL};
use crate::full_v1_reducer::{
    Decision, DurableExecution, FullV1Reducer, Reduction, ReductionInput, TerminalProjection,
};

use super::*;

#[path = "tests/support.rs"]
mod support;
use support::*;

#[path = "tests/continuity.rs"]
mod continuity;

#[path = "tests/unhandled.rs"]
mod unhandled;

pub(super) fn with_host_size(mut runtime: RuntimePlan) -> RuntimePlan {
    crate::native_v2_admission::resolve_runtime_size(
        &mut runtime,
        &crate::native_v2_hosting::host_run_sizes(),
    )
    .assert_value();
    runtime
}

#[test]
fn built_in_templates_have_no_terminals_inside_parallel_branches() {
    for template in BuiltinGraphTemplate::all() {
        for delivery in [
            TemplateDelivery::None,
            TemplateDelivery::Push,
            TemplateDelivery::PullRequest,
            TemplateDelivery::Merge,
            TemplateDelivery::Comment,
        ] {
            let graph = match template.materialize(delivery) {
                Ok(graph) => graph,
                Err(BuiltinTemplateError::UnsupportedDelivery { .. }) => continue,
                Err(error) => panic!("invalid built-in template: {error}"),
            };
            for node in all_nodes(&graph.root) {
                if let GraphNode::Par(group) = node {
                    for branch in group.branches.as_slice() {
                        assert!(
                            all_nodes(branch).iter().all(|node| !matches!(
                                node,
                                GraphNode::Succeed(_) | GraphNode::Fail(_)
                            )),
                            "{} ({delivery}) has a terminal in {}",
                            template.name(),
                            group.name
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn catalog_and_template_inputs_are_closed() {
    assert_eq!(
        BuiltinGraphTemplate::all(),
        &[
            BuiltinGraphTemplate::SingleWorker,
            BuiltinGraphTemplate::SoftwareChange,
            BuiltinGraphTemplate::AutoResearch,
            BuiltinGraphTemplate::IssueReview,
            BuiltinGraphTemplate::PrReview,
            BuiltinGraphTemplate::CodeReview,
        ]
    );
    assert_eq!(
        BuiltinGraphTemplate::parse("code-review"),
        Some(BuiltinGraphTemplate::CodeReview)
    );
    assert_eq!(
        BuiltinGraphTemplate::parse("software-change"),
        Some(BuiltinGraphTemplate::SoftwareChange)
    );
    assert_eq!(
        BuiltinGraphTemplate::parse("auto-research"),
        Some(BuiltinGraphTemplate::AutoResearch)
    );
    assert_eq!(BuiltinGraphTemplate::parse("unknown"), None);
    assert!(matches!(
        BuiltinGraphTemplate::SingleWorker.materialize(TemplateDelivery::Merge),
        Err(BuiltinTemplateError::UnsupportedDelivery { .. })
    ));

    let authored = json!({"task":"repair checkout"});
    let single = BuiltinGraphTemplate::SingleWorker
        .materialize(TemplateDelivery::None)
        .assert_value();
    single
        .initial_input
        .validate_value(&authored)
        .assert_value();
    let research = BuiltinGraphTemplate::AutoResearch
        .materialize(TemplateDelivery::None)
        .assert_value();
    research
        .initial_input
        .validate_value(&authored)
        .assert_value();
    research
        .initial_input
        .validate_value(&json!({"task":"repair checkout","options":{"iterations":200}}))
        .assert_value();
    assert!(
        research
            .initial_input
            .validate_value(&json!({"task":"repair checkout","options":{"iterations":"200"}}))
            .is_err()
    );
    assert!(
        research
            .initial_input
            .validate_value(&json!({"task":"repair checkout","iterations":10}))
            .is_err()
    );
    let software = BuiltinGraphTemplate::SoftwareChange
        .materialize(TemplateDelivery::None)
        .assert_value();
    software
        .initial_input
        .validate_value(&authored)
        .assert_value();
    assert!(
        software
            .initial_input
            .validate_value(&json!({"task":"repair checkout","acceptanceFeedback":""}))
            .is_err()
    );
    assert!(
        software
            .initial_input
            .validate_value(&json!({"task":"repair checkout","issueNumber":"208"}))
            .is_err()
    );
    let delivered = BuiltinGraphTemplate::SoftwareChange
        .materialize(TemplateDelivery::PullRequest)
        .assert_value();
    delivered
        .initial_input
        .validate_value(&authored)
        .assert_value();
    delivered
        .initial_input
        .validate_value(&json!({"task":"repair checkout","issueNumber":"208"}))
        .assert_value();
}

#[tokio::test]
async fn every_supported_materialization_is_admissible() {
    let cases = vec![
        (
            BuiltinGraphTemplate::SingleWorker,
            TemplateDelivery::None,
            vec!["worker"],
        ),
        (
            BuiltinGraphTemplate::SoftwareChange,
            TemplateDelivery::None,
            vec!["acceptance", "code", "worker"],
        ),
        (
            BuiltinGraphTemplate::SoftwareChange,
            TemplateDelivery::Push,
            vec!["acceptance", "code", "deliver", "worker"],
        ),
        (
            BuiltinGraphTemplate::SoftwareChange,
            TemplateDelivery::PullRequest,
            vec!["acceptance", "code", "deliver", "worker"],
        ),
        (
            BuiltinGraphTemplate::SoftwareChange,
            TemplateDelivery::Merge,
            vec!["acceptance", "code", "deliver", "worker"],
        ),
        (
            BuiltinGraphTemplate::AutoResearch,
            TemplateDelivery::None,
            auto_research_leaves(TemplateDelivery::None),
        ),
        (
            BuiltinGraphTemplate::AutoResearch,
            TemplateDelivery::Push,
            auto_research_leaves(TemplateDelivery::Push),
        ),
    ];

    for (template, delivery, expected) in cases {
        assert_admissible(template, delivery, &expected).await;
        let graph = template.materialize(delivery).assert_value();
        for node in all_nodes(&graph.root) {
            match node {
                GraphNode::Step(node) => assert!(node.timeout_ms.is_none()),
                GraphNode::Verifier(node) => assert!(node.timeout_ms.is_none()),
                _ => {}
            }
        }
    }
}

fn auto_research_leaves(delivery: TemplateDelivery) -> Vec<&'static str> {
    let mut leaves = vec![
        "explorer",
        "synthesizer",
        "challenger",
        "researcher",
        "reviewer",
    ];
    if delivery == TemplateDelivery::Push {
        leaves.push("checkpoint_delivery");
    }
    leaves
}

#[path = "auto_research_tests.rs"]
mod research_tests;

#[test]
fn software_change_has_one_global_ten_cycle_budget() {
    for delivery in [
        TemplateDelivery::None,
        TemplateDelivery::Push,
        TemplateDelivery::PullRequest,
        TemplateDelivery::Merge,
    ] {
        let graph = BuiltinGraphTemplate::SoftwareChange
            .materialize(delivery)
            .assert_value();
        let loops = all_nodes(&graph.root)
            .into_iter()
            .filter_map(|node| match node {
                GraphNode::Loop(loop_node) => Some(loop_node),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(loops.len(), 1, "software-change must contain one loop");
        let change_loop = loops.first().assert_value_with("software-change loop");
        assert_eq!(change_loop.name.as_str(), "change_loop");
        assert_eq!(change_loop.max_iterations.get(), 10);
        assert!(change_loop.until.is_none());
    }
}

#[tokio::test]
async fn rejected_parallel_reviews_dispatch_repair_with_both_diagnostics() {
    let (verified, initial_input) = verified_software_template(TemplateDelivery::None).await;
    let history = [
        settled_worker(),
        settled_review(
            2,
            "acceptance",
            REJECTED_LABEL,
            "missing requested behavior",
        ),
        settled_review(3, "code", REJECTED_LABEL, "unsafe error handling"),
    ];
    let reduction = reduce(&verified, &initial_input, &history);

    assert!(reduction.decisions.iter().any(|decision| matches!(
        decision,
        Decision::Dispatch { occurrence, input, .. }
            if occurrence.node.as_str() == "worker"
                && input == &json!({
                    "task":"repair checkout",
                    "phase":{"after":"rejected"},
                    "acceptanceFeedback":"missing requested behavior",
                    "codeFeedback":"unsafe error handling",
                    "deliveryFeedback":""
                })
    )));
}

fn crashed_parallel_review_history() -> Vec<DurableExecution> {
    let review_input = default_review_input();
    vec![
        settled_worker(),
        settled_review(
            2,
            "acceptance",
            REJECTED_LABEL,
            "missing requested behavior",
        ),
        settled_failure(
            SettledExecutionSpec {
                execution: 3,
                node_instance: 3,
                node: "code",
                settled_at: 3,
                input: review_input,
            },
            WorkerErrorCode::Crash,
        ),
    ]
}

#[tokio::test]
async fn crashed_parallel_review_retries_only_the_failed_verifier() {
    let (verified, initial_input) = verified_software_template(TemplateDelivery::None).await;
    let mut history = crashed_parallel_review_history();
    let reduction = reduce(&verified, &initial_input, &history);

    assert_eq!(
        reduction
            .decisions
            .iter()
            .filter(|decision| matches!(decision, Decision::Dispatch { .. }))
            .count(),
        1
    );
    assert!(reduction.decisions.iter().any(|decision| matches!(
        decision,
        Decision::Dispatch { occurrence, attempt, input, .. }
            if occurrence.node.as_str() == "code"
                && attempt.get() == MAX_AGENT_VERIFIER_ATTEMPTS
                && input == &default_review_input()
    )));
    assert!(reduction.terminal.is_none());

    let mut recovered = settled_review_execution(
        SettledExecutionSpec {
            execution: 4,
            node_instance: 3,
            node: "code",
            settled_at: 5,
            input: default_review_input(),
        },
        ACCEPTED_LABEL,
        "implementation sound",
    );
    recovered.attempt = PositiveInteger::new(MAX_AGENT_VERIFIER_ATTEMPTS).assert_value();
    history.push(recovered);
    let reviewed = reduce(&verified, &initial_input, &history);
    assert_dispatched_together(&reviewed, &["worker"]);
    let repair_input = json!({
        "task":"repair checkout",
        "phase":{"after":"rejected"},
        "acceptanceFeedback":"missing requested behavior",
        "codeFeedback":"implementation sound",
        "deliveryFeedback":""
    });
    assert!(reviewed.decisions.iter().any(|decision| matches!(
        decision, Decision::Dispatch { input, .. } if input == &repair_input
    )));
    history.push(settled_agent(SettledExecutionSpec {
        execution: 5,
        node_instance: 1,
        node: "worker",
        settled_at: 6,
        input: repair_input,
    }));
    let next_round = reduce(&verified, &initial_input, &history);
    assert_dispatched_together(&next_round, &["acceptance", "code"]);
    assert!(next_round.decisions.iter().all(|decision| match decision {
        Decision::Dispatch { attempt, .. } => attempt.get() == 1,
        _ => true,
    }));
}

#[tokio::test]
async fn repeatedly_crashed_parallel_review_fails_after_the_retry_limit() {
    let (verified, initial_input) = verified_software_template(TemplateDelivery::None).await;
    let review_input = default_review_input();
    let mut history = crashed_parallel_review_history();
    history.push(settled_failure_attempt(
        SettledExecutionSpec {
            execution: 4,
            node_instance: 3,
            node: "code",
            settled_at: 5,
            input: review_input,
        },
        WorkerErrorCode::Crash,
        MAX_AGENT_VERIFIER_ATTEMPTS,
    ));

    assert_eq!(
        reduce(&verified, &initial_input, &history).terminal,
        Some(TerminalProjection::Failed {
            context: None,
            reason: "review_failed".parse().assert_value()
        })
    );
}

#[tokio::test]
async fn accepted_second_review_round_ignores_stale_sibling_verdicts() {
    let (verified, initial_input) = verified_software_template(TemplateDelivery::None).await;
    let review_input = default_review_input();
    let mut history = vec![
        settled_worker(),
        settled_review(2, "acceptance", ACCEPTED_LABEL, "requirements met"),
        settled_review(3, "code", REJECTED_LABEL, "unsafe error handling"),
        settled_agent(SettledExecutionSpec {
            execution: 4,
            node_instance: 1,
            node: "worker",
            settled_at: 4,
            input: json!({
                "task":"repair checkout",
                "phase":{"after":"accepted"},
                "acceptanceFeedback":"requirements met",
                "codeFeedback":"unsafe error handling",
                "deliveryFeedback":""
            }),
        }),
    ];
    assert_dispatched_together(
        &reduce(&verified, &initial_input, &history),
        &["acceptance", "code"],
    );

    history.extend([
        settled_review_execution(
            SettledExecutionSpec {
                execution: 5,
                node_instance: 2,
                node: "acceptance",
                settled_at: 6,
                input: review_input.clone(),
            },
            ACCEPTED_LABEL,
            "repaired change meets requirements",
        ),
        settled_review_execution(
            SettledExecutionSpec {
                execution: 6,
                node_instance: 3,
                node: "code",
                settled_at: 5,
                input: review_input,
            },
            ACCEPTED_LABEL,
            "repaired implementation is sound",
        ),
    ]);

    assert_eq!(
        reduce(&verified, &initial_input, &history).terminal,
        Some(TerminalProjection::Succeeded {
            output: serde_json::Value::Null,
        })
    );
}

#[tokio::test]
async fn accepted_reviews_complete_or_dispatch_pull_request_delivery() {
    for delivery in [
        TemplateDelivery::None,
        TemplateDelivery::Push,
        TemplateDelivery::PullRequest,
    ] {
        let (verified, initial_input) = verified_software_template(delivery).await;
        let reviews = accepted_review_history(delivery);
        let worker_history = [settled_worker()];
        let after_worker = reduce(&verified, &initial_input, &worker_history);
        assert_dispatched_together(&after_worker, &["acceptance", "code"]);
        let reviewed = reduce(&verified, &initial_input, &reviews);

        if delivery == TemplateDelivery::None {
            assert_eq!(
                reviewed.terminal,
                Some(TerminalProjection::Succeeded {
                    output: serde_json::Value::Null,
                })
            );
            continue;
        }
        assert_dispatched_together(&reviewed, &[DELIVERY_NODE]);
        let (mode, outcome) = match delivery {
            TemplateDelivery::Push => (DeliveryMode::Push, DELIVERY_PUSHED_LABEL),
            TemplateDelivery::PullRequest => (DeliveryMode::PullRequestV2, DELIVERY_READY_LABEL),
            _ => unreachable!(),
        };
        let receipt = delivery_receipt(mode, outcome);
        let mut delivered = reviews;
        delivered.push(settled_delivery(
            SettledExecutionSpec {
                execution: 4,
                node_instance: 4,
                node: DELIVERY_NODE,
                settled_at: 4,
                input: delivery_input(),
            },
            mode,
            outcome,
        ));
        assert_eq!(
            reduce(&verified, &initial_input, &delivered).terminal,
            Some(TerminalProjection::Succeeded { output: receipt })
        );
    }
}

#[tokio::test]
async fn merge_delivery_repairs_recoverable_outcomes_then_returns_the_receipt() {
    for recoverable in [
        DELIVERY_CI_FAILED_LABEL,
        DELIVERY_CONFLICT_LABEL,
        DELIVERY_REPAIR_REQUIRED_LABEL,
    ] {
        assert_recoverable_delivery(recoverable).await;
    }
}

#[tokio::test]
async fn delivery_infrastructure_failure_never_dispatches_code_repair() {
    for code in [WorkerErrorCode::Crash, WorkerErrorCode::Refusal] {
        let (verified, initial_input) = verified_software_template(TemplateDelivery::Merge).await;
        let mut history = accepted_review_history(TemplateDelivery::Merge);
        history.push(settled_failure(
            SettledExecutionSpec {
                execution: 4,
                node_instance: 4,
                node: DELIVERY_NODE,
                settled_at: 4,
                input: delivery_input(),
            },
            code,
        ));

        let reduction = reduce(&verified, &initial_input, &history);
        assert_eq!(
            reduction.terminal,
            Some(TerminalProjection::Failed {
                context: None,
                reason: "delivery_failed".parse().assert_value()
            })
        );
        assert!(reduction.decisions.iter().all(|decision| !matches!(
            decision,
            Decision::Dispatch { occurrence, .. }
                if occurrence.node.as_str() == "worker"
        )));
    }
}

async fn assert_recoverable_delivery(recoverable: &str) {
    let delivery_feedback = format!(
        "sourceRevision: {}\nreviewBaseRevision: {}\ntrusted delivery reported {recoverable}",
        "a".repeat(40),
        "b".repeat(40),
    );
    let (verified, initial_input) = verified_software_template(TemplateDelivery::Merge).await;
    let mut history = accepted_review_history(TemplateDelivery::Merge);
    let repair_input = json!({
        "task":"repair checkout",
        "phase":{"after":recoverable},
        "acceptanceFeedback":"requirements met",
        "codeFeedback":"implementation sound",
        "deliveryFeedback":delivery_feedback
    });
    history.push(settled_delivery_with_diagnostic(
        SettledExecutionSpec {
            execution: 4,
            node_instance: 4,
            node: DELIVERY_NODE,
            settled_at: 4,
            input: delivery_input(),
        },
        DeliveryMode::MergeV3,
        recoverable,
        &delivery_feedback,
    ));
    assert_dispatch(
        &reduce(&verified, &initial_input, &history),
        "worker",
        &repair_input,
    );
    history.push(settled_agent(SettledExecutionSpec {
        execution: 5,
        node_instance: 1,
        node: "worker",
        settled_at: 5,
        input: repair_input,
    }));
    assert_review_repair_preserves_delivery_feedback(
        &verified,
        &initial_input,
        &mut history,
        &delivery_feedback,
    );
    assert_repaired_reviews_then_merge(&verified, &initial_input, &mut history, &delivery_feedback);
}

fn assert_review_repair_preserves_delivery_feedback(
    verified: &VerifiedGraph,
    initial_input: &Value,
    history: &mut Vec<DurableExecution>,
    delivery_feedback: &str,
) {
    let review_input = json!({"task":"repair checkout","deliveryFeedback":delivery_feedback,"reviewResponses":[],"reviewContext":REVIEW_CONTEXT,"reviewScope":review_scope()});
    let reviews = reduce(verified, initial_input, history);
    assert_dispatch(&reviews, "acceptance", &review_input);
    assert_dispatch(&reviews, "code", &review_input);
    history.extend([
        settled_review_execution_with_output(
            SettledExecutionSpec {
                execution: 6,
                node_instance: 2,
                node: "acceptance",
                settled_at: 6,
                input: review_input.clone(),
            },
            ACCEPTED_LABEL,
            "requirements met after integration",
            repaired_change_manifest(),
        ),
        settled_review_execution(
            SettledExecutionSpec {
                execution: 7,
                node_instance: 3,
                node: "code",
                settled_at: 7,
                input: review_input,
            },
            REJECTED_LABEL,
            "repair an integration defect",
        ),
    ]);
    let repair_input = json!({
        "task":"repair checkout",
        "phase":{"after":"accepted"},
        "acceptanceFeedback":"requirements met after integration",
        "codeFeedback":"repair an integration defect",
        "deliveryFeedback":delivery_feedback,
    });
    assert_dispatch(
        &reduce(verified, initial_input, history),
        "worker",
        &repair_input,
    );
    history.push(settled_agent(SettledExecutionSpec {
        execution: 8,
        node_instance: 1,
        node: "worker",
        settled_at: 8,
        input: repair_input,
    }));
}

fn assert_repaired_reviews_then_merge(
    verified: &VerifiedGraph,
    initial_input: &Value,
    history: &mut Vec<DurableExecution>,
    delivery_feedback: &str,
) {
    let repaired = reduce(verified, initial_input, history);
    assert_dispatched_together(&repaired, &["acceptance", "code"]);
    let review_input = json!({
        "task":"repair checkout",
        "deliveryFeedback":delivery_feedback,"reviewResponses":[],"reviewContext":REVIEW_CONTEXT,
        "reviewScope":review_scope()
    });
    assert_dispatch(&repaired, "acceptance", &review_input);
    assert_dispatch(&repaired, "code", &review_input);
    history.push(settled_review_execution_with_output(
        SettledExecutionSpec {
            execution: 9,
            node_instance: 2,
            node: "acceptance",
            settled_at: 9,
            input: review_input.clone(),
        },
        ACCEPTED_LABEL,
        "CI repair meets the request",
        repaired_change_manifest(),
    ));
    history.push(settled_review_execution(
        SettledExecutionSpec {
            execution: 10,
            node_instance: 3,
            node: "code",
            settled_at: 10,
            input: review_input,
        },
        ACCEPTED_LABEL,
        "CI repair is sound",
    ));
    assert_dispatch(
        &reduce(verified, initial_input, history),
        DELIVERY_NODE,
        &repaired_delivery_input(),
    );
    history.push(settled_delivery(
        SettledExecutionSpec {
            execution: 11,
            node_instance: 4,
            node: DELIVERY_NODE,
            settled_at: 11,
            input: repaired_delivery_input(),
        },
        DeliveryMode::MergeV3,
        DELIVERY_MERGED_LABEL,
    ));
    let receipt = delivery_receipt(DeliveryMode::MergeV3, DELIVERY_MERGED_LABEL);
    assert_eq!(
        reduce(verified, initial_input, history).terminal,
        Some(TerminalProjection::Succeeded { output: receipt })
    );
}

async fn assert_admissible(
    template: BuiltinGraphTemplate,
    delivery: TemplateDelivery,
    expected: &[&str],
) {
    let graph = template.materialize(delivery).assert_value();
    let leaves = executable_leaves(&graph.root);
    let names = leaves
        .iter()
        .map(|node| node.name().as_str())
        .collect::<BTreeSet<_>>();
    assert_eq!(names, expected.iter().copied().collect());
    assert_instruction_ownership(&leaves);

    let runtime = runtime_for(template, delivery, &leaves);
    let initial_input = json!({"task":"implement the requested change"});
    let policy = if delivery == TemplateDelivery::None {
        DeliveryPolicy::Optional
    } else {
        DeliveryPolicy::Required
    };
    let admitted = NativeV2Admission
        .validate_intent(
            &RunSubmissionIntent {
                profile_name: None,
                environment_name: None,
                workspace: None,
                environment: None,
                title: RunTitle::new("Built-in template admission").assert_value(),
                graph,
                initial_input,
                runtime,
                branch: None,
                submission_key: IdempotencyKey::new(format!(
                    "template-{}-{}",
                    template.name(),
                    delivery.name()
                ))
                .assert_value(),
            },
            policy,
        )
        .await;
    admitted.unwrap_or_else(|error| {
        panic!(
            "{} with {} delivery was not admissible: {error:?}",
            template.name(),
            delivery.name()
        )
    });
}

async fn verified_software_template(
    delivery: TemplateDelivery,
) -> (
    openengine_cluster_server::admission::VerifiedGraph,
    serde_json::Value,
) {
    let template = BuiltinGraphTemplate::SoftwareChange;
    let graph = template.materialize(delivery).assert_value();
    let runtime = runtime_for(template, delivery, &executable_leaves(&graph.root));
    let initial_input = if delivery == TemplateDelivery::None {
        json!({"task":"repair checkout","reviewScope":review_scope()})
    } else {
        json!({"task":"repair checkout","issueNumber":"208","reviewScope":review_scope()})
    };
    let admitted = NativeV2Admission
        .admit(RunSubmission {
            profile_name: None,
            environment_name: None,
            workspace: None,
            context_sources: Vec::new(),
            environment: None,
            title: RunTitle::new("Template behavior").assert_value(),
            graph,
            initial_input: initial_input.clone(),
            runtime,
            source: Some(resolved_source()),
            submission_key: IdempotencyKey::new(format!("template-behavior-{}", delivery.name()))
                .assert_value(),
        })
        .await
        .assert_value();
    (
        openengine_cluster_server::admission::VerifiedGraph {
            compiled_ir: admitted.graph,
            diagnostics: Vec::new(),
        },
        initial_input,
    )
}

fn reduce(
    verified: &openengine_cluster_server::admission::VerifiedGraph,
    initial_input: &serde_json::Value,
    history: &[DurableExecution],
) -> Reduction {
    let next_node_instance = history
        .iter()
        .map(|execution| execution.node_instance.get())
        .max()
        .unwrap_or(0)
        + 1;
    let next_execution = history
        .iter()
        .map(|execution| execution.execution.get())
        .max()
        .unwrap_or(0)
        + 1;
    FullV1Reducer::native_v2(verified)
        .reduce(ReductionInput {
            initial_input,
            executions: history,
            next_node_instance,
            next_execution,
        })
        .assert_value()
}

fn assert_dispatched_together(reduction: &Reduction, expected: &[&str]) {
    let dispatched = reduction
        .decisions
        .iter()
        .filter_map(|decision| match decision {
            Decision::Dispatch { occurrence, .. } => Some(occurrence.node.as_str()),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(dispatched, expected.iter().copied().collect());
}

fn assert_dispatch(reduction: &Reduction, node: &str, expected_input: &serde_json::Value) {
    assert!(
        reduction.decisions.iter().any(|decision| matches!(
            decision,
            Decision::Dispatch { occurrence, input, .. }
                if occurrence.node.as_str() == node && input == expected_input
        )),
        "expected {node} input {expected_input}; decisions: {:?}",
        reduction.decisions
    );
}

fn all_nodes(root: &GraphNode) -> Vec<&GraphNode> {
    let mut nodes = Vec::new();
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        nodes.push(node);
        pending.extend(openengine_cluster_server::graph_verifier::graph_node_children(node));
    }
    nodes
}

#[tokio::test]
async fn pull_request_delivery_routes_a_pre_review_git_failure_to_repair() {
    let (verified, initial_input) = verified_software_template(TemplateDelivery::PullRequest).await;
    let mut history = accepted_review_history(TemplateDelivery::PullRequest);
    history.push(settled_delivery_with_diagnostic(
        SettledExecutionSpec {
            execution: 4,
            node_instance: 4,
            node: DELIVERY_NODE,
            settled_at: 4,
            input: delivery_input(),
        },
        DeliveryMode::PullRequestV2,
        DELIVERY_REPAIR_REQUIRED_LABEL,
        "git push: unfamiliar failure",
    ));
    assert_dispatch(
        &reduce(&verified, &initial_input, &history),
        "worker",
        &json!({
            "task":"repair checkout", "phase":{"after":"repair_required"},
            "acceptanceFeedback":"requirements met",
            "codeFeedback":"implementation sound",
            "deliveryFeedback":"git push: unfamiliar failure"
        }),
    );
}

#[tokio::test]
async fn a_truncated_review_never_hides_a_complete_rejection() {
    let (verified, initial_input) = verified_software_template(TemplateDelivery::Push).await;
    let history = vec![
        settled_worker(),
        settled_truncated_review(
            SettledExecutionSpec {
                execution: 2,
                node_instance: 2,
                node: "acceptance",
                settled_at: 2,
                input: default_review_input(),
            },
            TRUNCATED_REVIEW_REASONS[0],
            "review_output_truncated",
            change_manifest(),
        ),
        settled_review(3, "code", REJECTED_LABEL, "unsafe error handling"),
    ];

    let reduction = reduce(&verified, &initial_input, &history);
    assert!(
        !reduction.decisions.iter().any(|decision| matches!(
            decision,
            Decision::Dispatch { occurrence, .. } if occurrence.node.as_str() == DELIVERY_NODE
        )),
        "a complete rejection must repair before any delivery: {:?}",
        reduction.decisions
    );
    assert!(reduction.decisions.iter().any(|decision| matches!(
        decision,
        Decision::Dispatch { occurrence, .. } if occurrence.node.as_str() == "worker"
    )));
}

#[tokio::test]
async fn merge_delivery_never_runs_for_an_unreadable_verdict() {
    let (verified, initial_input) = verified_software_template(TemplateDelivery::Merge).await;
    let history = vec![
        settled_worker(),
        settled_truncated_review(
            SettledExecutionSpec {
                execution: 2,
                node_instance: 2,
                node: "acceptance",
                settled_at: 2,
                input: default_review_input(),
            },
            TRUNCATED_REVIEW_REASONS[0],
            "review_output_truncated",
            change_manifest(),
        ),
        settled_review(3, "code", ACCEPTED_LABEL, "implementation sound"),
    ];

    let reduction = reduce(&verified, &initial_input, &history);
    assert!(
        !reduction.decisions.iter().any(|decision| matches!(
            decision,
            Decision::Dispatch { occurrence, .. } if occurrence.node.as_str() == DELIVERY_NODE
        )),
        "merge delivery must never publish an unreadable verdict: {:?}",
        reduction.decisions
    );
    assert_eq!(
        reduction.terminal,
        Some(TerminalProjection::Failed {
            context: None,
            reason: TRUNCATED_REVIEW_REASONS[0].parse().assert_value()
        }),
        "the merge run fails under the reviewer's own reason, not an exhausted retry"
    );
}

#[tokio::test]
async fn a_truncated_acceptance_never_authorizes_merge_delivery() {
    let (verified, initial_input) = verified_software_template(TemplateDelivery::Merge).await;
    let history = vec![
        settled_worker(),
        settled_truncated_accepted_review(
            SettledExecutionSpec {
                execution: 2,
                node_instance: 2,
                node: "acceptance",
                settled_at: 2,
                input: default_review_input(),
            },
            TRUNCATED_REVIEW_REASONS[0],
            "review_output_truncated",
            change_manifest(),
        ),
        settled_review(3, "code", ACCEPTED_LABEL, "implementation sound"),
    ];

    let reduction = reduce(&verified, &initial_input, &history);
    assert!(
        !reduction.decisions.iter().any(|decision| matches!(
            decision,
            Decision::Dispatch { occurrence, .. } if occurrence.node.as_str() == DELIVERY_NODE
        )),
        "a partial accepted signal must not authorize merge: {:?}",
        reduction.decisions
    );
    assert_eq!(
        reduction.terminal,
        Some(TerminalProjection::Failed {
            context: None,
            reason: TRUNCATED_REVIEW_REASONS[0].parse().assert_value()
        }),
        "a partial acceptance is a truncated verdict, not a repair request"
    );
    assert!(
        !reduction.decisions.iter().any(|decision| matches!(
            decision,
            Decision::Dispatch { occurrence, .. } if occurrence.node.as_str() == "worker"
        )),
        "a truncated verdict must fail at once instead of exhausting the repair loop"
    );
}

/// A merge run still repairs a peer's complete rejection before any terminal failure, even when the
/// other reviewer's verdict was truncated.
#[tokio::test]
async fn a_truncated_merge_review_never_hides_a_complete_rejection() {
    let (verified, initial_input) = verified_software_template(TemplateDelivery::Merge).await;
    let history = vec![
        settled_worker(),
        settled_truncated_review(
            SettledExecutionSpec {
                execution: 2,
                node_instance: 2,
                node: "acceptance",
                settled_at: 2,
                input: default_review_input(),
            },
            TRUNCATED_REVIEW_REASONS[0],
            "review_output_truncated",
            change_manifest(),
        ),
        settled_review(3, "code", REJECTED_LABEL, "unsafe error handling"),
    ];

    let reduction = reduce(&verified, &initial_input, &history);
    assert!(
        !reduction.decisions.iter().any(|decision| matches!(
            decision,
            Decision::Dispatch { occurrence, .. } if occurrence.node.as_str() == DELIVERY_NODE
        )),
        "a complete rejection must repair before any merge delivery: {:?}",
        reduction.decisions
    );
    assert!(reduction.decisions.iter().any(|decision| matches!(
        decision,
        Decision::Dispatch { occurrence, .. } if occurrence.node.as_str() == "worker"
    )));
    assert_ne!(
        reduction
            .terminal
            .as_ref()
            .map(|terminal| matches!(terminal, TerminalProjection::Failed { .. })),
        Some(true),
        "the repair round has not finished yet"
    );
}

/// Every named unreadable review outcome keeps the reviewed head, delivers it, and then fails under
/// its own name, so an operator reads the same reason in the run result as in the review receipt.
#[tokio::test]
async fn truncated_reviews_publish_the_reviewed_head_then_fail_with_its_receipt() {
    let (verified, initial_input) = verified_software_template(TemplateDelivery::Push).await;
    for reason in TRUNCATED_REVIEW_REASONS {
        let mut history = vec![
            settled_worker(),
            settled_truncated_review(
                SettledExecutionSpec {
                    execution: 2,
                    node_instance: 2,
                    node: "acceptance",
                    settled_at: 2,
                    input: default_review_input(),
                },
                reason,
                "review_output",
                change_manifest(),
            ),
            settled_truncated_review(
                SettledExecutionSpec {
                    execution: 3,
                    node_instance: 3,
                    node: "code",
                    settled_at: 3,
                    input: default_review_input(),
                },
                reason,
                "review_output",
                json!({}),
            ),
        ];

        let delivered = reduce(&verified, &initial_input, &history);
        assert_dispatch(&delivered, DELIVERY_NODE, &delivery_input());
        let receipt = delivery_receipt(DeliveryMode::Push, DELIVERY_PUSHED_LABEL);
        assert_eq!(
            receipt["headRevision"].as_str().map(str::len),
            Some(40),
            "{reason}"
        );
        history.push(settled_delivery(
            SettledExecutionSpec {
                execution: 4,
                node_instance: 4,
                node: DELIVERY_NODE,
                settled_at: 4,
                input: delivery_input(),
            },
            DeliveryMode::Push,
            DELIVERY_PUSHED_LABEL,
        ));
        assert_eq!(
            reduce(&verified, &initial_input, &history).terminal,
            Some(TerminalProjection::Failed {
                context: None,
                reason: reason.parse().assert_value()
            }),
            "{reason}"
        );
    }
}

#[tokio::test]
async fn delivery_links_survive_state_promotion_and_terminal_projection() {
    for (delivery, mode, label) in [
        (
            TemplateDelivery::PullRequest,
            DeliveryMode::PullRequestV2,
            DELIVERY_READY_LABEL,
        ),
        (
            TemplateDelivery::Merge,
            DeliveryMode::MergeV3,
            DELIVERY_MERGED_LABEL,
        ),
    ] {
        let (verified, initial_input) = verified_software_template(delivery).await;
        let mut history = accepted_review_history(delivery);
        let mut settled = settled_delivery(
            SettledExecutionSpec {
                execution: 4,
                node_instance: 4,
                node: DELIVERY_NODE,
                settled_at: 4,
                input: delivery_input(),
            },
            mode,
            label,
        );
        let crate::full_v1_reducer::DurableExecutionState::Settled {
            outcome: WorkerOutcome::Verifier { output, .. },
            ..
        } = &mut settled.state
        else {
            panic!("expected delivery receipt");
        };
        output["links"] = json!({
            "url":"https://github.enterprise.example/acme/project/pull/17",
            "commitUrl":format!("https://github.enterprise.example/acme/project/commit/{}", "b".repeat(40)),
        });
        let expected = output.clone();
        history.push(settled);
        assert_eq!(
            reduce(&verified, &initial_input, &history).terminal,
            Some(TerminalProjection::Succeeded { output: expected }),
            "nested optional receipt links must survive the complete {mode:?} template",
        );
    }
}
