//! Consuming-crate checks for trusted host APIs; public DTOs cannot supply these facts.
#[path = "native_v2_trusted_host/production_factory.rs"]
mod production_factory;

use std::{
    sync::{Arc, Mutex},
    collections::BTreeMap,
    time::Duration,
};
use async_trait::async_trait;
use openengine_cluster_protocol::*;
use serde_json::json;
use tokio::sync::watch;
use zeroshot_engine::{
    native_v2_platform::*,
    native_v2_admission::DeliveryPolicy,
    native_v2_contract::DeliveryCheckpoint,
    native_v2_runner::{NodeRunner, NodeRunRequest, NodeHandle, NodeRunnerError},
    native_v2_supervisor::{
        RunRuntimeExit,
        checkpoints::{RunCheckpointStore, CheckpointError},
    },
    native_v2_wait::WaitPolicy,
    full_v1_reducer::{DurableExecution, ExecutionBoundary},
    v2_run_ledger::{RunLedger, fake::FakeRunLedger},
};
struct Runner;
#[async_trait]
impl NodeRunner for Runner {
    async fn start(&self, _: NodeRunRequest) -> Result<NodeHandle, NodeRunnerError> {
        panic!("builtin-only fixture must not launch a worker")
    }
    async fn close_run(&self, _: &RunId) {}
}
struct Cleanup;
#[async_trait]
impl CapsuleCleanup for Cleanup {
    async fn destroy_or_confirm_absent(
        &self,
        _: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        Ok(CapsuleDestroyed::confirmed())
    }
}
struct Claim;
impl ExclusiveControllerClaim for Claim {}
struct Store;
#[async_trait]
impl RunCheckpointStore for Store {
    async fn enter(
        &self,
        _: &ExecutionBoundary,
        _: &[DurableExecution],
    ) -> Result<(), CheckpointError> {
        Ok(())
    }
    async fn finish(&self, _: &[DurableExecution]) -> Result<(), CheckpointError> {
        Ok(())
    }
    async fn suspend(
        &self,
        _: &[DurableExecution],
        _: &[RunVector],
    ) -> Result<(), CheckpointError> {
        Ok(())
    }
    async fn retain_delivery_state(&self, _: &DeliveryCheckpoint) -> Result<(), CheckpointError> {
        Ok(())
    }
    async fn delivery_state(&self) -> Result<Option<DeliveryCheckpoint>, CheckpointError> {
        Ok(None)
    }
}
struct Allocator {
    live: bool,
    loss: watch::Sender<bool>,
    links: Mutex<BTreeMap<RunId, RunId>>,
    admissions: Mutex<Vec<serde_json::Value>>,
}
impl Allocator {
    fn capsule(&self) -> AllocatedCapsule {
        let mut c =
            AllocatedCapsule::new(Arc::new(Runner), self.loss.subscribe(), Arc::new(Cleanup));
        c.checkpoints = Some(Arc::new(Store));
        c
    }
}
#[async_trait]
impl CapsuleAllocator for Allocator {
    fn supports_request_ask(&self) -> bool {
        true
    }
    fn suspension_policy(&self) -> Option<WaitPolicy> {
        Some(WaitPolicy {
            in_place_threshold: self.live.then_some(Duration::from_secs(60)),
            ..WaitPolicy::default()
        })
    }
    async fn claim_controller(
        &self,
        _: &RunId,
    ) -> Result<Arc<dyn ExclusiveControllerClaim>, ControllerClaimUnavailable> {
        Ok(Arc::new(Claim))
    }
    async fn allocate(
        &self,
        r: CapsuleAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, CapsuleAllocationUnavailable> {
        self.admissions.lock().unwrap().push(json!({"privateRunId":r.run_id,"publicRunId":r.admitted.public_run_id,"input":r.admitted.original_input}));
        Ok(self.capsule())
    }
    async fn destroy_or_confirm_absent(
        &self,
        _: &RunId,
        _: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        Ok(CapsuleDestroyed::confirmed())
    }
    async fn reserve_retained_workspace(
        &self,
        r: RetainedWorkspaceReservation<'_>,
    ) -> Result<(), RetainedAllocationUnavailable> {
        self.links
            .lock()
            .unwrap()
            .insert(r.source_run_id.clone(), r.run_id.clone());
        Ok(())
    }
    async fn allocate_from_retained(
        &self,
        _: RetainedAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, RetainedAllocationUnavailable> {
        Ok(self.capsule())
    }
    async fn workspace_recovery(&self, id: &RunId) -> WorkspaceRecovery {
        let l = self.links.lock().unwrap();
        WorkspaceRecovery {
            recoverable: !l.contains_key(id),
            successor_run_id: l.get(id).cloned(),
            resumed_from: l.iter().find_map(|(s, n)| (n == id).then(|| s.clone())),
            ..Default::default()
        }
    }
    async fn materialize_answer_files(&self, _: &RunId) -> Result<Vec<std::path::PathBuf>, String> {
        Ok(vec![])
    }
    async fn accept_answer_files(
        &self,
        r: zeroshot_engine::native_v2_files::inputs::InputAdmission<'_>,
    ) -> Result<zeroshot_engine::native_v2_files::inputs::FrozenFileInputs, String> {
        Ok(zeroshot_engine::native_v2_files::inputs::FrozenFileInputs {
            run_id: r.run_id.clone(),
            value: r.value.clone(),
            claim: None,
        })
    }
}

async fn fixture(
    live: bool,
) -> (
    NativeV2PlatformController,
    Arc<FakeRunLedger>,
    Arc<Allocator>,
) {
    let ledger = Arc::new(FakeRunLedger::new());
    let allocator = Arc::new(Allocator {
        live,
        loss: watch::channel(false).0,
        links: Default::default(),
        admissions: Default::default(),
    });
    let ctl = NativeV2PlatformController::new_with_delivery_policy(
        ledger.clone(),
        allocator.clone(),
        DeliveryPolicy::Optional,
    )
    .await
    .unwrap();
    (ctl, ledger, allocator)
}

fn submission(live: bool) -> RunSubmission {
    let state = json!({"kind":"record","fields":{
     "task":{"type":{"kind":"string"},"required":true},
     "text":{"type":{"kind":"string"},"required":true},
     "durationMs":{"type":{"kind":"integer"},"required":true}
    }});
    let question = json!({"kind":"verifier","name":"question","worker":"builtin.request.ask@1",
  "input":{"kind":"record","fields":{"text":{"type":{"kind":"string"},"required":true}}},
  "output":{"kind":"record","fields":{"document":{"type":{"kind":"filepath"},"required":true}}},
  "signals":{"decision":["approve","reject"]},
  "diagnostic":{"kind":"record","fields":{"message":{"type":{"kind":"string"},"required":true}}},
  "inputBindings":[{"target":["text"],"value":{"source":"state","path":["text"]}}],
  "writeBindings":[],"attempts":1,"timeoutMs":600000});
    let pending = if live {
        json!({"kind":"par","name":"parallel","state":state,
  "branches":[question,{"kind":"verifier","name":"timer","worker":"builtin.request.wait@1",
   "input":{"kind":"record","fields":{"durationMs":{"type":{"kind":"integer"},"required":false},"dueAt":{"type":{"kind":"string"},"required":false}}},
   "output":{"kind":"null"},"signals":{"wait":["elapsed"]},
   "diagnostic":{"kind":"record","fields":{"message":{"type":{"kind":"string"},"required":true}}},
   "inputBindings":[{"target":["durationMs"],"value":{"source":"state","path":["durationMs"]}}],
   "writeBindings":[],"attempts":1}],"join":{"kind":"all"},"promotedStatePaths":[]})
    } else {
        question
    };
    let mut nodes = json!({"question":{"kind":"request"}});
    if live {
        nodes["timer"] = json!({"kind":"request"});
    }
    serde_json::from_value(json!({"title":"Trusted host fixture",
  "graph":{"profile":"openengine.graph.full/v1","initialInput":state,
   "policy":{"policy":"policy.native-v2@1","default":"deny"},
   "root":{"kind":"seq","name":"run","state":state,"children":[pending,{"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}],"promotedStatePaths":[]}},
  "initialInput":{"task":"fixture","text":"Select a file","durationMs":5000},
  "runtime":{"harness":"codex","provider":"openai","size":"host",
   "activeMemory":{"repository":false,"graph":false},"globalAgents":{"postmortem":{"enabled":false}},"nodes":nodes},
  "source":{"repository":"owner/repo","branch":"main","revision":"1111111111111111111111111111111111111111"},
  "submissionKey":"host-fixture"})).unwrap()
}

fn original_answer() -> RequestAnswer {
    serde_json::from_value(json!({"signals":{"decision":"approve"},"output":{"document":{"kind":"staged","runId":"upload-namespace","operation":"answer"}}})).unwrap()
}
fn actor(subject: &str) -> VerifiedAnswerActor {
    VerifiedAnswerActor {
        answered_by: serde_json::from_value(json!({"kind":"person","displayName":"Alex Rivera"}))
            .unwrap(),
        subject: subject.into(),
    }
}

#[tokio::test]
async fn trusted_admission_preserves_public_origin_and_private_task_ownership() {
    let (ctl, ledger, allocator) = fixture(false).await;
    let private = RunId::new("private-task");
    let public = RunId::new("original-public-run");
    let submission = submission(false);
    let env = RunEnvironment::exact(&submission.runtime, None, Default::default()).unwrap();
    let request = RunSubmitParams {
        run_id: private.clone(),
        submission,
    };
    let origin = RunAdmissionOrigin {
        run_id: public.clone(),
        original_input: Some(json!({"task":"author-facing"})),
    };
    ctl.submit_hosted_with_exact_environment(
        (request.clone(), None, origin),
        env.clone(),
        RunSourceCredentials::default(),
    )
    .await
    .unwrap();
    let stored = ledger.get(&private).await.unwrap().unwrap();
    assert_eq!(stored.snapshot.run_id, private);
    assert_eq!(stored.admitted.public_run_id, Some(public.clone()));
    assert_eq!(
        stored.admitted.original_input,
        Some(json!({"task":"author-facing"}))
    );
    assert!(ledger.get(&public).await.unwrap().is_none());
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if !allocator.admissions.lock().unwrap().is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let retry = ctl
        .submit_hosted_with_exact_environment(
            (
                request,
                None,
                RunAdmissionOrigin {
                    run_id: RunId::new("replacement-origin"),
                    original_input: None,
                },
            ),
            env,
            RunSourceCredentials::default(),
        )
        .await
        .unwrap();
    assert!(retry.deduped);
    assert_eq!(retry.run_id, private);
    assert_eq!(
        allocator.admissions.lock().unwrap().as_slice(),
        &[json!({"privateRunId":private,"publicRunId":public,"input":{"task":"author-facing"}})]
    );
}

async fn answer_path(live: bool, public_run_id: Option<RunId>) {
    let (ctl, ledger, allocator) = fixture(live).await;
    let run = RunId::new("original-run");
    let submission = RunSubmitParams {
        run_id: run.clone(),
        submission: submission(live),
    };
    if let Some(public_run_id) = &public_run_id {
        let environment =
            RunEnvironment::exact(&submission.submission.runtime, None, Default::default())
                .unwrap();
        ctl.submit_hosted_with_exact_environment(
            (
                submission,
                None,
                RunAdmissionOrigin {
                    run_id: public_run_id.clone(),
                    original_input: None,
                },
            ),
            environment,
            RunSourceCredentials::default(),
        )
        .await
        .unwrap();
    } else {
        ctl.submit(submission).await.unwrap();
    }
    let request = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if !live {
                if let Some(RunSuspension::Request { request, .. }) =
                    ledger.get(&run).await.unwrap().unwrap().snapshot.suspension
                {
                    break *request;
                }
            } else if let Some(row) = ctl
                .inbox_list(InboxListParams::default())
                .await
                .unwrap()
                .requests
                .first()
            {
                let mut p = InboxShowParams::new(run.clone());
                p.request_id = Some(row.request_id.clone());
                break ctl.inbox_show(p).await.unwrap().request;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let original = original_answer();
    let mut params = RunResumeParams::new(run.clone());
    params.part_id = run.clone();
    params.successor_run_id = if live {
        run.clone()
    } else {
        RunId::new("private-successor")
    };
    params.from = Some(RunResumeFrom::Answer {
        request_id: Some(request.id.clone()),
        signals: original.signals.clone(),
        output: json!({"document":"/private/inputs/report.csv"}),
    });
    params.public_answer = Some(original.clone());
    params.answer_actor = Some(actor("winner"));
    // Invalid original values must fail before pinning or creating a continuation.
    let mut invalid = params.clone();
    invalid.public_answer.as_mut().unwrap().output = json!({"document":false});
    assert!(ctl.resume(invalid).await.is_err());
    assert!(allocator.links.lock().unwrap().is_empty());
    let receipt = ctl.resume(params.clone()).await.unwrap();
    // Host-level receipts retain private routing separately from the admitted public identity.
    assert_eq!(receipt.current_part_id, params.successor_run_id);
    let successor = ledger.get(&params.successor_run_id).await.unwrap().unwrap();
    let expected_public_run_id = Some(public_run_id.unwrap_or_else(|| run.clone()));
    assert_eq!(successor.snapshot.run_id, params.successor_run_id);
    assert_eq!(successor.admitted.public_run_id, expected_public_run_id);
    assert_eq!(successor.snapshot.public_run_id, expected_public_run_id);
    let detail = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let mut p = InboxShowParams::new(run.clone());
            p.request_id = Some(request.id.clone());
            let d = ctl.inbox_show(p).await.unwrap();
            if d.answer.is_some() {
                break d;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(detail.answer.as_ref(), Some(&original));
    assert_eq!(detail.answered_by, Some(actor("winner").answered_by));
    assert!(detail.answered_at.is_some());
    assert!(
        ctl.resume(params.clone()).await.is_ok(),
        "identical original selection must replay after materialization"
    );
    let mut foreign = params.clone();
    foreign.answer_actor = Some(actor("other-file-authority"));
    assert!(
        ctl.resume(foreign.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("different file authority")
    );
    let mut conflict = params.clone();
    conflict.public_answer.as_mut().unwrap().output["document"]["operation"] = json!("different");
    assert!(
        ctl.resume(conflict.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("different accepted answer")
    );
    let mut p = InboxShowParams::new(run);
    p.request_id = Some(request.id);
    assert_eq!(ctl.inbox_show(p.clone()).await.unwrap(), detail);
    assert_eq!(allocator.links.lock().unwrap().len(), usize::from(!live));
    if live {
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if ledger
                    .get(&params.run_id)
                    .await
                    .unwrap()
                    .unwrap()
                    .snapshot
                    .terminal
                    .is_some()
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        drop(ctl);
        let restarted = NativeV2PlatformController::new_with_delivery_policy(
            ledger.clone(),
            allocator.clone(),
            DeliveryPolicy::Optional,
        )
        .await
        .unwrap();
        let before = ledger
            .get(&params.run_id)
            .await
            .unwrap()
            .unwrap()
            .snapshot
            .cursor;
        let runs = ledger.list().await.unwrap().len();
        assert_eq!(restarted.resume(params.clone()).await.unwrap(), receipt);
        assert!(
            restarted
                .resume(foreign)
                .await
                .unwrap_err()
                .to_string()
                .contains("different file authority")
        );
        assert!(
            restarted
                .resume(conflict)
                .await
                .unwrap_err()
                .to_string()
                .contains("different accepted answer")
        );
        assert_eq!(restarted.inbox_show(p).await.unwrap(), detail);
        assert_eq!(
            ledger
                .get(&params.run_id)
                .await
                .unwrap()
                .unwrap()
                .snapshot
                .cursor,
            before
        );
        assert_eq!(ledger.list().await.unwrap().len(), runs);
        assert!(allocator.links.lock().unwrap().is_empty());
        assert_eq!(allocator.admissions.lock().unwrap().len(), 1);
    }
    let wire = serde_json::to_value(&params).unwrap();
    assert!(wire.get("answerActor").is_none() && wire.get("publicAnswer").is_none());
    for (key, value) in [
        ("answerActor", json!({"subject":"spoof"})),
        ("publicAnswer", json!({"signals":{},"output":{}})),
    ] {
        let mut spoof = wire.clone();
        spoof[key] = value;
        assert!(serde_json::from_value::<RunResumeParams>(spoof).is_err());
    }
}

#[tokio::test]
async fn suspended_trusted_answer_preserves_original_and_replays_winner() {
    answer_path(false, None).await;
}
#[tokio::test]
async fn live_trusted_answer_preserves_original_and_replays_winner() {
    answer_path(true, None).await;
}
#[tokio::test]
async fn suspended_hosted_answer_preserves_public_origin_and_replays_winner() {
    answer_path(false, Some(RunId::new("gateway-original-public-run"))).await;
}

#[test]
fn hosted_storage_can_validate_an_attested_continuation_from_a_consuming_crate() {
    use zeroshot_engine::native_v2_hosting::HostedRequestContinuation;
    let suspension:RunSuspension=serde_json::from_value(json!({"reason":"request","node":"question","createdAt":1000,
 "request":{"id":"question-id","text":"Select a file","signals":{"decision":["approve","reject"]},
 "output":{"kind":"record","fields":{"document":{"type":{"kind":"filepath"},"required":true}}},"expiresAt":2000}})).unwrap();
    let from = RunResumeFrom::Answer {
        request_id: Some(VectorId::new("question-id").unwrap()),
        signals: original_answer().signals,
        output: json!({"document":"/private/inputs/file"}),
    };
    assert!(
        HostedRequestContinuation::validate_attested(
            suspension.clone(),
            from.clone(),
            (original_answer(), actor("winner")),
            UnixTimestampMillis::new(1500).unwrap()
        )
        .is_ok()
    );
    let mut invalid = original_answer();
    invalid.output = json!({"document":false});
    assert!(
        HostedRequestContinuation::validate_attested(
            suspension.clone(),
            from.clone(),
            (invalid, actor("winner")),
            UnixTimestampMillis::new(1500).unwrap()
        )
        .is_err()
    );
    assert!(
        HostedRequestContinuation::validate_attested(
            suspension,
            from,
            (original_answer(), actor("winner")),
            UnixTimestampMillis::new(2000).unwrap()
        )
        .unwrap_err()
        .contains("expired")
    );
}
