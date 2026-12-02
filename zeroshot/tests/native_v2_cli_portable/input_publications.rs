//! Request and final artifacts bound to accepted file inputs and answers publish their bytes.
use super::file_inputs::{receipt, settled};
use super::{Fixture, success};
use serde_json::{Value, json};
use std::fs;

fn ask(name: &str, output: Value, artifacts: Value, writes: Value) -> Value {
    json!({"kind":"verifier","name":name,"worker":"builtin.request.ask@1",
        "input":{"kind":"record","fields":{"text":{"required":true,"type":{"kind":"string"}}}},
        "output":output,"signals":{"decision":["approved"]},
        "diagnostic":{"kind":"record","fields":{"message":{"required":true,"type":{"kind":"string"}}}},
        "attempts":1,"inputBindings":[{"target":["text"],"value":{"source":"state","path":["text"]}}],
        "writeBindings":writes,"artifacts":artifacts})
}

fn bound(field: &str) -> Value {
    json!({"kind":"binding","value":{"source":"state","path":[field]}})
}

/// The protocol's `file-publication` fixture, extended with a filepath answer that a later
/// request and the final result publish once the answering request is known to have passed.
fn configure(fixture: &Fixture) {
    let mut graph: Value = serde_json::from_str(include_str!(
        "../../../protocol/openengine-cluster/v1/fixtures/graph/positive/file-publication.json"
    ))
    .unwrap();
    graph["root"]["state"]["fields"]["reply"] =
        json!({"required":false,"type":{"kind":"filepath"}});
    let state = graph["root"]["state"].clone();
    let reply =
        json!({"kind":"record","fields":{"reply":{"required":true,"type":{"kind":"filepath"}}}});
    let answered = json!({"kind":"seq","name":"answered","state":state,"promotedStatePaths":[],
        "children":[
            ask("review", json!({"kind":"record","fields":{}}),
                json!({"file":bound("file"),"reply":bound("reply")}), json!([])),
            {"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[],
             "artifacts":{"file":bound("file"),"reply":bound("reply"),
                          "seed":{"kind":"literal","path":"seed"}}}]});
    let approved = json!({"kind":"in","labels":["approved"],
        "value":{"source":"signal","name":"approval","field":"decision"}});
    graph["root"]["children"] = json!([
        ask("approval", reply, json!({"file":bound("file")}),
            json!([{"target":["reply"],"value":{"node":"approval","channel":"out","path":["reply"]}}])),
        {"kind":"choice","name":"approved","state":state,"promotedStatePaths":[],
         "branches":[{"when":approved,"node":answered}],
         "otherwise":{"kind":"fail","name":"rejected","reason":"rejected"}}
    ]);
    fixture.write("graph.json", &graph);
    let mut runtime: Value =
        serde_json::from_slice(&fs::read(fixture.root.path("runtime.json")).unwrap()).unwrap();
    runtime["nodes"] = json!({"approval":{"kind":"request"},"review":{"kind":"request"}});
    runtime["workspaceCheckpoints"] = true.into();
    fixture.write("runtime.json", &runtime);
}

fn download(fixture: &Fixture, artifact: &Value, name: &str) -> Vec<u8> {
    assert_eq!(artifact["kind"], "managed", "{artifact}");
    let destination = fixture.root.path(name);
    success(
        &fixture
            .command(&[
                "file",
                "download",
                artifact["address"]["path"].as_str().unwrap(),
                destination.to_str().unwrap(),
                "--run",
                artifact["address"]["scope"]["runId"].as_str().unwrap(),
            ])
            .output()
            .unwrap(),
    );
    fs::read(destination).unwrap()
}

fn request_artifacts(fixture: &Fixture, part: &str) -> Value {
    let request = fixture.json(&["inbox", "show", part, "--part", part]);
    assert_eq!(request["state"], "pending", "{request}");
    request["request"]["artifacts"].clone()
}

fn answer(fixture: &Fixture, id: &str, output: Value) -> String {
    let answer = json!({"signals":{"decision":"approved"},"output":output});
    fixture.write("answer.json", &answer);
    receipt(
        &fixture
            .command(&["answer", id, "--input"])
            .arg(fixture.root.path("answer.json"))
            .output()
            .unwrap(),
    )
}

#[test]
fn request_and_final_artifacts_publish_accepted_input_and_answer_files() {
    for managed in [false, true] {
        let fixture = Fixture::new().outside_workspace();
        configure(&fixture);
        fs::write(fixture.root.path("input.bin"), b"accepted input bytes").unwrap();
        fs::write(fixture.root.path("answer.bin"), b"accepted answer bytes").unwrap();
        fixture.write(
            "input.json",
            &json!({"text":"Review the file","file":fixture.root.path("input.bin")}),
        );
        let mut command = fixture.run_command("finish", true);
        command.arg("--workspace");
        if managed {
            command.arg("--copy-workspace");
        }
        let id = receipt(&command.output().unwrap());
        let status = settled(&fixture, &id, "suspended");
        let artifacts = request_artifacts(&fixture, &id);
        assert_eq!(
            download(&fixture, &artifacts["file"], "approval-file"),
            b"accepted input bytes",
            "{status}"
        );
        // Accepted bytes are frozen at admission; later edits never reach a publication.
        fs::write(fixture.root.path("input.bin"), b"later input edit").unwrap();
        let part = answer(
            &fixture,
            &id,
            json!({"reply":fixture.root.path("answer.bin")}),
        );
        fs::write(fixture.root.path("answer.bin"), b"later answer edit").unwrap();
        settled(&fixture, &part, "suspended");
        let artifacts = request_artifacts(&fixture, &part);
        assert_eq!(
            download(&fixture, &artifacts["file"], "review-file"),
            b"accepted input bytes"
        );
        assert_eq!(
            download(&fixture, &artifacts["reply"], "review-reply"),
            b"accepted answer bytes"
        );
        let part = answer(&fixture, &part, json!({}));
        let done = settled(&fixture, &part, "finished");
        assert_eq!(
            done["status"]["terminalResult"]["status"], "succeeded",
            "{done}"
        );
        let artifacts = &done["status"]["metadata"]["artifacts"];
        assert_eq!(
            download(&fixture, &artifacts["file"], "final-file"),
            b"accepted input bytes"
        );
        assert_eq!(
            download(&fixture, &artifacts["reply"], "final-reply"),
            b"accepted answer bytes"
        );
        // A workspace path keeps its placement's reference beside the captured inputs.
        assert_eq!(
            artifacts["seed"]["kind"],
            if managed { "managed" } else { "local" }
        );
    }
}
