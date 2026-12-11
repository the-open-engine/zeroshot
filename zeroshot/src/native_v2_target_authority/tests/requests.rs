use super::*;
use crate::native_v2_admission::{DeliveryPolicy, NativeV2Admission};
use crate::native_v2_contract::{ExecutionId, ExecutionRef, NodeInstanceId};
use crate::v2_run_ledger::{CreateRun, RunEvent, RunLedger};
use openengine_cluster_protocol::{
    InboxListParams, NodeName, PositiveInteger, RequestState, RunStatusParams, RunSuspension,
    RunVector, RunVectorContent, Sha256Digest, UnixTimestampMillis, WorkspaceRecovery,
};

#[derive(Default)]
struct RequestAllocator {
    claims: std::sync::Mutex<BTreeMap<RunId, RunId>>,
    files: Option<crate::native_v2_files::WorkspaceFiles>,
    clock: Option<Arc<std::sync::atomic::AtomicU64>>,
    refuse_claim: std::sync::atomic::AtomicBool,
    rollback: Option<Arc<request_files::AnswerRollback>>,
}
#[async_trait]
impl CapsuleAllocator for RequestAllocator {
    fn supports_request_ask(&self) -> bool {
        true
    }
    fn suspension_policy(&self) -> Option<crate::native_v2_wait::WaitPolicy> {
        let clock = self.clock.clone();
        Some(crate::native_v2_wait::WaitPolicy {
            wall_clock: Arc::new(move || {
                clock
                    .as_ref()
                    .map_or_else(crate::native_v2_runner::current_timestamp, |clock| {
                        UnixTimestampMillis::new(clock.load(std::sync::atomic::Ordering::SeqCst))
                            .unwrap()
                    })
            }),
            ..Default::default()
        })
    }
    async fn accept_answer_files(
        &self,
        request: crate::native_v2_files::inputs::InputAdmission<'_>,
    ) -> Result<crate::native_v2_files::inputs::FrozenFileInputs, String> {
        match &self.files {
            Some(files) => files
                .freeze_answer_inputs(request)
                .map_err(|error| error.to_string()),
            None => Ok(crate::native_v2_files::inputs::FrozenFileInputs {
                run_id: request.run_id.clone(),
                value: request.value.clone(),
                claim: None,
            }),
        }
    }
    async fn release_answer_uploads(
        &self,
        schema: &openengine_cluster_protocol::PayloadType,
        value: &Value,
    ) {
        if let Some(files) = &self.files {
            files.release_staged_inputs(schema, value).unwrap();
        }
    }
    async fn release_unadmitted_answer(
        &self,
        claim: &crate::native_v2_files::inputs::FileInputClaim,
    ) {
        if let Some(rollback) = &self.rollback {
            rollback.entered.notify_one();
            rollback.proceed.notified().await;
        }
        if let Some(files) = &self.files {
            files.release_file_input_claim(claim).unwrap();
        }
    }
    async fn claim_controller(
        &self,
        run: &RunId,
    ) -> Result<Arc<dyn ExclusiveControllerClaim>, ControllerClaimUnavailable> {
        if self
            .refuse_claim
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(ControllerClaimUnavailable);
        }
        NoAllocation.claim_controller(run).await
    }
    async fn allocate(
        &self,
        request: crate::native_v2_platform::CapsuleAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, CapsuleAllocationUnavailable> {
        NoAllocation.allocate(request).await
    }
    async fn destroy_or_confirm_absent(
        &self,
        run: &RunId,
        exit: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        NoAllocation.destroy_or_confirm_absent(run, exit).await
    }
    async fn workspace_recovery(&self, run: &RunId) -> WorkspaceRecovery {
        let claims = self.claims.lock().assert_value();
        let successor = claims.get(run).cloned();
        let parent = claims
            .iter()
            .find(|(_, child)| *child == run)
            .map(|(source, _)| source.clone());
        WorkspaceRecovery {
            recoverable: successor.is_none(),
            successor_run_id: successor,
            resumed_from: parent,
            ..Default::default()
        }
    }
    async fn reserve_retained_workspace(
        &self,
        request: crate::native_v2_platform::RetainedWorkspaceReservation<'_>,
    ) -> Result<(), crate::native_v2_platform::RetainedAllocationUnavailable> {
        let mut claims = self.claims.lock().assert_value();
        if claims
            .insert(request.source_run_id.clone(), request.run_id.clone())
            .is_some()
        {
            return Err(CapsuleAllocationUnavailable::Runtime.into());
        }
        Ok(())
    }
}
struct RequestFactory {
    ledger: Arc<FakeRunLedger>,
    allocator: Arc<RequestAllocator>,
}
#[async_trait]
impl TargetControllerFactory for RequestFactory {
    fn supports_request_ask(&self) -> bool {
        true
    }
    fn supports_run_suspension(&self) -> bool {
        true
    }
    fn supports_workspace_recovery(&self) -> bool {
        true
    }
    fn run_sizes(&self) -> Option<openengine_cluster_protocol::TargetRunSizesDiscovery> {
        Some(fixture_run_sizes())
    }
    async fn create(&self) -> Result<Arc<NativeV2PlatformController>, TargetAuthorityError> {
        NativeV2PlatformController::new_with_delivery_policy(
            self.ledger.clone(),
            self.allocator.clone(),
            DeliveryPolicy::Optional,
        )
        .await
        .map(Arc::new)
        .map_err(|error| TargetAuthorityError::unavailable(error.to_string()))
    }
    async fn submit(
        &self,
        _: &NativeV2PlatformController,
        _: TargetRunRequest,
    ) -> Result<TargetRunReceipt, TargetAuthorityError> {
        Err(TargetAuthorityError::invalid("fixture only resumes"))
    }
}
pub(super) async fn seed(ledger: &FakeRunLedger, index: u8, expired: bool) -> RunId {
    seed_with_output(ledger, index, expired, json!({"kind":"record","fields":{}})).await
}
async fn seed_with_output(
    ledger: &FakeRunLedger,
    index: u8,
    expired: bool,
    output: Value,
) -> RunId {
    let id = RunId::new(format!("018f5e78-7f95-7c22-8d98-3f15af20c9{index:02}"));
    let mut submission = request().submission;
    submission.graph = serde_json::from_value(json!({
        "profile": "openengine.graph.full/v1",
        "initialInput": {
            "kind": "record",
            "fields": {"text": {"required": true, "type": {"kind": "string"}}}
        },
        "policy": {"policy": "policy.native-v2@1", "default": "deny"},
        "root": {
            "kind": "seq",
            "name": "root",
            "state": {
                "kind": "record",
                "fields": {"text": {"required": true, "type": {"kind": "string"}}}
            },
            "children": [
                {
                    "kind": "verifier",
                    "name": "approval",
                    "worker": crate::native_v2_request::ASK_WORKER_REF,
                    "input": crate::native_v2_request::input_schema().assert_value(),
                    "output": output,
                    "signals": {"decision": ["approved", "rejected"]},
                    "diagnostic": crate::native_v2_wait::diagnostic_schema().assert_value(),
                    "inputBindings": [{
                        "target": ["text"],
                        "value": {"source": "state", "path": ["text"]}
                    }],
                    "writeBindings": [],
                    "attempts": 1
                },
                {"kind": "succeed", "name": "done", "output": {"kind": "null"}, "bindings": []}
            ],
            "promotedStatePaths": []
        }
    }))
    .assert_value();
    submission.initial_input = json!({"text":"Approve?"});
    submission.runtime=serde_json::from_value(json!({"harness":"codex","provider":"openai","size":"small","nodes":{"approval":{"kind":"request"}}})).assert_value();
    let admitted = NativeV2Admission
        .admit_with_policy(submission, DeliveryPolicy::Optional)
        .await
        .assert_value();
    ledger
        .create_or_get(CreateRun {
            run_id: id.clone(),
            submission_key: IdempotencyKey::new(format!("request-{index}")).assert_value(),
            submission_digest: Sha256Digest::new("a".repeat(64)).assert_value(),
            admitted,
        })
        .await
        .assert_value();
    let suspension:RunSuspension=serde_json::from_value(json!({"reason":"request","node":"approval","createdAt":1000,"request":{"id":format!("question-{index}"),"text":"Approve?","signals":{"decision":["approved","rejected"]},"output":output,"expiresAt":if expired {1001} else {UnixTimestampMillis::new(openengine_cluster_protocol::MAX_SAFE_GENERATION).assert_value().get()}}})).assert_value();
    let RunSuspension::Request {
        request: question, ..
    } = &suspension
    else {
        unreachable!()
    };
    let reference = ExecutionRef {
        run_id: id.clone(),
        node: NodeName::new("approval").assert_value(),
        node_instance: NodeInstanceId::new(1).assert_value(),
        execution: ExecutionId::new(1).assert_value(),
    };
    ledger
        .append(
            &id,
            vec![
                RunEvent::RunStarted,
                RunEvent::NodeStarted {
                    reference: reference.clone(),
                    occurrence: crate::full_v1_reducer::StructuralOccurrence {
                        node: reference.node.clone(),
                        map_indices: vec![],
                    },
                    attempt: PositiveInteger::new(1).assert_value(),
                    input: json!({"text":"Approve?"}),
                },
                RunEvent::RequestDeferred { reference },
                RunEvent::Vector {
                    vector: RunVector {
                        id: question.id.clone(),
                        run_id: id.clone(),
                        created_at: UnixTimestampMillis::new(1000).assert_value(),
                        content: RunVectorContent::Request {
                            artifacts: Default::default(),
                            node: NodeName::new("approval").assert_value(),
                            text: question.text.clone(),
                            signals: question.signals.clone(),
                            output: question.output.clone(),
                            expires_at: question.expires_at,
                        },
                    },
                },
                RunEvent::Suspended { suspension },
            ],
        )
        .await
        .assert_value();
    id
}
#[tokio::test]
async fn direct_request_discovery_inbox_and_expiry_resume_use_the_controller_ledger() {
    let ledger = Arc::new(FakeRunLedger::new());
    let mut ids = vec![];
    for index in 1..=3 {
        ids.push(seed(&ledger, index, index == 3).await);
    }
    let factory = Arc::new(RequestFactory {
        ledger: ledger.clone(),
        allocator: Arc::new(RequestAllocator::default()),
    });
    let (address, endpoint, task) = direct_test_server(factory).await;
    let discovery = http(address, TestHttpRequest::empty("GET", DISCOVERY_PATH, None)).await;
    assert_eq!(
        serde_json::from_slice::<Value>(&discovery.body).assert_value()["extensions"]["request_ask"]
            ["kind"],
        "openengine.request-ask/v1"
    );
    let client = connect_client(&endpoint, None).await;
    let page = client
        .inbox_list(InboxListParams {
            include_request_ids: true,
            after: None,
            limit: Some(2),
        })
        .await
        .assert_value();
    assert_eq!(page.requests.len(), 2);
    assert_eq!(page.next_after, Some(ids[1].clone()));
    let page = client
        .inbox_list(InboxListParams {
            include_request_ids: true,
            after: page.next_after,
            limit: Some(2),
        })
        .await
        .assert_value();
    assert_eq!(page.requests[0].state, RequestState::Expired);
    let show = client
        .inbox_show(RunStatusParams::new(ids[2].clone()))
        .await
        .assert_value();
    assert_eq!(show.request.text, "Approve?");
    let params = RunResumeParams {
        discard_workspace_changes: None,
        runtime: None,
        part_id: ids[2].clone(),
        run_id: ids[2].clone(),
        successor_run_id: other_run_id(),
        from: Some(
            serde_json::from_value(
                json!({"kind":"answer","signals":{"decision":"approved"},"output":{}}),
            )
            .assert_value(),
        ),
        connections: Default::default(),
        connection_resolver: None,
        github_token: None,
        git_credentials: None,
        commit_identity: None,
        answer_vector_id: None,
        commit_co_author: None,
    };
    assert!(
        client
            .run_resume(params.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("expired")
    );
    let show = client
        .inbox_show(RunStatusParams::new(ids[2].clone()))
        .await
        .assert_value();
    assert_eq!(show.successor_run_id, Some(other_run_id()));
    assert_eq!(show.state, RequestState::Expired);
    assert_logical_run(&client, &ids[2], params).await;
    assert_eq!(ledger.list().await.assert_value().len(), 4);
    task.abort();
}

async fn assert_logical_run(
    client: &ClusterClient<DialedWebSocketTransport>,
    root: &RunId,
    params: RunResumeParams,
) {
    let stale_force = openengine_cluster_protocol::RunForceParams {
        run_id: root.clone(),
        part_id: Some(root.clone()),
    };
    for error in [
        client.run_resume(params).await.unwrap_err(),
        client.run_force(stale_force).await.unwrap_err(),
    ] {
        let (code, details) = match error {
            openengine_cluster_client::ClientError::Rpc(error) => {
                let data = error.data.assert_value();
                (data.code, data.details)
            }
            openengine_cluster_client::ClientError::Backend(error) => (error.code, error.details),
            other => panic!("expected a remote conflict, got {other}"),
        };
        assert_eq!(code, openengine_cluster_protocol::RUN_CONFLICT);
        assert_eq!(
            details.assert_value()["currentPartId"],
            json!(other_run_id())
        );
    }
    let rows = client
        .run_list(openengine_cluster_protocol::RunListParams {})
        .await
        .assert_value()
        .runs;
    assert_eq!(rows.len(), 3);
    let resumed = rows.iter().find(|row| row.run_id == *root).assert_value();
    assert_eq!(resumed.current_part_id, other_run_id());
    let original = client
        .run_status(RunStatusParams {
            run_id: root.clone(),
            part_id: Some(root.clone()),
        })
        .await
        .assert_value();
    assert!(matches!(
        original.status,
        openengine_cluster_protocol::RunStatus::Suspended { .. }
    ));
    assert_eq!(original.current_part_id, other_run_id());
    assert_eq!(original.part_id, *root);
}

#[tokio::test]
async fn an_earlier_question_bookmark_finds_the_new_question_and_keeps_both_vector_addresses() {
    use openengine_cluster_protocol::{RunVectorParams, RunVectorsParams};

    let ledger = Arc::new(FakeRunLedger::new());
    let root = seed(&ledger, 1, false).await;
    let child = seed(&ledger, 2, false).await;
    let unrelated = seed(&ledger, 3, false).await;
    let allocator = Arc::new(RequestAllocator::default());
    allocator
        .claims
        .lock()
        .assert_value()
        .insert(root.clone(), child.clone());
    let factory = Arc::new(RequestFactory { ledger, allocator });
    let (_, endpoint, server) = direct_test_server(factory).await;
    let client = connect_client(&endpoint, None).await;

    for alias in [&root, &child] {
        let latest = client
            .inbox_show(RunStatusParams::new(alias.clone()))
            .await
            .assert_value();
        assert_eq!((&latest.run_id, &latest.part_id), (&root, &child));
        assert_eq!(latest.request.id.as_str(), "question-2");

        for part in [&root, &child] {
            let exact = RunStatusParams {
                run_id: alias.clone(),
                part_id: Some(part.clone()),
            };
            let question = client.inbox_show(exact).await.assert_value();
            assert_eq!((&question.run_id, &question.part_id), (&root, part));
            let vectors = client
                .run_vectors(RunVectorsParams {
                    run_id: alias.clone(),
                    part_id: Some(part.clone()),
                    after: None,
                    limit: None,
                })
                .await
                .assert_value();
            assert_eq!((&vectors.run_id, &vectors.part_id), (&root, part));
            let recorded = vectors
                .vectors
                .iter()
                .find(|item| item.id == question.request.id)
                .assert_value();
            assert_eq!((&recorded.run_id, &recorded.part_id), (&root, part));
            let event = client
                .run_vector(RunVectorParams {
                    run_id: alias.clone(),
                    part_id: Some(part.clone()),
                    id: recorded.id.clone(),
                })
                .await
                .assert_value();
            assert_eq!((&event.run_id, &event.part_id), (&root, part));
        }
    }
    let foreign = RunStatusParams {
        run_id: root.clone(),
        part_id: Some(unrelated.clone()),
    };
    assert!(client.inbox_show(foreign.clone()).await.is_err());
    assert!(client.run_status(foreign).await.is_err());
    let other = client
        .inbox_show(RunStatusParams::new(unrelated.clone()))
        .await
        .assert_value();
    assert_eq!(other.run_id, unrelated);
    assert_eq!(other.request.id.as_str(), "question-3");
    server.abort();
}

#[path = "request_files.rs"]
mod request_files;
