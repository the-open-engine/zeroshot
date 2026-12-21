//! Failed CLI recovery selects the latest entry, while suspension retains its held history.

use super::{Fixture, success};
use serde_json::{Value, json};
use std::fs;
use std::process::Command;
use std::time::{Duration, Instant};

fn review_loop() -> Fixture {
    let fixture = Fixture::new().outside_workspace();
    let review = json!({
        "kind":"verifier", "name":"review", "worker":"agent.review@1",
        "instructions":"Review this round.", "input":{"kind":"null"}, "output":{"kind":"null"},
        "signals":{"done":["yes","no"]}, "diagnostic":{"kind":"null"},
        "inputBindings":[], "writeBindings":[], "attempts":1
    });
    let done = json!({"kind":"in","value":{"source":"signal","name":"review","field":"done"},"labels":["yes"]});
    fixture.write("graph.json", &json!({
        "profile":"openengine.graph.full/v1", "initialInput":{"kind":"null"},
        "policy":{"policy":"policy.native-v2@1","default":"deny"},
        "root":{"kind":"seq","name":"root","state":{"kind":"null"},"promotedStatePaths":[],"children":[
            {"kind":"loop","name":"reviews","state":{"kind":"null"},"maxIterations":3,
             "until":done,"body":review,"promotedStatePaths":[]},
            {"kind":"choice","name":"result","state":{"kind":"null"},"promotedStatePaths":[],
             "branches":[{"when":done,"node":{"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}}],
             "otherwise":{"kind":"fail","name":"failed","reason":"reviews_failed"}}
        ]}
    }));
    fixture.write("runtime.json", &json!({
        "harness":"codex","provider":"openai","size":"host",
        "activeMemory":{"repository":false,"graph":false},"globalAgents":{"postmortem":{"enabled":false}},
        "nodes":{"review":{"kind":"agent","model":"fixture-owned-model",
            "connections":{"openai":["OPENAI_API_KEY","FIXTURE_MODE","REVIEW_RECEIPTS"]}}}
    }));
    fixture
}

fn wait_finished(fixture: &Fixture, id: &str, expected: &str) {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let status = fixture.json(&["status", id]);
        if status["status"]["phase"] == "finished" {
            assert_eq!(
                status["status"]["terminalResult"]["status"], expected,
                "{status}"
            );
            return;
        }
        assert!(Instant::now() < deadline, "{status}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

#[test]
fn failed_loop_rewinds_across_handoffs_and_restarts_at_the_original_entry() {
    let fixture = review_loop();
    let receipts = fixture.root.path("reviews.jsonl");
    let output = fixture
        .run_command("review-fail", true)
        .env("REVIEW_RECEIPTS", &receipts)
        .output()
        .unwrap();
    success(&output);
    let submitted: Value = serde_json::from_slice(&output.stdout).unwrap();
    let id = submitted["runId"].as_str().unwrap();
    wait_finished(&fixture, id, "failed");
    let discarded_cursor = fixture.json(&["status", id])["atCursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let points = fixture.json(&["checkpoints", id]);
    let entries = points["checkpoints"].as_array().unwrap();
    let earlier = entries
        .iter()
        .find(|point| point["node"] == "review" && point["loopIterations"] == json!([1]))
        .unwrap()["checkpointId"]
        .as_str()
        .unwrap();
    let latest = entries.last().unwrap()["checkpointId"].as_str().unwrap();
    fs::write(
        fixture.workspace.join("later-edit"),
        "preserve current files",
    )
    .unwrap();
    let resume = |selection: &[&str], mode: &str| {
        let output = fixture
            .command(&["resume", id])
            .args(selection)
            .env("FIXTURE_MODE", mode)
            .env("REVIEW_RECEIPTS", &receipts)
            .output()
            .unwrap();
        success(&output);
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["runId"], id);
        value
    };
    let resumed = resume(&["--from-checkpoint", latest], "review-fail");
    wait_finished(&fixture, id, "failed");
    assert_discarded_cursor(&fixture, id, &discarded_cursor);
    assert_eq!(fs::read_to_string(&receipts).unwrap().lines().count(), 4);
    assert!(fixture.workspace.join("later-edit").exists());
    let surviving = fixture.json(&["checkpoints", id]);
    assert!(
        surviving["checkpoints"]
            .as_array()
            .unwrap()
            .iter()
            .any(|point| point["checkpointId"] == earlier)
    );
    let rewound = resume(&["--from-checkpoint", earlier], "review-fail");
    wait_finished(&fixture, id, "failed");
    assert_eq!(rewound["runId"], resumed["runId"]);
    assert_eq!(fs::read_to_string(&receipts).unwrap().lines().count(), 7);
    let stale = fixture
        .command(&["checkpoints", id, "--after", latest])
        .output()
        .unwrap();
    assert!(
        !stale.status.success(),
        "discarded checkpoint cursors must not reopen the old suffix"
    );
    let restarted = resume(&["--restart"], "review-fail");
    wait_finished(&fixture, id, "failed");
    assert_eq!(fs::read_to_string(&receipts).unwrap().lines().count(), 10);
    assert!(fixture.workspace.join("later-edit").exists());
    assert_eq!(restarted["runId"], id);
    let part = fixture.execution(id);
    let ledger = rusqlite::Connection::open_with_flags(
        fixture
            .root
            .path(&format!("state/runs/{part}/runs.sqlite3")),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let imports: u64 = ledger.query_row("SELECT COUNT(*) FROM v2_run_events WHERE json_extract(event_json, '$.kind') = 'prior_execution'", [], |row| row.get(0)).unwrap();
    assert_eq!(
        imports, 0,
        "root restart must not import a successor's starting seed"
    );
    drop(ledger);
    resume(
        &["--restart", "--discard-workspace-changes"],
        "review-finish",
    );
    wait_finished(&fixture, id, "succeeded");
    assert_eq!(fs::read_to_string(&receipts).unwrap().lines().count(), 11);
    assert!(!fixture.workspace.join("later-edit").exists());
}

fn assert_discarded_cursor(fixture: &Fixture, id: &str, cursor: &str) {
    let stale = fixture
        .command(&["logs", id, "--after", cursor])
        .output()
        .unwrap();
    assert!(
        !stale.status.success(),
        "a cursor inside the discarded suffix must fail"
    );
    assert!(
        String::from_utf8_lossy(&stale.stderr).contains("cursor"),
        "{stale:?}"
    );
}

#[test]
fn checkpointless_failed_resume_explains_explicit_restart_and_keeps_later_work() {
    let fixture = Fixture::new().outside_workspace();
    let mut runtime: Value =
        serde_json::from_slice(&fs::read(fixture.root.path("runtime.json")).unwrap()).unwrap();
    runtime["workspaceCheckpoints"] = json!(false);
    fixture.write("runtime.json", &runtime);
    let started = fixture.run("fail", true);
    success(&started);
    let started: Value = serde_json::from_slice(&started.stdout).unwrap();
    let id = started["runId"].as_str().unwrap();
    wait_finished(&fixture, id, "failed");
    fs::write(fixture.workspace.join("later-edit"), "keep").unwrap();
    let refused = fixture.command(&["resume", id]).output().unwrap();
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    let route = if cfg!(windows) {
        " --controller contained"
    } else {
        ""
    };
    assert!(
        stderr.contains("no entry checkpoints")
            && stderr.contains("original graph entry")
            && stderr.contains("keep the current files")
            && stderr.contains(&format!("zeroshot resume {id}{route} --restart")),
        "{stderr}"
    );
    let resumed = fixture
        .command(&["resume", id, "--restart"])
        .env("FIXTURE_MODE", "finish")
        .output()
        .unwrap();
    success(&resumed);
    let resumed: Value = serde_json::from_slice(&resumed.stdout).unwrap();
    wait_finished(&fixture, resumed["runId"].as_str().unwrap(), "succeeded");
    assert_eq!(
        fs::read_to_string(fixture.workspace.join("later-edit")).unwrap(),
        "keep"
    );
}

#[test]
fn earlier_version_checkpoints_stay_listed_and_each_refusal_names_the_restart() {
    let fixture = Fixture::new().outside_workspace();
    let started = fixture.run("fail", true);
    success(&started);
    let started: Value = serde_json::from_slice(&started.stdout).unwrap();
    let id = started["runId"].as_str().unwrap();
    wait_finished(&fixture, id, "failed");
    let storage = fixture.root.path(&format!("state/runs/{id}"));
    crate::inspection::wait_released(&storage);
    // The previous release saved points without a history boundary and kept no prepared root.
    let mut saved = 0;
    for entry in fs::read_dir(storage.join("checkpoints/points")).unwrap() {
        let path = entry.unwrap().path();
        let mut point: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let fields = point.as_object_mut().unwrap();
        assert!(fields.remove("historyThrough").is_some());
        fields.remove("entryBoundary");
        fs::write(&path, serde_json::to_vec(&point).unwrap()).unwrap();
        saved += 1;
    }
    assert!(saved > 0);
    fs::remove_file(storage.join("checkpoints/root.json")).unwrap();
    fs::write(fixture.workspace.join("later-edit"), "keep").unwrap();

    let listed = fixture.json(&["checkpoints", id]);
    let listed = listed["checkpoints"].as_array().unwrap();
    assert_eq!(listed.len(), saved, "earlier points stay listed");
    let newest = listed.last().unwrap()["checkpointId"].as_str().unwrap();
    let restart = format!("`zeroshot resume {id} --restart`");
    let refusal = |selection: &[&str]| {
        let refused = fixture
            .command(&["resume", id])
            .args(selection)
            .output()
            .unwrap();
        assert!(!refused.status.success(), "{selection:?}");
        let stderr = String::from_utf8_lossy(&refused.stderr).into_owned();
        assert!(stderr.contains(&restart), "{selection:?}: {stderr}");
        assert!(
            stderr.contains("original graph entry") && stderr.contains("keep the current files"),
            "{selection:?}: {stderr}"
        );
        stderr
    };
    let selections: [&[&str]; 3] = [
        &[],
        &["--from-checkpoint", newest],
        &["--from-checkpoint", newest, "--discard-workspace-changes"],
    ];
    for selection in selections {
        let stderr = refusal(selection);
        assert!(
            stderr.contains(&format!(
                "checkpoint {newest} was saved by an earlier Zeroshot version"
            )),
            "{selection:?}: {stderr}"
        );
    }
    let stderr = refusal(&["--restart", "--discard-workspace-changes"]);
    assert!(
        stderr.contains("no saved copy of its original prepared files"),
        "{stderr}"
    );
    assert_interrupted_earlier_restore_names_its_version(&fixture, id, newest);
    // Every refusal precedes mutation: same part, same points, same files.
    assert_eq!(fixture.json(&["status", id])["runId"], id);
    assert_eq!(
        fixture.json(&["checkpoints", id])["checkpoints"]
            .as_array()
            .unwrap()
            .len(),
        saved
    );
    let resumed = fixture
        .command(&["resume", id, "--restart"])
        .env("FIXTURE_MODE", "finish")
        .output()
        .unwrap();
    success(&resumed);
    let resumed: Value = serde_json::from_slice(&resumed.stdout).unwrap();
    wait_finished(&fixture, resumed["runId"].as_str().unwrap(), "succeeded");
    assert_eq!(
        fs::read_to_string(fixture.workspace.join("later-edit")).unwrap(),
        "keep"
    );
}

/// An earlier version can leave a restore of such a point interrupted. Its own command is then
/// the only one the fence admits, and this version cannot finish it: the refusal must say so
/// instead of naming the restart, which the fence refuses in turn.
fn assert_interrupted_earlier_restore_names_its_version(fixture: &Fixture, id: &str, point: &str) {
    use zeroshot_engine::native_v2_supervisor::checkpoints::{
        self, CheckpointRestore, CheckpointRestoreSelection,
    };
    let storage = fixture.root.path(&format!("state/runs/{id}"));
    let restore = CheckpointRestore {
        restore_workspace: true,
        directory: storage.join("checkpoints"),
        selection: CheckpointRestoreSelection::Checkpoint {
            checkpoint_id: openengine_cluster_protocol::CheckpointId::new(point).unwrap(),
        },
    };
    let snapshot = checkpoints::pin(&restore).unwrap();
    let path = storage.join("workspace-recovery.json");
    let original = fs::read(&path).unwrap();
    let mut recovery: Value = serde_json::from_slice(&original).unwrap();
    recovery["pendingRestore"] = json!({
        "selection": restore.selection, "snapshot": snapshot, "attempt": id,
    });
    fs::write(&path, serde_json::to_vec(&recovery).unwrap()).unwrap();
    let restart = fixture
        .command(&["resume", id, "--restart"])
        .output()
        .unwrap();
    assert!(!restart.status.success());
    let repeat = format!("resume {id} --from-checkpoint {point}");
    let stderr = String::from_utf8_lossy(&restart.stderr).into_owned();
    assert!(stderr.contains(&repeat), "{stderr}");
    let repeated = fixture
        .command(&["resume", id, "--from-checkpoint", point])
        .arg("--discard-workspace-changes")
        .output()
        .unwrap();
    assert!(!repeated.status.success());
    let stderr = String::from_utf8_lossy(&repeated.stderr).into_owned();
    assert!(
        stderr.contains("interrupted file restore")
            && stderr.contains("v17.6.2 or earlier")
            && stderr.contains(&repeat)
            && !stderr.contains("--restart"),
        "{stderr}"
    );
    fs::write(&path, original).unwrap();
}

#[test]
fn suspended_resume_keeps_completed_history_and_current_checkout_without_consent() {
    assert_suspended_resume(false, false);
}

#[test]
fn python_suspended_resume_keeps_completed_history_and_current_checkout_without_consent() {
    assert_suspended_resume(true, false);
}

#[test]
fn python_suspended_resume_recovers_an_interrupted_ledger_without_a_temporary_image() {
    assert_suspended_resume(true, true);
}

#[cfg(unix)]
#[test]
fn python_suspended_ledger_recovery_preserves_state_directory_alias() {
    let root = tempfile::tempdir().unwrap();
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(root.path(), &alias).unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "startup::resume_checkpoint::python_suspended_resume_recovers_an_interrupted_ledger_without_a_temporary_image",
            "--exact",
        ])
        .env("TMPDIR", alias)
        .output()
        .unwrap();
    success(&output);
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed; 0 failed"));
}

fn assert_suspended_resume(sdk: bool, interrupted: bool) {
    let fixture = Fixture::new().outside_workspace();
    let mut graph: Value =
        serde_json::from_slice(&fs::read(fixture.root.path("graph.json")).unwrap()).unwrap();
    let first = graph["root"]["children"][0].clone();
    let mut second = first.clone();
    second["name"] = json!("second");
    graph["root"]["children"] = json!([first, second, {"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}]);
    fixture.write("graph.json", &graph);
    let mut runtime: Value =
        serde_json::from_slice(&fs::read(fixture.root.path("runtime.json")).unwrap()).unwrap();
    runtime["nodes"]["worker"]["connections"]["openai"] =
        json!(["OPENAI_API_KEY", "FIXTURE_MODE", "FIXTURE_RECEIPTS"]);
    runtime["nodes"]["second"] = runtime["nodes"]["worker"].clone();
    fixture.write("runtime.json", &runtime);
    let receipts = fixture.root.path("calls.txt");
    let started = fixture
        .run_command("suspend-complete", true)
        .env("FIXTURE_RECEIPTS", &receipts)
        .output()
        .unwrap();
    success(&started);
    let started: Value = serde_json::from_slice(&started.stdout).unwrap();
    let id = started["runId"].as_str().unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    while !fixture.workspace.join("suspend-ready").exists() {
        assert!(Instant::now() < deadline, "worker never became ready");
        std::thread::sleep(Duration::from_millis(30));
    }
    fixture.json(&["suspend", id]);
    fs::write(fixture.workspace.join("release"), "release").unwrap();
    loop {
        let status = fixture.json(&["status", id]);
        if status["status"]["phase"] == "suspended" {
            assert_eq!(status["status"]["node"], "second");
            break;
        }
        assert!(Instant::now() < deadline, "{status}");
        std::thread::sleep(Duration::from_millis(30));
    }
    fs::write(fixture.workspace.join("later-edit"), "preserve").unwrap();
    let mut resume = if sdk {
        sdk_recovery(&fixture, id, "resume", None)
    } else {
        fixture.command(&["resume", id])
    };
    if interrupted {
        crate::inspection::wait_released(&fixture.root.path(&format!("state/runs/{id}")));
        interrupt_ledger_without_temporary_image(&fixture, id, &mut resume);
    }
    let resumed = resume
        .env("FIXTURE_MODE", "finish")
        .env("FIXTURE_RECEIPTS", &receipts)
        .output()
        .unwrap();
    success(&resumed);
    assert!(!String::from_utf8_lossy(&resumed.stderr).contains("Selected checkpoint"));
    let resumed: Value = serde_json::from_slice(&resumed.stdout).unwrap();
    wait_finished(&fixture, resumed["runId"].as_str().unwrap(), "succeeded");
    if interrupted {
        assert!(!fixture.root.path("missing-temporary-directory").exists());
    }
    assert_eq!(fs::read_to_string(receipts).unwrap().lines().count(), 2);
    assert_eq!(
        fs::read_to_string(fixture.workspace.join("later-edit")).unwrap(),
        "preserve"
    );
}

// Abrupt controller loss relies on the Linux supervisor or Windows Jobs to clean up workers.
#[cfg(any(target_os = "linux", windows))]
#[test]
fn python_resume_restarts_a_lost_controller_on_its_first_call_with_or_without_checkpoints() {
    for checkpoints in [true, false] {
        assert_python_resume_after_controller_loss(checkpoints, false);
    }
}

#[cfg(any(target_os = "linux", windows))]
#[test]
fn python_resume_recovers_an_interrupted_ledger_without_a_temporary_image() {
    assert_python_resume_after_controller_loss(false, true);
}

#[cfg(any(target_os = "linux", windows))]
fn assert_python_resume_after_controller_loss(checkpoints: bool, interrupted: bool) {
    let fixture = Fixture::new().outside_workspace();
    let mut runtime: Value =
        serde_json::from_slice(&fs::read(fixture.root.path("runtime.json")).unwrap()).unwrap();
    runtime["workspaceCheckpoints"] = json!(checkpoints);
    fixture.write("runtime.json", &runtime);
    let started = fixture.run("block-quiet", true);
    success(&started);
    let started: Value = serde_json::from_slice(&started.stdout).unwrap();
    let id = started["runId"].as_str().unwrap();
    fixture.await_child();
    let points = fixture.json(&["checkpoints", id]);
    assert_eq!(
        !points["checkpoints"].as_array().unwrap().is_empty(),
        checkpoints
    );
    let ready: Value = serde_json::from_slice(
        &fs::read(
            fixture
                .root
                .path(&format!("state/runs/{id}/controller.ready.json")),
        )
        .unwrap(),
    )
    .unwrap();
    crate::inspection::kill_controller(u32::try_from(ready["pid"].as_u64().unwrap()).unwrap());
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let status = fixture.json(&["status", id]);
        if status["controller"]["state"] == "lost" {
            // Status must not reconcile the durable phase before the SDK chooses its selector.
            assert_eq!(status["status"]["phase"], "running", "{status}");
            break;
        }
        assert!(Instant::now() < deadline, "{status}");
        std::thread::sleep(Duration::from_millis(30));
    }
    fs::write(fixture.workspace.join("later-edit"), "keep").unwrap();
    let storage = fixture.root.path(&format!("state/runs/{id}"));
    let mut resume = sdk_recovery(
        &fixture,
        id,
        if checkpoints { "resume" } else { "restart" },
        None,
    );
    if interrupted {
        interrupt_ledger_without_temporary_image(&fixture, id, &mut resume);
    }
    let resumed = resume.env("FIXTURE_MODE", "finish").output().unwrap();
    success(&resumed);
    let resumed: Value = serde_json::from_slice(&resumed.stdout).unwrap();
    assert_eq!(resumed["runId"], id);
    let successor = resumed["runId"].as_str().unwrap();
    assert_eq!(successor, id);
    wait_finished(&fixture, successor, "succeeded");
    assert_eq!(
        fixture.private_snapshot(id)["status"]["terminalResult"]["reason"],
        "runtime_lost"
    );
    assert_eq!(
        fs::read_to_string(fixture.workspace.join("later-edit")).unwrap(),
        "keep"
    );
    assert!(!storage.join("runs.sqlite3-journal").exists());
}

fn interrupt_ledger_without_temporary_image(fixture: &Fixture, id: &str, resume: &mut Command) {
    let storage = fixture.root.path(&format!("state/runs/{id}"));
    crate::inspection::sqlite_crash::interrupt(&storage.join("runs.sqlite3"));
    let missing = fixture.root.path("missing-temporary-directory");
    let mut status = fixture.command(&["status", id]);
    for variable in ["TMPDIR", "TMP", "TEMP"] {
        resume.env(variable, &missing);
        status.env(variable, &missing);
    }
    let refused = status.output().unwrap();
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("run ledger storage is unavailable"),
        "{refused:?}"
    );
    assert!(storage.join("runs.sqlite3-journal").is_file());
}

fn sdk_recovery(fixture: &Fixture, id: &str, operation: &str, checkpoint: Option<&str>) -> Command {
    let mut command = fixture.sdk_command(r#"import asyncio, json, sys
from zeroshot import Client, LocalTarget
async def main():
    async with Client(target=LocalTarget(state_dir=sys.argv[1], controller="contained")) as client:
        run = client.get_run(sys.argv[2])
        if sys.argv[3] == "answer":
            detail = await run.request()
            successor = await run.answer({"signals":{},"output":{}}, request_id=detail.request.id)
        else:
            successor = await run.resume(restart=sys.argv[3] == "restart", from_checkpoint=sys.argv[4] or None)
        print(json.dumps({"runId": successor.id}))
asyncio.run(main())
"#);
    command
        .arg(fixture.root.path("state"))
        .arg(id)
        .arg(operation)
        .arg(checkpoint.unwrap_or_default());
    command
}

fn two_question_history() -> Fixture {
    let fixture = Fixture::new().outside_workspace();
    let mut graph: Value =
        serde_json::from_slice(&fs::read(fixture.root.path("graph.json")).unwrap()).unwrap();
    let schema =
        serde_json::to_value(zeroshot_engine::native_v2_request::input_schema().unwrap()).unwrap();
    let diagnostic = zeroshot_engine::native_v2_wait::diagnostic_schema().unwrap();
    let question = |name: &str| {
        json!({
            "kind":"verifier", "name":name, "worker":zeroshot_engine::native_v2_request::ASK_WORKER_REF,
            "input":schema, "output":{"kind":"record","fields":{}}, "signals":{},
            "diagnostic":diagnostic, "inputBindings":[
                {"target":["text"],"value":{"source":"state","path":["text"]}}
            ], "writeBindings":[], "attempts":1
        })
    };
    let worker = graph["root"]["children"][0].clone();
    graph["initialInput"] = schema.clone();
    graph["root"]["state"] = schema.clone();
    graph["root"]["children"] = json!([question("q1"), worker, question("q2"),
        {"kind":"fail","name":"done","reason":"fixture_failed"}]);
    fixture.write("graph.json", &graph);
    fixture.write("input.json", &json!({"text":"Question"}));
    let mut runtime: Value =
        serde_json::from_slice(&fs::read(fixture.root.path("runtime.json")).unwrap()).unwrap();
    runtime["nodes"]["q1"] = json!({"kind":"request"});
    runtime["nodes"]["q2"] = json!({"kind":"request"});
    runtime["globalAgents"] = json!({"postmortem":{"enabled":false}});
    fixture.write("runtime.json", &runtime);
    fixture.write("answer.json", &json!({"signals":{},"output":{}}));
    fixture
}

fn wait_question(fixture: &Fixture, id: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = fixture.json(&["status", id]);
        if status["status"]["phase"] == "suspended" {
            return status["status"]["request"]["id"]
                .as_str()
                .unwrap()
                .to_owned();
        }
        assert!(Instant::now() < deadline, "{status}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

#[test]
fn inbox_default_selects_a_surviving_answer_after_rewind_discards_a_later_question() {
    let (fixture, run) = start_question_history();
    let run = run.as_str();
    let q1 = wait_question(&fixture, run);
    let answer = || {
        let output = fixture
            .command(&["answer", run, "--input"])
            .arg(fixture.root.path("answer.json"))
            .env("FIXTURE_MODE", "finish")
            .output()
            .unwrap();
        success(&output);
    };
    answer();
    let q2 = wait_question(&fixture, run);
    assert_ne!(q1, q2);
    answer();
    wait_finished(&fixture, run, "failed");
    let checkpoint = fixture.checkpoint_for_node(run, "worker");
    let rewound = fixture
        .command(&["resume", run, "--from-checkpoint", &checkpoint])
        .env("FIXTURE_MODE", "fail")
        .output()
        .unwrap();
    success(&rewound);
    wait_finished(&fixture, run, "failed");
    let selected = fixture.json(&["inbox", "show", run]);
    assert_eq!(selected["runId"], run);
    assert_eq!(selected["request"]["id"], q1);
    assert_eq!(selected["state"], "answered");
    assert_eq!(
        fixture.json(&["inbox", "show", run, "--request-id", &q1])["request"]["id"],
        q1
    );
    // Rewind removes the visit from the current timeline, not its retained settlement.
    let discarded = fixture.json(&["inbox", "show", run, "--request-id", &q2]);
    assert_eq!(discarded["state"], "answered");
    assert!(discarded.get("answer").is_some());
}

#[test]
fn request_suspension_rewinds_to_checkpoint_and_root_with_current_files() {
    let (fixture, run) = start_question_history();
    let run = run.as_str();
    let mut question = wait_question(&fixture, run);
    fs::write(
        fixture.workspace.join("later-edit"),
        "preserve current files",
    )
    .unwrap();
    for (sdk, restart) in [(false, false), (true, false), (false, true), (true, true)] {
        let before = fixture.json(&["status", run]);
        assert!(
            !before["workspaceRecovery"]["recoverable"]
                .as_bool()
                .unwrap()
        );
        let plain = fixture.command(&["resume", run]).output().unwrap();
        assert!(!plain.status.success());
        assert!(String::from_utf8_lossy(&plain.stderr).contains("zeroshot answer"));
        let checkpoint = fixture.checkpoint_for_node(run, "q1");
        let selection = (!restart).then_some(checkpoint.as_str());
        let mut command = if sdk {
            sdk_recovery(
                &fixture,
                run,
                if restart { "restart" } else { "resume" },
                selection,
            )
        } else {
            let mut command = fixture.command(&["resume", run]);
            if let Some(checkpoint) = selection {
                command.args(["--from-checkpoint", checkpoint]);
            } else {
                command.arg("--restart");
            }
            command
        };
        let receipt = control_receipt(&mut command);
        assert_eq!(receipt["runId"], run);
        assert_eq!(receipt["runId"], before["runId"]);
        let next = wait_question(&fixture, run);
        assert_ne!(next, question);
        assert_discarded_cursor(&fixture, run, before["atCursor"].as_str().unwrap());
        let removed = fixture.json(&["inbox", "show", run, "--request-id", &question]);
        assert_ne!(removed["state"], "pending");
        assert!(removed.get("answer").is_none());
        assert_eq!(
            fs::read_to_string(fixture.workspace.join("later-edit")).unwrap(),
            "preserve current files"
        );
        question = next;
    }
}

fn start_question_history() -> (Fixture, String) {
    let fixture = two_question_history();
    let started = fixture.run("finish", true);
    success(&started);
    let started: Value = serde_json::from_slice(&started.stdout).unwrap();
    let run = started["runId"].as_str().unwrap().to_owned();
    (fixture, run)
}

#[test]
fn interrupted_serial_answers_retry_without_losing_history_or_workspace() {
    use zeroshot_engine::native_v2_portable_controller::{ControllerLease, PortableControllerPaths};
    let (fixture, run) = start_question_history();
    fs::write(
        fixture.workspace.join("later-edit"),
        "preserve current files",
    )
    .unwrap();
    for sdk in [false, true] {
        let question = wait_question(&fixture, &run);
        let part = fixture.execution(&run);
        let storage = fixture.root.path(&format!("state/runs/{part}"));
        crate::inspection::wait_released(&storage);
        let interrupted = uuid::Uuid::now_v7().to_string();
        let abandoned = fixture.root.path(&format!("state/runs/{interrupted}"));
        let lease =
            ControllerLease::acquire(PortableControllerPaths::new(abandoned.clone()).lease())
                .unwrap();
        let path = storage.join("workspace-recovery.json");
        let mut recovery: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        recovery["successorRunId"] = json!(interrupted);
        let saved = serde_json::to_vec(&recovery).unwrap();
        fs::write(&path, &saved).unwrap();
        let blocked = fixture
            .command(&["answer", &run, "--input"])
            .arg(fixture.root.path("answer.json"))
            .env("FIXTURE_MODE", "finish")
            .output()
            .unwrap();
        assert!(!blocked.status.success());
        let diagnostic = String::from_utf8_lossy(&blocked.stderr);
        assert!(!diagnostic.is_empty(), "{blocked:?}");
        assert!(!diagnostic.contains(&interrupted), "{blocked:?}");
        assert_eq!(fs::read(&path).unwrap(), saved);
        assert!(abandoned.exists());
        drop(lease);
        let visible = fixture.json(&["status", &run]);
        assert_eq!(visible["runId"], run);
        assert_eq!(fixture.execution(&run), part);
        assert!(visible["workspaceRecovery"].get("successorRunId").is_none());
        let mut command = if sdk {
            sdk_recovery(&fixture, &run, "answer", None)
        } else {
            let mut command = fixture.command(&["answer", &run, "--input"]);
            command.arg(fixture.root.path("answer.json"));
            command
        };
        let receipt = control_receipt(&mut command);
        assert_eq!(receipt["runId"], run);
        assert_ne!(fixture.execution(&run), part);
        assert!(!abandoned.exists());
        let record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(record["successorRunId"], fixture.execution(&run));
        assert_eq!(
            fixture.json(&["inbox", "show", &run, "--request-id", &question])["state"],
            "answered"
        );
        assert_eq!(
            fs::read_to_string(fixture.workspace.join("later-edit")).unwrap(),
            "preserve current files"
        );
    }
    wait_finished(&fixture, &run, "failed");
}

fn control_receipt(command: &mut Command) -> Value {
    let output = command.env("FIXTURE_MODE", "finish").output().unwrap();
    success(&output);
    serde_json::from_slice(&output.stdout).unwrap()
}
