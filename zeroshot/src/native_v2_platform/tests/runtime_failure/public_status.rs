use super::*;
use openengine_cluster_protocol::{PROTOCOL_VERSION, WorkspaceRecovery};
use openengine_cluster_server::Dispatcher;

async fn wire(
    dispatcher: &Dispatcher<NativeV2PlatformController>,
    method: &str,
    params: Value,
) -> Value {
    let response = tokio::time::timeout(
        Duration::from_secs(2),
        dispatcher
            .dispatch(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string()),
    )
    .await
    .assert_value_with("public status must not wait for failed storage");
    serde_json::from_str(&response).assert_value()
}

#[tokio::test]
async fn initialized_public_status_preserves_cached_failure_without_ledger_reads() {
    let mut harness = FailureHarness::new(FailurePoint::Output, true, true).await;
    harness.release_fault();
    let native = harness.failed().await;
    harness.assert_history_unavailable().await;
    let attempts = harness.ledger.reads.attempts.load(Ordering::SeqCst);
    for held in [false, true] {
        harness.ledger.reads.hold(held);
        for policy in [None, Some(false), Some(true)] {
            harness.controller.hosted_workspace_checkpoint_opt_out = policy;
            let dispatcher =
                Dispatcher::new(harness.controller.clone(), ConnectionContext::default());
            assert!(
                wire(
                    &dispatcher,
                    "initialize",
                    json!({"protocolVersion":PROTOCOL_VERSION})
                )
                .await
                .get("result")
                .is_some()
            );
            let response = wire(&dispatcher, "run/status", json!({"runId":native.run_id})).await;
            let result = &response["result"];
            assert_eq!(result["runId"], json!(native.run_id), "{response}");
            assert_eq!(
                result["status"],
                serde_json::to_value(&native.status).assert_value()
            );
            assert_eq!(
                result["atCursor"],
                json!(crate::native_v2_observability::run_position(
                    &native.run_id,
                    &native.run_id,
                    &native.at_cursor,
                ))
            );
        }
    }
    assert_eq!(
        harness.ledger.reads.attempts.load(Ordering::SeqCst),
        attempts
    );
    harness.ledger.reads.hold(false);
}

struct CommittedRecovery(StdMutex<BTreeMap<RunId, RunId>>);

#[async_trait]
impl CapsuleAllocator for CommittedRecovery {
    async fn claim_controller(
        &self,
        _: &RunId,
    ) -> Result<Arc<dyn ExclusiveControllerClaim>, ControllerClaimUnavailable> {
        panic!("status cannot claim a controller")
    }
    async fn allocate(
        &self,
        _: CapsuleAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, CapsuleAllocationUnavailable> {
        panic!("status cannot allocate work")
    }
    async fn destroy_or_confirm_absent(
        &self,
        _: &RunId,
        _: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        panic!("status cannot clean up work")
    }
    async fn committed_recovery(&self, id: &RunId) -> WorkspaceRecovery {
        let links = self.0.lock().assert_value();
        WorkspaceRecovery {
            recoverable: !links.contains_key(id),
            resumed_from: links
                .iter()
                .find_map(|(root, child)| (child == id).then(|| root.clone())),
            successor_run_id: links.get(id).cloned(),
            ..Default::default()
        }
    }
}

#[tokio::test]
async fn cached_failure_uses_verified_root_and_committed_current_execution_only() {
    let root = RunId::new("original-public-run");
    let mut harness = FailureHarness::with_setup(FailureSetup {
        point: FailurePoint::Output,
        permanent: true,
        lose_reads: true,
        report: None,
        public_root: Some(root.clone()),
    })
    .await;
    harness
        .ledger
        .inner
        .append(
            &harness.before.run_id,
            vec![RunEvent::RunTokenUsageObserved {
                usage: Some(
                    serde_json::from_value(json!({"inputTokens":17,"outputTokens":4}))
                        .assert_value(),
                ),
            }],
        )
        .await
        .assert_value();
    harness
        .controller
        .observability
        .refresh_runtime(&harness.before.run_id)
        .await;
    harness.release_fault();
    let native = harness.failed().await;
    let host = Arc::new(CommittedRecovery(StdMutex::new(BTreeMap::from([(
        root.clone(),
        native.run_id.clone(),
    )]))));
    harness.controller.allocator = host.clone();
    let dispatcher = Dispatcher::new(harness.controller.clone(), ConnectionContext::default());
    wire(
        &dispatcher,
        "initialize",
        json!({"protocolVersion":PROTOCOL_VERSION}),
    )
    .await;
    let attempts = harness.ledger.reads.attempts.load(Ordering::SeqCst);
    harness.ledger.reads.hold(true);
    let response = wire(&dispatcher, "run/status", json!({"runId":root})).await;
    let mut cached = openengine_cluster_server::ClusterBackend::run_status(
        &harness.controller,
        &ConnectionContext::default(),
        RunStatusParams::new(root.clone()),
    )
    .await
    .assert_value();
    let position = cached.at_cursor.clone();
    tokio::time::timeout(
        Duration::from_secs(2),
        crate::native_v2_target_authority::registered::Assignment::project_status(
            &harness.controller,
            &mut cached,
        ),
    )
    .await
    .assert_value()
    .assert_value();
    assert_eq!(cached.at_cursor, position);
    assert_eq!(response["result"]["runId"], json!(root), "{response}");
    assert_eq!(
        response["result"]["status"]["terminalResult"]["reason"],
        "runtime_failed"
    );
    assert_eq!(response["result"]["workspaceRecovery"]["recoverable"], true);
    assert_eq!(
        response["result"]["status"]["metadata"]["tokenUsage"]["inputTokens"],
        17
    );
    assert_eq!(
        response["result"]["status"]["metadata"]["tokenUsage"]["complete"],
        false
    );
    assert!(
        !response["result"]["workspaceRecovery"]["connectionRequirements"]
            .as_object()
            .assert_value()
            .is_empty()
    );
    assert!(!response.to_string().contains(native.run_id.as_str()));
    assert_eq!(
        harness.ledger.reads.attempts.load(Ordering::SeqCst),
        attempts
    );
    harness.ledger.reads.hold(false);

    // A private owner is never admitted as a public alias by the failure cache.
    let private = wire(&dispatcher, "run/status", json!({"runId":native.run_id})).await;
    assert!(private.get("error").is_some(), "{private}");
    // Nor may an uncommitted preparation, or an old failed worker after another handoff,
    // become the public current result merely because its status is cached.
    host.0.lock().assert_value().clear();
    assert!(
        wire(&dispatcher, "run/status", json!({"runId":root}))
            .await
            .get("error")
            .is_some()
    );
    host.0.lock().assert_value().extend([
        (root.clone(), native.run_id.clone()),
        (native.run_id, RunId::new("new-current-worker")),
    ]);
    assert!(
        wire(&dispatcher, "run/status", json!({"runId":root}))
            .await
            .get("error")
            .is_some()
    );
}
