use super::*;
use crate::native_v2_request::launch::{LaunchError, LaunchVisit, RunLaunchController, LaunchReply};
use openengine_cluster_protocol::{RunRelationship, RunSuspension, RunStatus};

#[derive(Default)]
struct Controller {
    accepted: StdMutex<BTreeMap<String, LaunchVisit>>,
    completed: StdMutex<BTreeSet<String>>,
    abandoned: StdMutex<Vec<String>>,
    lost: AtomicBool,
}

#[async_trait]
impl RunLaunchController for Controller {
    async fn sync(&self, v: &LaunchVisit) -> Result<LaunchReply, LaunchError> {
        let id = v.execution.as_str().to_owned();
        if let Some(previous) = self
            .accepted
            .lock()
            .assert_value()
            .insert(id.clone(), v.clone())
        {
            assert_eq!(&previous, v);
        }
        if self.lost.swap(false, Ordering::SeqCst) {
            return Err(LaunchError::Unavailable);
        }
        let run_id = RunId::new(id);
        Ok(
            if self
                .completed
                .lock()
                .assert_value()
                .contains(v.node.as_str())
            {
                LaunchReply::Succeeded {
                    run_id,
                    output: Value::Null,
                }
            } else {
                LaunchReply::Accepted { run_id }
            },
        )
    }

    async fn abandon(&self, v: &LaunchVisit) -> Result<(), LaunchError> {
        self.abandoned
            .lock()
            .assert_value()
            .push(v.node.as_str().to_owned());
        Ok(())
    }
}

fn invoke(name: &str, trigger: bool) -> Value {
    let (worker, signal, output) = if trigger {
        (
            "builtin.run.trigger@1",
            "accepted",
            json!({"kind":"record","fields":{"runId":{"required":true,"type":{"kind":"string"}}}}),
        )
    } else {
        ("builtin.run.handoff@1", "succeeded", null_type())
    };
    json!({"kind":"verifier","name":name,"worker":worker,
        "launch":{"profile":"test","environment":"linux","workspace":{"kind":"fresh"}},
        "input":null_type(),"inputBindings":[],"writeBindings":[],"attempts":1,
        "output":output,"signals":{"launch":[signal]},
        "diagnostic":crate::native_v2_wait::diagnostic_schema().assert_value()})
}

async fn start(
    spec: GraphSpec,
    controller: &Arc<Controller>,
    prior: Vec<DurableExecution>,
) -> Harness {
    let mut harness = harness(spec, Value::Null, FakeDriver::default()).await;
    let (supervisor, _) = super::checkpoint_tests::RecordingCheckpointStore::attach(&harness);
    harness.supervisor = supervisor.with_launch_controller(Some(controller.clone()));
    if !prior.is_empty() {
        harness
            .ledger
            .append(
                &harness.supervisor.run_id,
                prior
                    .into_iter()
                    .map(|execution| RunEvent::PriorExecution { execution })
                    .collect(),
            )
            .await
            .assert_value();
    }
    harness
}

#[tokio::test(start_paused = true)]
async fn trigger_retries_one_identity_without_parking_or_awaiting_completion() {
    let spec = graph(
        sequence(vec![invoke("fire", true), succeed("done")], null_type()),
        null_type(),
    );
    let host = Arc::new(Controller::default());
    host.lost.store(true, Ordering::SeqCst);
    let run = start(spec, &host, Vec::new()).await;
    assert!(matches!(
        run.supervisor.drive().await,
        Ok(TerminalResult::Succeeded { .. })
    ));
    let accepted = host.accepted.lock().assert_value();
    assert_eq!(accepted.len(), 1);
    assert_eq!(
        accepted.values().next().assert_value().kind,
        RunRelationship::Trigger
    );
    assert_eq!(run.driver.starts("fire"), 0);
}

#[tokio::test(start_paused = true)]
async fn first_result_restores_one_branch_then_remaining_wait_or_loser_is_durable() {
    for join in ["all", "any"] {
        let spec = parallel(
            json!({"kind":join}),
            vec![invoke("left", false), invoke("right", false)],
        );
        let host = Arc::new(Controller::default());
        let run = start(spec.clone(), &host, Vec::new()).await;
        assert!(matches!(
            run.supervisor.drive().await,
            Err(NativeV2SupervisorError::Suspended)
        ));
        let snap = run.supervisor.snapshot().await.assert_value();
        assert_eq!(host.accepted.lock().assert_value().len(), 2);
        let suspension = snap.suspension.clone().assert_value();
        assert!(matches!(suspension, RunSuspension::Handoff { .. }));
        let status = RunStatus::Suspended {
            suspension,
            metadata: Default::default(),
        };
        let mut wire = serde_json::to_value(&status).assert_value();
        assert_eq!(
            serde_json::from_value::<RunStatus>(wire.clone()).assert_value(),
            status
        );
        wire["reason"] = json!("command");
        assert!(serde_json::from_value::<RunStatus>(wire).is_err());
        host.completed.lock().assert_value().insert("right".into());
        let resumed = start(
            spec.clone(),
            &host,
            continuation_history(&snap).assert_value(),
        )
        .await;
        let result = resumed.supervisor.drive().await;
        if join == "any" {
            assert!(matches!(result, Ok(TerminalResult::Succeeded { .. })));
            assert_eq!(host.abandoned.lock().assert_value().as_slice(), ["left"]);
        } else {
            assert!(matches!(result, Err(NativeV2SupervisorError::Suspended)));
            let again = resumed.supervisor.snapshot().await.assert_value();
            assert_eq!(
                again
                    .branches
                    .values()
                    .filter(|b| b.suspension.is_some())
                    .count(),
                1
            );
            host.completed.lock().assert_value().insert("left".into());
            let last = start(spec, &host, continuation_history(&again).assert_value()).await;
            assert!(matches!(
                last.supervisor.drive().await,
                Ok(TerminalResult::Succeeded { .. })
            ));
        }
        assert_eq!(host.accepted.lock().assert_value().len(), 2);
    }
}

#[test]
fn launch_selects_only_preflighted_pairs_and_passes_only_child_payload() {
    use crate::native_v2_request::launch;
    let mut spec = invoke("build", false);
    spec.as_object_mut().assert_value().remove("kind");
    spec["launch"]["choices"] = json!([{"profile":"fast","environment":"gpu"}]);
    spec["input"] = json!({"kind":"record","fields":{
        "profile":{"type":{"kind":"string"},"required":false},
        "environment":{"type":{"kind":"string"},"required":false},
        "input":{"type":{"kind":"string"},"required":true}
    }});
    let node: openengine_cluster_protocol::VerifierNode =
        serde_json::from_value(spec).assert_value();
    let parent = RunId::new("parent");
    let id = openengine_cluster_protocol::ExecutionRef::new("visit").assert_value();
    let select = |input: Value| launch::visit(&parent, &id, &node, &input);
    let default = select(json!({"input":"data"})).assert_value();
    assert_eq!(default.choice.profile.as_str(), "test");
    let fast = select(json!({"input":"data","profile":"fast","environment":"gpu"})).assert_value();
    assert_eq!(fast.choice.environment.as_str(), "gpu");
    assert_eq!(fast.input, json!("data"));
    assert!(select(json!({"input":"data","profile":"fast"})).is_err());
    assert!(select(json!({"input":"data","environment":"anywhere"})).is_err());
    assert!(select(json!({"input":"data","repository":"secret"})).is_err());
}
