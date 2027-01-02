//! Exercise the authenticated protocol at the controller boundary with the real
//! reducer, durable ledger events, retained ownership and supervisor.
use super::*;
use openengine_cluster_protocol::{
    RegisteredRecovery as Command, RegisteredRecoveryReply as Reply, RegisteredWorkflowState,
    RegisteredDecision, RequestResolution, RequestAnswer, AcceptedRequestAnswer, AnsweredBy,
};

fn id() -> RunId {
    RunId::new(uuid::Uuid::now_v7().to_string())
}

async fn controller(driver: Arc<FakeDriver>) -> NativeV2PlatformController {
    let (ledger, _, runtime) = runtime_parts(driver);
    let mut allocator = SuspensionAllocator::new(runtime);
    allocator.policy.in_place_threshold = Some(Duration::ZERO);
    allocator.store = Arc::new(SuspensionStore {
        registered: true,
        retained_ledger: true,
        ..Default::default()
    });
    NativeV2PlatformController::new_with_delivery_policy(
        ledger,
        Arc::new(allocator),
        DeliveryPolicy::Optional,
    )
    .await
    .unwrap()
}

async fn workflow(c: &NativeV2PlatformController, command: Command) -> RegisteredWorkflowState {
    let reply = c
        .registered_command(command)
        .await
        .expect("registered control");
    let Reply::Workflow(state) = reply else {
        panic!("expected workflow, got {reply:?}");
    };
    state
}

async fn park(
    c: &NativeV2PlatformController,
    mut request: RunSubmitParams,
) -> RegisteredWorkflowState {
    let run = id();
    request.run_id = run.clone();
    c.registered.stage(&run, None).unwrap();
    submit_test_request(c, request).await.expect("submission");
    let observe = || Command::Workflow {
        run_id: run.clone(),
        part: run.clone(),
    };
    assert!(workflow(c, observe()).await.entry.is_none());
    workflow(
        c,
        Command::Activate {
            run_id: run.clone(),
            part: run.clone(),
        },
    )
    .await;
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let state = workflow(c, observe()).await;
            if state.parked {
                return state;
            }
            if let Some(entry) = state.entry {
                // Simulate a lost reply. Deliberately use a very different clock.
                for _ in 0..2 {
                    workflow(
                        c,
                        Command::Stamp {
                            run_id: run.clone(),
                            part: run.clone(),
                            entry: entry.clone(),
                            entered_at: UnixTimestampMillis::new(10_000).unwrap(),
                        },
                    )
                    .await;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("durable park")
}

fn answer(hold: &RunSuspension, sequence: u64) -> RegisteredDecision {
    let RunSuspension::Request {
        request,
        created_at,
        ..
    } = hold
    else {
        panic!()
    };
    assert_eq!(created_at.get(), 10_000);
    let answer = RequestAnswer {
        signals: serde_json::from_value(json!({"decision":"approved"})).unwrap(),
        output: json!({}),
    };
    RegisteredDecision {
        sequence,
        resolution: Some(RequestResolution::Answer {
            request_id: Some(request.id.clone()),
            answer_vector_id: Some(
                openengine_cluster_protocol::VectorId::new(uuid::Uuid::now_v7().to_string())
                    .unwrap(),
            ),
            accepted: Some(Box::new(AcceptedRequestAnswer {
                answer: answer.clone(),
                answered_by: AnsweredBy::unknown(),
                answered_at: UnixTimestampMillis::new(10_001).unwrap(),
                subject: None,
            })),
            answer,
        }),
        inbox: None,
        revoked: false,
    }
}

async fn wake(
    c: &NativeV2PlatformController,
    state: &RegisteredWorkflowState,
    decisions: Vec<RegisteredDecision>,
) -> RunId {
    let successor = id();
    let mut params = resume_params(&state.run_id);
    let command = |params| Command::Wake {
        previous: state.part.clone(),
        successor: successor.clone(),
        params: Box::new(params),
        upstream_proxy: None,
        decisions: decisions.clone(),
    };
    assert_eq!(
        c.registered_command(command(params.clone())).await.unwrap(),
        Reply::Refused,
        "missing cursor"
    );
    params.if_revision = Some(state.cursor.clone());
    for _ in 0..2 {
        assert_eq!(
            c.registered_command(command(params.clone())).await.unwrap(),
            Reply::Accepted {
                successor: successor.clone()
            }
        );
    }
    let staged = workflow(
        c,
        Command::Workflow {
            run_id: state.run_id.clone(),
            part: successor.clone(),
        },
    )
    .await;
    assert_eq!(staged.applied, decisions.last().map_or(0, |d| d.sequence));
    successor
}

async fn activate(c: &NativeV2PlatformController, run: &RunId, part: &RunId) {
    for _ in 0..2 {
        workflow(
            c,
            Command::Activate {
                run_id: run.clone(),
                part: part.clone(),
            },
        )
        .await;
    }
}

async fn finish_wake(c: &NativeV2PlatformController, root: &RunId, successor: &RunId) {
    activate(c, root, successor).await;
    assert!(matches!(
        terminal(c, successor).await,
        TerminalResult::Succeeded { .. }
    ));
}

#[tokio::test]
async fn registered_clock_stamps_and_gated_wake() {
    let driver = Arc::new(FakeDriver::new(Behavior::Complete));
    let c = controller(driver.clone()).await;
    let state = park(&c, requests::ask_request()).await;
    assert_eq!(state.holds.len(), 1);
    let successor = wake(&c, &state, vec![answer(&state.holds[0], 1)]).await;
    assert_eq!(driver.starts.load(Ordering::SeqCst), 0);
    finish_wake(&c, &state.run_id, &successor).await;
    assert_eq!(driver.starts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn registered_answer_replay_with_runnable_sibling() {
    let driver = Arc::new(FakeDriver::new(Behavior::Hang));
    let c = controller(driver.clone()).await;
    let state = park(&c, branches::mapped_request()).await;
    assert_eq!(state.holds.len(), 2);
    let first = answer(&state.holds[0], 1);
    let second = answer(&state.holds[1], 2);
    let successor = wake(&c, &state, vec![first.clone()]).await;
    activate(&c, &state.run_id, &successor).await;
    tokio::time::timeout(Duration::from_secs(5), driver.wait_started())
        .await
        .unwrap();
    let decide = |decisions| Command::Decide {
        run_id: state.run_id.clone(),
        part: successor.clone(),
        decisions,
    };
    let mut gap = second.clone();
    gap.sequence = 3;
    assert!(c.registered_command(decide(vec![gap])).await.is_err());
    for _ in 0..2 {
        let current = workflow(&c, decide(vec![first.clone(), second.clone()])).await;
        assert_eq!(current.applied, 2);
        assert!(current.holds.is_empty());
    }
    driver.release_workers.send_replace(true);
    assert!(matches!(
        terminal(&c, &successor).await,
        TerminalResult::Succeeded { .. }
    ));
    assert_eq!(driver.starts.load(Ordering::SeqCst), 2);
}

fn inbox_node(node: &mut Value) {
    use crate::native_v2_request::inbox;
    node["worker"] = json!(inbox::INBOX_WORKER_REF);
    node["input"] = json!(inbox::input_schema().unwrap());
    node["output"] = json!(inbox::output_schema().unwrap());
    node["signals"] = json!(inbox::signal_labels().unwrap());
    node["inputBindings"] = json!([]);
}

#[tokio::test]
async fn registered_inbox_is_matched_by_occurrence() {
    let c = controller(Arc::new(FakeDriver::new(Behavior::Complete))).await;
    let mut request = wait_request();
    let mut graph = serde_json::to_value(&request.submission.graph).unwrap();
    inbox_node(&mut graph["root"]["children"][0]);
    request.submission.graph = serde_json::from_value(graph).unwrap();
    let state = park(&c, request).await;
    let frontier = state.inbox.as_ref().unwrap();
    let occurrence = &frontier["activeHolds"][0]["occurrenceId"];
    assert!(occurrence.is_string());
    let decision = RegisteredDecision {
        sequence: 1,
        resolution: None,
        revoked: false,
        inbox: Some(json!({
            "acceptedCut":frontier["ledgerCut"],"outcomes":[{"occurrenceId":occurrence,"status":"received","runId":id(),"requestId":"some-request"}]
        })),
    };
    let successor = wake(&c, &state, vec![decision]).await;
    finish_wake(&c, &state.run_id, &successor).await;
    let after = workflow(
        &c,
        Command::Workflow {
            run_id: state.run_id,
            part: successor,
        },
    )
    .await;
    assert_eq!(after.inbox.unwrap()["activeHolds"], json!([]));
}

#[tokio::test]
async fn registered_timer_is_measured_by_platform() {
    let c = controller(Arc::new(FakeDriver::new(Behavior::Complete))).await;
    let state = park(&c, wait_request()).await;
    assert_eq!(state.holds[0].due_at().unwrap().get(), 7_210_000);
    let successor = wake(&c, &state, vec![]).await;
    finish_wake(&c, &state.run_id, &successor).await;
}

fn mapped_inbox() -> RunSubmitParams {
    let mut request = branches::mapped_request();
    let mut graph = serde_json::to_value(&request.submission.graph).unwrap();
    inbox_node(&mut graph["root"]["children"][0]["branches"][0]["body"]["children"][0]);
    request.submission.graph = serde_json::from_value(graph).unwrap();
    request
}

#[tokio::test]
async fn registered_inbox_selection_survives_a_new_sibling_and_a_handoff() {
    let c = controller(Arc::new(FakeDriver::new(Behavior::Complete))).await;
    let state = park(&c, mapped_inbox()).await;
    let frontier = state.inbox.as_ref().unwrap();
    let holds = frontier["activeHolds"].as_array().unwrap();
    assert_eq!(holds.len(), 2);
    let cut = frontier["ledgerCut"].as_u64().unwrap();
    // The first occurrence was selected before the second was published.
    // The successor restores both and receives the two selections in order.
    let selection = |i: usize| RegisteredDecision {
        sequence: (i + 1) as u64,
        resolution: None,
        revoked: false,
        inbox: Some(json!({
            "acceptedCut":cut - 1 + i as u64,
            "outcomes":[{
                "occurrenceId":holds[i]["occurrenceId"],"status":"received",
                "runId":id(),"requestId":"some-request"
            }]
        })),
    };
    let snapshot = c.ledger.get(&state.part).await.unwrap().unwrap().snapshot;
    let mut foreign = selection(0).inbox.unwrap();
    foreign["outcomes"][0]["occurrenceId"] = json!("unknown-sibling");
    let foreign = serde_json::from_value(foreign).unwrap();
    assert!(crate::native_v2_supervisor::registered_inbox_events(&snapshot, &foreign).is_err());
    let successor = wake(&c, &state, vec![selection(0), selection(1)]).await;
    finish_wake(&c, &state.run_id, &successor).await;
}

#[tokio::test]
async fn registered_timer_can_be_a_nonrepresentative_branch() {
    let c = controller(Arc::new(FakeDriver::new(Behavior::Complete))).await;
    let state = park(&c, branches::mapped_request()).await;
    let mut snapshot = c.ledger.get(&state.part).await.unwrap().unwrap().snapshot;
    use crate::native_v2_platform::registered::has_timer;
    assert!(!has_timer(&snapshot));
    let hold = snapshot
        .branches
        .values_mut()
        .find(|b| b.suspension != snapshot.suspension)
        .unwrap();
    let timer = UnixTimestampMillis::new(42_000).unwrap();
    hold.suspension = Some(RunSuspension::Wait {
        node: hold.suspension.as_ref().unwrap().node().clone(),
        created_at: UnixTimestampMillis::new(10_000).unwrap(),
        wait: openengine_cluster_protocol::RunWait { due_at: timer },
    });
    assert!(has_timer(&snapshot));
}

/// Replay through the actual ledger without starting a competing supervisor.
async fn seed(c: &NativeV2PlatformController, source: &StoredRun) -> StoredRun {
    let run_id = id();
    c.ledger
        .create_or_get(CreateRun {
            submission_key: IdempotencyKey::new(run_id.as_str()).unwrap(),
            run_id: run_id.clone(),
            submission_digest: source.submission_digest.clone(),
            admitted: source.admitted.clone(),
        })
        .await
        .unwrap();
    let events = crate::native_v2_supervisor::continuation_history(&source.snapshot)
        .unwrap()
        .into_iter()
        .map(|execution| RunEvent::PriorExecution { execution })
        .collect();
    c.ledger.append(&run_id, events).await.unwrap();
    c.ledger.get(&run_id).await.unwrap().unwrap()
}

#[tokio::test]
async fn registered_late_decisions_for_voided_waits_do_not_block_other_branches() {
    use crate::{full_v1_reducer::ExecutionVoidReason, v2_run_ledger::NodeState};
    for inbox in [false, true] {
        let c = controller(Arc::new(FakeDriver::new(Behavior::Complete))).await;
        let state = park(
            &c,
            if inbox {
                mapped_inbox()
            } else {
                branches::mapped_request()
            },
        )
        .await;
        let original = c.ledger.get(&state.part).await.unwrap().unwrap();
        let mut current = seed(&c, &original).await;
        let run = current.snapshot.run_id.clone();
        let started = c
            .ledger
            .append(&run, vec![RunEvent::RunStarted])
            .await
            .unwrap()
            .snapshot;
        let reference = started
            .executions
            .values()
            .next()
            .unwrap()
            .reference
            .clone();
        let voided = RunEvent::ExecutionVoided {
            reference,
            reason: ExecutionVoidReason::ParallelJoin,
        };
        current.snapshot = c.ledger.append(&run, vec![voided]).await.unwrap().snapshot;
        assert_eq!(current.snapshot.voided_waits().count(), 1);
        let mut successor = seed(&c, &current).await;
        let decisions = state
            .holds
            .iter()
            .enumerate()
            .map(|(i, hold)| {
                let sequence = i as u64 + 1;
                match hold {
                    RunSuspension::Inbox { inbox, .. } => RegisteredDecision {
                        sequence,
                        resolution: None,
                        revoked: false,
                        inbox: Some(json!({
                            "acceptedCut":state.inbox.as_ref().unwrap()["ledgerCut"],
                            "outcomes":[{"occurrenceId":inbox.occurrence_id,"status":"timeout"}]
                        })),
                    },
                    _ => answer(hold, sequence),
                }
            })
            .collect();
        c.apply_registered_decisions(&mut successor, decisions, None)
            .await
            .unwrap();
        assert_eq!(
            successor.snapshot.registered_decision.as_ref().unwrap().0,
            2
        );
        assert_eq!(successor.snapshot.executions.len(), 1);
        assert!(matches!(
            successor.snapshot.executions.values().next().unwrap().state,
            NodeState::Completed { .. }
        ));
    }
}

#[tokio::test]
async fn registered_park_releases_a_slot_and_wake_must_reacquire_it() {
    let mut c = controller(Arc::new(FakeDriver::new(Behavior::Complete))).await;
    c.max_concurrent_runs = Some(1);
    let parked = park(&c, requests::ask_request()).await;
    let mut sibling = request(Value::Null);
    sibling.run_id = id();
    sibling.submission.submission_key = IdempotencyKey::new("sibling").unwrap();
    let part = sibling.run_id.clone();
    c.registered.stage(&part, None).unwrap();
    submit_test_request(&c, sibling.clone()).await.unwrap();
    let successor = id();
    let command = || {
        let mut params = resume_params(&parked.run_id);
        params.if_revision = Some(parked.cursor.clone());
        Command::Wake {
            previous: parked.part.clone(),
            successor: successor.clone(),
            params: Box::new(params),
            upstream_proxy: None,
            decisions: vec![answer(&parked.holds[0], 1)],
        }
    };
    assert_eq!(c.registered_command(command()).await.unwrap(), Reply::Busy);
    assert!(c.ledger.get(&successor).await.unwrap().is_none());
    assert!(c.registered.get(&successor).is_none());
    let mut direct = resume_params(&parked.run_id);
    direct.successor_run_id = id();
    assert!(matches!(
        c.resume_public(direct).await,
        Err(NativeV2PlatformError::Busy)
    ));
    assert!(submit_test_request(&c, sibling).await.unwrap().deduped);
    activate(&c, &part, &part).await;
    c.wait_runtime_settled(&part).await;
    for _ in 0..2 {
        assert_eq!(
            c.registered_command(command()).await.unwrap(),
            Reply::Accepted {
                successor: successor.clone()
            }
        );
    }
    assert!(matches!(
        c.require_capacity().await,
        Err(NativeV2PlatformError::Busy)
    ));
    finish_wake(&c, &parked.run_id, &successor).await;
    c.require_capacity().await.unwrap();
}
