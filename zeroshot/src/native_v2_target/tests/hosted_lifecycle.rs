use openengine_cluster_protocol::{
    Cursor, ExecutionRef, RunForceParams, RunId, HostedRunListPageParams, RunLogsParams,
    RunStatusParams,
};
use openengine_cluster_testkit::assertions::AssertValue;
use zeroshot_engine::native_v2_cli::{
    CliOutcome, CliRunStatus, CliSubscription, CliSubscriptionItem, NativeV2CliBackend,
    NativeV2CliCommand, NeverDetach, RunSelector, RunWatchCommand, execute_native_v2_cli,
};

use super::fixtures::*;
use super::hosted_authority::*;

#[tokio::test]
async fn hosted_lifecycle_stays_platform_owned_from_queue_through_completion() {
    let root = temp_root();
    let (backend, dialer, server) = hosted_backend(&root, 23).await;
    let run_id = RunId::new("run-hosted");

    assert_queued(&backend, &run_id).await;
    assert_truncated_watch_reconnects(&backend, &run_id).await;
    assert_retained_logs(&backend, &run_id).await;
    assert_force_while_queued(&backend, &run_id).await;

    assert!(dialer.sessions.lock().assert_value().is_empty());
    assert_platform_requests(&server.await.assert_value());
}

async fn assert_queued<B>(backend: &B, run_id: &RunId)
where
    B: NativeV2CliBackend,
{
    let listed = backend
        .run_list(Some("prod"), HostedRunListPageParams::default())
        .await
        .assert_value();
    assert!(matches!(
        listed.runs.as_slice(),
        [run] if matches!(run.status, CliRunStatus::Queued(_))
    ));
    let status = backend
        .run_status(Some("prod"), RunStatusParams::new(run_id.clone()))
        .await
        .assert_value();
    assert!(matches!(status.status, CliRunStatus::Queued(_)));
}

async fn assert_truncated_watch_reconnects<B>(backend: &B, run_id: &RunId)
where
    B: NativeV2CliBackend,
{
    let mut output = Vec::new();
    let outcome = execute_native_v2_cli(
        NativeV2CliCommand::Watch(RunWatchCommand {
            follow: false,
            run: RunSelector {
                controller: Default::default(),
                target: Some("prod".to_owned()),
                part_id: None,
                run_id: run_id.clone(),
            },
            after: None,
        }),
        backend,
        &mut NeverDetach,
        &mut output,
    )
    .await
    .assert_value();
    assert_eq!(outcome, CliOutcome::Finished);
    let output = String::from_utf8(output).assert_value();
    assert_eq!(output.matches("\"cursor\":\"cloud:1\"").count(), 1);
    assert_eq!(output.matches("\"cursor\":\"v2:3\"").count(), 1);
}

async fn assert_retained_logs<B>(backend: &B, run_id: &RunId)
where
    B: NativeV2CliBackend,
{
    let execution = ExecutionRef::new("worker/1").assert_value();
    let mut logs = backend
        .run_logs(
            Some("prod"),
            RunLogsParams {
                no_follow: false,
                tail: None,
                through_cursor: None,
                part_id: None,
                run_id: run_id.clone(),
                from_cursor: Some(Cursor::new("v2:2")),
                execution: Some(execution.clone()),
            },
        )
        .await
        .assert_value();
    let log = logs.next().await.assert_value().assert_value();
    assert!(matches!(
        log,
        CliSubscriptionItem::Event(ref event)
            if event.cursor == Cursor::new("v2:4")
                && event.execution.as_ref() == Some(&execution)
    ));
}

async fn assert_force_while_queued<B>(backend: &B, run_id: &RunId)
where
    B: NativeV2CliBackend,
{
    let forced = backend
        .run_force(Some("prod"), RunForceParams::new(run_id.clone()))
        .await
        .assert_value();
    assert!(matches!(forced.status, CliRunStatus::Queued(_)));
}

fn assert_platform_requests(requests: &[CapturedHttpRequest]) {
    assert_eq!(requests.len(), 23);
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.path == "/oauth/token")
            .count(),
        1
    );
    assert!(
        requests
            .iter()
            .all(|request| request.path != "/native-v2/oecp-session")
    );
    assert!(requests.iter().any(|request| {
        request.path == "/native-v2/runs/run-hosted/watch?from_cursor=cloud%3A1"
    }));
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.path == "/native-v2/runs/run-hosted/logs")
            .count(),
        1,
        "finished watches read memory logs once through the hosted authority"
    );
    assert!(requests.iter().any(|request| {
        request.path == "/native-v2/runs/run-hosted/logs?from_cursor=v2%3A2&execution=worker%2F1"
    }));
    assert!(requests.iter().any(|request| {
        request.path == "/native-v2/runs/run-hosted/force" && request.body == "{}"
    }));
}
