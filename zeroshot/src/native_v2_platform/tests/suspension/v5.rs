use super::*;
use openengine_cluster_protocol::{AnsweredBy, AnswererKind, InboxShowParams, RunLaunchName};
use openengine_cluster_server::identity::{
    BindingAttributes, ConnectionIdentity, ConnectionIdentityConfig, PrincipalId, TenantId,
};

fn actor(subject: &str, kind: AnswererKind, label: &str) -> ConnectionContext {
    ConnectionContext::new(
        ConnectionIdentity::new(ConnectionIdentityConfig {
            principal: PrincipalId::new(subject),
            tenant: TenantId::new("fixture-org"),
            issued_at_ms: None,
            expires_at_ms: u64::MAX,
            binding_attributes: BindingAttributes::default(),
        })
        .with_answerer(AnsweredBy {
            kind,
            id: None,
            display_name: RunLaunchName::new(label).assert_value(),
        }),
        Default::default(),
    )
}

#[tokio::test]
async fn named_winners_survive_reverse_parallel_answers_terminal_state_and_lost_acknowledgements() {
    let driver = Arc::new(FakeDriver::new(Behavior::Complete));
    let (ledger, _, runtime) = runtime_parts(driver.clone());
    let mut allocator = SuspensionAllocator::new(runtime);
    allocator.store = Arc::new(SuspensionStore {
        retained_ledger: true,
        ..Default::default()
    });
    let controller = NativeV2PlatformController::new_with_delivery_policy(
        ledger.clone(),
        Arc::new(allocator),
        DeliveryPolicy::Optional,
    )
    .await
    .assert_value();
    let run = submit_test_request(&controller, branches::mapped_request())
        .await
        .assert_value()
        .run_id;
    requests::suspended(&controller, &run).await;
    let open = controller
        .inbox_list(Default::default())
        .await
        .assert_value()
        .requests;
    assert_eq!(open.len(), 2);
    let alice = actor("person-a", AnswererKind::Person, "Alex Rivera");
    let bot = actor("machine-b", AnswererKind::Service, "Release service");
    let mut receipts = Vec::new();
    for (row, context) in [(&open[1], &alice), (&open[0], &bot)] {
        let params = branches::answer(&run, row.request_id.clone());
        let result = ClusterBackend::run_resume(&controller, context, params.clone())
            .await
            .assert_value();
        assert_eq!(
            serde_json::to_value(&result).assert_value(),
            json!({"runId":run})
        );
        receipts.push((row.request_id.clone(), params, context.clone()));
        if receipts.len() == 1 {
            requests::suspended(&controller, &result.current_part_id).await;
            let sibling = controller
                .inbox_list(Default::default())
                .await
                .assert_value()
                .requests;
            assert_eq!(sibling.len(), 1);
            assert_eq!(sibling[0].request_id, open[0].request_id);
        } else {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let status = ClusterBackend::run_status(
                        &controller,
                        &alice,
                        RunStatusParams::new(run.clone()),
                    )
                    .await
                    .assert_value();
                    if matches!(status.status, RunStatus::Finished { .. }) {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .assert_value();
        }
    }
    let starts = driver.starts.load(Ordering::SeqCst);
    for (id, params, winner) in &receipts {
        let detail = ClusterBackend::inbox_show(
            &controller,
            &bot,
            InboxShowParams {
                run_id: run.clone(),
                part_id: None,
                request_id: Some(id.clone()),
            },
        )
        .await
        .assert_value();
        assert_eq!(
            detail.state,
            openengine_cluster_protocol::RequestState::Answered
        );
        assert_eq!(detail.answer.as_ref().unwrap().output, json!({}));
        assert_eq!(detail.answered_by.as_ref(), winner.identity().answerer());
        assert!(detail.answered_at.is_some());
        // A different authorized actor recovers the first receipt without changing its winner.
        for _ in 0..2 {
            let retried = ClusterBackend::run_resume(&controller, &bot, params.clone())
                .await
                .assert_value();
            assert_eq!(retried.run_id, run);
        }
        let mut conflict = params.clone();
        if let Some(openengine_cluster_protocol::RunResumeFrom::Answer { signals, .. }) =
            &mut conflict.from
        {
            signals.insert(
                serde_json::from_value(json!("decision")).assert_value(),
                EnumLabel::new("rejected").assert_value(),
            );
        }
        assert!(
            ClusterBackend::run_resume(&controller, &bot, conflict)
                .await
                .is_err()
        );
        let again = ClusterBackend::inbox_show(
            &controller,
            &alice,
            InboxShowParams {
                run_id: run.clone(),
                part_id: None,
                request_id: Some(id.clone()),
            },
        )
        .await
        .assert_value();
        assert_eq!(again.answer, detail.answer);
        assert_eq!(again.answered_by, detail.answered_by);
        assert_eq!(again.answered_at, detail.answered_at);
        assert!(
            serde_json::to_string(&again)
                .assert_value()
                .contains(winner.identity().answerer().unwrap().display_name.as_str())
        );
    }
    assert_eq!(
        driver.starts.load(Ordering::SeqCst),
        starts,
        "receipt replay cannot execute more work"
    );
    assert!(
        controller
            .inbox_list(Default::default())
            .await
            .assert_value()
            .requests
            .is_empty()
    );
}

#[tokio::test]
async fn concurrent_equal_and_conflicting_answers_commit_one_winner_without_consuming_a_sibling() {
    for equal in [true, false] {
        let driver = Arc::new(FakeDriver::new(Behavior::Complete));
        let (ledger, _, runtime) = runtime_parts(driver.clone());
        let mut allocator = SuspensionAllocator::new(runtime);
        allocator.store = Arc::new(SuspensionStore {
            retained_ledger: true,
            ..Default::default()
        });
        let controller = NativeV2PlatformController::new_with_delivery_policy(
            ledger.clone(),
            Arc::new(allocator),
            DeliveryPolicy::Optional,
        )
        .await
        .assert_value();
        let run = submit_test_request(&controller, branches::mapped_request())
            .await
            .assert_value()
            .run_id;
        requests::suspended(&controller, &run).await;
        let open = controller
            .inbox_list(Default::default())
            .await
            .assert_value()
            .requests;
        assert_eq!(open.len(), 2);
        let first = actor("person-a", AnswererKind::Person, "Alex Rivera");
        let second = actor("machine-b", AnswererKind::Service, "Release service");
        let left = branches::answer(&run, open[0].request_id.clone());
        let mut right = left.clone();
        if !equal {
            let Some(openengine_cluster_protocol::RunResumeFrom::Answer { signals, .. }) =
                &mut right.from
            else {
                unreachable!()
            };
            signals.insert(
                serde_json::from_value(json!("decision")).assert_value(),
                EnumLabel::new("rejected").assert_value(),
            );
        }
        let (a, b) = tokio::join!(
            ClusterBackend::run_resume(&controller, &first, left.clone()),
            ClusterBackend::run_resume(&controller, &second, right.clone()),
        );
        assert_eq!(
            usize::from(a.is_ok()) + usize::from(b.is_ok()),
            if equal { 2 } else { 1 }
        );
        let winner = if a.is_ok() { &first } else { &second };
        let winning_params = if a.is_ok() { &left } else { &right };
        let detail = ClusterBackend::inbox_show(
            &controller,
            &first,
            InboxShowParams {
                run_id: run.clone(),
                part_id: None,
                request_id: Some(open[0].request_id.clone()),
            },
        )
        .await
        .assert_value();
        if equal {
            assert!(
                [first.identity().answerer(), second.identity().answerer()]
                    .contains(&detail.answered_by.as_ref())
            );
        } else {
            assert_eq!(detail.answered_by.as_ref(), winner.identity().answerer());
        }
        assert!(detail.answered_at.is_some());
        tokio::time::timeout(Duration::from_secs(5), async {
            while driver.starts.load(Ordering::SeqCst) != 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .assert_value();
        let starts = driver.starts.load(Ordering::SeqCst);
        for _ in 0..2 {
            assert_eq!(
                ClusterBackend::run_resume(&controller, &second, winning_params.clone())
                    .await
                    .assert_value()
                    .run_id,
                run
            );
        }
        let again = ClusterBackend::inbox_show(
            &controller,
            &second,
            InboxShowParams {
                run_id: run.clone(),
                part_id: None,
                request_id: Some(open[0].request_id.clone()),
            },
        )
        .await
        .assert_value();
        assert_eq!(again.answer, detail.answer);
        assert_eq!(again.answered_by, detail.answered_by);
        assert_eq!(again.answered_at, detail.answered_at);
        let siblings = controller
            .inbox_list(Default::default())
            .await
            .assert_value()
            .requests;
        assert_eq!(siblings.len(), 1);
        assert_eq!(siblings[0].request_id, open[1].request_id);
        assert_eq!(driver.starts.load(Ordering::SeqCst), starts);
    }
}
