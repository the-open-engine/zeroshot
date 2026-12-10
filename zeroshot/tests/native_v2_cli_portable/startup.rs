//! Fresh and resumed controller startup preserves admitted run state.

#[cfg(feature = "ui")]
#[path = "standalone_profiles.rs"]
mod standalone_profiles;

#[path = "answer_fidelity_tests.rs"]
mod answer_fidelity;
#[path = "definition_errors.rs"]
mod definition_errors;
#[path = "file_inputs.rs"]
mod file_inputs;
#[path = "input_publications.rs"]
mod input_publications;
#[path = "python_file_workflows.rs"]
mod python_file_workflows;
#[path = "resume_checkpoint_tests.rs"]
mod resume_checkpoint;
#[path = "resume_due_tests.rs"]
mod resume_due;
#[path = "resume_runtime_tests.rs"]
mod resume_runtime;
#[path = "resume_runtime_refusal_tests.rs"]
mod resume_runtime_refusal;
#[path = "wait_threshold_tests.rs"]
mod wait_threshold;
#[path = "workspaces.rs"]
mod workspaces;

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::fixture::{Fixture, success};

#[path = "runtime_sizes.rs"]
mod runtime_sizes;

fn run_directories(fixture: &Fixture) -> BTreeSet<OsString> {
    let entries = match std::fs::read_dir(fixture.root.path("state/runs")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return BTreeSet::new(),
        Err(error) => panic!("cannot inspect run storage: {error}"),
    };
    entries.map(|entry| entry.unwrap().file_name()).collect()
}

#[test]
fn github_enterprise_issue_graphs_execute_with_root_and_prefixed_source_bases() {
    for base in ["https://ghe.example", "https://ghe.example/services/git"] {
        let fixture = Fixture::new();
        let repository = format!("{base}/acme/project");
        success(
            &std::process::Command::new("git")
                .current_dir(&fixture.workspace)
                .args(["remote", "set-url", "origin", &format!("{repository}.git")])
                .output()
                .unwrap(),
        );
        let payload = json!({"kind":"record","fields":{"issues":{"required":true,"type":{
            "kind":"array","items":{"kind":"record","fields":{
                "url":{"required":true,"type":{"kind":"string"}}
            }}
        }}}});
        fixture.write("graph.json", &json!({
            "profile":"openengine.graph.full/v1","initialInput":payload,
            "policy":{"policy":"policy.native-v2@1","default":"deny"},
            "root":{"kind":"seq","name":"root","state":payload,"promotedStatePaths":[],"children":[
                {"kind":"verifier","name":"publish","worker":"builtin.issue-delivery.write@1",
                    "input":payload,"output":payload,"signals":{},"diagnostic":{"kind":"null"},"attempts":1,
                    "inputBindings":[{"target":["issues"],"value":{"source":"state","path":["issues"]}}],
                    "writeBindings":[{"target":["issues"],"value":{"node":"publish","channel":"out","path":["issues"]}}]},
                {"kind":"succeed","name":"done","output":payload,
                    "bindings":[{"target":["issues"],"value":{"source":"state","path":["issues"]}}]}
            ]}
        }));
        fixture.write("input.json", &json!({"issues":[]}));
        fixture.write("runtime.json", &json!({
            "harness":"codex","provider":"openai","workspaceCheckpoints":false,
            "activeMemory":{"repository":false,"graph":false},"globalAgents":{"postmortem":{"enabled":false}},
            "nodes":{"publish":{"kind":"issue_delivery","destinations":[repository],"connections":{"github":["GH_TOKEN"]}}}
        }));
        let output = fixture
            .run_command("finish", true)
            .args([
                "--source-provider",
                "source.github",
                "--source-base-url",
                base,
                "--no-environment",
            ])
            .env("GH_TOKEN", "fixture-token")
            .output()
            .unwrap();
        success(&output);
        let receipt: Value = serde_json::from_slice(&output.stdout).unwrap();
        let id = receipt["runId"].as_str().unwrap();
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            let status = fixture.json(&["status", id]);
            if status["status"]["phase"] == "finished" {
                assert_eq!(
                    status["status"]["terminalResult"]["status"], "succeeded",
                    "{base}: {status}"
                );
                assert_eq!(
                    status["status"]["terminalResult"]["output"],
                    json!({"issues":[]})
                );
                break;
            }
            assert!(Instant::now() < deadline, "{base}: {status}");
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}

#[test]
fn busy_workspace_refusal_removes_only_the_new_run_directory() {
    for subfolders in [false, true] {
        let fixture = Fixture::new();
        let mut graph: Value =
            serde_json::from_slice(&std::fs::read(fixture.root.path("graph.json")).unwrap())
                .unwrap();
        graph["root"]["children"][0]["timeoutMs"] = json!(120000);
        fixture.write("graph.json", &graph);
        let first = fixture.workspace.join("first");
        let second = fixture.workspace.join("second");
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        let mut command = fixture.run_command("block", true);
        if subfolders {
            command.arg("--cwd").arg(&first);
        }
        let started = command.output().unwrap();
        success(&started);
        let started: Value = serde_json::from_slice(&started.stdout).unwrap();
        let id = started["runId"].as_str().unwrap();
        fixture.await_child();
        let ready: Value = serde_json::from_slice(
            &std::fs::read(
                fixture
                    .root
                    .path(&format!("state/runs/{id}/controller.ready.json")),
            )
            .unwrap(),
        )
        .unwrap();
        let controller = u32::try_from(ready["pid"].as_u64().unwrap()).unwrap();
        let legacy = fixture
            .root
            .path("state/runs/0199f33f-3b44-7d21-9000-000000000001");
        std::fs::create_dir(&legacy).unwrap();
        std::fs::write(legacy.join("retained"), b"older unadmitted run").unwrap();
        let before = run_directories(&fixture);

        let mut command = fixture.run_command("finish", true);
        if subfolders {
            command.arg("--cwd").arg(&second);
        }
        let refused = command.output().unwrap();
        let after = run_directories(&fixture);
        let independent = fixture
            .run_command("finish", false)
            .arg("--worktree")
            .output()
            .unwrap();
        let owner_status = fixture.json(&["status", id]);
        // Retire the running fixture before any regression assertion can fail.
        success(&fixture.command(&["force-stop", id]).output().unwrap());

        assert_workspace_refusal(&refused, id);
        success(&independent);
        assert_eq!(owner_status["status"]["phase"], "running");
        assert_eq!(after, before);
        assert_eq!(
            std::fs::read(legacy.join("retained")).unwrap(),
            b"older unadmitted run"
        );
        // The refused submission must not strand the workspace after its owner releases it.
        let deadline = Instant::now() + Duration::from_secs(30);
        while super::process_exists(controller) {
            assert!(Instant::now() < deadline, "stopped controller did not exit");
            std::thread::sleep(Duration::from_millis(30));
        }
        success(&fixture.run("finish", false));
    }
}

fn assert_workspace_refusal(output: &std::process::Output, owner: &str) {
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    for expected in [
        "controller exited before becoming ready: workspace is in use by",
        &format!("run {owner};"),
        "--worktree",
        "wait for",
    ] {
        assert!(error.contains(expected), "missing {expected}: {error}");
    }
}

#[test]
fn in_place_wait_workspace_refusal_preserves_owner_with_proxy_control() {
    let fixture = Fixture::new();
    let payload = json!({"kind":"record","fields":{"durationMs":{"required":true,"type":{"kind":"integer"}}}});
    fixture.write("graph.json", &json!({
        "profile":"openengine.graph.full/v1","initialInput":payload,
        "policy":{"policy":"policy.native-v2@1","default":"deny"},
        "root":{"kind":"seq","name":"root","state":payload,"promotedStatePaths":[],"children":[
            {"kind":"verifier","name":"wait","worker":"builtin.request.wait@1",
                "input":{"kind":"record","fields":{"dueAt":{"required":false,"type":{"kind":"string"}},"durationMs":{"required":false,"type":{"kind":"integer"}}}},
                "output":{"kind":"null"},"signals":{"wait":["elapsed"]},
                "diagnostic":{"kind":"record","fields":{"message":{"required":true,"type":{"kind":"string"}}}},
                "inputBindings":[{"target":["durationMs"],"value":{"source":"state","path":["durationMs"]}}],
                "writeBindings":[],"attempts":1},
            {"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}
        ]}
    }));
    fixture.write("input.json", &json!({"durationMs":120000}));
    fixture.write("runtime.json", &json!({
        "harness":"codex","provider":"openai","size":"host",
        "workspaceCheckpoints":false,
        "activeMemory":{"repository":false,"graph":false},"globalAgents":{"postmortem":{"enabled":false}},
        "nodes":{"wait":{"kind":"request"}}
    }));
    let started = fixture.run("finish", true);
    success(&started);
    let started: Value = serde_json::from_slice(&started.stdout).unwrap();
    let id = started["runId"].as_str().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let vectors = fixture.json(&["vectors", id]);
        if vectors["vectors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["kind"] == "wait")
        {
            break;
        }
        if Instant::now() >= deadline {
            success(&fixture.command(&["force-stop", id]).output().unwrap());
            panic!("run never waited: {vectors}");
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let before = run_directories(&fixture);
    let refusals = [None, Some("1")].map(|proxy_control| {
        let mut command = fixture.run_command("finish", true);
        command.env_remove("NODE_USE_ENV_PROXY");
        if let Some(value) = proxy_control {
            command.env("NODE_USE_ENV_PROXY", value);
        }
        let refused = command.output().unwrap();
        let after = run_directories(&fixture);
        let status = fixture.json(&["status", id]);
        (refused, after, status)
    });
    success(&fixture.command(&["force-stop", id]).output().unwrap());
    for (refused, after, status) in refusals {
        assert_workspace_refusal(&refused, id);
        assert_eq!(status["status"]["phase"], "running");
        assert_eq!(after, before);
    }
}

#[test]
fn oversized_submission_refusals_leave_no_run_directory() {
    let fixture = Fixture::new();
    let mut leftovers = Vec::new();
    for megabytes in [3, 5] {
        let mut command = fixture.run_command("volume", true);
        command.env("ZEROSHOT_ERROR_FORMAT", "json");
        fixture.write(
            "input.json",
            &json!({"blob": "x".repeat(megabytes * 1024 * 1024)}),
        );
        let refused = command.output().unwrap();
        assert!(!refused.status.success());
        let error: Value = serde_json::from_slice(&refused.stderr).unwrap();
        assert_eq!(error["code"], "submission.too_large", "{error}");
        leftovers.push((megabytes, run_directories(&fixture).len()));
    }
    assert_eq!(leftovers, [(3, 0), (5, 0)]);
}

#[test]
fn controller_startup_failure_keeps_its_recorded_reason_without_storage() {
    let fixture = Fixture::new();
    let refused = fixture
        .run_command("finish", true)
        .env("ZEROSHOT_RESTIC", fixture.root.path("missing-restic"))
        .output()
        .unwrap();
    assert!(!refused.status.success());
    let error = String::from_utf8_lossy(&refused.stderr);
    assert!(
        error.contains(
            "controller exited before becoming ready: portable controller I/O failed: \
             ZEROSHOT_RESTIC does not name a restic executable:"
        ),
        "{error}"
    );
    assert!(run_directories(&fixture).is_empty());
}

#[test]
fn admitted_run_failure_keeps_the_run_directory() {
    let fixture = Fixture::new();
    let failed = fixture.run("fail", false);
    assert!(!failed.status.success());
    let receipt: Value =
        serde_json::from_slice(failed.stdout.split(|byte| *byte == b'\n').next().unwrap()).unwrap();
    let id = receipt["runId"].as_str().unwrap();
    assert!(
        fixture
            .root
            .path(&format!("state/runs/{id}/runs.sqlite3"))
            .is_file()
    );
    assert_eq!(
        fixture.json(&["status", id])["status"]["terminalResult"]["status"],
        "failed"
    );
}

#[test]
fn interrupted_cli_keeps_an_admitted_run_directory() {
    let fixture = Fixture::new();
    let mut cli = fixture
        .run_command("block", false)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut receipt = String::new();
    let mut stdout = BufReader::new(cli.stdout.take().unwrap());
    stdout.read_line(&mut receipt).unwrap();
    let receipt: Value = serde_json::from_str(&receipt).unwrap();
    let id = receipt["runId"].as_str().unwrap();
    fixture.await_child();
    cli.kill().unwrap();
    cli.wait().unwrap();
    let retained = fixture
        .root
        .path(&format!("state/runs/{id}/runs.sqlite3"))
        .is_file();
    let status = fixture.json(&["status", id]);
    success(&fixture.command(&["force-stop", id]).output().unwrap());

    assert!(retained);
    assert_eq!(status["status"]["phase"], "running");
}

#[test]
fn profile_imports_validate_nested_local_catalog_and_refuse_untrusted_or_named_inline_graphs() {
    let fixture = Fixture::new();
    let graph = |root: Value| {
        let root = if root["kind"] == "profile" {
            json!({"kind":"seq","name":"scope","state":{"kind":"null"},"promotedStatePaths":[],"children":[root,
                {"kind":"succeed","name":"complete","output":{"kind":"null"},"bindings":[]}
            ]})
        } else {
            root
        };
        json!({
            "profile":"openengine.graph.full/v1", "initialInput":{"kind":"null"},
            "policy":{"policy":"policy.native-v2@1","default":"deny"}, "root":root
        })
    };
    let reference = |name: &str, child: &str| json!({"kind":"profile","name":name,"profile":child});
    let leaf =
        graph(json!({"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}));
    let middle = graph(reference("inner", "leaf"));
    let parent = graph(reference("outer", "middle"));
    fixture.write(
        "empty-runtime.json",
        &json!({"harness":"codex","provider":"openai","size":"host","nodes":{},"workspaceCheckpoints":false,"activeMemory":{"repository":false,"graph":false},"globalAgents":{"postmortem":{"enabled":false}}}),
    );
    fixture.write("null.json", &Value::Null);
    let save = |name: &str, value: &Value| {
        fixture.write("profile-graph.json", value);
        let output = fixture
            .command(&["profile", "set", name, "--graph"])
            .arg(fixture.root.path("profile-graph.json"))
            .arg("--runtime-config")
            .arg(fixture.root.path("empty-runtime.json"))
            .output()
            .unwrap();
        success(&output);
    };
    let validate = |target: bool| {
        let mut command = fixture.command(&[
            "run",
            "--title",
            "Profile import validation",
            "--profile",
            "local:parent",
            "--validate-only",
            "--input",
        ]);
        command.arg(fixture.root.path("null.json"));
        if target {
            command.args(["--target", "unconfigured"]);
        }
        command.output().unwrap()
    };
    save("leaf", &leaf);
    save("middle", &middle);
    save("parent", &parent);
    success(&validate(false));
    let executed = fixture
        .command(&[
            "run",
            "--title",
            "Nested local profile",
            "--profile",
            "local:parent",
            "--detach",
            "--input",
        ])
        .arg(fixture.root.path("null.json"))
        .output()
        .unwrap();
    success(&executed);
    let receipt: Value = serde_json::from_slice(&executed.stdout).unwrap();
    let id = receipt["runId"].as_str().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = fixture.json(&["status", id]);
        if status["status"]["phase"] == "finished" {
            assert_eq!(status["status"]["terminalResult"]["status"], "succeeded");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "imported local run did not finish: {status}"
        );
        std::thread::sleep(Duration::from_millis(30));
    }
    let admitted = run_directories(&fixture);
    assert_eq!(admitted.len(), 1);
    let shown = fixture.json(&["profile", "show", "parent"]);
    assert_eq!(
        shown["graph"], parent,
        "authoring keeps references, never saved expansions"
    );
    let refused = validate(true);
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("profile imports require a local run")
    );
    let inline = fixture
        .command(&[
            "run",
            "--title",
            "Inline import refusal",
            "--target",
            "unconfigured",
            "--validate-only",
            "--graph",
        ])
        .arg(fixture.root.path("profile-graph.json"))
        .arg("--runtime-config")
        .arg(fixture.root.path("empty-runtime.json"))
        .arg("--input")
        .arg(fixture.root.path("null.json"))
        .output()
        .unwrap();
    assert!(!inline.status.success());
    assert!(
        String::from_utf8_lossy(&inline.stderr).contains("profile imports require a local run")
    );
    let replace_middle = |child: &str| {
        let path = fixture.root.path("config/profiles.json");
        let mut stored: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        stored["profiles"]["middle"]["graph"] = graph(reference("inner", child));
        std::fs::write(path, serde_json::to_vec(&stored).unwrap()).unwrap();
    };
    replace_middle("missing");
    let missing = validate(false);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("missing profile missing"));
    replace_middle("parent");
    let cycle = validate(false);
    assert!(!cycle.status.success());
    assert!(String::from_utf8_lossy(&cycle.stderr).contains("cycle parent → middle → parent"));
    // Bypass authoring validation to model an untrusted stored expansion.
    let path = fixture.root.path("config/profiles.json");
    let mut stored: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    stored["profiles"]["parent"]["graph"]["root"]["children"][0]["body"] = leaf["root"].clone();
    std::fs::write(path, serde_json::to_vec(&stored).unwrap()).unwrap();
    let injected = validate(false);
    assert!(!injected.status.success());
    assert!(String::from_utf8_lossy(&injected.stderr).contains("must omit its expansion"));
    assert!(
        run_directories(&fixture) == admitted,
        "validation must not allocate runs"
    );
}

#[test]
fn contained_local_policy_reaches_submission_and_resume() {
    let fixture = Fixture::new();
    let failed = fixture
        .run_command("fail", false)
        .args(["--controller", "contained"])
        .output()
        .unwrap();
    assert!(!failed.status.success());
    let receipt: Value =
        serde_json::from_slice(failed.stdout.split(|b| *b == b'\n').next().unwrap()).unwrap();
    let id = receipt["runId"].as_str().unwrap();
    let resumed = fixture
        .command(&["resume", id, "--restart", "--controller", "contained"])
        .env("FIXTURE_MODE", "finish")
        .output()
        .unwrap();
    success(&resumed);
    let receipt: Value = serde_json::from_slice(&resumed.stdout).unwrap();
    let successor = receipt["runId"].as_str().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = fixture.json(&["status", successor]);
        if status["status"]["phase"] == "finished" {
            assert_eq!(status["status"]["terminalResult"]["status"], "succeeded");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "contained successor did not finish: {status}"
        );
        std::thread::sleep(Duration::from_millis(30));
    }
}

#[test]
fn contained_force_stop_survives_restart() {
    let fixture = Fixture::new();
    let submitted = fixture
        .run_command("block", true)
        .args(["--controller", "contained"])
        .output()
        .unwrap();
    success(&submitted);
    let receipt: Value = serde_json::from_slice(&submitted.stdout).unwrap();
    let id = receipt["runId"].as_str().unwrap();
    let worker = fixture.await_child();
    success(&fixture.command(&["force-stop", id]).output().unwrap());
    assert_terminal_restart(&fixture, id, worker, "force_stopped");
}

// Shared with the native Windows Job fixture so portable CI exercises the same restart checks.
pub(super) fn assert_terminal_restart(fixture: &Fixture, id: &str, worker: u32, reason: &str) {
    let terminal = fixture.json(&["status", id]);
    assert_eq!(terminal["status"]["phase"], "finished");
    assert_eq!(terminal["status"]["terminalResult"]["status"], "failed");
    assert_eq!(terminal["status"]["terminalResult"]["reason"], reason);
    assert!(
        !super::process_exists(worker),
        "stopped descendant survived"
    );
    std::fs::remove_file(fixture.workspace.join("mutation.txt")).unwrap();
    let resumed = fixture
        .command(&["resume", id, "--restart", "--controller", "contained"])
        .env("FIXTURE_MODE", "finish")
        .output()
        .unwrap();
    success(&resumed);
    let receipt: Value = serde_json::from_slice(&resumed.stdout).unwrap();
    let successor = receipt["runId"].as_str().unwrap();
    assert_eq!(successor, id);
    assert!(receipt.get("resumedFromPartId").is_none());
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = fixture.json(&["status", successor]);
        if status["status"]["phase"] == "finished" {
            assert_eq!(status["status"]["terminalResult"]["status"], "succeeded");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "restart did not finish: {status}"
        );
        std::thread::sleep(Duration::from_millis(30));
    }
    assert_eq!(
        std::fs::read_to_string(fixture.workspace.join("mutation.txt")).unwrap(),
        "native worker ran"
    );
    assert_eq!(
        fixture.private_snapshot(id)["status"]["terminalResult"],
        terminal["status"]["terminalResult"]
    );
    assert!(
        !super::process_exists(worker),
        "stopped descendant restarted"
    );
}

#[test]
fn launch_names_keep_the_original_saved_profile_through_replay_and_restart() {
    let fixture = Fixture::new().outside_workspace();
    let save = |name: &str| {
        let output = fixture
            .command(&["profile", "set", name, "--default", "--graph"])
            .arg(fixture.root.path("graph.json"))
            .arg("--runtime-config")
            .arg(fixture.root.path("runtime.json"))
            .output()
            .unwrap();
        success(&output);
    };
    save("original-profile");
    let start = |explicit: bool| {
        let mut command =
            fixture.command(&["run", "--title", "Launch names", "--detach", "--input"]);
        command
            .arg(fixture.root.path("input.json"))
            .arg("--cwd")
            .arg(&fixture.workspace)
            .args([
                "--submission-key",
                if explicit {
                    "explicit-name"
                } else {
                    "default-name"
                },
            ])
            .env("FIXTURE_MODE", "fail");
        if explicit {
            command.args(["--profile", "local:original-profile"]);
        }
        let output = command.output().unwrap();
        success(&output);
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["runId"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let wait = |id: &str, expected: &str| {
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            let status = fixture.json(&["status", id]);
            if status["status"]["phase"] == "finished" {
                assert_eq!(
                    status["status"]["terminalResult"]["status"], expected,
                    "{status}"
                );
                break;
            }
            assert!(Instant::now() < deadline, "{status}");
            std::thread::sleep(Duration::from_millis(30));
        }
    };
    let names = |id: &str| {
        let path = fixture.root.path(&format!("state/runs/{id}/runs.sqlite3"));
        let db =
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        let stored: String = db
            .query_row(
                "SELECT stored_json FROM v2_runs WHERE run_id=?1",
                [id],
                |row| row.get(0),
            )
            .unwrap();
        let value: Value = serde_json::from_str(&stored).unwrap();
        assert_eq!(value["admitted"]["profileName"], "original-profile");
        assert!(value["admitted"].get("environmentName").is_none());
    };
    for explicit in [true, false] {
        let id = start(explicit);
        wait(&id, "failed");
        names(&id);
        // Replacing the default with an equivalent definition changes only its display name.
        save("new-default");
        if !explicit {
            assert_eq!(start(false), id);
        }
        success(
            &fixture
                .command(&["profile", "remove", "original-profile"])
                .output()
                .unwrap(),
        );
        let mut resume = fixture.command(&["resume", &id, "--restart"]);
        resume.env("FIXTURE_MODE", "finish");
        if !explicit {
            resume
                .arg("--runtime-config")
                .arg(fixture.root.path("runtime.json"));
        }
        let output = resume.output().unwrap();
        success(&output);
        let receipt: Value = serde_json::from_slice(&output.stdout).unwrap();
        let successor = receipt["runId"].as_str().unwrap();
        wait(successor, "succeeded");
        names(successor);
        names(&id);
        save("original-profile");
    }
}
