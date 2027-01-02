use super::*;
use crate::full_v1_reducer::{BranchCheckpoint, ExecutionBoundary};
use crate::native_v2_request::RequestOutcome;
use crate::v2_run_ledger::{vector_event, PendingRequest};
use openengine_cluster_protocol::{RunRequest, RunSuspension, RunVectorContent};
use openengine_cluster_protocol::{RequestAnswer, RequestResolution, VectorId};

#[tokio::test]
async fn acknowledged_force_stop_fences_late_answer_transaction() {
    let ledger = SqliteRunLedger::open_in_memory().unwrap();
    let run = RunId::new("stop-then-answer");
    ledger
        .create_or_get(create(run.as_str(), run.as_str(), 'a'))
        .await
        .unwrap();
    let node = reference(&run, 1);
    let now = UnixTimestampMillis::new(1).unwrap();
    let until = UnixTimestampMillis::new(100).unwrap();
    let request = RunRequest {
        artifacts: Default::default(),
        values: Default::default(),
        id: VectorId::new("q1").unwrap(),
        text: "Accept?".into(),
        signals: Default::default(),
        output: serde_json::from_value(json!({"kind":"record","fields":{}})).unwrap(),
        expires_at: until,
    };
    let hold = RunSuspension::Request {
        node: node.node.clone(),
        created_at: now,
        request: Box::new(request.clone()),
    };
    let boundary = ExecutionBoundary {
        node: NodeName::new("tasks").unwrap(),
        map_indices: vec![],
        loop_iterations: vec![],
        attempt: 0,
    };
    let published = request_vector(&run, &node.node, &request, now);
    let before = ledger
        .append(
            &run,
            vec![
                RunEvent::RunStarted,
                started(node.clone()),
                RunEvent::RequestDeferred {
                    reference: node.clone(),
                },
                RunEvent::RequestPrepared {
                    pending: PendingRequest {
                        branch: Some((node.execution, boundary.clone())),
                        suspension: hold.clone(),
                        paths: Default::default(),
                    },
                },
                published,
                RunEvent::BranchParked {
                    execution: node.execution,
                    checkpoint: Box::new(BranchCheckpoint {
                        voided_wait: None,
                        boundary,
                        received_files: false,
                        suspension: Some(hold),
                    }),
                },
            ],
        )
        .await
        .unwrap();
    assert_eq!(before.snapshot.phase, RunPhase::Running);
    let resolution = RequestResolution::Answer {
        accepted: None,
        request_id: Some(request.id.clone()),
        answer_vector_id: None,
        answer: RequestAnswer {
            signals: Default::default(),
            output: json!({}),
        },
    };
    let checked =
        crate::native_v2_request::selected(&before.snapshot, resolution.request_id()).unwrap();
    assert!(crate::native_v2_request::pending_execution(&before.snapshot, checked).is_some());
    let vector = vector_event(
        &run,
        crate::native_v2_request::resolution_vector(&request, &resolution),
    )
    .unwrap();
    let completion = RunEvent::NodeCompleted {
        completion: NodeCompletion {
            reference: node,
            outcome: resolution.outcome(),
        },
    };
    let stopping = ledger
        .append(&run, vec![RunEvent::ForceStopRequested])
        .await
        .unwrap();
    assert!(stopping.snapshot.force_stop_requested);
    assert_eq!(stopping.snapshot.phase, RunPhase::Stopping);
    let after = ledger.append(&run, vec![vector, completion]).await;
    assert!(
        after.is_err(),
        "answer vector and node completion both committed after acknowledged force-stop"
    );
}

fn request_vector(
    run: &RunId,
    node: &NodeName,
    request: &RunRequest,
    now: UnixTimestampMillis,
) -> RunEvent {
    RunEvent::Vector {
        vector: openengine_cluster_protocol::RunVector {
            id: request.id.clone(),
            run_id: run.clone(),
            created_at: now,
            content: RunVectorContent::Request {
                artifacts: Default::default(),
                values: Default::default(),
                node: node.clone(),
                text: request.text.clone(),
                signals: request.signals.clone(),
                output: request.output.clone(),
                expires_at: request.expires_at,
            },
        },
    }
}
