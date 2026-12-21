use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Output};
use std::time::Duration;

use openengine_cluster_testkit::TemporaryDirectory;
use openengine_cluster_testkit::assertions::{AssertValue, JsonAt};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{Child, Command};
use tokio::time::{Instant, sleep, timeout, timeout_at};

const CLI_TIMEOUT: Duration = Duration::from_secs(20);
// Checkpoint I/O and runtime cleanup can outlast an individual CLI request.
const SUSPENSION_TIMEOUT: Duration = Duration::from_secs(120);
const DECLARED_KEY: &str = "local-declared-key";

pub(super) struct LocalFixture {
    root: TemporaryDirectory,
    executable: PathBuf,
    harness_environment: std::collections::BTreeMap<String, String>,
    pub(super) repository: PathBuf,
    working_directory: PathBuf,
    cwd: Option<PathBuf>,
    state: PathBuf,
    pub(super) config_blocker: PathBuf,
    graph: PathBuf,
    input: PathBuf,
    runtime: PathBuf,
    pub(super) head: String,
}

impl LocalFixture {
    pub(super) fn new() -> Self {
        let root =
            TemporaryDirectory::new_in("zv2l", &std::env::temp_dir().canonicalize().assert_value())
                .assert_value();
        let repository = root.path("repository");
        let state = root.path("state");
        let bin = root.path("bin");
        let config_blocker = root.path("config-blocker");
        fs::create_dir_all(&repository).assert_value_with("create repository");
        fs::create_dir_all(&bin).assert_value_with("create fake binary directory");
        fs::write(
            &config_blocker,
            b"local commands must not open target state\n",
        )
        .assert_value_with("write config blocker");
        write_fake_codex(&bin.join("codex"));
        initialize_repository(&repository);
        let head = git(&repository, &["rev-parse", "HEAD"]);

        let graph = root.path("graph.json");
        let input = root.path("input.json");
        let runtime = root.path("runtime.json");
        write_json(&graph, &local_graph::graph());
        write_json(&input, &Value::Null);
        write_json(&runtime, &local_runtime());
        Self {
            root,
            executable: env!("CARGO_BIN_EXE_zeroshot").into(),
            harness_environment: std::collections::BTreeMap::new(),
            working_directory: repository.clone(),
            cwd: None,
            repository,
            state,
            config_blocker,
            graph,
            input,
            runtime,
            head,
        }
    }

    pub(super) fn with_second_worker(self) -> Self {
        let mut graph = local_graph::graph();
        let mut second = graph["root"]["children"][0].clone();
        second["name"] = json!("second");
        graph["root"]["children"]
            .as_array_mut()
            .assert_value()
            .insert(1, second);
        let mut runtime = local_runtime();
        runtime["nodes"]["second"] = runtime["nodes"]["worker"].clone();
        write_json(&self.graph, &graph);
        write_json(&self.runtime, &runtime);
        self
    }

    pub(super) async fn wait_suspended(&self, run_id: &str) -> Value {
        let deadline = Instant::now() + SUSPENSION_TIMEOUT;
        loop {
            let status = self.json(&["status", run_id], "hold").await;
            if status["status"]["phase"] == "suspended" {
                return status;
            }
            assert!(Instant::now() < deadline, "run did not suspend: {status}");
            sleep(Duration::from_millis(30)).await;
        }
    }

    pub(super) fn with_past_wait(self) -> Self {
        let fixture = self.with_second_worker();
        let mut graph: Value =
            serde_json::from_slice(&fs::read(&fixture.graph).assert_value()).assert_value();
        let state =
            json!({"kind":"record","fields":{"dueAt":{"required":true,"type":{"kind":"string"}}}});
        graph["initialInput"] = state.clone();
        graph["root"]["state"] = state;
        graph["root"]["children"].as_array_mut().assert_value().insert(1, json!({
            "kind":"verifier","name":"wait","worker":"builtin.request.wait@1",
            "input":{"kind":"record","fields":{"dueAt":{"required":false,"type":{"kind":"string"}},"durationMs":{"required":false,"type":{"kind":"integer"}}}},
            "output":{"kind":"null"},"signals":{"wait":["elapsed"]},
            "diagnostic":{"kind":"record","fields":{"message":{"required":true,"type":{"kind":"string"}}}},
            "inputBindings":[{"target":["dueAt"],"value":{"source":"state","path":["dueAt"]}}],"writeBindings":[],"attempts":1
        }));
        graph["root"]["children"][3]["state"] = graph["root"]["state"].clone();
        let mut runtime: Value =
            serde_json::from_slice(&fs::read(&fixture.runtime).assert_value()).assert_value();
        runtime["nodes"]["wait"] = json!({"kind":"request"});
        write_json(&fixture.graph, &graph);
        write_json(&fixture.runtime, &runtime);
        write_json(&fixture.input, &json!({"dueAt":"2020-01-01T00:00:00Z"}));
        fixture
    }

    pub(super) fn without_checkpoints(self) -> Self {
        let mut runtime = local_runtime();
        runtime["workspaceCheckpoints"] = json!(false);
        write_json(&self.runtime, &runtime);
        self
    }

    pub(super) fn with_long_state_root(mut self) -> Self {
        self.state = self.root.path("state").join("s".repeat(120));
        self
    }

    pub(super) fn with_equivalent_state_root(mut self) -> Self {
        self.state = self.state.join(".");
        self
    }

    fn command_with_inline(&self, args: &[&str], mode: &str, inline: bool) -> Command {
        let mut command = Command::new(&self.executable);
        command
            .args(args)
            .current_dir(&self.working_directory)
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root.path("bin").display()),
            )
            .env("ZEROSHOT_STATE_DIR", &self.state)
            .env("ZEROSHOT_CONFIG_DIR", &self.config_blocker)
            .env("UNDECLARED_SECRET", "must-not-cross")
            .envs(&self.harness_environment)
            .kill_on_drop(true);
        if inline {
            command
                .env("OPENAI_API_KEY", DECLARED_KEY)
                .env("FAKE_CODEX_MODE", mode);
        }
        command
    }

    fn command(&self, args: &[&str], mode: &str) -> Command {
        self.command_with_inline(args, mode, true)
    }

    pub(super) async fn run(&self, title: &str, mode: &str, detach: bool) -> Output {
        self.run_request(title, mode, (detach, None)).await
    }

    pub(super) async fn run_with_key(&self, title: &str, mode: &str, key: &str) -> Output {
        self.run_request(title, mode, (true, Some(key))).await
    }

    async fn run_request(&self, title: &str, mode: &str, options: (bool, Option<&str>)) -> Output {
        let (detach, submission_key) = options;
        let mut arguments = vec![
            "run",
            "--title",
            title,
            "--graph",
            self.graph.to_str().assert_value_with("graph path"),
            "--input",
            self.input.to_str().assert_value_with("input path"),
            "--runtime-config",
            self.runtime.to_str().assert_value_with("runtime path"),
        ];
        if let Some(cwd) = &self.cwd {
            arguments.extend(["--cwd", cwd.to_str().assert_value_with("workspace path")]);
        }
        if let Some(key) = submission_key {
            arguments.extend(["--submission-key", key]);
        }
        if detach {
            arguments.push("-d");
        }
        self.output(&arguments, mode).await
    }

    pub(super) async fn submit_detached(&self, mode: &str) -> String {
        let output = self.run("Detached local acceptance", mode, true).await;
        assert_success(&output, "detached local run");
        let receipt: Value =
            serde_json::from_slice(&output.stdout).assert_value_with("run receipt JSON");
        let run_id = receipt
            .assert_key("runId")
            .as_str()
            .assert_value_with("run identity")
            .to_owned();
        assert_local_run_id(&run_id);
        run_id
    }

    pub(super) async fn output(&self, args: &[&str], mode: &str) -> Output {
        let budget = match args.first().copied() {
            Some("run" | "resume" | "answer" | "force-stop") => SUSPENSION_TIMEOUT,
            _ => CLI_TIMEOUT,
        };
        let deadline = Instant::now() + budget;
        loop {
            let started = timeout_at(deadline, self.command(args, mode).output())
                .await
                .assert_value_with(&format!("local CLI deadline: {args:?}"));
            match started {
                // A process another test forked while this fixture's executable was being
                // written holds it open for writing until that process executes.
                Err(error)
                    if error.kind() == std::io::ErrorKind::ExecutableFileBusy
                        && Instant::now() < deadline =>
                {
                    sleep(Duration::from_millis(20)).await;
                }
                started => return started.assert_value_with("start local CLI"),
            }
        }
    }

    pub(super) async fn connection_set(&self) -> Value {
        let mut command = self.command(&["connection", "set", "openai", "--json-stdin"], "finish");
        command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = command.spawn().assert_value_with("spawn connection set");
        child
            .stdin
            .take()
            .assert_value_with("connection set stdin")
            .write_all(
                br#"{"OPENAI_API_KEY":"local-declared-key","FAKE_CODEX_MODE":"finish","EXTRA":"not-injected"}"#,
            )
            .await
            .assert_value_with("write connection JSON");
        let output = timeout(CLI_TIMEOUT, child.wait_with_output())
            .await
            .assert_value_with("connection set deadline")
            .assert_value_with("wait for connection set");
        assert_success(&output, "connection set");
        serde_json::from_slice(&output.stdout).assert_value_with("connection set JSON")
    }

    pub(super) async fn run_from_stored_connection(&self) -> Output {
        let arguments = [
            "run",
            "--title",
            "Stored connection run",
            "--graph",
            self.graph.to_str().assert_value_with("graph path"),
            "--input",
            self.input.to_str().assert_value_with("input path"),
            "--runtime-config",
            self.runtime.to_str().assert_value_with("runtime path"),
        ];
        timeout(
            SUSPENSION_TIMEOUT,
            self.command_with_inline(&arguments, "finish", false)
                .output(),
        )
        .await
        .assert_value_with("stored connection run deadline")
        .assert_value_with("start stored connection run")
    }

    pub(super) async fn json(&self, args: &[&str], mode: &str) -> Value {
        let output = self.output(args, mode).await;
        let command = args.first().copied().unwrap_or("<empty>");
        assert_success(&output, &format!("local CLI JSON command `{command}`"));
        serde_json::from_slice(&output.stdout).assert_value_with("local CLI JSON output")
    }

    pub(super) async fn json_error(&self, args: &[&str], mode: &str) -> Value {
        let output = timeout(
            CLI_TIMEOUT,
            self.command(args, mode)
                .env("ZEROSHOT_ERROR_FORMAT", "json")
                .output(),
        )
        .await
        .assert_value_with("local CLI JSON error deadline")
        .assert_value_with("start local CLI");
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        serde_json::from_slice(&output.stderr).assert_value_with("local CLI JSON error")
    }

    pub(super) async fn interrupted(&self, args: &[&str], mode: &str, expected: &str) -> Output {
        let mut command = self.command(args, mode);
        command.stdout(std::process::Stdio::piped());
        command.stderr(std::process::Stdio::piped());
        let child = command.spawn().assert_value_with("spawn observer CLI");
        interrupt_after_observation(child, expected).await
    }

    pub(super) async fn assert_version_logs(&self, run_id: &str, count: usize) {
        let logs = self.output(&["logs", run_id], "finish").await;
        assert_success(&logs, "finished run version logs");
        let records = json_lines(&logs.stdout);
        let expected = concat!("Zeroshot version: ", env!("CARGO_PKG_VERSION"));
        assert_eq!(
            records
                .first()
                .assert_value()
                .assert_key("record")
                .assert_key("message"),
            expected
        );
        assert_eq!(
            records
                .iter()
                .filter(|log| log
                    .get("record")
                    .and_then(|record| record.get("message"))
                    .and_then(Value::as_str)
                    == Some(expected))
                .count(),
            count
        );
    }

    pub(super) async fn assert_replay(&self, command: &str, run_id: &str, expected: &str) {
        let output = self.output(&[command, run_id], "block").await;
        assert_success(&output, "terminal observation replay");
        assert!(
            String::from_utf8_lossy(&output.stdout).contains(expected),
            "{command} replay did not contain {expected:?}"
        );
    }

    /// Replays a failed run's watch, which exits unsuccessfully like the failed foreground run.
    pub(super) async fn assert_failed_watch_replay(&self, run_id: &str, reason: &str) {
        let output = self.output(&["watch", run_id], "block").await;
        let (stdout, stderr) = (
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        assert!(
            !output.status.success()
                && stdout.contains(reason)
                && stderr.contains("run finished unsuccessfully"),
            "watch replay must report the failed run\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
    }

    pub(super) async fn listed_run(&self, run_id: &str) -> Value {
        self.json(&["list"], "block")
            .await
            .assert_key("runs")
            .as_array()
            .assert_value_with("run list")
            .iter()
            .find(|run| run.assert_key("runId") == run_id)
            .assert_value_with(&format!("run {run_id} was absent from local inventory"))
            .clone()
    }

    async fn available_status(&self, run_id: &str, mode: &str) -> Option<Value> {
        let output = self.output(&["status", run_id], mode).await;
        output
            .status
            .success()
            .then(|| serde_json::from_slice(&output.stdout).assert_value_with("status JSON"))
    }

    pub(super) async fn wait_running(&self, run_id: &str) -> Value {
        let deadline = Instant::now() + SUSPENSION_TIMEOUT;
        loop {
            if let Some(status) = self.available_status(run_id, "block").await {
                if status.assert_key("status").assert_key("phase") == "running"
                    && status
                        .assert_key("status")
                        .assert_key("activeExecutions")
                        .as_array()
                        .is_some_and(|active| !active.is_empty())
                {
                    return status;
                }
            }
            assert!(Instant::now() < deadline, "run did not become active");
            sleep(Duration::from_millis(30)).await;
        }
    }

    pub(super) async fn wait_terminal(&self, run_id: &str, mode: &str, reason: &str) -> Value {
        let deadline = Instant::now() + SUSPENSION_TIMEOUT;
        let mut last_status = None;
        loop {
            if let Some(status) = self.available_status(run_id, mode).await {
                if let Some(terminal) = terminal_result(&status) {
                    assert_eq!(terminal.assert_key("reason"), reason, "{status}");
                    return status;
                }
                last_status = Some(status);
            }
            assert!(
                Instant::now() < deadline,
                "run did not finish with reason {reason}; last status: {last_status:?}"
            );
            sleep(Duration::from_millis(30)).await;
        }
    }

    pub(super) async fn wait_succeeded(&self, run_id: &str, mode: &str) -> Value {
        let deadline = Instant::now() + SUSPENSION_TIMEOUT;
        let mut last_status = None;
        loop {
            if let Some(status) = self.available_status(run_id, mode).await {
                let terminal = terminal_result(&status);
                if terminal == Some(&json!({"status":"succeeded", "output": null})) {
                    return status;
                }
                if terminal.is_some() {
                    let logs = self.output(&["logs", run_id], mode).await;
                    panic!(
                        "run failed while waiting for success: {status}; logs: {}",
                        String::from_utf8_lossy(&logs.stdout)
                    );
                }
                last_status = Some(status);
            }
            assert!(
                Instant::now() < deadline,
                "run did not succeed; last status: {last_status:?}; turns: {}",
                fs::read_to_string(self.repository.join("local-session.args"))
                    .unwrap_or_else(|_| "<unavailable>".to_owned())
            );
            sleep(Duration::from_millis(30)).await;
        }
    }

    pub(super) fn run_storage(&self, run_id: &str) -> PathBuf {
        self.state.join("runs").join(run_id)
    }

    pub(super) fn ready_pid(&self, run_id: &str) -> u32 {
        let bytes = fs::read(
            self.run_storage(&self.execution(run_id))
                .join("controller.ready.json"),
        )
        .assert_value_with("controller ready file");
        let ready: Value =
            serde_json::from_slice(&bytes).assert_value_with("controller ready JSON");
        assert_eq!(
            ready.assert_key("runId").as_str().assert_value(),
            self.execution(run_id)
        );
        let pid = ready
            .assert_key("pid")
            .as_u64()
            .assert_value_with("controller PID");
        u32::try_from(pid).assert_value_with("controller PID fits u32")
    }
}

fn terminal_result(status: &Value) -> Option<&Value> {
    (status.assert_key("status").assert_key("phase") == "finished")
        .then(|| status.assert_key("status").assert_key("terminalResult"))
}

impl Drop for LocalFixture {
    fn drop(&mut self) {
        let runs = self.state.join("runs");
        if let Ok(entries) = fs::read_dir(runs) {
            for ready in entries
                .flatten()
                .map(|entry| entry.path().join("controller.ready.json"))
            {
                let Ok(bytes) = fs::read(ready) else {
                    continue;
                };
                let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
                    continue;
                };
                let Some(pid) = value.get("pid").and_then(Value::as_u64) else {
                    continue;
                };
                let Ok(pid) = u32::try_from(pid) else {
                    continue;
                };
                let _ = signal(pid, libc::SIGKILL);
            }
        }
        if let Ok(pid) = fs::read_to_string(self.repository.join("fake-codex.pid")) {
            if let Ok(pid) = pid.trim().parse::<u32>() {
                let _ = signal(pid, libc::SIGKILL);
            }
        }
    }
}

async fn interrupt_after_observation(mut child: Child, expected: &str) -> Output {
    let pid = child.id().assert_value_with("observer CLI PID");
    let stdout = child.stdout.take().assert_value_with("observer stdout");
    let mut stdout = BufReader::new(stdout);
    let mut stderr = child.stderr.take().assert_value_with("observer stderr");
    let stderr = tokio::spawn(async move {
        let mut bytes = Vec::new();
        stderr
            .read_to_end(&mut bytes)
            .await
            .assert_value_with("read observer stderr");
        bytes
    });
    let mut bytes = Vec::new();
    let observed = timeout(CLI_TIMEOUT, async {
        loop {
            let read = stdout
                .read_until(b'\n', &mut bytes)
                .await
                .assert_value_with("read observer stdout");
            if read == 0 {
                return false;
            }
            if bytes
                .windows(expected.len())
                .any(|window| window == expected.as_bytes())
            {
                return true;
            }
        }
    })
    .await
    .unwrap_or(false);
    let stdout = tokio::spawn(async move {
        stdout
            .read_to_end(&mut bytes)
            .await
            .assert_value_with("finish observer stdout");
        bytes
    });
    let deadline = Instant::now() + CLI_TIMEOUT;
    signal(pid, libc::SIGINT).assert_value_with("interrupt observer CLI");
    let status = timeout_at(deadline, child.wait())
        .await
        .assert_value_with("observer CLI exit deadline")
        .assert_value_with("wait for observer CLI");
    let (bytes, stderr) = timeout_at(deadline, async {
        let stdout = stdout.await.assert_value_with("join observer stdout");
        let stderr = stderr.await.assert_value_with("join observer stderr");
        (stdout, stderr)
    })
    .await
    .assert_value_with("observer CLI output drain deadline");
    assert!(
        observed,
        "observer CLI exited before emitting {expected:?}\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&bytes),
        String::from_utf8_lossy(&stderr)
    );
    Output {
        status,
        stdout: bytes,
        stderr,
    }
}

pub(super) async fn wait_for_exit(pid: u32) {
    let deadline = Instant::now() + CLI_TIMEOUT;
    while process_exists(pid) {
        assert!(Instant::now() < deadline, "process {pid} did not exit");
        sleep(Duration::from_millis(20)).await;
    }
}

pub(super) fn process_exists(pid: u32) -> bool {
    let signalable = unsafe { libc::kill(pid as i32, 0) == 0 };
    signalable && !unreaped_zombie(pid)
}

/// A detached controller that exited can stay a zombie when an ancestor subreaper, such as an
/// enclosing Zeroshot controller, never waits for it. It no longer runs or holds leases.
fn unreaped_zombie(pid: u32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit_once(") ")
            .is_some_and(|(_, fields)| fields.starts_with('Z'))
    })
}

pub(super) fn signal(pid: u32, value: i32) -> std::io::Result<()> {
    if unsafe { libc::kill(pid as i32, value) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

pub(super) fn assert_success(output: &Output, context: &str) {
    assert!(
        output.status.success(),
        "{context} failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

pub(super) fn json_lines(bytes: &[u8]) -> Vec<Value> {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(|line| serde_json::from_str(line).assert_value_with("JSON output line"))
        .collect()
}

pub(super) fn receipt_run_id(output: &Output) -> String {
    let receipt: Value =
        serde_json::from_slice(&output.stdout).assert_value_with("run receipt JSON");
    receipt
        .assert_key("runId")
        .as_str()
        .assert_value_with("run receipt identity")
        .to_owned()
}

pub(super) fn assert_local_run_id(run_id: &str) {
    assert!(uuid::Uuid::parse_str(run_id).is_ok_and(|value| {
        value.get_version_num() == 7 && value.hyphenated().to_string() == run_id
    }));
}

fn initialize_repository(repository: &Path) {
    git(repository, &["init"]);
    // Instrumented CLI/controller processes clear their environment and write default LLVM
    // profiles in this checkout. Keep test instrumentation out of delivery commits and status;
    // linked worktrees share this repository-local exclude file.
    fs::write(repository.join(".git/info/exclude"), "*.profraw\n")
        .assert_value_with("exclude test coverage profiles");
    git(repository, &["config", "user.name", "Local CLI Test"]);
    git(
        repository,
        &["config", "user.email", "local-cli@example.invalid"],
    );
    git(repository, &["config", "commit.gpgsign", "false"]);
    fs::write(repository.join("seed.txt"), b"seed\n").assert_value_with("seed repository");
    git(repository, &["add", "seed.txt"]);
    git(repository, &["commit", "-m", "seed"]);
    git(repository, &["branch", "-M", "feature/local"]);
    git(
        repository,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/local-fixture.git",
        ],
    );
}

pub(super) fn git(repository: &Path, arguments: &[&str]) -> String {
    let output = StdCommand::new("git")
        .arg("-C")
        .arg(repository)
        .args(arguments)
        .output()
        .assert_value_with("run Git fixture command");
    assert_success(&output, "Git fixture command");
    String::from_utf8(output.stdout)
        .assert_value_with("Git UTF-8 output")
        .trim()
        .to_owned()
}

fn write_fake_codex(path: &Path) {
    openengine_cluster_testkit::fixture::write_executable(
        path,
        with_configuration_probe(
            br#"#!/bin/sh
test "${CODEX_API_KEY-}" = "local-declared-key" || exit 41
test -z "${OPENAI_API_KEY+x}" || exit 42
test -z "${UNDECLARED_SECRET+x}" || exit 43
{
  printf 'rpc=%s\nthread=%s\n' "$CODEX_FIXTURE_REQUEST" "$CODEX_FIXTURE_THREAD"
  printf 'mode=%s\n' "${FAKE_CODEX_MODE-}"
  for argument in "$@"; do printf 'arg=%s\n' "$argument"; done
  printf '%s\n' '---'
} >> "$PWD/local-session.args"
printf '%s\n' "$$" > "$PWD/fake-codex.pid"
printf 'preserved\n' > "$PWD/local-mutation.txt"
printf 'declared-only\n' > "$PWD/environment-proof.txt"
cat >/dev/null
printf '%s\n' '{"type":"thread.started","thread_id":"local-thread"}'
printf '%s\n' '{"type":"turn.started"}'
if test "${FAKE_CODEX_MODE-}" = hold || test "${FAKE_CODEX_MODE-}" = hold-fail; then
  while ! test -f "$PWD/release-turn"; do sleep 0.05; done
fi
if test "${FAKE_CODEX_MODE-}" = fail || test "${FAKE_CODEX_MODE-}" = hold-fail; then
  printf '%s\n' '{"type":"turn.failed","error":{"message":"injected failure"}}'
  exit 1
fi
if test "${FAKE_CODEX_MODE-}" = orphan-tool; then
  "$FAKE_TOOL_PYTHON" "$FAKE_TOOL_SCRIPT" setsid "$FAKE_TOOL_ROOT" &
  while :; do sleep 0.05; done
fi
if test "${FAKE_CODEX_MODE-}" = block; then
  parent="$PPID"
  trap 'exit 0' TERM INT HUP
  while kill -0 "$parent" 2>/dev/null; do
    printf '%s\n' '{"type":"turn.started"}'
    sleep 0.05
  done
  exit 0
fi
printf '%s\n' '{"type":"item.completed","item":{"type":"agent_message","text":"{\"response\":null}"}}'
printf '%s\n' '{"type":"turn.completed"}'
"#,
            "codex",
            &ProbeResponse::Configured(json!({})),
        ),
        0o755,
    )
    .assert_value_with("write fake Codex");
}

enum ProbeResponse {
    Configured(Value),
    Unsupported,
    Invalid,
}

fn with_configuration_probe(script: &[u8], harness: &str, response: &ProbeResponse) -> String {
    let script = std::str::from_utf8(script).assert_value_with("fake harness script");
    let probe = match harness {
        "codex" => codex_configuration_probe(response),
        "claude" => claude_configuration_probe(response),
        _ => unreachable!(),
    };
    let source = script.replacen("#!/bin/sh\n", &format!("#!/bin/sh\n{probe}\n"), 1);
    if harness == "codex" {
        openengine_cluster_testkit::fixture::codex_app_server_script(&source)
    } else {
        source
    }
}

fn codex_configuration_probe(response: &ProbeResponse) -> String {
    let result = match response {
        ProbeResponse::Unsupported => "exit 64".to_owned(),
        ProbeResponse::Invalid => {
            "printf '%s\\n' '{\"id\":2,\"result\":{\"config\":null,\"origins\":{},\"layers\":[]}}'"
                .to_owned()
        }
        ProbeResponse::Configured(settings) => {
            let mut configuration = json!({
                "sandbox_mode":null,"approval_policy":null,"permissions":null,
                "active_permissions":null,"sandbox_workspace_write":null,"projects":null
            });
            configuration
                .as_object_mut()
                .assert_value()
                .extend(settings.as_object().assert_value().clone());
            let response = json!({"id":2,"result":{
                "config":configuration,"origins":{},"layers":[]
            }});
            format!("printf '%s\\n' {}", shell_literal(&response.to_string()))
        }
    };
    format!(
        r#"if test "$*" = --version; then printf '%s\n' 'codex-cli 0.178.0'; exit 0; fi
if test "${{CODEX_FIXTURE_INSPECTION-}}" = true; then
  while IFS= read -r request; do
    case "$request" in
      *'"method":"initialize"'*) printf '%s\n' '{{"id":1,"result":{{}}}}' ;;
      *'"method":"config/read"'*) {result} ;;
      *'"method":"configRequirements/read"'*) printf '%s\n' '{{"id":3,"result":{{"requirements":null}}}}' ;;
    esac
  done
  exit 0
fi"#
    )
}

fn claude_configuration_probe(response: &ProbeResponse) -> String {
    let (mode, settings) = match response {
        ProbeResponse::Unsupported => ("default", "exit 64".to_owned()),
        ProbeResponse::Invalid => (
            "default",
            format!("printf '%s\\n' {}", shell_literal(&json!({
            "type":"control_response","response":{"subtype":"success",
                "request_id":"zeroshot-settings","response":{
                    "effective":{},"sources":[],"errors":[{"message":"Invalid or malformed JSON"}]
                }}
        }).to_string())),
        ),
        ProbeResponse::Configured(configuration) => {
            let mode = configuration
                .pointer("/permissions/defaultMode")
                .and_then(Value::as_str)
                .unwrap_or("default");
            let response = json!({"type":"control_response","response":{
                "subtype":"success","request_id":"zeroshot-settings","response":{
                    "effective":configuration,"sources":[{"source":"userSettings","settings":configuration}]
                }
            }});
            (
                mode,
                format!("printf '%s\\n' {}", shell_literal(&response.to_string())),
            )
        }
    };
    let initialize = json!({"type":"control_response","response":{
        "subtype":"success","request_id":"zeroshot-initialize",
        "response":{"current_permission_mode":mode}
    }});
    let initialize = shell_literal(&initialize.to_string());
    format!(
        r#"if test "$*" = --version; then printf '%s\n' '2.1.318 (Claude Code)'; exit 0; fi
for argument in "$@"; do
  if test "$argument" = --safe-mode; then
    while IFS= read -r request; do
      case "$request" in
        *'"subtype":"initialize"'*) printf '%s\n' {initialize} ;;
        *'"subtype":"get_settings"'*) {settings} ;;
      esac
    done
    exit 0
  fi
done"#
    )
}

fn shell_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn local_runtime() -> Value {
    json!({
        "harness":"codex",
        "provider":"openai",
        "size":"host",
        // Prompt and argument captures describe graph workers, not optional global work.
        "activeMemory":{"repository":false,"graph":false},
        "nodes":{
            "worker":{
                "kind":"agent",
                "model":"gpt-5.6",
                "effort":"high",
                "sessionScope":"execution",
                "connections":{"openai":["OPENAI_API_KEY", "FAKE_CODEX_MODE"]}
            }
        }
    })
}

#[path = "../support/local_graph.rs"]
mod local_graph;

fn write_json(path: &Path, value: &Value) {
    let bytes = serde_json::to_vec(value).assert_value_with("encode fixture JSON");
    fs::write(path, bytes).assert_value_with("write fixture JSON");
}

#[path = "harness_environment.rs"]
mod harness_environment;

#[path = "restic_selector.rs"]
mod restic_selector;

#[path = "script_spawn.rs"]
mod script_spawn;

#[path = "slow_checkpoint_restore.rs"]
mod slow_checkpoint_restore;

#[path = "resume_lane_executable.rs"]
mod resume_lane_executable;

#[path = "force_stop_lineage.rs"]
mod force_stop_lineage;

#[path = "resume_workspace.rs"]
mod resume_workspace;

#[cfg(target_os = "linux")]
#[path = "agent_tmpdir.rs"]
mod agent_tmpdir;

#[cfg(target_os = "linux")]
#[path = "../support/process_tree_ownership.rs"]
mod tree_ownership;

#[cfg(target_os = "linux")]
impl LocalFixture {
    pub(super) async fn check_owned_tool_stops(&mut self, signal_value: Option<i32>) {
        let tool = tree_ownership::EscapedTool::new();
        let fields = [
            (
                "FAKE_TOOL_SCRIPT",
                tool.script.to_string_lossy().into_owned(),
            ),
            (
                "FAKE_TOOL_ROOT",
                tool.directory().to_string_lossy().into_owned(),
            ),
            ("FAKE_TOOL_PYTHON", tool.python.clone()),
        ];
        let mut runtime = local_runtime();
        let connections = runtime["nodes"]["worker"]["connections"]["openai"]
            .as_array_mut()
            .assert_value();
        for (name, value) in fields {
            self.harness_environment.insert(name.to_owned(), value);
            connections.push(json!(name));
        }
        write_json(&self.runtime, &runtime);
        let run_id = self.submit_detached("orphan-tool").await;
        tool.wait_started().await;
        if let Some(value) = signal_value {
            signal(self.ready_pid(&run_id), value).assert_value();
            let end = Instant::now() + Duration::from_secs(5);
            while tool.live() && Instant::now() < end {
                sleep(Duration::from_millis(10)).await;
            }
            assert!(!tool.live(), "owner death alone did not stop the writer");
            let end = Instant::now() + Duration::from_secs(20);
            loop {
                let output = self
                    .output(&["resume", &run_id, "--restart"], "finish")
                    .await;
                if output.status.success() {
                    assert!(
                        !tool.live(),
                        "resume admitted while predecessor work was live"
                    );
                    self.wait_succeeded(&receipt_run_id(&output), "finish")
                        .await;
                    break;
                }
                assert!(
                    Instant::now() < end,
                    "resume did not recover after owner loss: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                sleep(Duration::from_millis(20)).await;
            }
        } else {
            self.json(&["force-stop", &run_id], "orphan-tool").await;
            self.wait_terminal(&run_id, "orphan-tool", "force_stopped")
                .await;
        }
        let ticks = fs::read(tool.directory().join("tool.log"))
            .assert_value()
            .len();
        sleep(Duration::from_millis(150)).await;
        assert!(
            !tool.live()
                && fs::read(tool.directory().join("tool.log"))
                    .assert_value()
                    .len()
                    == ticks,
            "settled run left its tool command writing"
        );
    }
}

#[path = "worktree_runs.rs"]
mod worktree_runs;

#[path = "conversations.rs"]
mod conversations;

#[path = "live_conversations.rs"]
mod live_conversations;

mod private_identity {
    include!("../support/run_identity.rs");
}

impl LocalFixture {
    pub(super) fn execution(&self, run: &str) -> String {
        private_identity::current(&self.state, run)
    }
    pub(super) fn private_snapshot(&self, run: &str) -> Value {
        private_identity::snapshot(&self.state, run)
    }
}
