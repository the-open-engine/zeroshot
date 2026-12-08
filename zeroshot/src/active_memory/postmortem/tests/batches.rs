use super::*;
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;
use tokio::sync::{Barrier, Semaphore};
use tokio::time::{Duration, timeout};

#[async_trait]
impl SessionFactory for Driver {
    async fn open(
        &self,
        invocation: &NodeInvocation,
        _: &ResolvedEnvironment,
    ) -> Result<Arc<dyn NodeSession>, NodeRunnerError> {
        self.opened.lock().assert_value().push((
            invocation.reference.node.as_str().to_owned(),
            invocation.reference.node_instance.get(),
        ));
        if invocation
            .reference
            .node
            .as_str()
            .starts_with("active_memory_")
            && self.fail_before_start.load(Ordering::SeqCst)
        {
            return Err(NodeRunnerError::DriverDetail(
                "native session initialization refused".into(),
            ));
        }
        Ok(Arc::new(CountingSession {
            closed: self.closed.clone(),
        }))
    }
}

const ROLE: &str = "active_memory_repository_maintenance";
const A: &str = "supplied-0000";
const B: &str = "supplied-0044";

#[derive(Clone, Copy)]
enum Answer {
    Success,
    Failure,
    Incomplete,
    Invalid,
    Duplicate,
    Foreign,
    RepositoryAlias,
    NodeOnly,
    UnknownRunReference,
}

pub(super) struct BatchGate {
    releases: Vec<Semaphore>,
    finished: Vec<AtomicBool>,
    inputs: StdMutex<Vec<Value>>,
    answer: Answer,
    barrier: Barrier,
    together: usize,
    starts: AtomicUsize,
    active: AtomicUsize,
    maximum: AtomicUsize,
    evidence_bytes: AtomicUsize,
    delay_ms: std::sync::atomic::AtomicU64,
    delayed: AtomicUsize,
}

pub(super) struct Activity<'a>(&'a BatchGate);
impl Drop for Activity<'_> {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}

impl BatchGate {
    fn new(count: usize, answer: Answer, together: usize) -> Arc<Self> {
        Arc::new(Self {
            releases: (0..count).map(|_| Semaphore::new(0)).collect(),
            finished: (0..count).map(|_| AtomicBool::new(false)).collect(),
            inputs: StdMutex::default(),
            answer,
            barrier: Barrier::new(together),
            together,
            starts: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
            maximum: AtomicUsize::new(0),
            evidence_bytes: AtomicUsize::new(0),
            delay_ms: std::sync::atomic::AtomicU64::new(0),
            delayed: AtomicUsize::new(0),
        })
    }

    pub(super) async fn enter(&self) -> Activity<'_> {
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.maximum.fetch_max(active, Ordering::SeqCst);
        if self.starts.fetch_add(1, Ordering::SeqCst) < self.together {
            self.barrier.wait().await;
        }
        Activity(self)
    }

    fn release(&self, index: usize) {
        self.releases[index].add_permits(1);
    }

    async fn observed(&self, predicate: impl Fn() -> bool) {
        timeout(Duration::from_secs(30), async {
            while !predicate() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .assert_value();
    }

    async fn finished(&self, fixture: &Fixture, index: usize) {
        self.observed(|| self.finished[index].load(Ordering::SeqCst))
            .await;
        super::deadline::completed(
            fixture,
            &format!(
                "repository_maintenance batch {}/{}",
                index + 1,
                self.releases.len()
            ),
            1,
        )
        .await;
    }

    pub(super) async fn answer(
        &self,
        invocation: &DriverInvocation,
        control: &DriverControl,
        fallback: Value,
    ) -> Result<Value, NodeRunnerError> {
        if invocation.node.reference.node.as_str() != ROLE {
            return Ok(fallback);
        }
        let input: Value =
            serde_json::from_str(invocation.node.input["context"].as_str().assert_value())
                .assert_value();
        let index = input["maintenance_batch"]["index"].as_u64().assert_value() as usize - 1;
        let retry = input["publication_retry"] == true;
        self.inspect(&input);
        self.inputs.lock().assert_value().push(input.clone());
        if !retry {
            let mut cancellation = control.cancellation();
            tokio::select! {
                permit = self.releases[index].acquire() => permit.assert_value().forget(),
                () = cancellation.cancelled() => {}, // Return late output to challenge cutoff.
            }
            let delay = self.delay_ms.load(Ordering::SeqCst);
            if delay > 0 {
                self.delayed.fetch_add(1, Ordering::SeqCst);
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_millis(delay)) => {},
                    () = cancellation.cancelled() => {},
                }
            }
        }
        let result = self.decisions(&input, index, retry);
        self.finished[index].store(true, Ordering::SeqCst);
        result
    }

    fn inspect(&self, input: &Value) {
        let assigned = input["supplied_lessons"].as_object().assert_value();
        assert!((1..=30).contains(&assigned.len()));
        assert_eq!(
            assigned.len(),
            input["lesson_changes"].as_object().assert_value().len()
        );
        assert!(input["evidence"].get("records").is_none());
        assert!(input["evidence"].get("executions").is_none());
        let path = std::path::Path::new(
            input["evidence"]["retained_evidence_file"]
                .as_str()
                .assert_value(),
        );
        assert!(
            std::fs::metadata(path)
                .assert_value()
                .permissions()
                .readonly()
        );
        let evidence = std::fs::read(path).assert_value();
        let retained: Value = serde_json::from_slice(&evidence).assert_value();
        assert!(retained["authored_graph"].is_object());
        assert!(
            retained["records"]
                .as_array()
                .is_some_and(|records| !records.is_empty())
        );
        self.evidence_bytes
            .fetch_max(evidence.len(), Ordering::SeqCst);
        for delivery in input["evidence"]["lesson_deliveries"]
            .as_array()
            .assert_value()
        {
            assert!(assigned.contains_key(delivery["lesson"]["id"].as_str().assert_value()));
        }
        let references = input["evidence"]["tool_observations"]
            .as_array()
            .assert_value()
            .iter()
            .map(|tool| format!("hook:{}", tool["seq"].as_u64().assert_value()))
            .collect::<BTreeSet<_>>();
        assert_eq!(
            input["evidence"]["current_run_references"],
            json!(references)
        );
    }

    fn decisions(
        &self,
        input: &Value,
        index: usize,
        retry: bool,
    ) -> Result<Value, NodeRunnerError> {
        let mut decisions = input["supplied_lessons"]
            .as_object()
            .assert_value()
            .keys()
            .map(|id| {
                let action = match id.as_str() {
                    A => "adapt",
                    B if !retry => "retire",
                    _ => "defer",
                };
                let mut answer = decision(action);
                answer["id"] = json!(id);
                if action == "defer" {
                    for key in ["title", "recommendation"] {
                        answer[key] = json!("");
                    }
                    for key in [
                        "files",
                        "folders",
                        "identifiers",
                        "keyword_groups",
                        "references",
                    ] {
                        answer[key] = json!([]);
                    }
                }
                answer["reason"] = json!(format!(
                    "Current source comparison retains canonical {A} and its compatible details."
                ));
                answer
            })
            .collect::<Vec<_>>();
        if index == 0 && !retry {
            match self.answer {
                Answer::Failure => {
                    return Err(NodeRunnerError::DriverDetail(
                        "controlled reviewer failure".into(),
                    ));
                }
                Answer::Incomplete => {
                    decisions.pop();
                }
                Answer::Invalid => decisions[0]["action"] = json!("unknown"),
                Answer::Duplicate => decisions.push(decisions[0].clone()),
                Answer::Foreign => decisions[0]["id"] = json!(B),
                Answer::RepositoryAlias => {
                    decisions[0]["references"] = json!(["repo:src/provider.rs", "node:worker"]);
                }
                Answer::NodeOnly => decisions[0]["references"] = json!(["node:worker"]),
                Answer::UnknownRunReference => {
                    decisions[0]["references"] = json!(["repository:src/provider.rs", "v2:999999"]);
                }
                Answer::Success => {}
            }
        }
        Ok(json!({"decisions":decisions}))
    }
}

fn seeds(count: usize) -> Vec<LessonDraft> {
    (0..count)
        .map(|index| {
            let mut lesson = seed_lesson();
            lesson.id = format!("supplied-{index:04}");
            lesson
        })
        .collect()
}

async fn case(count: usize, limit: u64, answer: Answer) -> (Arc<Fixture>, Arc<BatchGate>) {
    let fixture = Arc::new(fixture_with_limit(Default::default(), seeds(count), true, limit).await);
    let gate = BatchGate::new(count.div_ceil(30), answer, 1);
    *fixture.driver.batch_gate.lock().assert_value() = Some(gate.clone());
    (fixture, gate)
}

fn spawn(fixture: &Arc<Fixture>) -> tokio::task::JoinHandle<()> {
    let fixture = fixture.clone();
    tokio::spawn(async move {
        fixture.drive().await;
    })
}

async fn original(fixture: &Fixture) {
    for id in [A, B] {
        let record = fixture
            .store
            .lock()
            .await
            .record(id)
            .assert_value()
            .assert_value();
        assert_eq!(record.version.revision, 1);
        assert!(record.lesson.is_some());
    }
}

async fn committed(fixture: &Fixture, duplicate_retired: bool) {
    let store = fixture.store.lock().await;
    let a = store.record(A).assert_value().assert_value();
    let b = store.record(B).assert_value().assert_value();
    assert_eq!(a.version.revision, 2);
    assert_eq!(a.lesson.assert_value().evidence.node_id, ROLE);
    assert_eq!(b.version.revision, 2);
    assert_eq!(b.lesson.is_none(), duplicate_retired);
}

#[tokio::test]
async fn native_map_balances_empty_single_45_and_120_and_opens_independent_sessions() {
    for (count, sizes) in [
        (0, vec![]),
        (1, vec![1]),
        (45, vec![23, 22]),
        (120, vec![30; 4]),
    ] {
        let (fixture, gate) = case(count, 8, Answer::Success).await;
        if count == 45 {
            fixture.substantial_exploration();
            *fixture.source.deliveries.lock().assert_value() = [A, B]
                .into_iter()
                .enumerate()
                .map(|(index, id)| crate::active_memory::LessonDelivery {
                    lesson: crate::active_memory::LessonVersion {
                        id: id.into(),
                        revision: 1,
                    },
                    node_id: "worker".into(),
                    execution_id: Some(1),
                    tool_seq: Some(index as u64 + 1),
                    trigger: crate::active_memory::RetrievalTrigger {
                        kind: "file".into(),
                        terms: Vec::new(),
                        file: Some("src/provider.rs".into()),
                    },
                })
                .collect();
        }
        for index in 0..sizes.len() {
            gate.release(index);
        }
        fixture.drive().await;
        let inputs = gate.inputs.lock().assert_value();
        let mut ordered = inputs.iter().collect::<Vec<_>>();
        ordered.sort_by_key(|input| input["maintenance_batch"]["index"].as_u64());
        assert_eq!(
            ordered
                .iter()
                .map(|input| input["supplied_lessons"].as_object().assert_value().len())
                .collect::<Vec<_>>(),
            sizes
        );
        let ids = inputs
            .iter()
            .flat_map(|input| input["supplied_lessons"].as_object().assert_value().keys())
            .collect::<BTreeSet<_>>();
        if count == 45 {
            let references = inputs
                .iter()
                .flat_map(|input| {
                    input["evidence"]["current_run_references"]
                        .as_array()
                        .assert_value()
                })
                .map(|reference| reference.as_str().assert_value())
                .collect::<BTreeSet<_>>();
            assert_eq!(references, BTreeSet::from(["hook:1", "hook:2"]));
        }
        assert_eq!(
            ids.len(),
            count,
            "missing historical triggers must retain all eligible lessons"
        );
        let opened = fixture.driver.opened.lock().assert_value();
        let sessions = opened
            .iter()
            .filter(|(name, _)| name == ROLE)
            .map(|(_, id)| id)
            .collect::<Vec<_>>();
        assert_eq!(sessions.len(), sizes.len());
        assert_eq!(sessions.iter().collect::<BTreeSet<_>>().len(), sizes.len());
    }
}

#[tokio::test]
async fn canonical_edit_and_duplicate_retirement_publish_together_in_either_completion_order() {
    for order in [[1, 0], [0, 1]] {
        let (fixture, gate) = case(45, 8, Answer::Success).await;
        let drive = spawn(&fixture);
        gate.release(order[0]);
        gate.finished(&fixture, order[0]).await;
        original(&fixture).await;
        gate.release(order[1]);
        drive.await.assert_value();
        committed(&fixture, true).await;
        assert_eq!(fixture.lessons().await.len(), 44);
    }
}

#[tokio::test]
async fn failed_incomplete_invalid_duplicate_and_foreign_batches_never_publish_partial_mutations() {
    for answer in [
        Answer::Failure,
        Answer::Incomplete,
        Answer::Invalid,
        Answer::Duplicate,
        Answer::Foreign,
        Answer::RepositoryAlias,
        Answer::NodeOnly,
        Answer::UnknownRunReference,
    ] {
        let (fixture, gate) = case(45, 8, answer).await;
        let drive = spawn(&fixture);
        gate.release(1);
        gate.finished(&fixture, 1).await;
        original(&fixture).await;
        gate.release(0);
        drive.await.assert_value();
        original(&fixture).await;
        assert_eq!(fixture.lessons().await.len(), 45);
    }
}

#[tokio::test]
async fn stale_duplicate_retirement_retries_against_concurrent_edits_and_deletions() {
    for deleted in [false, true] {
        let (fixture, gate) = case(45, 8, Answer::Success).await;
        let drive = spawn(&fixture);
        gate.release(1);
        gate.finished(&fixture, 1).await;
        original(&fixture).await;
        let mut newer = fixture
            .store
            .lock()
            .await
            .record(B)
            .assert_value()
            .assert_value()
            .lesson
            .assert_value()
            .draft();
        newer.recommendation = "Preserve the concurrent new source detail.".into();
        let mutation = if deleted {
            LessonMutation::Delete {
                id: B.into(),
                expected_revision: 1,
            }
        } else {
            LessonMutation::Upsert {
                expected_revision: Some(1),
                draft: Box::new(newer),
            }
        };
        fixture
            .store
            .lock()
            .await
            .apply_batch(&[mutation])
            .assert_value();
        gate.release(0);
        drive.await.assert_value();
        committed(&fixture, deleted).await;
        let record = fixture
            .store
            .lock()
            .await
            .record(B)
            .assert_value()
            .assert_value();
        if !deleted {
            assert_eq!(
                record.lesson.assert_value().recommendation,
                "Preserve the concurrent new source detail."
            );
        }
        let inputs = gate.inputs.lock().assert_value();
        let retry = inputs
            .iter()
            .filter(|input| input["publication_retry"] == true)
            .collect::<Vec<_>>();
        assert!(!retry.is_empty());
        let ids = retry
            .iter()
            .flat_map(|input| input["supplied_lessons"].as_object().assert_value().keys())
            .collect::<BTreeSet<_>>();
        assert_eq!(ids.len(), 45 - usize::from(deleted));
        if deleted {
            assert!(!ids.contains(&B.to_owned()));
        } else {
            assert!(
                retry
                    .iter()
                    .any(|input| input["supplied_lessons"][B]["revision"] == 2)
            );
        }
    }
}

#[tokio::test]
async fn mapped_reviewers_and_independent_roles_share_limits_one_and_five() {
    for limit in [1, 5] {
        let fixture =
            Arc::new(fixture_with_limit(Default::default(), seeds(120), true, limit).await);
        let gate = BatchGate::new(4, Answer::Success, limit as usize);
        for index in 0..4 {
            gate.release(index);
        }
        *fixture.driver.batch_gate.lock().assert_value() = Some(gate.clone());
        timeout(Duration::from_secs(30), fixture.drive())
            .await
            .assert_value();
        assert_eq!(gate.maximum.load(Ordering::SeqCst), limit as usize);
        assert_eq!(gate.starts.load(Ordering::SeqCst), 7);
    }
}

#[tokio::test]
async fn production_shaped_replay_deadline_discards_all_repository_batches_but_keeps_independent_work()
 {
    let (fixture, gate) = case(45, 8, Answer::Success).await;
    fixture.substantial_exploration();
    fixture.output(
        "graph",
        json!({"lessons":[super::deadline::graph_candidate()]}),
    );
    fixture.driver.replay_records.store(64, Ordering::SeqCst);
    *fixture.source.deliveries.lock().assert_value() = (0..45)
        .map(|index| crate::active_memory::LessonDelivery {
            lesson: crate::active_memory::LessonVersion {
                id: format!("supplied-{index:04}"),
                revision: 1,
            },
            node_id: "worker".into(),
            execution_id: Some(1),
            tool_seq: Some(1),
            trigger: crate::active_memory::RetrievalTrigger {
                kind: "file".into(),
                terms: vec!["src/provider.rs".into()],
                file: Some("src/provider.rs".into()),
            },
        })
        .collect();
    let started = std::time::Instant::now();
    let drive = spawn(&fixture);
    gate.release(1);
    gate.finished(&fixture, 1).await;
    super::deadline::completed(&fixture, "graph", 1).await;
    original(&fixture).await;
    super::deadline::expire().await;
    drive.await.assert_value();
    original(&fixture).await;
    assert_eq!(fixture.lessons().await.len(), 46);
    super::deadline::assert_timeout(&fixture).await;
    let page = fixture
        .ledger
        .snapshot_and_tail(&fixture.run_id, None)
        .await
        .assert_value();
    let deliveries = page
        .events
        .iter()
        .filter_map(|event| match &event.event {
            RunEvent::SafeLog { line, .. } => line
                .as_str()
                .strip_prefix("Active Memory delivery: ")
                .map(|encoded| {
                    serde_json::from_str::<crate::active_memory::LessonDelivery>(encoded)
                        .assert_value()
                }),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(deliveries.len(), 45);
    assert!(
        deliveries
            .iter()
            .all(
                |delivery| delivery.trigger.file.as_deref() == Some("src/provider.rs")
                    && delivery.tool_seq == Some(1)
            )
    );
    let inputs = gate.inputs.lock().assert_value();
    let prompt_evidence: usize = inputs
        .iter()
        .map(|input| serde_json::to_vec(&input["evidence"]).assert_value().len())
        .sum();
    let repeated = gate.evidence_bytes.load(Ordering::SeqCst) * inputs.len();
    assert!(
        prompt_evidence < repeated / 2,
        "compact={prompt_evidence}, repeated={repeated}"
    );
    eprintln!(
        "synthetic 45-card timeout replay: wall={:?}, batch_evidence_bytes={prompt_evidence}, repeated_full_evidence_bytes={repeated}",
        started.elapsed()
    );
}

#[tokio::test]
async fn stop_before_write_dispatch_fences_pending_repository_and_completed_independent_proposals()
{
    let (fixture, gate) = case(45, 8, Answer::Success).await;
    fixture.substantial_exploration();
    fixture.output(
        "graph",
        json!({"lessons":[super::deadline::graph_candidate()]}),
    );
    let drive = spawn(&fixture);
    gate.release(1);
    gate.finished(&fixture, 1).await;
    super::deadline::completed(&fixture, "graph", 1).await;
    fixture.supervisor.force_stop().await.assert_value();
    drive.await.assert_value();
    original(&fixture).await;
    assert_eq!(fixture.lessons().await.len(), 45);
}

#[tokio::test]
async fn controlled_replay_finishes_parallel_review_before_the_serial_work_deadline() {
    for (limit, timed_out) in [(1, true), (8, false)] {
        let (fixture, gate) = case(45, limit, Answer::Success).await;
        fixture.driver.replay_records.store(64, Ordering::SeqCst);
        gate.delay_ms.store(400_000, Ordering::SeqCst);
        gate.release(0);
        gate.release(1);
        let started = std::time::Instant::now();
        let drive = spawn(&fixture);
        let simultaneous = if limit == 1 { 1 } else { 2 };
        gate.observed(|| gate.delayed.load(Ordering::SeqCst) == simultaneous)
            .await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_millis(400_001)).await;
        tokio::time::resume();
        if timed_out {
            gate.observed(|| gate.delayed.load(Ordering::SeqCst) == 2)
                .await;
            super::deadline::expire_by(Duration::from_millis(200_001)).await;
        }
        drive.await.assert_value();
        if timed_out {
            original(&fixture).await;
            super::deadline::assert_timeout(&fixture).await;
        } else {
            committed(&fixture, true).await;
        }
        let inputs = gate.inputs.lock().assert_value();
        let compact: usize = inputs
            .iter()
            .map(|input| serde_json::to_vec(&input["evidence"]).assert_value().len())
            .sum();
        let repeated = gate.evidence_bytes.load(Ordering::SeqCst) * inputs.len();
        assert!(compact < repeated / 2);
        eprintln!(
            "synthetic replay shared_limit={limit}, reviewer_service_ms=400000, work_deadline_ms=600000, timed_out={timed_out}, wall={:?}, compact_evidence_bytes={compact}, repeated_full_evidence_bytes={repeated}",
            started.elapsed()
        );
    }
}
