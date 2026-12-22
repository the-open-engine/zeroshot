//! Real resumed worker and postmortem subprocesses retain the original public run identity.
use super::{Fixture, success};
use super::fixture::{receipt, settled};
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[test]
fn postmortem_environment_keeps_original_run_after_answer_handoff() {
    let fixture = Fixture::new();
    let mut graph: Value =
        serde_json::from_slice(&std::fs::read(fixture.root.path("graph.json")).unwrap()).unwrap();
    let text =
        json!({"kind":"record","fields":{"text":{"required":true,"type":{"kind":"string"}}}});
    let worker = graph["root"]["children"][0].clone();
    graph["initialInput"] = text.clone();
    graph["root"]["state"] = text.clone();
    graph["root"]["children"] = json!([
        {"kind":"verifier","name":"ask","worker":"builtin.request.ask@1",
         "input":text,"output":{"kind":"record","fields":{}},"signals":{},
         "diagnostic":{"kind":"record","fields":{"message":{"required":true,"type":{"kind":"string"}}}},
         "attempts":1,"inputBindings":[{"target":["text"],"value":{"source":"state","path":["text"]}}],"writeBindings":[]},
        worker,
        {"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}
    ]);
    fixture.write("graph.json", &graph);
    fixture.write("input.json", &json!({"text":"Synthetic request"}));
    fixture.write("runtime.json", &json!({
        "harness":"codex","provider":"openai","size":"host",
        "activeMemory":{"repository":false,"graph":true},
        "globalAgents":{"postmortem":{"enabled":true}},
        "nodes":{"ask":{"kind":"request"},"worker":{"kind":"agent","model":"fixture-owned-model",
            "connections":{"openai":["OPENAI_API_KEY","FIXTURE_MODE"]}}}
    }));
    fixture.write("answer.json", &json!({"signals":{},"output":{}}));
    let run = receipt(&fixture.run("postmortem-env", true));
    settled(&fixture, &run, "suspended");
    let request = fixture.json(&["inbox", "show", &run]);
    let answer = fixture
        .command(&[
            "answer",
            &run,
            "--request-id",
            request["request"]["id"].as_str().unwrap(),
            "--input",
        ])
        .arg(fixture.root.path("answer.json"))
        .env("FIXTURE_MODE", "postmortem-env")
        .output()
        .unwrap();
    success(&answer);
    assert_eq!(
        serde_json::from_slice::<Value>(&answer.stdout).unwrap()["runId"],
        run
    );
    let status = settled(&fixture, &run, "finished");
    assert_eq!(status["status"]["terminalResult"]["status"], "succeeded");
    let rows: Vec<Value> = std::fs::read_to_string(fixture.workspace.join("environment.ndjson"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let roles: BTreeSet<_> = rows
        .iter()
        .map(|row| row["node"].as_str().unwrap())
        .collect();
    assert_eq!(
        roles,
        BTreeSet::from([
            "worker",
            "active_memory_graph",
            "active_memory_graph_maintenance"
        ])
    );
    for row in rows {
        assert_eq!(row["runId"], run, "{row}");
        assert_eq!(row["personalMcpDisabled"], row["node"] != "worker", "{row}");
        assert!(row["execution"].as_str().unwrap().starts_with("nv2-"));
    }
}
