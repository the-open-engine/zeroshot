use super::*;
use crate::v2_run_ledger::sqlite::SqliteRunLedger;
use openengine_cluster_protocol::{InboxShowParams, RequestState};

fn values() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/request-values.json"
    ))
    .unwrap()
}

fn schema() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/request-values-schema.json"
    ))
    .unwrap()
}

struct EditSecondBody;

#[async_trait]
impl NodeDriver for EditSecondBody {
    async fn run(
        &self,
        _: DriverInvocation,
        _: DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        let mut changed = values();
        changed["issues"][1]["body"] = json!("Changed after approval");
        Ok(WorkerOutcome::Verified {
            output: changed,
            artifacts: vec![],
        })
    }
}

#[tokio::test]
async fn selected_issue_records_survive_approval_body_only_edit_and_durable_controller_restart() {
    let (ledger, _, runtime) = runtime_parts(Arc::new(EditSecondBody));
    let allocator = Arc::new(SuspensionAllocator::new(runtime));
    let controller = NativeV2PlatformController::new_with_delivery_policy(
        ledger.clone(),
        allocator.clone(),
        DeliveryPolicy::Optional,
    )
    .await
    .unwrap();
    let mut params = requests::ask_request();
    let mut graph = serde_json::to_value(&params.submission.graph).unwrap();
    graph["initialInput"] = schema();
    graph["root"]["state"] = schema();
    let mut ask = graph["root"]["children"][0].clone();
    ask["input"] = schema();
    ask["input"]["fields"]["text"] = json!({"required":true,"type":{"kind":"string"}});
    ask["inputBindings"] = json!([
        {"target":["text"],"value":{"source":"state","path":["summary"]}},
        {"target":["issues"],"value":{"source":"state","path":["issues"]}},
        {"target":["count"],"value":{"source":"state","path":["count"]}},
        {"target":["summary"],"value":{"source":"state","path":["summary"]}}
    ]);
    let mut edit = graph["root"]["children"][1]["otherwise"].clone();
    edit["output"] = schema();
    edit["writeBindings"] = json!([
        {"value":{"node":edit["name"],"channel":"out","path":["issues"]},"target":["issues"]}
    ]);
    let done = json!({"kind":"succeed","name":"done","output":schema(),"bindings":[
        {"target":["issues"],"value":{"source":"state","path":["issues"]}},
        {"target":["count"],"value":{"source":"state","path":["count"]}},
        {"target":["summary"],"value":{"source":"state","path":["summary"]}}
    ]});
    graph["root"]["children"] = json!([ask, edit, done]);
    params.submission.graph = serde_json::from_value(graph).unwrap();
    params.submission.initial_input = values();
    let run = submit_test_request(&controller, params)
        .await
        .unwrap()
        .run_id;
    requests::suspended(&controller, &run).await;
    let pending = controller
        .inbox_show(InboxShowParams::new(run.clone()))
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(&pending.request.values).unwrap(),
        values()
    );
    let question = pending.request.id.clone();
    let receipt = controller
        .resume(branches::answer(&run, question.clone()))
        .await
        .unwrap();
    let TerminalResult::Succeeded { output } =
        terminal(&controller, &receipt.current_part_id).await
    else {
        panic!("body edit must complete");
    };
    let mut expected = values();
    expected["issues"][1]["body"] = json!("Changed after approval");
    assert_eq!(output, expected);
    controller
        .wait_runtime_settled(&receipt.current_part_id)
        .await;

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("runs.sqlite3");
    let disk = SqliteRunLedger::open(&path).unwrap();
    for row in ledger.list().await.unwrap() {
        let stored = ledger.get(&row.run_id).await.unwrap().unwrap();
        disk.create_or_get(CreateRun {
            run_id: row.run_id.clone(),
            submission_key: stored.submission_key,
            submission_digest: stored.submission_digest,
            admitted: stored.admitted,
        })
        .await
        .unwrap();
        let events = ledger
            .snapshot_and_tail(&row.run_id, None)
            .await
            .unwrap()
            .events;
        disk.append(
            &row.run_id,
            events.into_iter().map(|row| row.event).collect(),
        )
        .await
        .unwrap();
    }
    drop(disk);
    let disk = Arc::new(SqliteRunLedger::open(path).unwrap());
    let restarted = NativeV2PlatformController::new_with_delivery_policy(
        disk,
        allocator,
        DeliveryPolicy::Optional,
    )
    .await
    .unwrap();
    let archived = restarted
        .inbox_show(InboxShowParams {
            request_id: Some(question),
            ..InboxShowParams::new(run)
        })
        .await
        .unwrap();
    assert_eq!(archived.state, RequestState::Answered);
    assert_eq!(
        serde_json::to_value(archived.request.values).unwrap(),
        values()
    );
    assert_eq!(archived.request.text, values()["summary"].as_str().unwrap());
}
