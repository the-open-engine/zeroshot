#![cfg(unix)]

use std::fs;

use openengine_cluster_testkit::assertions::{AssertAt, AssertValue, JsonAt};
use serde_json::{Value, json};

mod fixture {
    include!("native_v2_cli_local/fixture.rs");
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    mod environment_hooks {
        include!("native_v2_cli_local/environment_hooks_tests.rs");
    }
    mod restic_diagnostics {
        include!("native_v2_cli_local/restic_diagnostics.rs");
    }
    mod requests {
        include!("native_v2_cli_local/requests.rs");
    }
    mod steering {
        include!("native_v2_cli_local/steering.rs");
    }
    mod networks {
        include!("native_v2_cli_local/networks.rs");
    }
}
use fixture::*;

const TITLE: &str = "Local no-delivery acceptance";

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn runtime_failure_cause_survives_cli_log_replay() {
    let fixture = LocalFixture::new();
    fs::write(fixture.repository.join(".gitignore"), "dev-server.pipe\n")
        .assert_value_with("ignore the unsupported checkpoint entry");
    git(&fixture.repository, &["add", ".gitignore"]);
    git(
        &fixture.repository,
        &["commit", "-m", "ignore the unsupported checkpoint entry"],
    );
    use std::os::unix::ffi::OsStrExt;

    let fifo = std::ffi::CString::new(
        fixture
            .repository
            .join("dev-server.pipe")
            .as_os_str()
            .as_bytes(),
    )
    .assert_value();
    // SAFETY: fifo is a live NUL-terminated filename in this test's private directory.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);

    let run_id = fixture.submit_detached("finish").await;
    wait_for_exit(fixture.ready_pid(&run_id)).await;
    // Logs emit JSONL; require the complete serialized cause in durable replay.
    let expected = serde_json::to_string(
        "Runtime failed: workspace checkpoint is unavailable: candidate contains an \
         unsupported filesystem entry \"dev-server.pipe\"",
    )
    .assert_value_with("serialize the complete cause");
    fixture.assert_replay("logs", &run_id, &expected).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn local_connection_crud_supplies_declared_fields_only() {
    let fixture = LocalFixture::new();
    let mutation = fixture.connection_set().await;
    assert_eq!(
        mutation.assert_key("connection").assert_key("key"),
        "openai"
    );
    assert_eq!(
        mutation.assert_key("connection").assert_key("fields"),
        &json!(["EXTRA", "FAKE_CODEX_MODE", "OPENAI_API_KEY"])
    );
    assert!(!mutation.to_string().contains("local-declared-key"));

    let listed = fixture.json(&["connection", "list"], "finish").await;
    assert_eq!(
        listed
            .assert_key("connections")
            .as_array()
            .assert_value_with("connection list")
            .len(),
        1
    );

    let output = fixture.run_from_stored_connection().await;
    assert_success(&output, "stored connection local run");
    assert_eq!(
        fs::read_to_string(fixture.repository.join("environment-proof.txt"))
            .assert_value_with("environment proof"),
        "declared-only\n"
    );

    let deleted = fixture
        .json(&["connection", "delete", "openai"], "finish")
        .await;
    assert_eq!(deleted.assert_key("deleted"), true);
}

#[tokio::test(flavor = "multi_thread")]
async fn target_omitted_run_derives_source_and_preserves_workspace_mutation() {
    let fixture = LocalFixture::new();
    let output = fixture.run(TITLE, "finish", false).await;
    assert_success(&output, "foreground local run");
    let lines = json_lines(&output.stdout);
    let run_id = lines
        .as_slice()
        .assert_at(0)
        .assert_key("runId")
        .as_str()
        .assert_value_with("run receipt identity");
    assert_local_run_id(run_id);
    let retired_pid = fixture.ready_pid(run_id);
    wait_for_exit(retired_pid).await;

    let status = fixture.json(&["status", run_id], "finish").await;
    assert_eq!(status.assert_key("title"), TITLE);
    assert_eq!(
        status.assert_key("source").assert_key("repository"),
        "acme/local-fixture"
    );
    assert_eq!(
        status.assert_key("source").assert_key("branch"),
        "feature/local"
    );
    assert_eq!(
        status.assert_key("source").assert_key("revision"),
        &fixture.head
    );
    assert_eq!(status.assert_key("size"), "host");
    assert_eq!(status.assert_key("status").assert_key("phase"), "finished");
    assert_eq!(
        status
            .assert_key("status")
            .assert_key("terminalResult")
            .assert_key("status"),
        "succeeded"
    );
    assert_eq!(
        status
            .assert_key("status")
            .assert_key("terminalResult")
            .assert_key("output"),
        &Value::Null
    );

    assert_eq!(
        fs::read_to_string(fixture.repository.join("local-mutation.txt"))
            .assert_value_with("workspace mutation"),
        "preserved\n"
    );
    assert_eq!(
        fs::read_to_string(fixture.repository.join("environment-proof.txt"))
            .assert_value_with("environment proof"),
        "declared-only\n"
    );
    assert!(fixture.config_blocker.is_file());
    assert!(!fixture.config_blocker.join("targets.json").exists());
    assert!(
        !fixture
            .run_storage(run_id)
            .join("controller.bootstrap.json")
            .exists(),
        "private bootstrap must be consumed"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn detached_local_run_reconnects_without_observer_ownership_and_force_stops() {
    let fixture = LocalFixture::new().with_long_state_root();
    let run_id = fixture.submit_detached("block").await;
    let active_pid = fixture.ready_pid(&run_id);
    let storage = fixture.run_storage(&run_id);
    let socket =
        zeroshot_engine::native_v2_portable_controller::PortableControllerPaths::new(&storage)
            .socket();
    assert_ne!(socket, storage.join("controller.sock"));
    assert!(socket.exists(), "long state root uses a live short socket");
    let fixture = fixture.with_equivalent_state_root();
    let running = fixture.wait_running(&run_id).await;
    let execution = running
        .assert_key("status")
        .assert_key("activeExecutions")
        .as_array()
        .assert_value_with("active executions")
        .as_slice()
        .assert_at(0)
        .assert_key("execution")
        .as_str()
        .assert_value_with("active execution")
        .to_owned();

    assert_eq!(
        fixture.listed_run(&run_id).await.assert_key("runId"),
        run_id.as_str()
    );

    let watch = fixture
        .interrupted(&["watch", &run_id], "block", &run_id)
        .await;
    assert_success(&watch, "interrupted local watch");
    assert!(String::from_utf8_lossy(&watch.stdout).contains(&run_id));
    assert_eq!(
        fixture
            .json(&["status", &run_id], "block")
            .await
            .assert_key("status")
            .assert_key("phase"),
        "running",
        "disconnecting an observer must not cancel the run"
    );
    assert!(
        process_exists(active_pid),
        "active controller retired early"
    );

    let logs = fixture
        .interrupted(&["logs", &run_id], "block", "Codex turn started")
        .await;
    assert_success(&logs, "interrupted local logs");
    assert!(String::from_utf8_lossy(&logs.stdout).contains("Codex turn started"));

    let attach = fixture
        .interrupted(
            &["attach", &run_id, &execution],
            "block",
            "Codex turn started",
        )
        .await;
    assert_success(&attach, "interrupted read-only local attach");
    let attached = String::from_utf8_lossy(&attach.stdout);
    assert!(attached.contains("\"type\":\"working\""));
    assert!(attached.contains("Codex turn started"));
    assert_eq!(
        fixture
            .json(&["status", &run_id], "block")
            .await
            .assert_key("status")
            .assert_key("phase"),
        "running"
    );

    let forced = fixture.json(&["force-stop", &run_id], "block").await;
    assert_eq!(forced.assert_key("runId"), run_id.as_str());
    wait_for_exit(active_pid).await;
    let terminal = fixture
        .wait_terminal(&run_id, "block", "force_stopped")
        .await;
    assert_eq!(
        terminal.assert_key("status").assert_key("phase"),
        "finished"
    );

    fixture
        .assert_failed_watch_replay(&run_id, "force_stopped")
        .await;
    fixture
        .assert_replay("logs", &run_id, "Codex turn started")
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn dead_controller_reconciles_runtime_loss_and_keeps_durable_observation() {
    let fixture = LocalFixture::new().with_long_state_root();
    let run_id = fixture.submit_detached("block").await;
    fixture.wait_running(&run_id).await;
    let logs = fixture
        .interrupted(&["logs", &run_id], "block", "Codex turn started")
        .await;
    assert_success(&logs, "durable log readiness before controller loss");

    let controller_pid = fixture.ready_pid(&run_id);
    signal(controller_pid, libc::SIGKILL).assert_value_with("kill detached controller");
    wait_for_exit(controller_pid).await;

    let observed = fixture.json(&["status", &run_id], "block").await;
    assert_eq!(observed["status"]["phase"], "running");
    assert_eq!(observed["controller"]["state"], "lost");
    assert_eq!(
        fixture.listed_run(&run_id).await["controller"]["state"],
        "lost"
    );
    let logs = fixture.output(&["logs", &run_id], "block").await;
    assert_eq!(logs.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&logs.stdout).contains("Codex turn started"));
    assert!(String::from_utf8_lossy(&logs.stderr).contains("zeroshot resume"));
    fixture.json(&["force-stop", &run_id], "block").await;

    let terminal = fixture
        .wait_terminal(&run_id, "block", "runtime_lost")
        .await;
    assert_eq!(
        terminal.assert_key("status").assert_key("phase"),
        "finished"
    );
    assert_eq!(
        terminal.assert_key("status").assert_key("terminalResult"),
        &json!({"status":"failed", "reason":"runtime_lost"})
    );

    let listed = fixture.listed_run(&run_id).await;
    assert_eq!(
        listed
            .assert_key("status")
            .assert_key("terminalResult")
            .assert_key("reason"),
        "runtime_lost"
    );
    fixture
        .assert_failed_watch_replay(&run_id, "runtime_lost")
        .await;
    fixture
        .assert_replay("logs", &run_id, "Codex turn started")
        .await;

    // Like its retained scratch, the killed run keeps its provider's short Linux `TMPDIR` link.
    let storage = fixture.run_storage(&run_id);
    for entry in fs::read_dir("/tmp").assert_value_with("list /tmp") {
        let link = entry.assert_value_with("read /tmp entry").path();
        if fs::read_link(&link).is_ok_and(|target| target.starts_with(&storage)) {
            fs::remove_file(link).assert_value_with("remove the killed run's scratch link");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn stable_submission_key_reuses_only_the_same_exact_source_revision() {
    let fixture = LocalFixture::new();
    let first = fixture
        .run_with_key("Idempotent local run", "block", "stable-local-key")
        .await;
    assert_success(&first, "first local submission");
    let first_run_id = receipt_run_id(&first);
    fixture.wait_running(&first_run_id).await;

    let retry = fixture
        .run_with_key("Idempotent local run", "block", "stable-local-key")
        .await;
    assert_success(&retry, "idempotent local retry");
    assert_eq!(receipt_run_id(&retry), first_run_id);

    std::fs::write(fixture.repository.join("source-moved.txt"), "moved\n")
        .assert_value_with("write moved source");
    git(&fixture.repository, &["add", "source-moved.txt"]);
    git(&fixture.repository, &["commit", "-m", "move source"]);
    let conflict = fixture
        .run_with_key("Idempotent local run", "block", "stable-local-key")
        .await;
    assert!(!conflict.status.success(), "moved source retry succeeded");
    assert!(
        String::from_utf8_lossy(&conflict.stderr)
            .contains("submission key already identifies a different admitted run")
    );

    let forced = fixture.json(&["force-stop", &first_run_id], "block").await;
    assert_eq!(forced.assert_key("runId"), first_run_id.as_str());
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_identical_submissions_create_one_local_run() {
    let fixture = LocalFixture::new();
    let first = fixture.run_with_key(
        "Concurrent idempotent local run",
        "block",
        "concurrent-local-key",
    );
    let second = fixture.run_with_key(
        "Concurrent idempotent local run",
        "block",
        "concurrent-local-key",
    );
    let (first, second) = tokio::join!(first, second);
    assert_success(&first, "first concurrent local submission");
    assert_success(&second, "second concurrent local submission");
    let run_id = receipt_run_id(&first);
    assert_eq!(receipt_run_id(&second), run_id);

    let listed = fixture.json(&["list"], "block").await;
    assert_eq!(
        listed
            .assert_key("runs")
            .as_array()
            .assert_value_with("run list")
            .len(),
        1
    );
    fixture.json(&["force-stop", &run_id], "block").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_local_run_restarts_on_its_retained_workspace_with_fresh_connections() {
    let fixture = LocalFixture::new();
    let branch = git(&fixture.repository, &["symbolic-ref", "--short", "HEAD"]);
    let failed = fixture.run("Recoverable local run", "fail", false).await;
    assert!(
        !failed.status.success(),
        "injected local failure succeeded\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&failed.stdout),
        String::from_utf8_lossy(&failed.stderr)
    );
    let failed_run_id = json_lines(&failed.stdout)
        .as_slice()
        .assert_at(0)
        .assert_key("runId")
        .as_str()
        .assert_value_with("failed run receipt")
        .to_owned();
    wait_for_exit(fixture.ready_pid(&failed_run_id)).await;
    fs::write(fixture.repository.join("resume-sentinel.txt"), "retained\n")
        .assert_value_with("write retained workspace sentinel");

    let failed_status = fixture.json(&["status", &failed_run_id], "finish").await;
    assert_eq!(
        failed_status
            .assert_key("workspaceRecovery")
            .assert_key("recoverable"),
        true
    );
    let forced = fixture
        .json(&["force-stop", &failed_run_id], "finish")
        .await;
    assert_eq!(
        forced.assert_key("workspaceRecovery"),
        failed_status.assert_key("workspaceRecovery")
    );

    let resumed = fixture
        .json(&["resume", &failed_run_id, "--restart"], "finish")
        .await;
    assert_eq!(resumed["runId"], failed_run_id);
    let successor_run_id = resumed
        .assert_key("currentPartId")
        .as_str()
        .assert_value_with("successor run identity")
        .to_owned();
    assert_local_run_id(&successor_run_id);
    assert_ne!(successor_run_id, failed_run_id);
    assert_eq!(
        resumed.assert_key("resumedFromPartId"),
        failed_run_id.as_str()
    );

    let successor = fixture.wait_succeeded(&successor_run_id, "finish").await;
    for run_id in [&failed_run_id, &successor_run_id] {
        fixture.assert_version_log(run_id).await;
    }
    assert_eq!(
        successor
            .assert_key("workspaceRecovery")
            .assert_key("resumedFrom"),
        failed_run_id.as_str()
    );
    assert_eq!(
        fs::read_to_string(fixture.repository.join("resume-sentinel.txt"))
            .assert_value_with("workspace edit made after the failure"),
        "retained\n",
        "a restart must keep workspace edits made after the failure"
    );
    assert_eq!(
        git(&fixture.repository, &["symbolic-ref", "--short", "HEAD"]),
        branch
    );
    let turns = fs::read_to_string(fixture.repository.join("local-session.args"))
        .assert_value_with("local session arguments");
    let first_successor_turn = turns
        .split("---\n")
        .find(|turn| turn.lines().any(|line| line == "mode=finish"))
        .assert_value_with("successor provider turn");
    assert!(
        !first_successor_turn
            .lines()
            .any(|line| line == "arg=resume"),
        "successor reused a predecessor provider session"
    );
    let predecessor = fixture
        .json(
            &["status", &failed_run_id, "--part", &failed_run_id],
            "finish",
        )
        .await;
    assert_eq!(
        predecessor
            .assert_key("workspaceRecovery")
            .assert_key("successorRunId"),
        successor_run_id.as_str()
    );
    assert_eq!(
        predecessor
            .assert_key("workspaceRecovery")
            .assert_key("recoverable"),
        false
    );
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn force_stop_settles_after_the_agents_tool_commands_stop() {
    LocalFixture::new().check_owned_tool_stops(None).await;
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn killed_controller_stops_agent_work_before_resume() {
    LocalFixture::new()
        .check_owned_tool_stops(Some(libc::SIGKILL))
        .await;
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn terminated_controller_stops_agent_work_before_resume() {
    LocalFixture::new()
        .check_owned_tool_stops(Some(libc::SIGTERM))
        .await;
}

/// A checkpoint choice rewinds a paused run: the step that checkpoint was taken before runs
/// again, on the files as they are now.
#[tokio::test(flavor = "multi_thread")]
async fn suspended_attempt_rewinds_to_a_checkpoint_with_current_files() {
    let fixture = LocalFixture::new().with_second_worker();
    let run_id = fixture.submit_detached("hold").await;
    fixture.wait_running(&run_id).await;
    let pid = fixture.ready_pid(&run_id);
    fixture.json(&["suspend", &run_id], "hold").await;
    fs::write(fixture.repository.join("release-turn"), b"release").assert_value();
    let suspended = fixture.wait_suspended(&run_id).await;
    assert_eq!(suspended["status"]["node"], "second");
    wait_for_exit(pid).await;
    let checkpoints = fixture.json(&["checkpoints", &run_id], "hold").await;
    let first_step = checkpoints["checkpoints"]
        .as_array()
        .assert_value()
        .iter()
        .find(|item| item["node"] == "worker")
        .assert_value()["checkpointId"]
        .as_str()
        .assert_value()
        .to_owned();
    fs::write(
        fixture.repository.join("README.md"),
        b"changed after suspension",
    )
    .assert_value();

    let rewound = fixture
        .json(
            &["resume", &run_id, "--from-checkpoint", &first_step],
            "finish",
        )
        .await;
    assert_eq!(rewound["runId"], run_id);
    let successor = rewound["currentPartId"].as_str().assert_value();
    assert_ne!(successor, run_id);
    fixture.wait_succeeded(successor, "finish").await;
    // The first part ran the first step once; the rewind runs it again and then the second.
    assert_eq!(
        fs::read_to_string(fixture.repository.join("local-session.args"))
            .assert_value()
            .matches("mode=")
            .count(),
        3
    );
    assert_eq!(
        fs::read(fixture.repository.join("README.md")).assert_value(),
        b"changed after suspension"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn suspended_attempt_exits_continues_once_and_preserves_vector_record_and_files() {
    let fixture = LocalFixture::new().with_second_worker();
    let run_id = fixture.submit_detached("hold").await;
    fixture.wait_running(&run_id).await;
    let pid = fixture.ready_pid(&run_id);
    let requested = fixture.json(&["suspend", &run_id], "hold").await;
    assert_eq!(requested["status"]["suspendRequested"], true);
    assert_eq!(requested["status"]["activeExecutions"][0]["node"], "worker");
    let repeated = fixture.json(&["suspend", &run_id], "hold").await;
    // Unrelated live logs may advance the cursor while suspension remains unchanged.
    assert_eq!(repeated["status"], requested["status"]);
    fs::write(fixture.repository.join("release-turn"), b"release").assert_value();
    let suspended = fixture.wait_suspended(&run_id).await;
    assert_eq!(suspended["status"]["reason"], "command");
    assert_eq!(suspended["status"]["node"], "second");
    wait_for_exit(pid).await;
    for _ in 0..2 {
        assert_eq!(fixture.json(&["status", &run_id], "hold").await, suspended);
        assert_eq!(
            fixture.listed_run(&run_id).await["status"],
            suspended["status"]
        );
    }
    let calls = || {
        fs::read_to_string(fixture.repository.join("local-session.args"))
            .assert_value()
            .matches("mode=")
            .count()
    };
    assert_eq!(calls(), 1);
    assert_success(
        &fixture.output(&["watch", &run_id], "hold").await,
        "suspended watch",
    );
    assert_success(
        &fixture.output(&["logs", &run_id], "hold").await,
        "suspended logs",
    );
    let checkpoints = fixture.json(&["checkpoints", &run_id], "hold").await;
    assert!(
        checkpoints["checkpoints"]
            .as_array()
            .assert_value()
            .iter()
            .any(|item| item["node"] == "second")
    );
    fs::write(
        fixture.repository.join("README.md"),
        b"changed after suspension",
    )
    .assert_value();
    fs::write(
        fixture.repository.join("new-file"),
        b"untracked after suspension",
    )
    .assert_value();
    let resumed = fixture.json(&["resume", &run_id], "finish").await;
    assert_eq!(resumed["runId"], run_id);
    let successor = resumed["currentPartId"].as_str().assert_value();
    assert_eq!(resumed["resumedFromPartId"], run_id);
    fixture.wait_succeeded(successor, "finish").await;
    assert_eq!(calls(), 2);
    assert_eq!(
        fs::read(fixture.repository.join("README.md")).assert_value(),
        b"changed after suspension"
    );
    assert_eq!(
        fs::read(fixture.repository.join("new-file")).assert_value(),
        b"untracked after suspension"
    );
    let source = fixture
        .json(&["status", &run_id, "--part", &run_id], "finish")
        .await;
    assert_eq!(source["status"]["phase"], "suspended");
    assert_eq!(source["workspaceRecovery"]["successorRunId"], successor);
    assert!(
        !fixture
            .output(&["force-stop", &run_id, "--part", &run_id], "finish")
            .await
            .status
            .success()
    );
    assert_eq!(
        fixture
            .json(&["status", &run_id, "--part", &run_id], "finish")
            .await,
        source
    );
    assert!(
        !fixture
            .output(&["resume", &run_id], "finish")
            .await
            .status
            .success()
    );
    let page = fixture
        .json(&["vectors", successor, "--limit", "2"], "finish")
        .await;
    assert_eq!(page["vectors"][0]["kind"], "suspend_request");
    assert_eq!(page["vectors"][1]["kind"], "suspension");
    assert_eq!(page["vectors"][0]["runId"], run_id);
    let cursor = page["nextAfter"].as_str().assert_value();
    let rest = fixture
        .json(&["vectors", successor, "--after", cursor], "finish")
        .await;
    assert_eq!(rest["vectors"][0]["kind"], "continuation");
    let id = page["vectors"][0]["id"].as_str().assert_value();
    assert_eq!(
        fixture
            .json(&["vectors", "show", successor, id], "finish")
            .await,
        page["vectors"][0]
    );
    let diagnostic = fixture
        .json_error(&["vectors", "show", successor, "unknown"], "finish")
        .await;
    assert_eq!(diagnostic["schema"], "zeroshot.error/v1");
    assert_eq!(diagnostic["kind"], "run_not_found");
    assert_eq!(diagnostic["code"], "run.not_found");
    assert_eq!(diagnostic["message"], "vector was not found");
    for limit in ["0", "101"] {
        assert!(
            !fixture
                .output(&["vectors", successor, "--limit", limit], "finish")
                .await
                .status
                .success()
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn past_wait_is_host_owned_and_records_due_time_between_workers() {
    let fixture = LocalFixture::new().with_past_wait();
    let run = fixture.submit_detached("finish").await;
    fixture.wait_succeeded(&run, "finish").await;
    let calls = fs::read_to_string(fixture.repository.join("local-session.args")).assert_value();
    assert_eq!(calls.matches("mode=").count(), 2);
    let page = fixture.json(&["vectors", &run], "finish").await;
    assert_eq!(page["vectors"][0]["kind"], "wait");
    assert_eq!(page["vectors"][0]["node"], "wait");
}

#[tokio::test(flavor = "multi_thread")]
async fn suspend_refusals_do_not_change_ended_or_checkpointless_runs_and_force_still_wins() {
    let fixture = LocalFixture::new();
    let run = fixture.submit_detached("hold").await;
    fixture.wait_running(&run).await;
    fixture.json(&["suspend", &run], "hold").await;
    fs::write(fixture.repository.join("release-turn"), b"release").assert_value();
    let finished = fixture.wait_succeeded(&run, "hold").await;
    assert!(
        !fixture
            .output(&["suspend", &run], "hold")
            .await
            .status
            .success()
    );
    assert_eq!(fixture.json(&["status", &run], "hold").await, finished);

    let fixture = LocalFixture::new().without_checkpoints();
    let run = fixture.submit_detached("hold").await;
    fixture.wait_running(&run).await;
    let before = fixture.json(&["status", &run], "hold").await;
    assert!(
        !fixture
            .output(&["suspend", &run], "hold")
            .await
            .status
            .success()
    );
    let after = fixture.json(&["status", &run], "hold").await;
    // Provider bookkeeping can advance the cursor while this held turn is running.
    assert_eq!(after["status"]["phase"], "running");
    assert_eq!(
        after["status"]["activeExecutions"],
        before["status"]["activeExecutions"]
    );
    assert_ne!(after["status"]["suspendRequested"], true);
    assert_eq!(
        fixture.json(&["vectors", &run], "hold").await["vectors"],
        json!([])
    );
    fixture.json(&["force-stop", &run], "hold").await;
    fixture.wait_terminal(&run, "hold", "force_stopped").await;

    let fixture = LocalFixture::new().with_second_worker();
    let run = fixture.submit_detached("hold").await;
    fixture.wait_running(&run).await;
    fixture.json(&["suspend", &run], "hold").await;
    fixture.json(&["force-stop", &run], "hold").await;
    fixture.wait_terminal(&run, "hold", "force_stopped").await;
}
