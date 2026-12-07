//! Exercise the scheduler command with retained local history on every native CI lane.
use super::{Fixture, success};
use serde_json::{Value, json};
use std::fs;
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn lines(bytes: &[u8]) -> Vec<Value> {
    serde_json::Deserializer::from_slice(bytes)
        .into_iter()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn due_wait_batch_continues_mapped_waits_once_preserving_completed_work_and_edits() {
    let fixture = Fixture::new().outside_workspace();
    let mut graph: Value =
        serde_json::from_slice(&fs::read(fixture.root.path("graph.json")).unwrap()).unwrap();
    let first = graph["root"]["children"][0].clone();
    let mut last = first.clone();
    last["name"] = json!("last");
    let payload = json!({"kind":"record","fields":{
        "durationMs":{"required":true,"type":{"kind":"integer"}},
        "items":{"required":true,"type":{"kind":"array","items":{"kind":"integer"}}}
    }});
    graph["initialInput"] = payload.clone();
    graph["root"]["state"] = payload.clone();
    graph["root"]["children"] = json!([
        first,
        {"kind":"map","name":"timers","state":payload,"promotedStatePaths":[],
            "maxItems":2,"over":{"source":"state","path":["items"]},"body":{
                "kind":"verifier","name":"timer","worker":"builtin.request.wait@1",
                "input":{"kind":"record","fields":{"durationMs":{"required":false,"type":{"kind":"integer"}},"dueAt":{"required":false,"type":{"kind":"string"}}}},
                "output":{"kind":"null"},"signals":{"wait":["elapsed"]},
                "diagnostic":{"kind":"record","fields":{"message":{"required":true,"type":{"kind":"string"}}}},
                "inputBindings":[{"target":["durationMs"],"value":{"source":"state","path":["durationMs"]}}],
                "writeBindings":[],"attempts":1
            }},
        last,
        {"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}
    ]);
    fixture.write("graph.json", &graph);
    fixture.write("input.json", &json!({"durationMs":15000,"items":[1,2]}));
    let mut runtime: Value =
        serde_json::from_slice(&fs::read(fixture.root.path("runtime.json")).unwrap()).unwrap();
    runtime["globalAgents"] = json!({"postmortem":{"enabled":false}});
    runtime["nodes"]["worker"]["connections"]["openai"] =
        json!(["OPENAI_API_KEY", "FIXTURE_MODE", "FIXTURE_RECEIPTS"]);
    runtime["nodes"]["last"] = runtime["nodes"]["worker"].clone();
    runtime["nodes"]["timer"] = json!({"kind":"request"});
    fixture.write("runtime.json", &runtime);
    let receipts = fixture.root.path("calls.txt");
    let submitted = fixture
        .run_command("finish", true)
        .env("FIXTURE_RECEIPTS", &receipts)
        .output()
        .unwrap();
    success(&submitted);
    let submitted: Value = serde_json::from_slice(&submitted.stdout).unwrap();
    let id = submitted["runId"].as_str().unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let vectors = fixture.json(&["vectors", id]);
        if vectors["vectors"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["kind"] == "wait")
            .count()
            == 2
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "mapped waits never started: {vectors}"
        );
        std::thread::sleep(Duration::from_millis(30));
    }
    // An explicit suspension parks existing local timers without a new suspension policy.
    fixture.json(&["suspend", id]);
    let suspended = loop {
        let status = fixture.json(&["status", id]);
        if status["status"]["phase"] == "suspended" {
            break status;
        }
        assert!(Instant::now() < deadline, "wait never suspended: {status}");
        std::thread::sleep(Duration::from_millis(30));
    };
    assert_eq!(suspended["status"]["reason"], "wait");
    crate::inspection::wait_released(&fixture.root.path(&format!("state/runs/{id}")));
    fs::write(
        fixture.workspace.join("later-edit"),
        "preserve current bytes",
    )
    .unwrap();
    assert_eq!(fs::read_to_string(&receipts).unwrap().lines().count(), 1);
    let future = fixture.command(&["resume", "--due"]).output().unwrap();
    success(&future);
    assert_eq!(
        lines(&future.stdout),
        vec![json!({"attempted":0,"resumed":0,"failed":0})]
    );
    assert_eq!(fixture.json(&["status", id])["currentPartId"], id);
    let old_vectors = fixture.json(&["vectors", id]);
    let due = suspended["status"]["wait"]["dueAt"].as_u64().unwrap();
    while SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis()
        < u128::from(due)
    {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(30));
    }
    let missing_credentials = fixture.command(&["resume", "--due"]).output().unwrap();
    assert!(!missing_credentials.status.success());
    let refused = lines(&missing_credentials.stdout);
    assert_eq!(refused[0]["action"], "failed");
    assert_eq!(refused[0]["partId"], id);
    assert_eq!(
        refused.last().unwrap(),
        &json!({"attempted":1,"resumed":0,"failed":1})
    );
    assert_eq!(fixture.json(&["status", id])["currentPartId"], id);
    let start = |args: &[&str]| {
        fixture
            .command(args)
            .env("FIXTURE_MODE", "finish")
            .env("FIXTURE_RECEIPTS", &receipts)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let first = start(&["resume", "--due", "--controller", "contained"]);
    let second = start(&["resume", "--due"]);
    let manual = start(&["resume", id, "--part", id]);
    let results = [first, second, manual].map(|child| child.wait_with_output().unwrap());
    let mut accepted = Vec::new();
    for result in &results[..2] {
        let report = lines(&result.stdout);
        let summary = report.last().expect("batch summary");
        assert_eq!(
            result.status.success(),
            summary["failed"] == 0,
            "{result:?}"
        );
        for action in &report[..report.len() - 1] {
            assert_eq!(action["partId"], id);
            if action["action"] == "resumed" {
                accepted.push(action["result"]["currentPartId"].clone());
            } else {
                assert_eq!(action["action"], "failed");
            }
        }
    }
    if results[2].status.success() {
        let receipt: Value = serde_json::from_slice(&results[2].stdout).unwrap();
        accepted.push(receipt["currentPartId"].clone());
    }
    assert_eq!(accepted.len(), 1, "{results:?}");
    let finished = loop {
        let status = fixture.json(&["status", id]);
        if status["status"]["phase"] == "finished" {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "continuation did not finish: {status}"
        );
        std::thread::sleep(Duration::from_millis(30));
    };
    assert_eq!(
        finished["status"]["terminalResult"]["status"], "succeeded",
        "{finished}"
    );
    assert_eq!(finished["currentPartId"], accepted[0]);
    assert_eq!(fs::read_to_string(receipts).unwrap().lines().count(), 2);
    assert_eq!(
        fs::read_to_string(fixture.workspace.join("later-edit")).unwrap(),
        "preserve current bytes"
    );
    let vectors = fixture.json(&["vectors", id]);
    for old in old_vectors["vectors"].as_array().unwrap() {
        assert!(
            vectors["vectors"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["id"] == old["id"])
        );
    }
    let repeated = fixture.command(&["resume", "--due"]).output().unwrap();
    success(&repeated);
    assert_eq!(
        lines(&repeated.stdout),
        vec![json!({"attempted":0,"resumed":0,"failed":0})]
    );
}
