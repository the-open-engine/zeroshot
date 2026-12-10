//! Exercise the host setting across environment-cleared fresh and successor controllers.
use super::{Fixture, run_directories, success};
use serde_json::{Value, json};
use std::fs;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SETTING: &str = "ZEROSHOT_WAIT_IN_PLACE_THRESHOLD";

fn phase(fixture: &Fixture, id: &str, expected: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let status = fixture.json(&["status", id]);
        if status["status"]["phase"] == expected {
            return status;
        }
        assert_ne!(status["status"]["phase"], "finished", "{status}");
        assert!(Instant::now() < deadline, "expected {expected}: {status}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

#[test]
fn local_wait_threshold_rejects_invalid_values_before_creating_runs() {
    let fixture = Fixture::new();
    for value in [
        "0",
        "-1",
        "+1",
        "1.5",
        "1s",
        " 1",
        "2592001",
        "18446744073709551616",
    ] {
        let before = run_directories(&fixture);
        let output = fixture
            .run_command("finish", false)
            .env(SETTING, value)
            .output()
            .unwrap();
        assert!(!output.status.success(), "accepted {value}: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(SETTING),
            "{output:?}"
        );
        assert_eq!(run_directories(&fixture), before);
    }
}

#[test]
fn local_wait_threshold_suspends_and_continues_with_and_without_workspace_checkpoints() {
    for checkpoints in [false, true] {
        let fixture = Fixture::new().outside_workspace();
        let mut graph: Value =
            serde_json::from_slice(&fs::read(fixture.root.path("graph.json")).unwrap()).unwrap();
        let worker = graph["root"]["children"][0].clone();
        let mut last = worker.clone();
        last["name"] = json!("last");
        let payload = json!({"kind":"record","fields":{"durationMs":{"required":true,"type":{"kind":"integer"}}}});
        let wait = |name: &str| {
            json!({
                "kind":"verifier","name":name,"worker":"builtin.request.wait@1",
                "input":{"kind":"record","fields":{"durationMs":{"required":false,"type":{"kind":"integer"}},"dueAt":{"required":false,"type":{"kind":"string"}}}},
                "output":{"kind":"null"},"signals":{"wait":["elapsed"]},
                "diagnostic":{"kind":"record","fields":{"message":{"required":true,"type":{"kind":"string"}}}},
                "inputBindings":[{"target":["durationMs"],"value":{"source":"state","path":["durationMs"]}}],
                "writeBindings":[],"attempts":1
            })
        };
        graph["initialInput"] = payload.clone();
        graph["root"]["state"] = payload;
        graph["root"]["children"] = json!([worker, wait("first_wait"), wait("second_wait"), last,
            {"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}]);
        fixture.write("graph.json", &graph);
        fixture.write("input.json", &json!({"durationMs":15000}));
        let mut runtime: Value =
            serde_json::from_slice(&fs::read(fixture.root.path("runtime.json")).unwrap()).unwrap();
        runtime["workspaceCheckpoints"] = json!(checkpoints);
        runtime["globalAgents"] = json!({"postmortem":{"enabled":false}});
        runtime["nodes"]["worker"]["connections"]["openai"] =
            json!(["OPENAI_API_KEY", "FIXTURE_MODE", "FIXTURE_RECEIPTS"]);
        runtime["nodes"]["last"] = runtime["nodes"]["worker"].clone();
        for name in ["first_wait", "second_wait"] {
            runtime["nodes"][name] = json!({"kind":"request"});
        }
        fixture.write("runtime.json", &runtime);
        let receipts = fixture.root.path("calls.txt");
        let submitted = fixture
            .run_command("finish", true)
            .env(SETTING, "1")
            .env("FIXTURE_RECEIPTS", &receipts)
            .output()
            .unwrap();
        success(&submitted);
        let submitted: Value = serde_json::from_slice(&submitted.stdout).unwrap();
        let id = submitted["runId"].as_str().unwrap();
        let mut previous_part = fixture.execution(id);
        for name in ["first_wait", "second_wait"] {
            let suspended = phase(&fixture, id, "suspended");
            assert_eq!(suspended["status"]["reason"], "wait", "{suspended}");
            assert_eq!(suspended["status"]["node"], name, "{suspended}");
            assert_eq!(suspended["runId"], id);
            assert_eq!(fixture.execution(id), previous_part);
            crate::inspection::wait_released(
                &fixture.root.path(&format!("state/runs/{previous_part}")),
            );
            assert_eq!(fs::read_to_string(&receipts).unwrap().lines().count(), 1);
            let vectors = fixture.json(&["vectors", id]);
            let due = suspended["status"]["wait"]["dueAt"].as_u64().unwrap();
            let wait = vectors["vectors"]
                .as_array()
                .unwrap()
                .iter()
                .rev()
                .find(|v| v["kind"] == "wait")
                .unwrap();
            assert_eq!(wait["dueAt"], due, "{vectors}");
            let before = run_directories(&fixture);
            let refused = fixture
                .command(&["resume", id])
                .env(SETTING, "1")
                .env("FIXTURE_MODE", "finish")
                .env("FIXTURE_RECEIPTS", &receipts)
                .output()
                .unwrap();
            assert!(
                !refused.status.success(),
                "early resume accepted: {refused:?}"
            );
            assert!(
                String::from_utf8_lossy(&refused.stderr).contains("due"),
                "{refused:?}"
            );
            assert_eq!(run_directories(&fixture), before);
            fs::write(fixture.workspace.join("later-edit"), "keep current bytes").unwrap();
            let deadline = Instant::now() + Duration::from_secs(120);
            while SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis()
                < u128::from(due)
            {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(30));
            }
            let resumed = fixture
                .command(&["resume", id])
                .env(SETTING, "1")
                .env("FIXTURE_MODE", "finish")
                .env("FIXTURE_RECEIPTS", &receipts)
                .output()
                .unwrap();
            success(&resumed);
            let resumed: Value = serde_json::from_slice(&resumed.stdout).unwrap();
            assert_eq!(resumed["runId"], id);
            let next = fixture.execution(id);
            assert_ne!(next, previous_part);
            previous_part = next;
        }
        let finished = phase(&fixture, id, "finished");
        assert_eq!(
            finished["status"]["terminalResult"]["status"], "succeeded",
            "{finished}"
        );
        assert_eq!(fs::read_to_string(&receipts).unwrap().lines().count(), 2);
        assert_eq!(
            fs::read_to_string(fixture.workspace.join("later-edit")).unwrap(),
            "keep current bytes"
        );
    }
}
