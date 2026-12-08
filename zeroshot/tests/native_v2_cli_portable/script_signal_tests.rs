use crate::fixture::{Fixture, success};
use openengine_cluster_protocol::RunId;
use serde_json::{Value, json};
use std::sync::Arc;
use zeroshot_engine::native_v2_observability::NativeV2Observability;
use zeroshot_engine::v2_run_ledger::sqlite::SqliteRunLedger;

#[test]
fn script_stderr_survives_input_failure_and_oversized_stdout() {
    for mode in ["stdin", "stdout"] {
        let fixture = Fixture::new();
        let python = fixture
            .sdk_command("import sys; print(sys.executable)")
            .output()
            .unwrap();
        success(&python);
        let python = String::from_utf8(python.stdout).unwrap();
        let mut graph: Value =
            serde_json::from_slice(&std::fs::read(fixture.root.path("graph.json")).unwrap())
                .unwrap();
        let payload =
            json!({"kind":"record","fields":{"blob":{"type":{"kind":"string"},"required":true}}});
        graph["initialInput"] = payload.clone();
        graph["root"]["state"] = payload.clone();
        graph["root"]["children"][0]
            .as_object_mut()
            .unwrap()
            .remove("instructions");
        graph["root"]["children"][0]["input"] = payload.clone();
        graph["root"]["children"][0]["inputBindings"] =
            json!([{"target":["blob"],"value":{"source":"state","path":["blob"]}}]);
        graph["root"]["children"][1]["state"] = payload;
        fixture.write("graph.json", &graph);
        fixture.write("input.json", &json!({"blob":"x".repeat(256 * 1024)}));
        let source = format!(
            r#"
import os, sys, time, json
print(json.dumps({{'event':'progress','message':'after-transfer-progress'}}), file=sys.stderr, flush=True)
print('after-transfer-error ' + os.environ['SCRIPT_TOKEN'], file=sys.stderr, flush=True)
sys.stderr.write('after-transfer-partial')
sys.stderr.flush()
if {mode:?} == 'stdin': os.close(0)
else:
    sys.stdin.read()
    sys.stdout.buffer.write(b'x' * (8 * 1024 * 1024 + 1))
    sys.stdout.flush()
    sys.stdout.close()
# Keep the emitted partial line pending until cleanup closes stderr.
time.sleep(0.1)
sys.exit(1)
"#
        );
        fixture.write(
            "runtime.json",
            &json!({
                "harness":"codex","provider":"openai","size":"host","workspaceCheckpoints":false,
                "activeMemory":{"repository":false,"graph":false},
                "globalAgents":{"postmortem":{"enabled":false}},
                "nodes":{"worker":{"kind":"script","connections":{"openai":["SCRIPT_TOKEN"]},
                    "command":[python.trim(),"-X","utf8","-c",source]}}
            }),
        );
        let finished = fixture
            .run_command("finish", false)
            .env("SCRIPT_TOKEN", "private-transfer-key")
            .output()
            .unwrap();
        assert_eq!(finished.status.code(), Some(1), "{finished:?}");
        let receipt: Value =
            serde_json::from_slice(finished.stdout.split(|byte| *byte == b'\n').next().unwrap())
                .unwrap();
        let logs = fixture
            .command(&["logs", receipt["runId"].as_str().unwrap()])
            .output()
            .unwrap();
        success(&logs);
        let logs = String::from_utf8(logs.stdout).unwrap();
        let mut found = Vec::new();
        for line in logs.lines() {
            let record: Value = serde_json::from_str(line).unwrap();
            let message = record["record"]["message"].as_str().unwrap().trim_end();
            if message.contains("after-transfer-") {
                if message.starts_with('{') {
                    let event: Value = serde_json::from_str(message).unwrap();
                    assert_eq!(
                        event,
                        json!({"event":"progress","message":"after-transfer-progress"})
                    );
                    found.push(("progress".to_owned(), record["record"]["level"].clone()));
                } else {
                    found.push((message.to_owned(), record["record"]["level"].clone()));
                }
            }
        }
        assert_eq!(
            found,
            vec![
                ("progress".to_owned(), json!("info")),
                ("after-transfer-error [REDACTED]".to_owned(), json!("error")),
                ("after-transfer-partial".to_owned(), json!("error")),
            ],
            "transfer diagnostics must persist exactly once: {mode}"
        );
        assert!(!logs.contains("private-transfer-key"));
        assert!(logs.contains("script_timing"));
        // Windows can acknowledge this input into Tokio's blocking write buffer before
        // the child closes stdin. That yields an ordinary process failure instead of a
        // transfer failure; oversized stdout still forces transfer cleanup on every OS.
        assert!(
            logs.contains(if mode == "stdin" {
                "script stdin did not accept complete JSON input"
            } else {
                "script output exceeds 8 MiB"
            }) || (cfg!(windows) && mode == "stdin" && logs.contains("script process failed")),
            "unexpected failure diagnostic for {mode}: {logs}"
        );
    }
}

#[test]
fn script_stderr_reaches_logs_and_attach_before_exit() {
    use std::time::{Duration, Instant};

    let fixture = Fixture::new();
    let node = std::process::Command::new("node")
        .args(["-p", "process.execPath"])
        .output()
        .unwrap();
    success(&node);
    let node = String::from_utf8(node.stdout).unwrap();
    let mut graph: Value =
        serde_json::from_slice(&std::fs::read(fixture.root.path("graph.json")).unwrap()).unwrap();
    let mut worker = graph["root"]["children"][0].clone();
    worker.as_object_mut().unwrap().remove("instructions");
    worker.as_object_mut().unwrap().remove("timeoutMs");
    graph["root"]["children"] = json!([
        worker,
        {"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}
    ]);
    fixture.write("graph.json", &graph);
    let release = fixture.root.path("release");
    // Release even after an assertion fails, so a regression cannot leave a blocked worker.
    struct Release(std::path::PathBuf);
    impl Drop for Release {
        fn drop(&mut self) {
            let _ = std::fs::write(&self.0, "ready");
        }
    }
    let release = Release(release);
    let attach_ready = fixture.root.path("attach-ready");
    let secret = "private-live-\"quoted\nsecond-live\\tail\r\t\u{8}\u{c}";
    let source = format!(
        "const fs = require('node:fs'); fs.readFileSync(0); \
         console.error(JSON.stringify({{event:'progress',message:'live-progress',token:process.env.OPENAI_API_KEY}})); \
         console.error(JSON.stringify({{event:'action',message:'live-action'}})); \
         console.error(process.env.OPENAI_API_KEY); \
         console.error(process.env.SCRIPT_LONG); \
         console.error('ordinary-diagnostic'); \
         let attached = false; \
         const timer = setInterval(() => {{\
           if(!attached && fs.existsSync({})) {{attached=true; console.error(JSON.stringify({{event:'progress',message:'attach-progress'}}));}} \
           if(fs.existsSync({})) {{clearInterval(timer); process.exitCode=1;}}}}, 20);",
        serde_json::to_string(&attach_ready).unwrap(),
        serde_json::to_string(&release.0).unwrap(),
    );
    fixture.write(
        "runtime.json",
        &json!({
            "harness":"codex","provider":"openai","size":"host","workspaceCheckpoints":false,
            "activeMemory":{"repository":false,"graph":false},
            "globalAgents":{"postmortem":{"enabled":false}},
            "nodes":{"worker":{"kind":"script","connections":{"openai":["OPENAI_API_KEY","SCRIPT_LONG"]},
                "command":[node.trim(),"-e",source]}}
        }),
    );
    let started = fixture
        .run_command("finish", true)
        .env("OPENAI_API_KEY", secret)
        .env("SCRIPT_LONG", "long-live-secret".repeat(1200))
        .output()
        .unwrap();
    success(&started);
    let receipt: Value = serde_json::from_slice(&started.stdout).unwrap();
    let id = receipt["runId"].as_str().unwrap();
    struct StopOnPanic<'a>(&'a Fixture, &'a str);
    impl Drop for StopOnPanic<'_> {
        fn drop(&mut self) {
            if std::thread::panicking() {
                let _ = self.0.command(&["force-stop", self.1]).output();
            }
        }
    }
    let _cleanup = StopOnPanic(&fixture, id);
    let records = live_script_records(&fixture, &["logs", id], "ordinary-diagnostic", None);
    assert!(!release.0.exists());
    let status = fixture.json(&["status", id]);
    assert!(status["status"]["terminalResult"].is_null());
    for (message, level) in [
        ("live-progress", "info"),
        ("live-action", "info"),
        ("ordinary-diagnostic", "error"),
    ] {
        let record = records
            .iter()
            .find(|record| {
                record["record"]["message"]
                    .as_str()
                    .is_some_and(|text| text.contains(message))
            })
            .expect("stderr must be durable before exit");
        assert_eq!(record["record"]["level"], level);
    }
    let logged = serde_json::to_string(&records).unwrap();
    for fragment in ["private-live-", "second-live", "long-live-secret"] {
        assert!(!logged.contains(fragment), "credential leaked");
    }
    assert!(logged.contains("diagnostics omitted"));
    let execution = status["status"]["activeExecutions"][0]["execution"]
        .as_str()
        .unwrap();
    let attached = live_script_records(
        &fixture,
        &["attach", id, execution],
        "attach-progress",
        Some(attach_ready),
    );
    assert!(
        attached
            .iter()
            .any(|record| record.to_string().contains("attach-progress")),
        "{attached:?}"
    );
    drop(release);
    let deadline = Instant::now() + Duration::from_secs(40);
    let status = loop {
        let status = fixture.json(&["status", id]);
        if !status["status"]["terminalResult"].is_null() {
            break status;
        }
        assert!(Instant::now() < deadline, "script failed to settle");
        std::thread::sleep(Duration::from_millis(20));
    };
    let watched = fixture.command(&["watch", id]).output().unwrap();
    assert_eq!(watched.status.code(), Some(1));
    let failure = String::from_utf8(watched.stderr).unwrap();
    assert!(!failure.contains("live-progress"), "{failure}");
    assert!(!failure.contains("live-action"), "{failure}");
    assert!(!failure.contains("attach-progress"), "{failure}");
    let logs = fixture.command(&["logs", id]).output().unwrap();
    success(&logs);
    let logs = String::from_utf8(logs.stdout).unwrap();
    let errors = logs
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|record| record["record"]["level"] == "error")
        .collect::<Vec<_>>();
    // RunFailure collects only Error records when it falls back to the durable log.
    let errors = serde_json::to_string(&errors).unwrap();
    assert!(errors.contains("ordinary-diagnostic"));
    for progress in ["live-progress", "live-action", "attach-progress"] {
        assert!(!errors.contains(progress), "{errors}");
    }
    for fragment in ["private-live-", "second-live", "long-live-secret"] {
        assert!(!logs.contains(fragment), "credential leaked");
        assert!(!status.to_string().contains(fragment), "credential leaked");
    }
    assert_eq!(logs.matches("live-progress").count(), 1);
    assert_eq!(logs.matches("live-action").count(), 1);
    assert!(logs.contains("script_timing"));
}

fn live_script_records(
    fixture: &Fixture,
    arguments: &[&str],
    expected: &str,
    trigger: Option<std::path::PathBuf>,
) -> Vec<Value> {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    use std::time::Duration;
    let mut child = fixture
        .command(arguments)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let expected = expected.to_owned();
    let (send, receive) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut records = Vec::new();
        for line in BufReader::new(stdout).lines() {
            let line = line.unwrap();
            let record: Value = serde_json::from_str(&line).unwrap();
            if record["event"]["type"] == "working"
                && let Some(path) = &trigger
            {
                std::fs::write(path, "ready").unwrap();
            }
            let found = line.contains(&expected);
            records.push(record);
            if found {
                break;
            }
        }
        let _ = send.send(records);
    });
    let records = receive.recv_timeout(Duration::from_secs(40));
    let _ = child.kill();
    child.wait().unwrap();
    reader.join().unwrap();
    records.unwrap_or_else(|_| receive.try_recv().unwrap_or_default())
}

#[test]
fn script_stderr_redacts_json_unicode_and_multiline_pieces_in_durable_logs() {
    let fixture = Fixture::new();
    let python = fixture
        .sdk_command("import sys; print(sys.executable)")
        .output()
        .unwrap();
    success(&python);
    let python = String::from_utf8(python.stdout).unwrap();
    let mut graph: Value =
        serde_json::from_slice(&std::fs::read(fixture.root.path("graph.json")).unwrap()).unwrap();
    let mut worker = graph["root"]["children"][0].clone();
    worker.as_object_mut().unwrap().remove("instructions");
    worker["output"] = json!({"kind":"null"});
    graph["root"]["children"] = json!([
        worker,
        {"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}
    ]);
    fixture.write("graph.json", &graph);
    let source = r#"
import sys, os, json
sys.stdin.read()
unicode = os.environ['SCRIPT_UNICODE']
pieces = os.environ['SCRIPT_MULTILINE'].split('\n')
payload = {
    'token': 'prefix ' + unicode + ' suffix',
    'pieces': pieces,
    'nested': [{unicode: pieces[1]}],
    'overlap': os.environ['SCRIPT_LEFT'] + os.environ['SCRIPT_RIGHT'][2:],
    'slash': os.environ['SCRIPT_SLASH'],
}
for ascii, event in [(True, 'progress'), (False, 'action')]:
    print(json.dumps({'event': event, 'marker': 'encoded-json-credential', 'payload': payload}, ensure_ascii=ascii), file=sys.stderr)
for piece in pieces:
    print('bare-fragment=' + json.dumps(piece)[1:-1], file=sys.stderr)
    print('quoted-fragment=' + json.dumps(piece), file=sys.stderr)
print('prefixed-json=' + json.dumps({'token': unicode}), file=sys.stderr)
print('malformed-json=' + json.dumps({'token': unicode})[:-1], file=sys.stderr)
nested = unicode
for _ in range(140): nested = [nested]
print(json.dumps({'event': 'progress', 'marker': 'deep-json-credential', 'value': nested}), file=sys.stderr)
print('null')
"#;
    fixture.write("runtime.json", &json!({
        "harness":"codex","provider":"openai","size":"host","workspaceCheckpoints":false,
        "activeMemory":{"repository":false,"graph":false},
        "globalAgents":{"postmortem":{"enabled":false}},
        "nodes":{"worker":{"kind":"script",
            "connections":{"openai":["SCRIPT_UNICODE","SCRIPT_MULTILINE","SCRIPT_LEFT","SCRIPT_RIGHT","SCRIPT_SLASH"]},
                "command":[python.trim(),"-X","utf8","-c",source]}}
    }));
    let finished = fixture
        .run_command("finish", false)
        .env("SCRIPT_UNICODE", "credential-é-🔐-tail")
        .env("SCRIPT_MULTILINE", "first-\"\\\nsecond-quote\"\\end")
        .env("SCRIPT_LEFT", "ababa")
        .env("SCRIPT_RIGHT", "babac")
        .env("SCRIPT_SLASH", "private/path")
        .output()
        .unwrap();
    success(&finished);
    let receipt: Value =
        serde_json::from_slice(finished.stdout.split(|byte| *byte == b'\n').next().unwrap())
            .unwrap();
    let logs = fixture
        .command(&["logs", receipt["runId"].as_str().unwrap()])
        .output()
        .unwrap();
    success(&logs);
    let logs = String::from_utf8(logs.stdout).unwrap();
    let mut count = 0;
    let mut fragments = 0;
    let mut prefixed = 0;
    let mut deep = 0;
    for line in logs.lines() {
        let record: Value = serde_json::from_str(line).unwrap();
        let message = record["record"]["message"].as_str().unwrap();
        if let Some(piece) = message.strip_prefix("bare-fragment=") {
            assert_eq!(
                piece.trim_end(),
                "[REDACTED]",
                "escaped diagnostics must be redacted"
            );
            assert_eq!(record["record"]["level"], "error");
            fragments += 1;
            continue;
        }
        if let Some(piece) = message.strip_prefix("quoted-fragment=") {
            assert_eq!(
                piece.trim_end(),
                "\"[REDACTED]\"",
                "escaped diagnostics must be redacted"
            );
            assert_eq!(record["record"]["level"], "error");
            fragments += 1;
            continue;
        }
        if message.starts_with("prefixed-json=") || message.starts_with("malformed-json=") {
            assert!(message.contains("[REDACTED]"), "{message}");
            assert!(!message.contains("credential-"), "{message}");
            assert_eq!(record["record"]["level"], "error");
            prefixed += 1;
            continue;
        }
        if message.contains("deep-json-credential")
            && let Ok(fields) = serde_json::from_str::<
                std::collections::BTreeMap<String, &serde_json::value::RawValue>,
            >(message)
        {
            let mut nested = fields["value"].get().trim();
            for _ in 0..140 {
                nested = nested.strip_prefix('[').unwrap().trim();
                nested = nested.strip_suffix(']').unwrap().trim();
            }
            assert_eq!(
                serde_json::from_str::<String>(nested).unwrap(),
                "[REDACTED]",
                "deep credentials must be redacted"
            );
            assert_eq!(record["record"]["level"], "info");
            deep += 1;
            continue;
        }
        // The same check also catches credentials in the base's final multi-line stderr blob.
        for line in message.lines() {
            let Ok(value) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if value["marker"] != "encoded-json-credential" {
                continue;
            }
            assert_eq!(
                value["payload"],
                json!({
                    "token":"prefix [REDACTED] suffix", "pieces":["[REDACTED]","[REDACTED]"],
                    "nested":[{"[REDACTED]":"[REDACTED]"}], "overlap":"[REDACTED]", "slash":"[REDACTED]",
                }),
                "decoded stderr credentials must be redacted"
            );
            assert_eq!(record["record"]["level"], "info");
            count += 1;
        }
    }
    assert_eq!(
        count, 2,
        "both escaped and literal JSON records must persist"
    );
    assert_eq!(fragments, 4);
    assert_eq!(prefixed, 2);
    assert_eq!(deep, 1);
}

#[test]
fn script_verifiers_reject_positional_arrays_while_steps_accept_arrays() {
    for kind in ["step", "verifier"] {
        let fixture = Fixture::new();
        let node = std::process::Command::new("node")
            .args(["-p", "process.execPath"])
            .output()
            .unwrap();
        success(&node);
        let node = String::from_utf8(node.stdout).unwrap();
        let mut graph: Value =
            serde_json::from_slice(&std::fs::read(fixture.root.path("graph.json")).unwrap())
                .unwrap();
        let mut script = graph["root"]["children"][0].clone();
        script.as_object_mut().unwrap().remove("instructions");
        script["kind"] = json!(kind);
        let output = if kind == "verifier" {
            script["signals"] = json!({"status":["ready"]});
            script["diagnostic"] = json!({"kind":"record","fields":{}});
            json!([null, {"status":"ready"}, {}])
        } else {
            script["output"] = json!({"kind":"array","items":{"kind":"string"}});
            json!(["plain", "step", "output"])
        };
        graph["root"]["children"] = json!([
            script,
            {"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}
        ]);
        fixture.write("graph.json", &graph);
        let command =
            format!("require('node:fs').readFileSync(0); console.log(JSON.stringify({output}));");
        fixture.write(
            "runtime.json",
            &json!({
                "harness":"codex","provider":"openai","size":"host","workspaceCheckpoints":false,
                "activeMemory":{"repository":false,"graph":false},
                "globalAgents":{"postmortem":{"enabled":false}},
                "nodes":{"worker":{"kind":"script","command":[node.trim(),"-e",command]}}
            }),
        );
        let result = fixture.run("finish", false);
        assert_eq!(result.status.code(), Some(i32::from(kind == "verifier")));
        let receipt: Value =
            serde_json::from_slice(result.stdout.split(|byte| *byte == b'\n').next().unwrap())
                .unwrap();
        let id = receipt["runId"].as_str().unwrap();
        let logs = fixture.command(&["logs", id]).output().unwrap();
        success(&logs);
        let logs = String::from_utf8(logs.stdout).unwrap();
        let records = logs
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        let timing = records
            .iter()
            .filter_map(|record| record["record"]["message"].as_str())
            .filter_map(|message| serde_json::from_str::<Value>(message).ok())
            .find(|value| value["event"] == "script_timing")
            .unwrap();
        assert_eq!(timing["succeeded"], kind == "step");
        if kind == "verifier" {
            let status = fixture.json(&["status", id]);
            let terminal = &status["status"]["terminalResult"];
            assert_eq!(terminal["reason"], "unhandled");
            let cause = terminal["context"]["primary"]["message"].as_str().unwrap();
            assert!(cause.contains("worker") && cause.contains("malformed"));
            assert!(logs.contains("script output violates declared schema"));
            assert!(terminal["context"].get("verifiers").is_none());
        }
        assert!(!fixture.workspace.join("mutation.txt").exists());
    }
}

#[test]
fn malformed_script_verifier_logs_redact_escaped_connection_credentials() {
    for secret in [
        "malformed-fixture-plain",
        "malformed-fixture-\"quoted\nline\\secret\r\t\u{8}\u{c}",
    ] {
        let fixture = Fixture::new();
        let node = std::process::Command::new("node")
            .args(["-p", "process.execPath"])
            .output()
            .unwrap();
        success(&node);
        let node = String::from_utf8(node.stdout).unwrap();
        let mut graph: Value =
            serde_json::from_slice(&std::fs::read(fixture.root.path("graph.json")).unwrap())
                .unwrap();
        let mut verifier = graph["root"]["children"][0].clone();
        verifier["kind"] = json!("verifier");
        verifier.as_object_mut().unwrap().remove("instructions");
        verifier["signals"] = json!({"status":["ready"]});
        verifier["diagnostic"] = json!({"kind":"null"});
        graph["root"]["children"] = json!([
            verifier,
            {"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}
        ]);
        fixture.write("graph.json", &graph);
        fixture.write("runtime.json", &json!({
            "harness":"codex","provider":"openai","size":"host","workspaceCheckpoints":false,
            "activeMemory":{"repository":false,"graph":false},
            "globalAgents":{"postmortem":{"enabled":false}},
            "nodes":{"worker":{"kind":"script","connections":{"openai":["OPENAI_API_KEY"]},
                "command":[node.trim(),"-e",
                    "require('node:fs').readFileSync(0); console.log(JSON.stringify({output:null, signals:process.env.OPENAI_API_KEY, diagnostic:null}));"]}}
        }));
        let result = fixture
            .run_command("finish", false)
            .env("OPENAI_API_KEY", secret)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1));
        let receipt: Value =
            serde_json::from_slice(result.stdout.split(|byte| *byte == b'\n').next().unwrap())
                .unwrap();
        let id = receipt["runId"].as_str().unwrap();
        let status = fixture.json(&["status", id]);
        let terminal = &status["status"]["terminalResult"];
        assert_eq!(terminal["reason"], "unhandled");
        let cause = terminal["context"]["primary"]["message"].as_str().unwrap();
        assert!(cause.contains("worker") && cause.contains("malformed"));
        let logs = fixture.command(&["logs", id]).output().unwrap();
        success(&logs);
        let logs = String::from_utf8(logs.stdout).unwrap();
        let diagnostic = logs
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|record| {
                record["record"]["message"].as_str().is_some_and(|message| {
                    message.contains("script output violates declared schema")
                })
            })
            .unwrap();
        let message = diagnostic["record"]["message"].as_str().unwrap();
        assert!(message.contains("[REDACTED]"), "{message}");
        for public in [
            logs,
            status.to_string(),
            String::from_utf8(result.stdout).unwrap(),
            String::from_utf8(result.stderr).unwrap(),
        ] {
            assert!(!public.contains("malformed-fixture-"), "{public}");
        }
        assert!(!fixture.workspace.join("mutation.txt").exists());
    }
}

#[test]
fn script_verifier_signals_route_and_persist_without_model_calls() {
    for label in ["ready", "logged_out"] {
        let fixture = Fixture::new();
        let node = std::process::Command::new("node")
            .args(["-p", "process.execPath"])
            .output()
            .unwrap();
        success(&node);
        let node = String::from_utf8(node.stdout).unwrap();
        let empty = json!({"kind":"record","fields":{}});
        let diagnostic = json!({"kind":"record","fields":{
            "reason":{"type":{"kind":"string"},"required":true}
        }});
        let step = |name| {
            json!({
                "kind":"step", "name":name, "worker":"test.route@1",
                "input":{"kind":"null"}, "output":{"kind":"string"},
                "inputBindings":[], "writeBindings":[], "attempts":1
            })
        };
        fixture.write(
            "graph.json",
            &json!({
                "profile":"openengine.graph.full/v1", "initialInput":empty,
                "policy":{"policy":"policy.native-v2@1","default":"deny"},
                "root":{"kind":"seq","name":"root","state":empty,"promotedStatePaths":[],
                    "children":[
                        {"kind":"verifier","name":"probe","worker":"test.probe@1",
                            "input":{"kind":"null"},"output":{"kind":"null"},
                            "inputBindings":[],"writeBindings":[],"attempts":1,
                            "signals":{"status":["ready","logged_out"]},"diagnostic":diagnostic},
                        {"kind":"choice","name":"route","state":empty,"promotedStatePaths":[],
                            "branches":[{"when":{"kind":"in",
                                "value":{"source":"signal","name":"probe","field":"status"},
                                "labels":["ready"]},"node":step("ready")}],
                            "otherwise":{"kind":"seq","name":"reject","state":empty,
                                "promotedStatePaths":[],"children":[step("logged_out"),
                                    {"kind":"fail","name":"stop","reason":"rejected"}]}},
                        {"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}
                    ]}
            }),
        );
        fixture.write("input.json", &json!({}));
        let probe = format!(
            "const fs = require('node:fs'); JSON.parse(fs.readFileSync(0, 'utf8')); \
             if (process.env.ZEROSHOT_NODE_KIND !== 'verifier') process.exit(9); \
             console.log(JSON.stringify({{output:null,signals:{{status:{label:?}}},\
             diagnostic:{{reason:'Session observation: {label}; token=' + process.env.OPENAI_API_KEY}}}}));"
        );
        let mut bindings = serde_json::Map::new();
        bindings.insert(
            "probe".to_owned(),
            json!({"kind":"script","command":[node.trim(),"-e",probe],
                "connections":{"openai":["OPENAI_API_KEY"]}}),
        );
        for branch in ["ready", "logged_out"] {
            let source = format!(
                "const fs = require('node:fs'); JSON.parse(fs.readFileSync(0, 'utf8')); \
                 fs.writeFileSync('route.txt', {branch:?}); console.log(JSON.stringify({branch:?}));"
            );
            bindings.insert(
                branch.to_owned(),
                json!({"kind":"script","command":[node.trim(),"-e",source]}),
            );
        }
        fixture.write(
            "runtime.json",
            &json!({
                "harness":"codex","provider":"openai","size":"host","workspaceCheckpoints":false,
                "activeMemory":{"repository":false,"graph":false},
                "globalAgents":{"postmortem":{"enabled":false}},"nodes":bindings
            }),
        );
        success(
            &fixture
                .run_command("finish", false)
                .arg("--validate-only")
                .output()
                .unwrap(),
        );
        let result = fixture.run("finish", false);
        if label == "ready" {
            success(&result);
        } else {
            assert_eq!(result.status.code(), Some(1));
        }
        assert_eq!(
            std::fs::read_to_string(fixture.workspace.join("route.txt")).unwrap(),
            label
        );
        assert!(
            !fixture.workspace.join("mutation.txt").exists(),
            "agent harness was invoked"
        );
        let receipt: Value =
            serde_json::from_slice(result.stdout.split(|byte| *byte == b'\n').next().unwrap())
                .unwrap();
        let id = receipt["runId"].as_str().unwrap();
        let status = fixture.json(&["status", id]);
        let terminal = &status["status"]["terminalResult"];
        assert_eq!(
            terminal["status"],
            if label == "ready" {
                "succeeded"
            } else {
                "failed"
            }
        );
        let logs = fixture.command(&["logs", id]).output().unwrap();
        success(&logs);
        let logs = String::from_utf8(logs.stdout).unwrap();
        let reports = logs
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|record| {
                record["record"]["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("Session observation:"))
            })
            .collect::<Vec<_>>();
        assert_eq!(reports.len(), 1, "{logs}");
        let message = reports[0]["record"]["message"].as_str().unwrap();
        let report: Value = serde_json::from_str(message).unwrap();
        assert_eq!(report["signals"]["status"], label);
        assert_eq!(
            report["diagnostic"]["reason"],
            format!("Session observation: {label}; token=[REDACTED]")
        );
        assert!(!logs.contains("fixture-key"));
        if label == "logged_out" {
            assert_eq!(terminal["reason"], "rejected");
            let context = &terminal["context"];
            assert_eq!(context["verifiers"].as_array().unwrap().len(), 1);
            let evidence = &context["verifiers"][0];
            assert_eq!(evidence["message"], message);
            assert_eq!(evidence["execution"]["node"], "probe");
            assert_eq!(evidence["execution"]["execution"], reports[0]["execution"]);
            assert_eq!(evidence["cursor"], reports[0]["cursor"]);
            let pinned = fixture.json(&["status", id, "--part", id]);
            let raw = pinned["status"]["terminalResult"]["context"]["verifiers"][0]["cursor"]
                .as_str()
                .unwrap();
            assert_eq!(evidence["cursor"], format!("{id}@{raw}"));
            let replay = fixture.command(&["watch", id]).output().unwrap();
            assert_eq!(replay.status.code(), Some(1));
            let terminal_event: Value = serde_json::from_slice(
                replay
                    .stdout
                    .split(|byte| *byte == b'\n')
                    .rfind(|line| !line.is_empty())
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(
                terminal_event["status"]["terminalResult"]["context"]["verifiers"][0]["cursor"],
                evidence["cursor"]
            );
            assert!(context["primary"].is_null());
            assert!(context["recorded"].as_array().unwrap().is_empty());
        }
        let ledger = SqliteRunLedger::open_read_only(
            fixture.root.path(&format!("state/runs/{id}/runs.sqlite3")),
        )
        .unwrap();
        let history = NativeV2Observability::new(Arc::new(ledger)).history();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let events = runtime.block_on(async {
            let mut after = None;
            let mut events = Vec::new();
            loop {
                let page = history.page(&RunId::new(id), after).await.unwrap();
                events.extend(page.events.into_iter().map(|event| event["event"].clone()));
                if page.complete {
                    break;
                }
                after = Some(page.next_cursor);
            }
            events
        });
        let completions = events
            .iter()
            .filter(|event| event["kind"] == "node_completed")
            .collect::<Vec<_>>();
        assert_eq!(completions.len(), 2, "{events:?}");
        assert_eq!(completions[0]["completion"]["reference"]["node"], "probe");
        assert_eq!(
            completions[0]["completion"]["outcome"]["status"],
            "verifier"
        );
        assert_eq!(
            completions[0]["completion"]["outcome"]["signals"]["status"],
            label
        );
        assert_eq!(completions[1]["completion"]["reference"]["node"], label);
        assert_eq!(completions[1]["completion"]["outcome"]["output"], label);
        let report_events = events
            .iter()
            .filter(|event| event["kind"] == "safe_log" && event["diagnostic"] == "verifier")
            .collect::<Vec<_>>();
        assert_eq!(report_events.len(), 1);
        assert_eq!(report_events[0]["line"], message);
        assert_eq!(
            report_events[0]["execution"],
            completions[0]["completion"]["reference"]["execution"]
        );
        let usage = events
            .iter()
            .filter(|event| event["kind"] == "token_usage_observed")
            .collect::<Vec<_>>();
        assert_eq!(usage.len(), 2);
        for event in usage {
            assert_eq!(
                event["usage"],
                json!({"inputTokens":0,"outputTokens":0,"cacheReadInputTokens":0,"cacheCreationInputTokens":0})
            );
        }
        let timings = events
            .iter()
            .filter_map(|event| event["line"].as_str())
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|value| value["event"] == "script_timing")
            .collect::<Vec<_>>();
        assert_eq!(timings.len(), 2);
        assert!(timings.iter().all(|timing| timing["succeeded"] == true));
    }
}
