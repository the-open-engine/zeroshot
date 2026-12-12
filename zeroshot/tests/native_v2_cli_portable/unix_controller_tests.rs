//! Runs on native Linux and macOS, against the shipped detached controller and owned children.

use std::fs::File;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use fs2::FileExt;
use serde_json::Value;

use super::{Fixture, process_exists, success};

// Keep portable resume coverage in the Unix controller suite selected by macOS CI.
#[path = "restic_resume_tests.rs"]
mod restic_resume_tests;

#[path = "resume_refusal_tests.rs"]
mod resume_refusal_tests;

#[path = "unix_controller_work_tests.rs"]
mod work;

/// The controller bounds its own shutdown at 30 seconds. Waiting past that bound separates a stop
/// that slow storage delayed from a controller that never settled: a test that expects a recorded
/// stop asserts the terminal afterwards, which a shutdown that ran into the bound does not have.
const STOP_LIMIT: Duration = Duration::from_secs(35);

struct Run {
    fixture: Fixture,
    id: String,
    child: u32,
    controller: i32,
    storage: PathBuf,
}

impl Run {
    fn start() -> Self {
        let fixture = Fixture::new();
        let (id, child) = fixture.start_blocked();
        Self::from_started(fixture, id, child)
    }

    fn from_started(fixture: Fixture, id: String, child: u32) -> Self {
        let storage = fixture.root.path(&format!("state/runs/{id}"));
        let ready: Value =
            serde_json::from_slice(&std::fs::read(storage.join("controller.ready.json")).unwrap())
                .unwrap();
        let controller = ready["pid"].as_i64().unwrap().try_into().unwrap();
        Self {
            fixture,
            id,
            child,
            controller,
            storage,
        }
    }

    fn signal(&self, signal: i32) {
        assert_eq!(unsafe { libc::kill(self.controller, signal) }, 0);
    }

    /// Stops the controller while it holds no write lock on the ledger. The provider reports a
    /// turn every 50 ms and each report is a ledger write, so a stop at an arbitrary instant can
    /// land inside a commit. The stopped controller then keeps the ledger locked: every command
    /// waits out SQLite's five-second busy timeout before it asks the controller, and `status`
    /// fails instead of reporting the recorded state. An outside write transaction rules that
    /// out, because the controller's next write waits for it without holding a lock.
    fn freeze_between_ledger_writes(&self) {
        let ledger = rusqlite::Connection::open(self.storage.join("runs.sqlite3")).unwrap();
        ledger.execute_batch("BEGIN IMMEDIATE").unwrap();
        self.signal(libc::SIGSTOP);
        // The signal call returns before every controller thread has stopped. Keep the ledger
        // until they have, so none of them starts a write after the transaction ends.
        std::thread::sleep(Duration::from_millis(100));
        ledger.execute_batch("ROLLBACK").unwrap();
    }

    fn wait_closed(&self, limit: Duration) {
        let lock = File::open(self.storage.join("controller.lock")).unwrap();
        let end = Instant::now() + limit;
        while lock.try_lock_exclusive().is_err() {
            assert!(Instant::now() < end, "controller did not release ownership");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !process_exists(self.child),
            "owned child outlived settlement"
        );
    }

    // Inspect without issuing a CLI command, which could recover a lost controller itself.
    fn terminal(&self) -> Value {
        let connection = rusqlite::Connection::open_with_flags(
            self.storage.join("runs.sqlite3"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let stored: String = connection
            .query_row(
                "SELECT stored_json FROM v2_runs WHERE run_id = ?1",
                [&self.id],
                |row| row.get(0),
            )
            .unwrap();
        serde_json::from_str::<Value>(&stored).unwrap()["snapshot"]["terminal"].clone()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        // Failed assertions must not leave a detached fixture running.
        let lock = File::open(self.storage.join("controller.lock")).unwrap();
        if lock.try_lock_exclusive().is_err() {
            unsafe {
                libc::kill(self.controller, libc::SIGKILL);
            }
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn resume_runtime_invalid_plan_does_not_reconcile_a_lost_controller() {
    let run = Run::start();
    run.freeze_between_ledger_writes();
    run.signal(libc::SIGKILL);
    // Abrupt owner loss releases the controller lock before its private supervisor finishes
    // cleaning up the child. Observe that cleanup without invoking ledger reconciliation.
    let deadline = Instant::now() + STOP_LIMIT;
    while process_exists(run.child) {
        assert!(
            Instant::now() < deadline,
            "owner-loss cleanup did not stop the child"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    run.wait_closed(STOP_LIMIT);
    let read_ledger = || {
        let ledger = rusqlite::Connection::open_with_flags(
            run.storage.join("runs.sqlite3"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        ledger
            .query_row::<String, _, _>(
                "SELECT stored_json FROM v2_runs WHERE run_id = ?1",
                [&run.id],
                |row| row.get(0),
            )
            .unwrap()
    };
    let before = read_ledger();
    assert!(run.terminal().is_null());
    let recovery = std::fs::read(run.storage.join("workspace-recovery.json")).unwrap();
    let mut runtime: Value =
        serde_json::from_slice(&std::fs::read(run.fixture.root.path("runtime.json")).unwrap())
            .unwrap();
    runtime["nodes"].as_object_mut().unwrap().remove("worker");
    run.fixture.write("invalid.json", &runtime);
    let output = run
        .fixture
        .command(&["resume", &run.id, "--runtime-config"])
        .arg(run.fixture.root.path("invalid.json"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("no binding"));
    assert_eq!(read_ledger(), before);
    assert_eq!(
        std::fs::read(run.storage.join("workspace-recovery.json")).unwrap(),
        recovery
    );
}

#[test]
fn unix_controller_stalled_requests_return_without_killing_the_controller() {
    use std::process::Stdio;

    let fixture = Fixture::new();
    let mut graph: Value =
        serde_json::from_slice(&std::fs::read(fixture.root.path("graph.json")).unwrap()).unwrap();
    // The worker's wall-clock timeout keeps advancing while its controller is stopped.
    // Only the request and shutdown deadlines below should bound this test.
    graph["root"]["children"][0]
        .as_object_mut()
        .unwrap()
        .remove("timeoutMs");
    fixture.write("graph.json", &graph);
    let (id, child) = fixture.start_blocked();
    let run = Run::from_started(fixture, id, child);
    let status = run.fixture.json(&["status", &run.id]);
    let execution = status["status"]["activeExecutions"][0]["execution"]
        .as_str()
        .unwrap();
    // The private queued stop is version-specific and accepts no retired selector or foreign run.
    // Check these refusals before freezing so a successful socket write cannot masquerade as one.
    for (method, params) in [
        (
            "zeroshot.local.force/v4",
            serde_json::json!({"runId":run.id}),
        ),
        (
            "zeroshot.local.force/v5",
            serde_json::json!({"runId":run.id,"partId":run.id}),
        ),
        (
            "zeroshot.local.force/v5",
            serde_json::json!({"runId":"foreign-run"}),
        ),
    ] {
        use std::io::{BufRead, Write};
        let ready: Value = serde_json::from_slice(
            &std::fs::read(run.storage.join("controller.ready.json")).unwrap(),
        )
        .unwrap();
        let mut stream =
            std::os::unix::net::UnixStream::connect(ready["socket"].as_str().unwrap()).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        writeln!(
            stream,
            "{}",
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":method,"params":params})
        )
        .unwrap();
        let mut reply = String::new();
        std::io::BufReader::new(stream)
            .read_line(&mut reply)
            .unwrap();
        if !reply.is_empty() {
            let reply: Value = serde_json::from_str(&reply).unwrap();
            assert!(reply.get("result").is_none(), "{reply}");
        }
        assert!(run.terminal().is_null());
        assert!(process_exists(run.child));
    }
    run.freeze_between_ledger_writes();
    let mut commands = Vec::new();
    for name in [
        "status",
        "list",
        "force-stop",
        "resume",
        "checkpoints",
        "watch",
        "logs",
        "attach",
    ] {
        let arguments = match name {
            "list" => vec![name],
            "attach" => vec![name, &run.id, execution],
            _ => vec![name, &run.id],
        };
        let child = run
            .fixture
            .command(&arguments)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Slow batch startup must not consume another child's request allowance.
        commands.push((name, child, Instant::now() + Duration::from_secs(14)));
    }
    while commands
        .iter_mut()
        .any(|(_, child, _)| child.try_wait().unwrap().is_none())
    {
        let expired = commands.iter_mut().find_map(|(name, child, deadline)| {
            (child.try_wait().unwrap().is_none() && Instant::now() >= *deadline).then_some(*name)
        });
        if let Some(name) = expired {
            for (_, child, _) in &mut commands {
                let _ = child.kill();
                child.wait().unwrap();
            }
            panic!("CLI command {name} exceeded the controller request deadline");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    for (name, child, _) in commands {
        let output = child.wait_with_output().unwrap();
        if matches!(name, "status" | "list" | "checkpoints") {
            success(&output);
            let value: Value = serde_json::from_slice(&output.stdout).unwrap();
            let value = if name == "list" {
                &value["runs"][0]
            } else {
                &value
            };
            assert_eq!(value["controller"]["state"], "unknown", "{name}: {value}");
        } else {
            assert_eq!(output.status.code(), Some(1), "{name}: {output:?}");
        }
        if name == "force-stop" {
            let message = String::from_utf8_lossy(&output.stderr);
            for expected in [
                &run.controller.to_string(),
                "force-stop",
                "within 10 seconds",
                "queued",
                "answers again",
            ] {
                assert!(message.contains(expected), "{message}");
            }
        }
    }
    assert!(process_exists(run.controller as u32));
    assert!(run.terminal().is_null());
    run.signal(libc::SIGCONT);
    run.wait_closed(STOP_LIMIT);
    assert_eq!(run.terminal()["reason"], "force_stopped");
}

#[test]
fn unix_controller_sigterm_persists_stop_retains_checkpoints_and_resumes() {
    let run = Run::start();
    let catalog = std::fs::read_dir(run.storage.join("checkpoints"))
        .unwrap()
        .count();
    assert!(catalog > 0);
    run.signal(libc::SIGTERM);
    run.wait_closed(STOP_LIMIT);
    assert_eq!(run.terminal()["reason"], "force_stopped");
    assert!(run.storage.join("checkpoints").is_dir());
    assert_eq!(
        std::fs::read_to_string(run.fixture.workspace.join("mutation.txt")).unwrap(),
        "native worker ran"
    );
    let checkpoints = run.fixture.json(&["checkpoints", &run.id]);
    assert!(!checkpoints["checkpoints"].as_array().unwrap().is_empty());
    success(
        &run.fixture
            .command(&["resume", &run.id, "--restart"])
            .env("FIXTURE_MODE", "finish")
            .output()
            .unwrap(),
    );
    assert_eq!(run.terminal()["reason"], "force_stopped");
}

#[test]
fn unix_controller_sigterm_worktree_resume_restores_files_without_rewinding_the_run_branch() {
    fn git(workspace: &std::path::Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .current_dir(workspace)
            .args(args)
            .output()
            .unwrap();
        success(&output);
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    let mut fixture = Fixture::new();
    let invoking = fixture.workspace.clone();
    let invoking_state = || {
        [
            git(&invoking, &["symbolic-ref", "HEAD"]),
            git(&invoking, &["rev-parse", "HEAD"]),
            git(&invoking, &["ls-files", "--stage"]),
            git(&invoking, &["status", "--porcelain=v1"]),
        ]
    };
    let before = invoking_state();
    let output = fixture
        .run_command("block", true)
        .arg("--worktree")
        .output()
        .unwrap();
    success(&output);
    let receipt: Value = serde_json::from_slice(&output.stdout).unwrap();
    let id = receipt["runId"].as_str().unwrap().to_owned();
    let recovery: Value = serde_json::from_slice(
        &std::fs::read(
            fixture
                .root
                .path(&format!("state/runs/{id}/workspace-recovery.json")),
        )
        .unwrap(),
    )
    .unwrap();
    fixture.workspace = PathBuf::from(recovery["workspace"].as_str().unwrap());
    let branch = recovery["localBranch"].as_str().unwrap();
    let child = fixture.await_child();
    let run = Run::from_started(fixture, id, child);
    run.signal(libc::SIGTERM);
    run.wait_closed(STOP_LIMIT);
    assert_eq!(run.terminal()["reason"], "force_stopped");
    assert_eq!(invoking_state(), before);

    let checkpoints = run.fixture.json(&["checkpoints", &run.id]);
    let checkpoint = checkpoints["checkpoints"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["node"] == "worker")
        .unwrap()["checkpointId"]
        .as_str()
        .unwrap();
    std::fs::write(
        run.fixture.workspace.join("seed"),
        "later committed recovery",
    )
    .unwrap();
    git(&run.fixture.workspace, &["commit", "-am", "later recovery"]);
    let live_head = git(&run.fixture.workspace, &["rev-parse", "HEAD"]);
    // Recovery must carry the saved branch through the shutdown-aware controller factory,
    // even when the retained checkout was detached after the stop.
    git(
        &run.fixture.workspace,
        &["checkout", "--detach", &live_head],
    );
    let output = run
        .fixture
        .command(&[
            "resume",
            &run.id,
            "--from-checkpoint",
            checkpoint,
            "--discard-workspace-changes",
        ])
        .env("FIXTURE_MODE", "finish")
        .output()
        .unwrap();
    success(&output);
    let resumed: Value = serde_json::from_slice(&output.stdout).unwrap();
    let successor = resumed["runId"].as_str().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = run.fixture.json(&["status", successor]);
        if status["status"]["phase"] == "finished" {
            assert_eq!(status["status"]["terminalResult"]["status"], "succeeded");
            break;
        }
        assert!(Instant::now() < deadline, "successor did not finish");
        std::thread::sleep(Duration::from_millis(30));
    }
    assert_eq!(
        git(&run.fixture.workspace, &["symbolic-ref", "HEAD"]),
        format!("refs/heads/{branch}")
    );
    assert_eq!(
        git(&run.fixture.workspace, &["rev-parse", "HEAD"]),
        live_head
    );
    assert_eq!(
        git(&run.fixture.workspace, &["rev-parse", branch]),
        live_head
    );
    assert_eq!(
        std::fs::read_to_string(run.fixture.workspace.join("seed")).unwrap(),
        "seed"
    );
    assert_eq!(
        std::fs::read_to_string(run.fixture.workspace.join("mutation.txt")).unwrap(),
        "native worker ran"
    );
    assert_eq!(invoking_state(), before);
    assert!(run.fixture.workspace.is_dir());
}

#[test]
fn unix_controller_repeated_sigterm_waits_for_durable_stop_after_slow_ledger() {
    let run = Run::start();
    let ledger = rusqlite::Connection::open(run.storage.join("runs.sqlite3")).unwrap();
    ledger.execute_batch("BEGIN IMMEDIATE").unwrap();
    for _ in 0..10 {
        run.signal(libc::SIGTERM);
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        run.terminal().is_null(),
        "stop was reported before persistence"
    );
    assert!(
        File::open(run.storage.join("controller.lock"))
            .unwrap()
            .try_lock_exclusive()
            .is_err()
    );
    ledger.execute_batch("ROLLBACK").unwrap();
    run.wait_closed(STOP_LIMIT);
    assert_eq!(run.terminal()["reason"], "force_stopped");
}

/// The provider reports a turn every 50 ms and each report is a ledger write. An outside
/// transaction keeps the first such write, and with it the controller's ledger connection, busy,
/// so the serving loop's next status read queues behind that write. The stop request finds the
/// read there and has to record the stop all the same once the ledger is free again.
#[test]
fn unix_controller_sigterm_behind_a_busy_ledger_still_persists_the_stop() {
    let run = Run::start();
    let ledger = rusqlite::Connection::open(run.storage.join("runs.sqlite3")).unwrap();
    ledger.execute_batch("BEGIN IMMEDIATE").unwrap();
    // Several provider reports and status reads fall into each pause.
    std::thread::sleep(Duration::from_millis(300));
    run.signal(libc::SIGTERM);
    std::thread::sleep(Duration::from_millis(300));
    ledger.execute_batch("ROLLBACK").unwrap();
    run.wait_closed(STOP_LIMIT);
    assert_eq!(run.terminal()["reason"], "force_stopped");
}

#[test]
fn unix_controller_blocked_ledger_has_bounded_shutdown_without_a_fabricated_stop() {
    let run = Run::start();
    let ledger = rusqlite::Connection::open(run.storage.join("runs.sqlite3")).unwrap();
    ledger.execute_batch("BEGIN IMMEDIATE").unwrap();
    run.signal(libc::SIGTERM);
    let end = Instant::now() + STOP_LIMIT;
    let lock = File::open(run.storage.join("controller.lock")).unwrap();
    while lock.try_lock_exclusive().is_err() {
        assert!(
            Instant::now() < end,
            "repeated signals extended the shutdown deadline"
        );
        // Exit can race this signal; only the controller's owned lock decides settlement.
        unsafe {
            libc::kill(run.controller, libc::SIGTERM);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    drop(lock);
    run.wait_closed(STOP_LIMIT);
    assert!(run.terminal().is_null());
    ledger.execute_batch("ROLLBACK").unwrap();
    let observed = run.fixture.json(&["status", &run.id]);
    assert_eq!(observed["status"]["phase"], "running");
    assert_eq!(observed["controller"]["state"], "lost");
    success(
        &run.fixture
            .command(&["force-stop", &run.id])
            .output()
            .unwrap(),
    );
    assert_eq!(
        run.fixture.json(&["status", &run.id])["status"]["terminalResult"]["reason"],
        "runtime_lost"
    );
    assert!(run.storage.join("checkpoints").is_dir());
}

#[test]
fn unix_controller_detachment_preserves_terminal_closure_behavior() {
    use std::os::fd::{FromRawFd, AsRawFd};
    use std::os::unix::process::CommandExt;

    let fixture = Fixture::new();
    let mut master = -1;
    let mut slave = -1;
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        },
        0
    );
    let terminal = unsafe { File::from_raw_fd(master) };
    let input = unsafe { File::from_raw_fd(slave) };
    assert_eq!(
        unsafe { libc::fcntl(terminal.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) },
        0
    );
    let mut command = fixture.run_command("block", true);
    command.stdin(input);
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let output = command.output().unwrap();
    success(&output);
    let receipt: Value = serde_json::from_slice(&output.stdout).unwrap();
    let child = fixture.await_child();
    let run = Run::from_started(
        fixture,
        receipt["runId"].as_str().unwrap().to_owned(),
        child,
    );
    // The detached controller is in a different session from the invoking terminal/CLI.
    assert_eq!(unsafe { libc::getsid(run.controller) }, run.controller);
    assert_ne!(unsafe { libc::getsid(0) }, run.controller);
    drop(terminal);
    std::thread::sleep(Duration::from_millis(100));
    // Ownership and the live provider show that the run survived the closed terminal. The stop
    // recorded below shows that nothing else had ended it.
    assert!(
        File::open(run.storage.join("controller.lock"))
            .unwrap()
            .try_lock_exclusive()
            .is_err(),
        "terminal closure ended the detached controller"
    );
    assert!(process_exists(run.child));
    run.signal(libc::SIGTERM);
    run.wait_closed(STOP_LIMIT);
    assert_eq!(run.terminal()["reason"], "force_stopped");
}
