//! Exercise real re-exec, independent run ledgers, and detached continuation.
use super::fixture::{Fixture, receipt, settled, success};
use serde_json::{Value, json};

fn graph(mut children: Vec<Value>) -> Value {
    let success = json!({"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]});
    children.push(success);
    let root = json!({"kind":"seq","name":"root","children":children,
                      "state":{"kind":"null"},"promotedStatePaths":[]});
    json!({"profile":"openengine.graph.full/v1","root":root,
        "initialInput":{"kind":"null"},"policy":{"policy":"policy.native-v2@1","default":"deny"}})
}

fn runtime(nodes: Value) -> Value {
    json!({"harness":"codex","provider":"openai","size":"host","activeMemory":{"repository":false,"graph":false},
        "globalAgents":{"postmortem":{"enabled":false}},"nodes":nodes})
}

fn invoke(kind: &str, profile: &str, environment: &str) -> Value {
    let (signal, output) = if kind == "handoff" {
        ("succeeded", json!({"kind":"null"}))
    } else {
        (
            "accepted",
            json!({"kind":"record","fields":{"runId":{"required":true,"type":{"kind":"string"}}}}),
        )
    };
    json!({"kind":"verifier","name":"invoke","worker":format!("builtin.run.{kind}@1"),
        "launch":{"profile":profile,"environment":environment,"workspace":{"kind":"fresh"}},
        "input":{"kind":"null"},"output":output,"inputBindings":[],"writeBindings":[],"attempts":1,
        "diagnostic":{"kind":"record","fields":{"message":{"type":{"kind":"string"},"required":true}}},
        "signals":{"launch":[signal]}})
}

fn profile(f: &Fixture, name: &str, graph: Value, runtime: Value) {
    f.write("child.json", &graph);
    f.write("child-runtime.json", &runtime);
    success(
        &f.command(&["profile", "set", name, "--graph"])
            .arg(f.root.path("child.json"))
            .arg("--runtime-config")
            .arg(f.root.path("child-runtime.json"))
            .output()
            .unwrap(),
    );
}

fn setup(kind: &str) -> Fixture {
    let f = Fixture::new();
    profile(&f, "leaf", graph(vec![]), runtime(json!({})));
    f.write("graph.json", &graph(vec![invoke(kind, "leaf", "linux")]));
    f.write(
        "runtime.json",
        &runtime(json!({"invoke":{"kind":"request"}})),
    );
    f.write(
        "environment.json",
        &json!({"startup":"printf '%s' \"$MODE\" > child-marker","variables":{"MODE":"frozen"}}),
    );
    f
}

fn start(f: &Fixture) -> String {
    receipt(
        &f.run_command_with("finish", true, &["--bind-environment", &binding(f)])
            .output()
            .unwrap(),
    )
}
fn binding(f: &Fixture) -> String {
    format!("linux={}", f.root.path("environment.json").display())
}

#[test]
fn validates_all_aliases_before_admission() {
    let f = setup("handoff");
    for options in [
        vec![],
        vec!["--bind-environment", "linux="],
        vec![
            "--bind-environment",
            "linux=one",
            "--bind-environment",
            "linux=two",
        ],
    ] {
        let rejected = f
            .run_command_with("finish", false, &options)
            .arg("--validate-only")
            .output()
            .unwrap();
        assert!(!rejected.status.success());
        assert!(
            String::from_utf8_lossy(&rejected.stderr).contains("--bind-environment"),
            "{rejected:?}"
        );
    }
    let checked = f
        .run_command_with("finish", false, &["--bind-environment", &binding(&f)])
        .arg("--validate-only")
        .output()
        .unwrap();
    success(&checked);
    assert!(!f.root.path("state/runs").exists());
}

#[test]
fn detached_handoff_resumes_the_nested_chain_with_frozen_aliases() {
    let f = setup("handoff");
    let runtime = runtime(json!({"invoke":{"kind":"request"}}));
    profile(
        &f,
        "middle",
        graph(vec![invoke("handoff", "leaf", "linux")]),
        runtime,
    );
    f.write(
        "graph.json",
        &graph(vec![invoke("handoff", "middle", "second")]),
    );
    f.write("second.json", &json!({"startup":"sleep 1"}));
    let run = receipt(
        &f.run_command_with(
            "finish",
            true,
            &[
                "--bind-environment",
                &binding(&f),
                "--bind-environment",
                &format!("second={}", f.root.path("second.json").display()),
            ],
        )
        .output()
        .unwrap(),
    );
    f.write("environment.json", &json!({"startup":"exit 66"}));
    let asleep = settled(&f, &run, "suspended");
    assert_eq!(asleep["status"]["reason"], "handoff", "{asleep}");
    let result = settled(&f, &run, "finished");
    assert_eq!(
        result["status"]["terminalResult"]["status"], "succeeded",
        "{result}"
    );
    assert!(!f.workspace.join("child-marker").exists());
    let mut children = std::fs::read_dir(f.root.path("state-workspaces"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect::<Vec<_>>();
    children.sort();
    assert_eq!(children.len(), 2);
    assert_eq!(
        std::fs::read(children[1].join("child-marker")).unwrap(),
        b"frozen"
    );
}

#[test]
fn restarting_a_sleeping_parent_retires_only_the_superseded_child() {
    let f = Fixture::new();
    let text =
        json!({"kind":"record","fields":{"text":{"type":{"kind":"string"},"required":true}}});
    let diagnostic =
        json!({"kind":"record","fields":{"message":{"required":true,"type":{"kind":"string"}}}});
    let mut child = graph(vec![json!({
        "kind":"verifier","name":"ask","worker":"builtin.request.ask@1",
        "input":text,"output":{"kind":"record","fields":{}},"signals":{},
        "diagnostic":diagnostic,
        "attempts":1,"inputBindings":[{"target":["text"],"value":{"source":"state","path":["text"]}}],"writeBindings":[]
    })]);
    child["initialInput"] = text.clone();
    child["root"]["state"] = text.clone();
    profile(
        &f,
        "leaf",
        child,
        runtime(json!({"ask":{"kind":"request"}})),
    );
    let input = json!({"kind":"record","fields":{"input":{"type":text,"required":true}}});
    let mut launch = invoke("handoff", "leaf", "linux");
    launch["input"] = input.clone();
    launch["inputBindings"] =
        json!([{"target":["input"],"value":{"source":"state","path":["input"]}}]);
    let mut parent = graph(vec![launch]);
    parent["initialInput"] = input.clone();
    parent["root"]["state"] = input;
    f.write("graph.json", &parent);
    f.write(
        "runtime.json",
        &runtime(json!({"invoke":{"kind":"request"}})),
    );
    f.write("input.json", &json!({"input":{"text":"Proceed?"}}));
    f.write("environment.json", &json!({}));
    let run = start(&f);
    let first = settled(&f, &run, "suspended");
    let original = first["status"]["childRunId"].as_str().unwrap();
    settled(&f, original, "suspended");
    success(&f.command(&["resume", &run, "--restart"]).output().unwrap());
    let second = settled(&f, &run, "suspended");
    let replacement = second["status"]["childRunId"].as_str().unwrap();
    assert_ne!(original, replacement);
    settled(&f, replacement, "suspended");
    let stopped = settled(&f, original, "finished");
    assert_eq!(
        stopped["status"]["terminalResult"]["reason"],
        "force_stopped"
    );
    success(&f.command(&["force-stop", &run]).output().unwrap());
    settled(&f, replacement, "finished");
}

#[test]
fn trigger_completes_while_an_independent_child_is_preparing() {
    let f = setup("trigger");
    let gate = f.root.path("release");
    f.write("environment.json",&json!({"startup":format!("for i in $(seq 1 200); do test -f '{}' && exit 0; sleep 0.1; done; exit 1",gate.display())}));
    let run = start(&f);
    let result = settled(&f, &run, "finished");
    assert_eq!(
        result["status"]["terminalResult"]["status"], "succeeded",
        "{result}"
    );
    let child = std::fs::read_dir(f.root.path("state-workspaces"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .file_name()
        .into_string()
        .unwrap();
    let queued = f.json(&["status", &child]);
    std::fs::write(gate, "ok").unwrap();
    assert_ne!(queued["status"]["phase"], "finished", "{queued}");
    let result = settled(&f, &child, "finished");
    assert_eq!(
        result["status"]["terminalResult"]["status"], "succeeded",
        "{result}"
    );
}

#[test]
fn handoff_returns_frozen_artifacts_after_child_teardown() {
    let f = setup("handoff");
    let files = json!({"kind":"record","fields":{"copy":{"type":{"kind":"filepath"},"required":true},
        "marker":{"type":{"kind":"filepath"},"required":true}}});
    let input =
        json!({"kind":"record","fields":{"file":{"type":{"kind":"filepath"},"required":true}}});
    let mut leaf = graph(vec![]);
    leaf["initialInput"] = input.clone();
    leaf["root"]["state"] = input.clone();
    leaf["root"]["children"][0]["artifacts"] = json!({
        "marker":{"kind":"literal","path":"child-marker"},
        "copy":{"kind":"binding","value":{"source":"state","path":["file"]}}
    });
    profile(&f, "collector", leaf, runtime(json!({})));
    f.write(
        "environment.json",
        &json!({
            "startup":"printf frozen > child-marker",
            "teardown":"rm -f child-marker"
        }),
    );
    let mut launch = invoke("handoff", "collector", "linux");
    launch["launch"]["artifacts"] = json!(["copy", "marker"]);
    let initial = json!({"kind":"record","fields":{"input":{"type":input,"required":true}}});
    launch["input"] = initial.clone();
    launch["inputBindings"] =
        json!([{"target":["input"],"value":{"source":"state","path":["input"]}}]);
    launch["output"] = files;
    launch["writeBindings"] = json!([
        {"target":["marker"],"value":{"node":"invoke","channel":"out","path":["marker"]}},
        {"target":["copy"],"value":{"node":"invoke","channel":"out","path":["copy"]}}
    ]);
    let mut state = initial.clone();
    for name in ["copy", "marker"] {
        state["fields"][name] = json!({"required":false,"type":{"kind":"filepath"}});
    }
    let mut parent = graph(vec![launch]);
    parent["initialInput"] = initial;
    parent["root"]["state"] = state.clone();
    let mut done = parent["root"]["children"][1].take();
    done["artifacts"] = json!({
        "copy":{"kind":"binding","value":{"source":"state","path":["copy"]}},
        "marker":{"kind":"binding","value":{"source":"state","path":["marker"]}}
    });
    parent["root"]["children"][1] = json!({
        "kind":"choice","name":"check","state":state,"promotedStatePaths":[],
        "branches":[{"when":{"kind":"in","value":{"name":"invoke","source":"signal","field":"launch"},
                    "labels":["succeeded"]},"node":done}],
        "otherwise":{"kind":"fail","name":"failed","reason":"failed"}
    });
    f.write("graph.json", &parent);
    f.write("input.json", &json!({"input":{"file":"seed"}}));
    let run = start(&f);
    let result = settled(&f, &run, "finished");
    assert_eq!(
        result["status"]["terminalResult"]["status"], "succeeded",
        "{result}"
    );
    for (key, expected) in [("copy", "seed"), ("marker", "frozen")] {
        let address = &result["status"]["metadata"]["artifacts"][key]["address"];
        assert_eq!(address["scope"]["runId"], run);
        let dest = f.root.path(key);
        success(
            &f.command(&["file", "download", address["path"].as_str().unwrap()])
                .arg(&dest)
                .args(["--run", &run])
                .output()
                .unwrap(),
        );
        assert_eq!(std::fs::read_to_string(dest).unwrap(), expected);
    }
}
