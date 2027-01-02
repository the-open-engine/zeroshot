use super::*;
use crate::full_v1_reducer::{DurableExecutionState, HistoryPosition, StructuralOccurrence};
use crate::native_v2_contract::{ExecutionId, ExecutionRef, NodeCompletion, NodeInstanceId};
use crate::native_v2_request::RequestOutcome;
use crate::v2_run_ledger::{MAX_EVENT_BYTES, RunEvent, RunLedgerError};
use openengine_cluster_protocol::{
    MAX_SAFE_GENERATION, RunResumeFrom, RunSuspension, RunVector, UnixTimestampMillis, VectorId,
};
use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::json;

fn reference(node: NodeName) -> ExecutionRef {
    ExecutionRef {
        origin_run_id: None,
        public_run_id: None,
        run_id: RunId::new("r".repeat(64)),
        node,
        node_instance: NodeInstanceId::new(u64::MAX).assert_value(),
        execution: ExecutionId::new(u64::MAX).assert_value(),
    }
}

fn events(suspension: &RunSuspension, answer: &RunResumeFrom) -> [RunEvent; 2] {
    let RunSuspension::Request { node, request, .. } = suspension else {
        panic!("request fixture required");
    };
    let resolution = crate::native_v2_request::resolve(
        suspension,
        Some(answer),
        UnixTimestampMillis::new(1999).assert_value(),
    )
    .assert_value();
    let reference = reference(node.clone());
    [
        RunEvent::NodeCompleted {
            completion: NodeCompletion {
                reference: reference.clone(),
                outcome: resolution.outcome(),
            },
        },
        RunEvent::Vector {
            vector: RunVector {
                id: VectorId::new("v".repeat(64)).assert_value(),
                run_id: reference.run_id,
                created_at: UnixTimestampMillis::new(MAX_SAFE_GENERATION).assert_value(),
                content: crate::native_v2_request::resolution_vector(request, &resolution),
            },
        },
    ]
}

fn sized_answer(event: usize, extra: usize) -> (RunSuspension, RunResumeFrom) {
    let suspension: RunSuspension = serde_json::from_value(json!({
        "reason":"request", "node":"n".repeat(if event == 0 {128} else {1}), "createdAt":1000,
        "request":{"id":"q".repeat(if event == 0 {1} else {64}), "text":"Review?",
            "signals":{}, "output":{"kind":"record","fields":{
                "feedback":{"required":true,"type":{"kind":"string"}}
            }}, "expiresAt":2000}
    }))
    .assert_value();
    let mut answer = RunResumeFrom::Answer {
        request_id: None,
        signals: Default::default(),
        output: json!({"feedback":""}),
    };
    let overhead = serde_json::to_vec(&events(&suspension, &answer)[event])
        .assert_value()
        .len();
    if let RunResumeFrom::Answer { output, .. } = &mut answer {
        output["feedback"] = json!("x".repeat(MAX_EVENT_BYTES - overhead + extra));
    }
    let sizes =
        events(&suspension, &answer).map(|value| serde_json::to_vec(&value).assert_value().len());
    assert_eq!(sizes[event], MAX_EVENT_BYTES + extra);
    assert!(sizes[1 - event] < MAX_EVENT_BYTES, "events: {sizes:?}");
    (suspension, answer)
}

#[test]
fn host_acceptance_rejects_oversized_completion_and_answer_vector_events() {
    for event in 0..2 {
        let (suspension, answer) = sized_answer(event, 1);
        assert_eq!(
            crate::v2_run_ledger::validate_event(&events(&suspension, &answer)[event]),
            Err(RunLedgerError::EventTooLarge),
        );
        let error = HostedRequestContinuation::validate(
            suspension,
            answer,
            UnixTimestampMillis::new(1999).assert_value(),
        )
        .unwrap_err();
        assert_eq!(
            error,
            format!("$.output: {}", RunLedgerError::EventTooLarge)
        );
    }
}

#[test]
fn attested_continuation_checks_the_original_receipt_size_after_materialization() {
    let (suspension, original) = sized_answer(1, 0);
    let RunResumeFrom::Answer {
        request_id,
        signals,
        output,
    } = original
    else {
        unreachable!()
    };
    let actor = openengine_cluster_protocol::VerifiedAnswerActor {
        answered_by: serde_json::from_value(
            json!({"kind":"service","displayName":"x".repeat(128)}),
        )
        .unwrap(),
        subject: "verified-service".into(),
    };
    let error = HostedRequestContinuation::validate_attested(
        suspension,
        RunResumeFrom::Answer {
            request_id,
            signals: signals.clone(),
            output: json!({"feedback":"materialized"}),
        },
        (
            openengine_cluster_protocol::RequestAnswer { signals, output },
            actor,
        ),
        UnixTimestampMillis::new(1999).unwrap(),
    )
    .unwrap_err();
    assert_eq!(
        error,
        format!("$.output: {}", RunLedgerError::EventTooLarge)
    );
}

#[test]
fn host_acceptance_at_each_event_ceiling_still_settles_the_answer() {
    for event in 0..2 {
        let (suspension, answer) = sized_answer(event, 0);
        let RunSuspension::Request { node, .. } = &suspension else {
            panic!("request fixture required");
        };
        let reference = reference(node.clone());
        let continuation = HostedRequestContinuation::validate(
            suspension.clone(),
            answer.clone(),
            UnixTimestampMillis::new(1999).assert_value(),
        )
        .assert_value();
        let mut workspace = HostedWorkspace {
            history_through: None,
            workspace_prepared: false,
            resumed_from: Some(RunId::new("predecessor")),
            vector_seed: vec![],
            comment_publications: None,
            checkpoints: Arc::new(
                crate::native_v2_supervisor::checkpoints::DeliveryCheckpointStore::new(
                    Default::default(),
                ),
            ),
            execution_seed: vec![DurableExecution {
                origin_run_id: None,
                branch: None,
                delivery_state: None,
                dispatch_position: HistoryPosition::new(1).assert_value(),
                node_instance: reference.node_instance,
                execution: reference.execution,
                occurrence: StructuralOccurrence {
                    node: node.clone(),
                    map_indices: vec![],
                },
                attempt: openengine_cluster_protocol::PositiveInteger::new(1).assert_value(),
                input: json!({"text":"Review?"}),
                state: DurableExecutionState::Active,
            }],
            request_continuation: Some(continuation),
            delivery_run_id: None,
        };
        workspace.settle_request(&reference.run_id).assert_value();
        assert_eq!(workspace.vector_seed.len(), 1);
        let resolution = crate::native_v2_request::resolve(
            &suspension,
            Some(&answer),
            UnixTimestampMillis::new(1999).assert_value(),
        )
        .assert_value();
        assert!(matches!(&workspace.execution_seed[0].state,
            DurableExecutionState::Settled {outcome, ..} if *outcome == resolution.outcome()));
        assert_eq!(
            workspace.vector_seed[0].content,
            crate::native_v2_request::resolution_vector(
                match &suspension {
                    RunSuspension::Request { request, .. } => request,
                    _ => unreachable!(),
                },
                &resolution,
            )
        );
    }
}

fn request() -> RunSuspension {
    serde_json::from_value(json!({
        "reason":"request", "node":"approval", "createdAt":1000,
        "request":{"id":"question", "text":"Review?", "signals":{},
            "output":{"kind":"record","fields":{}}, "expiresAt":2000}
    }))
    .assert_value()
}

fn restored_workspace() -> HostedWorkspace {
    HostedWorkspace {
        history_through: None,
        workspace_prepared: false,
        resumed_from: Some(RunId::new("predecessor")),
        vector_seed: vec![],
        comment_publications: None,
        checkpoints: Arc::new(
            crate::native_v2_supervisor::checkpoints::DeliveryCheckpointStore::new(
                Default::default(),
            ),
        ),
        execution_seed: vec![DurableExecution {
            origin_run_id: None,
            branch: None,
            delivery_state: None,
            dispatch_position: HistoryPosition::new(1).assert_value(),
            node_instance: NodeInstanceId::new(1).assert_value(),
            execution: ExecutionId::new(1).assert_value(),
            occurrence: StructuralOccurrence {
                node: NodeName::new("approval").assert_value(),
                map_indices: vec![],
            },
            attempt: openengine_cluster_protocol::PositiveInteger::new(1).assert_value(),
            input: json!({"text":"Review?"}),
            state: DurableExecutionState::Active,
        }],
        request_continuation: Some(
            HostedRequestContinuation::validate(
                request(),
                RunResumeFrom::Expiry { request_id: None },
                UnixTimestampMillis::new(2000).assert_value(),
            )
            .assert_value(),
        ),
        delivery_run_id: None,
    }
}

#[test]
fn host_acceptance_requires_explicit_expiry_and_checks_answer_shape_before_admission() {
    let answer = RunResumeFrom::Answer {
        request_id: None,
        signals: Default::default(),
        output: json!({"unknown":true}),
    };
    let error = HostedRequestContinuation::validate(
        request(),
        answer.clone(),
        UnixTimestampMillis::new(1999).assert_value(),
    )
    .unwrap_err();
    assert!(
        error.contains("$.output") && error.contains("undeclared field unknown"),
        "{error}"
    );
    let error = HostedRequestContinuation::validate(
        request(),
        answer,
        UnixTimestampMillis::new(2000).assert_value(),
    )
    .unwrap_err();
    assert_eq!(error, "request expired; select expiry explicitly");
    let error = HostedRequestContinuation::validate(
        request(),
        RunResumeFrom::Expiry { request_id: None },
        UnixTimestampMillis::new(1999).assert_value(),
    )
    .unwrap_err();
    assert!(error.contains("not expired"), "{error}");
}

#[test]
fn restored_request_rejects_missing_predecessor_and_ambiguous_or_foreign_history() {
    for invalid in 0..5 {
        let mut workspace = restored_workspace();
        match invalid {
            0 => workspace.resumed_from = None,
            1 => workspace.execution_seed.clear(),
            2 => workspace
                .execution_seed
                .push(workspace.execution_seed[0].clone()),
            3 => {
                workspace.execution_seed[0].occurrence.node =
                    NodeName::new("foreign").assert_value()
            }
            _ => workspace.execution_seed[0].dispatch_position = HistoryPosition::MAX,
        }
        let history = workspace.execution_seed.clone();
        let error = workspace
            .settle_request(&RunId::new("successor"))
            .unwrap_err();
        let expected = match invalid {
            0 => "request continuation requires its predecessor",
            4 => "history position",
            _ => "request checkpoint must contain its one pending execution",
        };
        assert!(error.contains(expected), "{error}");
        assert_eq!(workspace.execution_seed, history);
        assert!(workspace.vector_seed.is_empty());
    }
}

#[test]
fn explicit_expiry_settles_after_all_restored_history_and_without_replaying_it() {
    use crate::full_v1_reducer::ExecutionVoidReason;
    let mut workspace = restored_workspace();
    let mut earlier = workspace.execution_seed[0].clone();
    earlier.occurrence.node = NodeName::new("earlier").assert_value();
    earlier.state = DurableExecutionState::Settled {
        position: HistoryPosition::new(5).assert_value(),
        outcome: openengine_cluster_protocol::RequestResolution::Expiry { request_id: None }
            .outcome(),
    };
    let mut voided = earlier.clone();
    voided.node_instance = NodeInstanceId::new(2).assert_value();
    voided.execution = ExecutionId::new(2).assert_value();
    voided.occurrence.node = NodeName::new("loser").assert_value();
    voided.dispatch_position = HistoryPosition::new(6).assert_value();
    voided.state = DurableExecutionState::Voided {
        position: HistoryPosition::new(8).assert_value(),
        reason: ExecutionVoidReason::ParallelJoin,
    };
    workspace.execution_seed[0].node_instance = NodeInstanceId::new(3).assert_value();
    workspace.execution_seed[0].execution = ExecutionId::new(3).assert_value();
    workspace.execution_seed[0].dispatch_position = HistoryPosition::new(10).assert_value();
    workspace
        .execution_seed
        .extend([earlier.clone(), voided.clone()]);
    let successor = RunId::new("successor");
    workspace.settle_request(&successor).assert_value();
    assert_eq!(workspace.execution_seed[1..], [earlier, voided]);
    assert!(matches!(&workspace.execution_seed[0].state,
        DurableExecutionState::Settled { position, outcome }
        if position.get() == 11 && *outcome == openengine_cluster_protocol::RequestResolution::Expiry { request_id: None }.outcome()));
    assert_eq!(workspace.vector_seed.len(), 1);
    assert_eq!(workspace.vector_seed[0].run_id, successor);
    assert!(matches!(&workspace.vector_seed[0].content,
        openengine_cluster_protocol::RunVectorContent::Expiry { request_id } if request_id.as_str() == "question"));
    let history = workspace.execution_seed.clone();
    workspace.settle_request(&successor).assert_value();
    assert_eq!(workspace.execution_seed, history);
    assert_eq!(
        workspace.vector_seed.len(),
        1,
        "a consumed continuation cannot settle twice"
    );
}

fn mapped_file_request(id: &str) -> RunSuspension {
    let mut hold = request();
    let RunSuspension::Request { request, .. } = &mut hold else {
        unreachable!()
    };
    request.id = VectorId::new(id).unwrap();
    request.output = serde_json::from_value(json!({"kind":"record","fields":{
        "review":{"required":true,"type":{"kind":"filepath"}}
    }}))
    .unwrap();
    hold
}

fn restore_mapped_frontier() -> HostedWorkspace {
    use crate::full_v1_reducer::{BranchCheckpoint, ExecutionBoundary};
    let mut workspace = restored_workspace();
    let initial = workspace.execution_seed.pop().unwrap();
    let wait = serde_json::from_value(json!({
        "reason":"wait","node":"timer","createdAt":1000,"wait":{"dueAt":3000}
    }))
    .unwrap();
    let boundary = ExecutionBoundary {
        node: NodeName::new("tasks").unwrap(),
        map_indices: vec![],
        loop_iterations: vec![],
        attempt: 0,
    };
    for (index, hold) in [
        mapped_file_request("first"),
        wait,
        mapped_file_request("second"),
    ]
    .into_iter()
    .enumerate()
    {
        let index = index as u64;
        let mut item = initial.clone();
        item.execution = ExecutionId::new(index + 1).unwrap();
        item.node_instance = NodeInstanceId::new(index + 1).unwrap();
        item.dispatch_position = HistoryPosition::new(index + 1).unwrap();
        item.occurrence.node = hold.node().clone();
        item.occurrence.map_indices = vec![index];
        if matches!(hold, RunSuspension::Wait { .. }) {
            item.input = json!({"durationMs":2000});
        }
        item.branch = Some(Box::new(BranchCheckpoint {
            voided_wait: None,
            boundary: boundary.clone(),
            suspension: Some(hold),
            received_files: false,
        }));
        workspace.execution_seed.push(item);
    }
    workspace
}

#[test]
fn hosted_answer_settles_only_the_addressed_map_item_and_retains_file_checkpointing() {
    let successor = RunId::new("successor");
    let mut workspace = restore_mapped_frontier();
    let before = workspace.execution_seed.clone();
    let id = VectorId::new("second").unwrap();
    let output = json!({"review":"/restored/inputs/review.txt"});
    let from = RunResumeFrom::Answer {
        request_id: Some(id.clone()),
        signals: Default::default(),
        output: output.clone(),
    };
    let now = UnixTimestampMillis::new(1999).unwrap();
    assert_eq!(
        HostedRequestContinuation::validate(mapped_file_request("first"), from.clone(), now)
            .unwrap_err(),
        "unknown pending request ID"
    );
    let answer_id = VectorId::new("admitted-answer").unwrap();
    workspace.request_continuation = Some(
        HostedRequestContinuation::validate(mapped_file_request("second"), from, now)
            .unwrap()
            .with_answer_vector_id(Some(answer_id.clone())),
    );
    let continuation = workspace.request_continuation.clone();
    workspace.settle_request(&successor).unwrap();
    assert_eq!(workspace.execution_seed[..2], before[..2]);
    let selected = &workspace.execution_seed[2];
    let retained = selected.branch.as_ref().unwrap();
    assert_eq!(
        retained.boundary,
        before[2].branch.as_ref().unwrap().boundary
    );
    assert!(retained.suspension.is_none() && retained.received_files);
    let DurableExecutionState::Settled { position, outcome } = &selected.state else {
        panic!("the addressed map item must settle")
    };
    assert_eq!(position.get(), 4);
    assert!(
        matches!(outcome, openengine_cluster_protocol::WorkerOutcome::Verifier {output: actual, ..} if actual == &output)
    );
    assert_eq!(workspace.vector_seed.len(), 1);
    let vector = &workspace.vector_seed[0];
    assert_eq!(vector.id, answer_id);
    assert_eq!(vector.run_id, successor);
    assert!(
        matches!(&vector.content, openengine_cluster_protocol::RunVectorContent::Answer {request_id, answer, ..}
        if request_id == &id && answer.as_ref().is_some_and(|answer| answer.output == output))
    );
    let mut conflicting = restore_mapped_frontier();
    conflicting.request_continuation = continuation;
    conflicting.vector_seed.push(vector.clone());
    assert_eq!(
        conflicting.settle_request(&successor).unwrap_err(),
        "answer vector ID is already in use"
    );
    assert_eq!(conflicting.execution_seed, before);
    let settled = workspace.execution_seed.clone();
    workspace.settle_request(&successor).unwrap();
    assert_eq!(workspace.execution_seed, settled);
    assert_eq!(workspace.vector_seed.len(), 1);
}

#[test]
fn attested_hosted_continuation_keeps_original_receipt_and_separate_execution_value() {
    use openengine_cluster_protocol::{
        AnsweredBy, RequestAnswer, RunVectorContent, VerifiedAnswerActor,
    };
    let mut workspace = restore_mapped_frontier();
    let before = workspace.execution_seed.clone();
    let original = RequestAnswer {
        signals: Default::default(),
        output: json!({"review":{"kind":"staged","runId":"upload-namespace","operation":"answer"}}),
    };
    let output = json!({"review":"/private/inputs/review.txt"});
    let actor = VerifiedAnswerActor {
        answered_by: serde_json::from_value::<AnsweredBy>(
            json!({"kind":"person","displayName":"Alex Rivera"}),
        )
        .unwrap(),
        subject: "verified-winner".into(),
    };
    let now = UnixTimestampMillis::new(1500).unwrap();
    workspace.request_continuation = Some(
        HostedRequestContinuation::validate_attested(
            mapped_file_request("second"),
            RunResumeFrom::Answer {
                request_id: Some(VectorId::new("second").unwrap()),
                signals: Default::default(),
                output: output.clone(),
            },
            (original.clone(), actor.clone()),
            now,
        )
        .unwrap(),
    );
    workspace
        .settle_request(&RunId::new("private-successor"))
        .unwrap();
    assert_eq!(workspace.execution_seed[..2], before[..2]);
    assert!(matches!(&workspace.execution_seed[2].state,
        DurableExecutionState::Settled {outcome: openengine_cluster_protocol::WorkerOutcome::Verifier {output: actual, ..}, ..} if actual == &output));
    assert!(
        workspace.execution_seed[2]
            .branch
            .as_ref()
            .unwrap()
            .received_files
    );
    assert!(matches!(&workspace.vector_seed[0].content,
        RunVectorContent::Answer {answer: Some(answer), answered_by: Some(answered_by), answered_at: Some(answered_at), ..}
            if answer == &original && answered_by == &actor.answered_by && answered_at == &now));
    workspace
        .settle_request(&RunId::new("private-successor"))
        .unwrap();
    assert_eq!(workspace.vector_seed.len(), 1);
}

#[test]
fn hosted_expiry_rejects_missing_or_duplicate_mapped_request_ids_before_settlement() {
    for (selected, duplicate) in [("absent", false), ("second", true)] {
        let mut workspace = restore_mapped_frontier();
        if duplicate {
            workspace.execution_seed[0]
                .branch
                .as_mut()
                .unwrap()
                .suspension = Some(mapped_file_request("second"));
        }
        let hold = mapped_file_request(selected);
        workspace.request_continuation = Some(
            HostedRequestContinuation::validate(
                hold,
                RunResumeFrom::Expiry {
                    request_id: Some(VectorId::new(selected).unwrap()),
                },
                UnixTimestampMillis::new(2000).unwrap(),
            )
            .unwrap(),
        );
        let history = workspace.execution_seed.clone();
        assert_eq!(
            workspace
                .settle_request(&RunId::new("successor"))
                .unwrap_err(),
            "request checkpoint must contain its one pending execution"
        );
        assert_eq!(workspace.execution_seed, history);
        assert!(workspace.vector_seed.is_empty());
    }
}
