use super::*;
use openengine_cluster_protocol::{InboxListParams, RunResumeFrom};
use tokio::sync::Notify;

#[derive(Default)]
pub(super) struct ReplayedFile {
    pub(super) rejected: StdMutex<Option<RunId>>,
    pub(super) entered: Notify,
    pub(super) release: Notify,
}

#[tokio::test]
async fn replayed_file_answer_drains_after_disconnect_and_allows_unrelated_admission() {
    let driver = Arc::new(FakeDriver::new(Behavior::Hang));
    let (ledger, _, runtime) = runtime_parts(driver.clone());
    let replay = Arc::new(ReplayedFile::default());
    let mut allocator = SuspensionAllocator::new(runtime);
    allocator.store = Arc::new(SuspensionStore {
        retained_ledger: true,
        live_files: Some(replay.clone()),
        ..Default::default()
    });
    let controller = NativeV2PlatformController::new_with_delivery_policy(
        ledger.clone(),
        Arc::new(allocator),
        DeliveryPolicy::Optional,
    )
    .await
    .unwrap();
    let mut submission = branches::mapped_request();
    let mut graph = serde_json::to_value(&submission.submission.graph).unwrap();
    graph["root"]["children"][0]["branches"][0]["body"]["children"][0]["output"]["fields"]["report"] =
        json!({"required":false,"type":{"kind":"filepath"}});
    submission.submission.graph = serde_json::from_value(graph).unwrap();
    let run = submit_test_request(&controller, submission)
        .await
        .unwrap()
        .run_id;
    requests::suspended(&controller, &run).await;
    let rows = controller
        .inbox_list(InboxListParams {
            include_request_ids: true,
            ..Default::default()
        })
        .await
        .unwrap()
        .requests;
    let successor = controller
        .resume(branches::answer(&run, rows[0].request_id.clone().unwrap()))
        .await
        .unwrap()
        .current_part_id;
    tokio::time::timeout(Duration::from_secs(5), driver.wait_started())
        .await
        .expect("the first answered item starts its worker");
    let id = rows[1].request_id.clone().unwrap();
    let mut file_answer = branches::live_answer(&successor, id.clone());
    if let Some(RunResumeFrom::Answer { output, .. }) = &mut file_answer.from {
        *output = json!({"report":"report.csv"});
    }
    // The first freeze fails. Its admission is tombstoned, but the question stays open.
    let initial = controller.resume(file_answer.clone()).await.unwrap_err();
    assert!(initial.to_string().contains("pin failed"));
    let client = tokio::spawn({
        let controller = controller.clone();
        async move { controller.resume(file_answer).await }
    });
    tokio::time::timeout(Duration::from_secs(5), replay.entered.notified())
        .await
        .expect("a previously frozen manifest must still be materialized");
    client.abort();
    assert!(client.await.unwrap_err().is_cancelled());
    tokio::time::timeout(
        Duration::from_secs(5),
        submit_test_request(&controller, request_with_key(Value::Null, "independent")),
    )
    .await
    .expect("file I/O held the global submission turn")
    .unwrap();
    replay.release.notify_one();
    driver.release_workers.send_replace(true);
    assert!(matches!(
        terminal(&controller, &successor).await,
        TerminalResult::Succeeded { .. }
    ));
    let answer = controller
        .inbox_show(openengine_cluster_protocol::InboxShowParams {
            run_id: successor,
            part_id: None,
            request_id: Some(id),
        })
        .await
        .unwrap();
    assert_eq!(
        answer.state,
        openengine_cluster_protocol::RequestState::Answered
    );
}
