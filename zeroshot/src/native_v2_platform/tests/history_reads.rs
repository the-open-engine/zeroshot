//! Reads addressed to a whole run, without a `partId`, answer from its surviving history.

use super::*;
use openengine_cluster_protocol::{
    InboxShowParams, RunCheckpointsParams, RunVectorParams, RunVectorsParams, VectorId,
};
use openengine_cluster_server::BackendErrorKind;
use openengine_cluster_testkit::assertions::AssertError;

async fn finished_run(harness: &Harness) -> RunId {
    let run = submit_test_request(&harness.controller, request(Value::Null))
        .await
        .assert_value()
        .run_id;
    terminal(&harness.controller, &run).await;
    run
}

#[tokio::test]
async fn a_vector_or_question_that_a_run_never_recorded_is_reported_as_not_found() {
    let harness = harness(Behavior::Complete).await;
    let run = finished_run(&harness).await;
    let context = ConnectionContext::default();
    let unknown = VectorId::new("never-recorded").assert_value();

    let shown = ClusterBackend::run_vector(
        &harness.controller,
        &context,
        RunVectorParams {
            run_id: run.clone(),
            part_id: None,
            id: unknown.clone(),
        },
    )
    .await
    .assert_error();
    // A page cannot start after a vector that the run does not have.
    let listed = ClusterBackend::run_vectors(
        &harness.controller,
        &context,
        RunVectorsParams {
            run_id: run.clone(),
            part_id: None,
            after: Some(unknown.clone()),
            limit: None,
        },
    )
    .await
    .assert_error();
    let asked = ClusterBackend::inbox_show(
        &harness.controller,
        &context,
        InboxShowParams {
            run_id: run.clone(),
            part_id: None,
            request_id: Some(unknown),
        },
    )
    .await
    .assert_error();
    for error in [shown, listed, asked] {
        assert_eq!(error.kind, BackendErrorKind::Application);
        assert_eq!(error.code, NOT_FOUND);
        assert_eq!(error.message, "vector was not found");
    }

    // The same run does list what it recorded.
    let page = ClusterBackend::run_vectors(
        &harness.controller,
        &context,
        RunVectorsParams {
            run_id: run.clone(),
            part_id: None,
            after: None,
            limit: None,
        },
    )
    .await
    .assert_value();
    assert_eq!(page.run_id, run);
    assert_eq!(page.part_id, run);
}

#[tokio::test]
async fn the_checkpoints_of_a_run_fail_as_an_internal_error_on_a_host_that_keeps_none() {
    let harness = harness(Behavior::Complete).await;
    let run = finished_run(&harness).await;
    let error = ClusterBackend::run_checkpoints(
        &harness.controller,
        &ConnectionContext::default(),
        RunCheckpointsParams {
            run_id: run,
            part_id: None,
            after: None,
            limit: None,
        },
    )
    .await
    .assert_error();
    assert_eq!(error.code, INTERNAL_ERROR_CODE);
    assert_eq!(error.message, "native-v2 operation failed");
    assert!(error.details.is_none());
}
