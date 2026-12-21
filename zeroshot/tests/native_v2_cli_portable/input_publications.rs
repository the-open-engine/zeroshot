//! Request and final artifacts bound to accepted file inputs and answers publish their bytes.
use crate::fixture::{receipt, settled};
use super::{Fixture, success};
use serde_json::{Value, json};
use std::fs;
use std::time::{Duration, Instant};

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
    let request = fixture.json(&["inbox", "show", part]);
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

fn live_answer_publication(nested: bool) {
    let fixture = Fixture::new();
    let state = json!({"kind":"record","fields":{
        "text":{"required":true,"type":{"kind":"string"}},
        "reply":{"required":false,"type":{"kind":"filepath"}}
    }});
    let file = json!({"required":true,"type":{"kind":"filepath"}});
    let output = if nested {
        json!({"kind":"record","fields":{"bundle":{"required":true,"type":{
            "kind":"record","fields":{"file":file}
        }}}})
    } else {
        json!({"kind":"record","fields":{"file":file}})
    };
    let path = if nested {
        json!(["bundle", "file"])
    } else {
        json!(["file"])
    };
    let request = ask(
        "approval",
        output,
        json!({}),
        json!([
            {"target":["reply"],"value":{"node":"approval","channel":"out","path":path}}
        ]),
    );
    let mut graph: Value =
        serde_json::from_slice(&fs::read(fixture.root.path("graph.json")).unwrap()).unwrap();
    let mut sibling = graph["root"]["children"][0].clone();
    sibling["name"] = json!("sibling");
    sibling.as_object_mut().unwrap().remove("instructions");
    // The sibling is released after the answer; startup/checkpoint latency is not its deadline.
    sibling.as_object_mut().unwrap().remove("timeoutMs");
    graph["initialInput"] = state.clone();
    graph["root"]["state"] = state.clone();
    graph["root"]["children"] = json!([
        {"kind":"par","name":"parallel","state":state,"join":{"kind":"all"},
         "branches":[request,sibling],"promotedStatePaths":[["reply"]]},
        {"kind":"choice","name":"result","state":state,"promotedStatePaths":[],
         "branches":[{"when":{"kind":"in","labels":["approved"],
            "value":{"name":"approval","source":"signal","field":"decision"}},
          "node":{"kind":"succeed","name":"done","artifacts":{"data":bound("reply")},
            "output":{"kind":"record","fields":{"data":file}},
            "bindings":[{"target":["data"],"value":{"source":"state","path":["reply"]}}]}}],
         "otherwise":{"kind":"fail","name":"expired","reason":"expired"}}
    ]);
    fixture.write("graph.json", &graph);
    // No launch filepath may pre-create the file store and mask missing live-answer authority.
    fixture.write("input.json", &json!({"text":"Select a file"}));
    let release = serde_json::to_string(&fixture.root.path("release")).unwrap();
    let script = format!(
        "const fs=require('node:fs');const t=setInterval(()=>{{if(fs.existsSync({release})){{clearInterval(t);console.log('null')}}}},10)"
    );
    fixture.write("runtime.json", &json!({"harness":"codex","provider":"openai","size":"host",
        "workspaceCheckpoints":true,"activeMemory":{"repository":false,"graph":false},
        "globalAgents":{"postmortem":{"enabled":false}},
        "nodes":{"approval":{"kind":"request"},"sibling":{"kind":"script","command":["node","-e",script]}}}));
    let id = receipt(&fixture.run("finish", true));
    let deadline = Instant::now() + Duration::from_secs(60);
    let question = loop {
        let pending = fixture.json(&["inbox", "list"]);
        if let Some(row) = pending["requests"].as_array().unwrap().first() {
            assert_eq!(row["runId"], id);
            break row["requestId"].as_str().unwrap().to_owned();
        }
        assert!(Instant::now() < deadline, "{pending}");
        std::thread::sleep(Duration::from_millis(25));
    };
    fs::write(fixture.root.path("answer.bin"), b"accepted file bytes").unwrap();
    let output = if nested {
        json!({"bundle":{"file":fixture.root.path("answer.bin")}})
    } else {
        json!({"file":fixture.root.path("answer.bin")})
    };
    fixture.write(
        "answer.json",
        &json!({"signals":{"decision":"approved"},"output":output}),
    );
    assert_eq!(
        receipt(
            &fixture
                .command(&["answer", &id, "--request-id", &question, "--input"])
                .arg(fixture.root.path("answer.json"))
                .output()
                .unwrap()
        ),
        id
    );
    let detail = fixture.json(&["inbox", "show", &id, "--request-id", &question]);
    assert_eq!(detail["state"], "answered", "{detail}");
    assert_eq!(detail["answer"]["output"], output, "{detail}");
    fs::remove_file(fixture.root.path("answer.bin")).unwrap();
    fs::write(fixture.root.path("release"), b"release").unwrap();
    let status = settled(&fixture, &id, "finished");
    assert_eq!(
        status["status"]["terminalResult"]["status"], "succeeded",
        "{status}"
    );
    let retained = fixture.json(&["inbox", "show", &id, "--request-id", &question]);
    assert_eq!(retained["answer"], detail["answer"]);
    assert_eq!(retained["answeredBy"], detail["answeredBy"]);
    assert_eq!(
        download(
            &fixture,
            &status["status"]["metadata"]["artifacts"]["data"],
            "download.bin"
        ),
        b"accepted file bytes"
    );
}

#[test]
fn live_nested_file_answer_publishes_frozen_bytes_without_launch_file_inputs() {
    live_answer_publication(true);
}

#[test]
fn live_top_level_file_answer_publishes_frozen_bytes_without_launch_file_inputs() {
    live_answer_publication(false);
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

#[test]
fn accepted_staged_answer_releases_upload_and_preserves_published_bytes_after_handoff() {
    let fixture = Fixture::new().outside_workspace();
    configure(&fixture);
    fs::write(fixture.root.path("input.bin"), b"input bytes").unwrap();
    fixture.write(
        "input.json",
        &json!({"text":"Review the file","file":fixture.root.path("input.bin")}),
    );
    let id = receipt(
        &fixture
            .run_command("finish", true)
            .arg("--workspace")
            .output()
            .unwrap(),
    );
    settled(&fixture, &id, "suspended");
    let objects = fixture.root.path("state/files/objects");
    let before: std::collections::BTreeSet<_> = fs::read_dir(&objects)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    let source = fixture.root.path("answer.bin");
    fs::write(&source, b"accepted staged bytes").unwrap();
    let staged = fixture.json(&["file", "stage", source.to_str().unwrap()]);
    let upload = fs::read_dir(&objects)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| !before.contains(path))
        .unwrap();
    let question = fixture.json(&["inbox", "show", &id])["request"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(answer(&fixture, &id, json!({"reply":staged})), id);
    settled(&fixture, &id, "suspended");
    assert!(
        !upload.exists(),
        "confirmed acceptance must release the uploader's object"
    );
    let review = fixture.json(&["inbox", "show", &id]);
    assert_ne!(review["request"]["id"], question);
    assert_eq!(
        download(
            &fixture,
            &review["request"]["artifacts"]["reply"],
            "review-answer"
        ),
        b"accepted staged bytes"
    );
    let retained = fixture.json(&["inbox", "show", &id, "--request-id", &question]);
    assert_eq!(retained["answer"]["output"]["reply"], staged);
    assert_eq!(answer(&fixture, &id, json!({})), id);
    let status = settled(&fixture, &id, "finished");
    assert_eq!(status["status"]["terminalResult"]["status"], "succeeded");
    assert_eq!(
        download(
            &fixture,
            &status["status"]["metadata"]["artifacts"]["reply"],
            "final-answer"
        ),
        b"accepted staged bytes"
    );
    assert!(!upload.exists());
}

#[test]
fn file_cli_binds_legacy_request_beside_v5_publication_and_retains_both() {
    use std::sync::Arc;
    use openengine_cluster_protocol::{IdempotencyKey, RunId, UnixTimestampMillis};
    use openengine_cluster_server::identity::{
        BindingAttributes, ConnectionIdentity, ConnectionIdentityConfig, PrincipalId, TenantId,
    };
    use zeroshot_engine::native_v2_files::{
        DiskFileStore, FileAccess, FilePublicationOwner, SingleAccountFiles, TargetFileHost,
        publication::{FilePublication, canonical_address},
    };
    let fixture = Fixture::new().outside_workspace();
    let root = receipt(&fixture.run("finish", true));
    settled(&fixture, &root, "finished");
    let root = RunId::new(root);
    let identity = ConnectionIdentity::new(ConnectionIdentityConfig {
        principal: PrincipalId::new("local"),
        tenant: TenantId::new("local"),
        issued_at_ms: None,
        expires_at_ms: u64::MAX,
        binding_attributes: BindingAttributes::default(),
    });
    let store = DiskFileStore::open(
        fixture.root.path("state/files"),
        "local".to_owned(),
        Arc::new(SingleAccountFiles {
            principal: "local".to_owned(),
            tenant: "local".to_owned(),
        }),
    )
    .unwrap();
    let access = FileAccess {
        target: "local",
        identity: &identity,
    };
    let (_, signal) = tokio::sync::watch::channel(false);
    let mut receipts = Vec::new();
    for (owner, public, bytes) in [
        (
            FilePublicationOwner::Request {
                run_id: root.clone(),
                request: IdempotencyKey::new("old-question").unwrap(),
            },
            None,
            "legacy bytes",
        ),
        (
            FilePublicationOwner::Final {
                run_id: RunId::new("01900000-0000-7000-8000-000000000002"),
            },
            Some(root.clone()),
            "v5 bytes",
        ),
    ] {
        fs::write(fixture.workspace.join("proof"), bytes).unwrap();
        let files = store
            .capture_publication(
                &access,
                &fixture.workspace,
                &FilePublication {
                    owner,
                    public_run_id: public,
                    paths: [("report".parse().unwrap(), "proof".to_owned())]
                        .into_iter()
                        .collect(),
                    inputs: Vec::new(),
                    now: UnixTimestampMillis::new(1).unwrap(),
                    cancellation: zeroshot_engine::execution::driver::DriverCancellation::new(
                        signal.clone(),
                    ),
                    preflight: Arc::new(|_| Ok(())),
                },
            )
            .unwrap();
        let openengine_cluster_protocol::PublishedFile::Managed { address, .. } =
            files.values().next().unwrap()
        else {
            panic!("managed")
        };
        receipts.push(address.clone());
    }
    assert!(!store.public_run_is_bound(&root).unwrap());
    let listed = fixture.json(&["file", "list", "--run", root.as_str()]);
    assert_eq!(listed["paths"].as_array().unwrap().len(), 2, "{listed}");
    assert!(store.public_run_is_bound(&root).unwrap());
    let canonical = canonical_address(&root, &receipts[0]);
    // The mapping and frozen bytes survive removal of independently retained run state.
    fs::remove_dir_all(fixture.root.path(&format!("state/runs/{}", root.as_str()))).unwrap();
    for (index, (address, bytes)) in [
        (canonical, b"legacy bytes".as_slice()),
        (receipts[1].clone(), b"v5 bytes".as_slice()),
    ]
    .into_iter()
    .enumerate()
    {
        let artifact = json!({"kind":"managed", "target":"local", "address":address});
        assert_eq!(
            download(&fixture, &artifact, &format!("retained-{index}")),
            bytes
        );
    }
}
