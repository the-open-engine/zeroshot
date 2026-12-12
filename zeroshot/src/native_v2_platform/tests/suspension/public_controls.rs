use super::*;
use openengine_cluster_server::Dispatcher;
use std::sync::atomic::AtomicBool;

/// Committed lineage and a provisional workspace claim can advance independently.
struct ControlHost {
    root: RunId,
    child: RunId,
    linked: AtomicBool,
    committed: AtomicBool,
    gate: AtomicBool,
    captured: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

#[async_trait]
impl CapsuleAllocator for ControlHost {
    async fn claim_controller(
        &self,
        _: &RunId,
    ) -> Result<Arc<dyn ExclusiveControllerClaim>, ControllerClaimUnavailable> {
        Err(ControllerClaimUnavailable)
    }

    async fn allocate(
        &self,
        _: CapsuleAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, CapsuleAllocationUnavailable> {
        panic!("retained control reads cannot start work")
    }

    async fn destroy_or_confirm_absent(
        &self,
        _: &RunId,
        _: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        Ok(CapsuleDestroyed::confirmed())
    }

    async fn workspace_recovery(&self, id: &RunId) -> WorkspaceRecovery {
        if !self.linked.load(Ordering::SeqCst) {
            return Default::default();
        }
        WorkspaceRecovery {
            resumed_from: (id == &self.child).then(|| self.root.clone()),
            successor_run_id: (id == &self.root).then(|| self.child.clone()),
            ..Default::default()
        }
    }

    async fn committed_recovery(&self, id: &RunId) -> WorkspaceRecovery {
        if !self.committed.load(Ordering::SeqCst) {
            return Default::default();
        }
        let observed = self.workspace_recovery(id).await;
        if id == &self.root && self.gate.swap(false, Ordering::SeqCst) {
            self.captured.notify_one();
            self.release.notified().await;
        }
        observed
    }
}

async fn wire(
    dispatcher: &Dispatcher<NativeV2PlatformController>,
    method: &str,
    params: Value,
) -> Value {
    serde_json::from_str(
        &dispatcher
            .dispatch(
                &json!({
                    "jsonrpc":"2.0", "id":1, "method":method, "params":params,
                })
                .to_string(),
            )
            .await,
    )
    .assert_value()
}

async fn fixture() -> (
    Arc<NativeV2PlatformController>,
    Arc<ControlHost>,
    Dispatcher<NativeV2PlatformController>,
) {
    let ledger = Arc::new(FakeRunLedger::default());
    let root = RunId::new(uuid::Uuid::now_v7().to_string());
    let child = RunId::new(uuid::Uuid::now_v7().to_string());
    for (index, id) in [&root, &child].into_iter().enumerate() {
        let mut request = request_with_key(Value::Null, &format!("retained-control-{index}"));
        request.run_id = id.clone();
        persist_request(ledger.as_ref(), &request).await;
        let mut events = vec![RunEvent::RunStarted];
        if id == &child {
            events.push(
                crate::v2_run_ledger::vector_event(
                    id,
                    RunVectorContent::Continuation {
                        resumed_from: root.clone(),
                        checkpoint_id: None,
                        history_through: None,
                    },
                )
                .assert_value(),
            );
            // A retained released publication still uses its private producing owner and path.
            events.push(RunEvent::FinalArtifactsPublished {
                artifacts: serde_json::from_value(json!({"report":{
                    "kind":"managed", "target":"fixture", "address":{
                        "scope":{"kind":"run","runId":child}, "path":"final/report/report.txt"
                    }
                }}))
                .assert_value(),
            });
        }
        let result = TerminalResult::Succeeded {
            output: Value::Null,
        };
        events.push(RunEvent::PrimaryGraphCompleted {
            result: result.clone(),
            auxiliary_pending: false,
            delivery_execution: None,
        });
        events.push(RunEvent::Terminal { result });
        ledger.append(id, events).await.assert_value();
    }
    let host = Arc::new(ControlHost {
        root,
        child,
        linked: AtomicBool::new(true),
        committed: AtomicBool::new(true),
        gate: AtomicBool::new(false),
        captured: Default::default(),
        release: Default::default(),
    });
    let controller = Arc::new(
        NativeV2PlatformController::new_with_delivery_policy(
            ledger,
            host.clone(),
            DeliveryPolicy::Optional,
        )
        .await
        .assert_value(),
    );
    let dispatcher = Dispatcher::from_shared(controller.clone(), ConnectionContext::default());
    let initialized = wire(
        &dispatcher,
        "initialize",
        json!({
            "protocolVersion":openengine_cluster_protocol::PROTOCOL_VERSION,
        }),
    )
    .await;
    assert!(initialized.get("error").is_none(), "{initialized}");
    (controller, host, dispatcher)
}

#[tokio::test]
async fn force_projects_retained_successor_publications_like_status() {
    let (_, host, dispatcher) = fixture().await;
    let status = wire(&dispatcher, "run/status", json!({"runId":host.root})).await;
    let force = wire(&dispatcher, "run/force", json!({"runId":host.root})).await;
    let pointer = "/result/status/metadata/artifacts/report";
    let publication = force.pointer(pointer).unwrap();
    assert_eq!(publication, status.pointer(pointer).unwrap());
    assert_eq!(publication["address"]["scope"]["runId"], host.root.as_str());
    assert_ne!(publication["address"]["path"], "final/report/report.txt");
    assert!(!force.to_string().contains(host.child.as_str()), "{force}");
}

#[tokio::test]
async fn steer_handoff_and_provisional_claim_refuse_without_private_identifiers() {
    let (controller, host, dispatcher) = fixture().await;
    let before = controller
        .ledger
        .get(&host.root)
        .await
        .assert_value()
        .unwrap()
        .snapshot
        .cursor;
    // Pause after the public read selected the old head, then commit the handoff.
    host.linked.store(false, Ordering::SeqCst);
    host.gate.store(true, Ordering::SeqCst);
    let copy = dispatcher.clone();
    let params = json!({"runId":host.root,"text":"keep working","mode":"standing"});
    let attempted = params.clone();
    let task = tokio::spawn(async move { wire(&copy, "run/steer", attempted).await });
    tokio::time::timeout(Duration::from_secs(5), host.captured.notified())
        .await
        .assert_value();
    host.linked.store(true, Ordering::SeqCst);
    host.release.notify_one();
    let handoff = task.await.assert_value();
    assert_eq!(
        handoff["error"]["message"],
        "Run state changed; refresh the run before acting"
    );
    assert!(
        !handoff.to_string().contains(host.child.as_str()),
        "{handoff}"
    );
    // A workspace reservation fences the source even before committed lineage advances.
    host.committed.store(false, Ordering::SeqCst);
    let provisional = wire(&dispatcher, "run/steer", params.clone()).await;
    assert_eq!(provisional["error"], handoff["error"]);
    assert!(
        !provisional.to_string().contains(host.child.as_str()),
        "{provisional}"
    );
    let mut guarded: openengine_cluster_protocol::RunSteerParams =
        serde_json::from_value(params).assert_value();
    guarded.part_id = Some(host.root.clone());
    assert!(matches!(
        controller.steer(guarded).await,
        Err(NativeV2PlatformError::StalePart(_))
    ));
    assert_eq!(
        controller
            .ledger
            .get(&host.root)
            .await
            .assert_value()
            .unwrap()
            .snapshot
            .cursor,
        before
    );
}
