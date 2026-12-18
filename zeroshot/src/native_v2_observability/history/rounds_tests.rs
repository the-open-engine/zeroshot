//! The same public pages are replayed and rendered by the browser regression.
use super::*;
use crate::full_v1_reducer::{Decision, FullV1Reducer, ReductionInput};
use crate::native_v2_admission::NativeV2Admission;
use crate::native_v2_contract::{AdmittedRun, ExecutionRef, NodeCompletion, RunSubmission};
use crate::native_v2_supervisor::{durable_history, next_execution, next_node_instance_for};
use openengine_cluster_protocol::{RunTitle, WorkerOutcome};
use openengine_cluster_server::admission::VerifiedGraph;
use openengine_cluster_testkit::fixture::run_size;

struct Replay {
    ledger: Arc<FakeRunLedger>,
    admitted: AdmittedRun,
    owners: Vec<RunId>,
    ranges: Vec<SurvivingLedgerRange>,
}

impl Replay {
    async fn new(graph: Value) -> Self {
        let graph: openengine_cluster_protocol::GraphSpec = serde_json::from_value(graph).unwrap();
        let names = crate::native_v2_admission::executable_runtime_roles(&graph.root);
        let admitted = NativeV2Admission
            .admit(RunSubmission {
                profile_name: None,
                environment_name: None,
                workspace: None,
                context_sources: vec![],
                environment: None,
                title: RunTitle::new("Loop rounds").unwrap(),
                graph,
                initial_input: json!({"items":[]}),
                runtime: crate::native_v2_candidate::test_support::codex_runtime(
                    run_size("small"),
                    names
                        .into_iter()
                        .map(|(name, _)| {
                            (
                                name,
                                crate::native_v2_runner::test_support::binding(
                                    crate::execution::SessionScope::Execution,
                                ),
                            )
                        })
                        .collect(),
                ),
                source: None,
                submission_key: IdempotencyKey::new("loop-rounds").unwrap(),
            })
            .await
            .unwrap();
        let mut result = Self {
            ledger: Arc::new(
                FakeRunLedger::new()
                    .with_wall_clock(Arc::new(|| UnixTimestampMillis::new(1000).unwrap())),
            ),
            admitted,
            owners: vec![],
            ranges: vec![],
        };
        result.continue_from(None).await;
        result
    }

    fn owner(&self) -> &RunId {
        self.owners.last().unwrap()
    }

    async fn append(&self, events: Vec<RunEvent>) {
        self.ledger.append(self.owner(), events).await.unwrap();
    }

    async fn snapshot(&self) -> crate::v2_run_ledger::RunSnapshot {
        self.ledger
            .get(self.owner())
            .await
            .unwrap()
            .unwrap()
            .snapshot
    }

    async fn continue_from(&mut self, snapshot: Option<crate::v2_run_ledger::RunSnapshot>) {
        let id = RunId::new(format!(
            "0199f33f-3b44-7d21-9000-{:012}",
            self.owners.len() + 11
        ));
        if let Some(snapshot) = &snapshot {
            self.ranges.push(SurvivingLedgerRange {
                part_id: self.owner().clone(),
                after_cursor: initial_cursor(),
                through_cursor: snapshot.cursor.clone(),
            });
        }
        self.ledger
            .create_or_get(CreateRun {
                run_id: id.clone(),
                submission_key: IdempotencyKey::new(id.as_str()).unwrap(),
                submission_digest: Sha256Digest::new("a".repeat(64)).unwrap(),
                admitted: self.admitted.clone(),
            })
            .await
            .unwrap();
        self.owners.push(id);
        if let Some(snapshot) = snapshot {
            self.append(
                durable_history(&snapshot)
                    .unwrap()
                    .into_iter()
                    .map(|execution| RunEvent::PriorExecution { execution })
                    .collect(),
            )
            .await;
        }
        self.append(vec![RunEvent::RunStarted]).await;
    }

    async fn start(&self, expected: &str) -> ExecutionRef {
        let snapshot = self.snapshot().await;
        let executions = durable_history(&snapshot).unwrap();
        let graph = VerifiedGraph {
            compiled_ir: self.admitted.graph.clone(),
            diagnostics: vec![],
        };
        let reduction = FullV1Reducer::native_v2(&graph)
            .with_dispatch_limit(1)
            .reduce(ReductionInput {
                initial_input: &self.admitted.initial_input,
                executions: &executions,
                next_node_instance: next_node_instance_for(&snapshot, &executions).unwrap(),
                next_execution: next_execution(&executions).unwrap(),
            })
            .unwrap();
        let Some(Decision::Dispatch {
            node_instance,
            execution,
            occurrence,
            attempt,
            input,
            ..
        }) = reduction
            .decisions
            .into_iter()
            .find(|decision| matches!(decision, Decision::Dispatch { .. }))
        else {
            panic!("expected dispatch of {expected}")
        };
        assert_eq!(occurrence.node.as_str(), expected);
        let reference = ExecutionRef {
            origin_run_id: None,
            public_run_id: None,
            run_id: self.owner().clone(),
            node: occurrence.node.clone(),
            node_instance,
            execution,
        };
        self.append(vec![RunEvent::NodeStarted {
            reference: reference.clone(),
            occurrence,
            attempt,
            input,
        }])
        .await;
        reference
    }

    async fn complete(&self, reference: ExecutionRef, outcome: WorkerOutcome) {
        self.append(vec![RunEvent::NodeCompleted {
            completion: NodeCompletion { reference, outcome },
        }])
        .await;
    }

    async fn answer(&mut self, reference: ExecutionRef) {
        // The active request is restored, then answered in a new definition occurrence. The
        // public pages contain the accepted answer and no private continuation vector.
        self.append(vec![RunEvent::RequestDeferred {
            reference: reference.clone(),
        }])
        .await;
        let id = format!("question-{}", self.owners.len());
        let request = json!({"id":id, "text":"Continue?", "signals":{"verdict":["accepted","rejected"]}, "output":{"kind":"null"}, "expiresAt":2000});
        let mut vector = request.clone();
        vector["kind"] = json!("request");
        vector["runId"] = json!(self.owner());
        vector["node"] = json!(reference.node);
        vector["createdAt"] = json!(1000);
        self.append(vec![RunEvent::Vector { vector: serde_json::from_value(vector).unwrap() },
            RunEvent::Suspended { suspension: serde_json::from_value(json!({"reason":"request", "node":reference.node, "createdAt":1000, "request":request})).unwrap() }]).await;
        let mut answered = self.snapshot().await;
        // Answer admission settles the frozen prerequisite before importing it; the old ledger
        // remains suspended, and public execution_restored updates the original execution.
        let at = crate::v2_run_ledger::cursor_for(
            crate::v2_run_ledger::cursor_sequence(&answered.cursor).unwrap() + 1,
        );
        answered
            .executions
            .get_mut(&reference.execution)
            .unwrap()
            .state = crate::v2_run_ledger::NodeState::Completed {
            at,
            outcome: verdict(false),
        };
        self.continue_from(Some(answered)).await;
        self.append(vec![RunEvent::Vector { vector: serde_json::from_value(json!({"kind":"answer", "id":format!("answer-{}", self.owners.len()), "runId":self.owner(), "createdAt":1001, "requestId":id,
            "answer":{"signals":{"verdict":"rejected"},"output":null}, "answeredBy":{"kind":"person","displayName":"Reviewer"}, "answeredAt":1001})).unwrap() }]).await;
    }

    async fn pages(&self) -> Vec<Value> {
        let mut ranges = self.ranges.clone();
        ranges.push(SurvivingLedgerRange {
            part_id: self.owner().clone(),
            after_cursor: initial_cursor(),
            through_cursor: self.snapshot().await.cursor,
        });
        let timeline = RunHistoryTimeline {
            revision: PositiveInteger::new(2).unwrap(),
            ranges,
        };
        let service = crate::native_v2_observability::history::RunHistoryService::with_sources(
            self.ledger.clone(),
            crate::native_v2_observability::history::ControlCache::default(),
            None,
        );
        let mut pages = vec![];
        for index in 0..self.owners.len() {
            let mut after = initial_cursor();
            loop {
                let page = service
                    .timeline_page(
                        &timeline,
                        TimelinePageRequest {
                            run_id: &self.owners[0],
                            current_part: self.owner(),
                            offset: (index, after),
                            head: None,
                        },
                    )
                    .await
                    .unwrap();
                assert!(page.get("controlError").is_none(), "{page}");
                let done = page["events"]
                    .as_array()
                    .unwrap()
                    .last()
                    .is_none_or(|event| {
                        event["cursor"]
                            == json!(run_position(
                                &self.owners[0],
                                &self.owners[index],
                                &timeline.ranges[index].through_cursor
                            ))
                    });
                let next = page["events"]
                    .as_array()
                    .unwrap()
                    .last()
                    .map(|event| Cursor::new(event["cursor"].as_str().unwrap()));
                pages.push(page);
                if done {
                    break;
                }
                after = resolve_position(&self.owners[0], &self.owners, &next.unwrap())
                    .unwrap()
                    .1;
            }
        }
        pages
    }
}

fn verdict(accepted: bool) -> WorkerOutcome {
    serde_json::from_value(json!({"status":"verifier", "signals":{"verdict":if accepted {"accepted"} else {"rejected"}}, "output":null, "diagnostic":null, "artifacts":[]})).unwrap()
}

#[tokio::test]
async fn public_loop_rounds_match_browser_replay_with_answers_and_rewind() {
    let fixture: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../ui/src/fixtures/loop-rounds.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let mut cases = vec![];
    for continued in [false, true] {
        let mut replay = Replay::new(fixture["graph"].clone()).await;
        let mut running = Value::Null;
        for round in 1..=7 {
            for node in [
                "design",
                "design_review",
                "build_mock",
                "mock_review",
                "approve_ui",
                "request_feedback",
            ] {
                let entry = replay.snapshot().await;
                let reference = replay.start(node).await;
                if round == 6 && node == "build_mock" {
                    if continued {
                        replay
                            .complete(
                                reference.clone(),
                                WorkerOutcome::declared_failure(
                                    openengine_cluster_protocol::WorkerErrorCode::Crash,
                                ),
                            )
                            .await;
                        replay.continue_from(Some(entry)).await;
                        let resumed = replay.start(node).await;
                        running = json!(
                            replay.pages().await.last().unwrap()["events"]
                                .as_array()
                                .unwrap()
                                .last()
                                .unwrap()["cursor"]
                        );
                        replay.complete(resumed, verdict(true)).await;
                        continue;
                    }
                    running = json!(
                        replay.pages().await.last().unwrap()["events"]
                            .as_array()
                            .unwrap()
                            .last()
                            .unwrap()["cursor"]
                    );
                }
                if continued && round == 5 && ["approve_ui", "request_feedback"].contains(&node) {
                    replay.answer(reference).await;
                } else {
                    let accepted = match node {
                        "design_review" => round >= 3,
                        "mock_review" => round == 5 || round == 7,
                        "approve_ui" => round == 7,
                        _ => true,
                    };
                    replay.complete(reference, verdict(accepted)).await;
                }
                if (node == "design_review" && round < 3)
                    || (node == "mock_review" && round != 5 && round != 7)
                    || (node == "approve_ui" && round == 7)
                {
                    break;
                }
            }
        }
        replay
            .append(vec![RunEvent::Terminal {
                result: serde_json::from_value(json!({"status":"succeeded","output":null}))
                    .unwrap(),
            }])
            .await;
        cases.push(
            json!({"continued":continued,"runningCursor":running,"pages":replay.pages().await}),
        );
    }
    // Optionally emit the canonical public fixture for review or refresh.
    if let Ok(path) = std::env::var("LOOP_FIXTURE_OUTPUT") {
        std::fs::write(
            path,
            serde_json::to_string(&json!({"graph":fixture["graph"],"cases":cases})).unwrap(),
        )
        .unwrap();
    }
    for case in &cases {
        for page in case["pages"].as_array().unwrap() {
            for record in page["control"].as_array().unwrap() {
                assert!(record["visitId"].as_str().unwrap().starts_with("c5-"));
                assert!(
                    record["loopIterations"].is_array(),
                    "public round path missing: {record}"
                );
            }
        }
    }
    assert_eq!(json!(cases), fixture["cases"]);
}

#[tokio::test]
async fn public_single_step_loop_keeps_the_queued_leaf_iteration() {
    let fixture: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../ui/src/fixtures/loop-rounds.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let mut graph = fixture["graph"].clone();
    let repeated = &mut graph["root"]["children"][0];
    repeated["body"] = repeated["body"]["children"][0].clone();
    repeated["maxIterations"] = json!(2);
    let replay = Replay::new(graph).await;
    for iteration in 1..=2 {
        let reference = replay.start("design").await;
        let at = run_position(
            &replay.owners[0],
            replay.owner(),
            &replay.snapshot().await.cursor,
        );
        let pages = replay.pages().await;
        let queued = pages
            .iter()
            .flat_map(|page| page["control"].as_array().unwrap())
            .find(|record| record["node"] == "design" && record["cursor"] == json!(at))
            .unwrap();
        assert_eq!(queued["loopIterations"], json!([iteration]));
        assert_eq!(queued["state"], "completed");
        assert!(queued["visitId"].as_str().unwrap().starts_with("c5-"));
        replay.complete(reference, verdict(true)).await;
    }
}

#[test]
fn public_incomplete_control_ids_omit_the_unproven_iteration_path() {
    let root = RunId::new("public-root");
    for visit in [
        "older-opaque-visit",
        "[\"work\",[],[0]]",
        "[\"other\",[],[1]]",
        "[\"work\",[1],[1]]",
    ] {
        let mut page = json!({"events":[{"cursor":"v2:1","event":{"kind":"run_started"}}],"control":[{"cursor":"v2:1","node":"work","mapIndices":[],"visitId":visit,"state":"queued"}]});
        crate::native_v2_observability::history::public::page(
            &root,
            &root,
            &initial_cursor(),
            &mut page,
        );
        assert!(page["control"][0].get("loopIterations").is_none());
        assert!(
            page["control"][0]["visitId"]
                .as_str()
                .unwrap()
                .starts_with("c5-")
        );
    }
}
