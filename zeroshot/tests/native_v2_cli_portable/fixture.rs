use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use openengine_cluster_testkit::TemporaryDirectory;
use serde_json::{Value, json};

pub(super) struct Fixture {
    pub(super) root: TemporaryDirectory,
    pub(super) workspace: PathBuf,
    launch_directory: Option<PathBuf>,
    path: std::ffi::OsString,
}

impl Fixture {
    pub(super) fn new() -> Self {
        // Keep the state root short enough for the controller's Unix-domain socket path.
        let temporary_root = std::env::temp_dir();
        // macOS can report /var under TMPDIR, which guarded file operations refuse.
        #[cfg(unix)]
        let temporary_root = temporary_root.canonicalize().unwrap();
        let root = TemporaryDirectory::new_in("pc", &temporary_root).unwrap();
        let workspace = root.path("workspace space-é & (native)");
        let bin = root.path("bin space-é");
        std::fs::create_dir(&workspace).unwrap();
        std::fs::create_dir(&bin).unwrap();
        let node = Command::new("node")
            .args(["-p", "process.execPath"])
            .output()
            .unwrap();
        success(&node);
        let node = String::from_utf8(node.stdout).unwrap();
        std::fs::copy(
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/native_v2_cli_portable/harness.cjs"
            ),
            bin.join("harness.cjs"),
        )
        .unwrap();
        install_shim(&bin, node.trim(), "codex", "harness.cjs");
        let mut paths = vec![bin];
        paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        let fixture = Self {
            root,
            workspace,
            launch_directory: None,
            path: std::env::join_paths(paths).unwrap(),
        };
        for args in [
            vec!["init"],
            vec!["config", "user.name", "Fixture"],
            vec!["config", "user.email", "fixture@example.invalid"],
            vec!["config", "commit.gpgsign", "false"],
            vec![
                "remote",
                "add",
                "origin",
                "https://github.com/acme/native-fixture.git",
            ],
        ] {
            success(
                &Command::new("git")
                    .current_dir(&fixture.workspace)
                    .args(args)
                    .output()
                    .unwrap(),
            );
        }
        // Environment-cleared instrumented processes write default profiles in their checkout.
        // Keep them out of Git status and commits; linked worktrees share this exclude file.
        std::fs::write(fixture.workspace.join(".git/info/exclude"), "*.profraw\n").unwrap();
        std::fs::write(fixture.workspace.join("seed"), "seed").unwrap();
        success(
            &Command::new("git")
                .current_dir(&fixture.workspace)
                .args(["add", "--", "seed"])
                .output()
                .unwrap(),
        );
        success(
            &Command::new("git")
                .current_dir(&fixture.workspace)
                .args(["commit", "-m", "seed"])
                .output()
                .unwrap(),
        );
        fixture.write("graph.json", &local_graph::graph());
        fixture.write("input.json", &Value::Null);
        fixture.write(
            "runtime.json",
            // This stand-in mutates the workspace on every graph worker invocation.
            &json!({"harness":"codex","provider":"openai","size":"host",
            "activeMemory":{"repository":false,"graph":false},
            "nodes":{"worker":{"kind":"agent","model":"fixture-owned-model",
                "connections":{"openai":["OPENAI_API_KEY","FIXTURE_MODE"]}}}}),
        );
        fixture
    }

    pub(super) fn tool_harness(&self, harness: &str) {
        let bin = self.root.path("bin space-é");
        let node = Command::new("node")
            .args(["-p", "process.execPath"])
            .output()
            .unwrap();
        success(&node);
        let node = String::from_utf8(node.stdout).unwrap();
        let script = format!("tool-{harness}.cjs");
        std::fs::write(bin.join(&script), include_str!("tool_activity.cjs")).unwrap();
        let (executable, provider, key) = match harness {
            "claude" => (harness, "anthropic", "ANTHROPIC_API_KEY"),
            "antigravity" => ("agy", "google", "GEMINI_API_KEY"),
            _ => (harness, "openai", "OPENAI_API_KEY"),
        };
        install_shim(&bin, node.trim(), executable, &script);
        self.write("runtime.json", &json!({"harness":harness,"provider":provider,"size":"host",
            "workspaceCheckpoints":false,
            "activeMemory":{"repository":false,"graph":false},"globalAgents":{"postmortem":{"enabled":false}},
            "nodes":{"worker":{"kind":"agent","model":"fixture-owned-model",
                "connections":{provider:[key]}}}}));
    }

    pub(super) fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_zeroshot"));
        if let Some((subcommand, options)) = args.split_first() {
            command.arg(subcommand);
            // A Windows CI Job permits contained controllers. Keep explicit policies and target requests intact.
            if cfg!(windows)
                && matches!(*subcommand, "run" | "resume" | "answer")
                && !options
                    .iter()
                    .any(|opt| matches!(*opt, "--target" | "--controller" | "--validate-only"))
            {
                command.args(["--controller", "contained"]);
            }
            command.args(options);
        }
        command
            .current_dir(self.launch_directory.as_ref().unwrap_or(&self.workspace))
            .env_clear()
            .env("PATH", &self.path)
            .env("ZEROSHOT_STATE_DIR", self.root.path("state"))
            .env("ZEROSHOT_CONFIG_DIR", self.root.path("config"))
            .env("OPENAI_API_KEY", "fixture-key")
            .env("UNDECLARED_SECRET", "must-not-inherit");
        for name in [
            // Keep instrumented CLI profiles outside this disposable workspace.
            "LLVM_PROFILE_FILE",
            "SystemRoot",
            "WINDIR",
            "COMSPEC",
            "TEMP",
            "TMP",
            "PATHEXT",
            "USERPROFILE",
            "LOCALAPPDATA",
        ] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        // macOS lowers RLIMIT_STACK only from the main thread, and test spawns fork from another.
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt;

            // Exercise the real CLI and re-exec controller with the Windows stack budget.
            unsafe {
                command.pre_exec(|| {
                    let limit = libc::rlimit {
                        rlim_cur: 1024 * 1024,
                        rlim_max: 1024 * 1024,
                    };
                    if libc::setrlimit(libc::RLIMIT_STACK, &limit) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        command
    }

    pub(super) fn sdk_command(&self, script: &str) -> Command {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let python = root.join(if cfg!(windows) {
            ".venv/Scripts/python.exe"
        } else {
            ".venv/bin/python"
        });
        let python = if python.is_file() {
            python
        } else {
            PathBuf::from(if cfg!(windows) { "python" } else { "python3" })
        };
        let environment = self.command(&[]);
        let mut command = Command::new(python);
        command
            .env_clear()
            .envs(
                environment
                    .get_envs()
                    .filter_map(|(key, value)| value.map(|value| (key, value))),
            )
            .env("PYTHONPATH", root.join("sdks/python/src"))
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env(
                "ZEROSHOT_PYTHON_NATIVE_BINARY",
                env!("CARGO_BIN_EXE_zeroshot"),
            )
            .current_dir(&self.workspace)
            .args(["-c", script]);
        command
    }

    pub(super) fn run(&self, mode: &str, detach: bool) -> Output {
        self.run_command(mode, detach).output().unwrap()
    }

    pub(super) fn run_command(&self, mode: &str, detach: bool) -> Command {
        self.run_command_with(mode, detach, &[])
    }

    pub(super) fn run_command_with(&self, mode: &str, detach: bool, options: &[&str]) -> Command {
        if mode == "volume" {
            let mut graph = local_graph::graph();
            let payload = json!({"kind":"record","fields":{"blob":{"type":{"kind":"string"},"required":true}}});
            graph["initialInput"] = payload.clone();
            graph["root"]["state"] = payload.clone();
            graph["root"]["children"][0]["input"] = payload;
            graph["root"]["children"][0]["inputBindings"] =
                json!([{"target":["blob"],"value":{"source":"state","path":["blob"]}}]);
            graph["root"]["children"][1]["state"] = graph["root"]["state"].clone();
            self.write("graph.json", &graph);
            self.write("input.json", &json!({"blob":"x".repeat(256 * 1024)}));
        }
        let mut args = vec!["run", "--title", "Native portability fixture"];
        args.extend_from_slice(options);
        let mut command = self.command(&args);
        if self.launch_directory.is_some() {
            command.arg("--cwd").arg(&self.workspace);
        }
        for (option, file) in [
            ("--graph", "graph.json"),
            ("--input", "input.json"),
            ("--runtime-config", "runtime.json"),
        ] {
            command.arg(option).arg(self.root.path(file));
        }
        if detach {
            command.arg("--detach");
        }
        command.env("FIXTURE_MODE", mode);
        command
    }

    pub(super) fn json(&self, args: &[&str]) -> Value {
        let output = self.command(args).output().unwrap();
        success(&output);
        serde_json::from_slice(&output.stdout).unwrap()
    }

    pub(super) fn checkpoint_for_node(&self, run: &str, node: &str) -> String {
        let points = self.json(&["checkpoints", run]);
        points["checkpoints"]
            .as_array()
            .unwrap()
            .iter()
            .find(|point| point["node"] == node)
            .unwrap()["checkpointId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    pub(super) fn write(&self, file: &str, value: &Value) {
        std::fs::write(self.root.path(file), serde_json::to_vec(value).unwrap()).unwrap();
    }

    pub(super) fn outside_workspace(mut self) -> Self {
        // Instrumented CLI/controller processes write profiles in their launch directory.
        // Keep those test artifacts outside byte-for-byte checkout assertions.
        self.launch_directory = Some(self.root.path(""));
        self
    }

    pub(super) fn start_blocked(&self) -> (String, u32) {
        self.start_blocked_with(&[])
    }

    pub(super) fn start_blocked_with(&self, options: &[&str]) -> (String, u32) {
        let output = self
            .run_command_with("block", true, options)
            .output()
            .unwrap();
        (receipt(&output), self.await_child())
    }

    pub(super) fn await_child(&self) -> u32 {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Ok(pid) = std::fs::read_to_string(self.workspace.join("child.pid")) {
                if let Ok(pid) = pid.parse() {
                    return pid;
                }
            }
            assert!(Instant::now() < deadline, "provider never started");
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}

pub(super) fn receipt(output: &Output) -> String {
    success(output);
    serde_json::from_slice::<Value>(&output.stdout).unwrap()["runId"]
        .as_str()
        .unwrap()
        .into()
}
pub(super) fn settled(fixture: &Fixture, id: &str, phase: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let status = fixture.json(&["status", id]);
        if status["status"]["phase"] == phase {
            return status;
        }
        assert_ne!(status["status"]["phase"], "finished", "{status}");
        assert!(Instant::now() < deadline, "{status}");
        std::thread::sleep(Duration::from_millis(25));
    }
}
pub(super) fn success(output: &Output) {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn install_shim(bin: &Path, node: &str, name: &str, script: &str) {
    #[cfg(windows)]
    {
        // npm installs both a POSIX launcher and a Windows command shim.
        std::fs::write(bin.join(name), "#!/bin/sh\nexit 42\n").unwrap();
        std::fs::write(
            bin.join(format!("{name}.cmd")),
            format!("@echo off\r\n\"{node}\" \"%~dp0{script}\" %*\r\n"),
        )
        .unwrap();
    }
    #[cfg(unix)]
    {
        let shim = bin.join(name);
        openengine_cluster_testkit::fixture::write_executable(
            &shim,
            format!(
                "#!/bin/sh\nexec '{}' '{}' \"$@\"\n",
                node.replace('\'', "'\\''"),
                bin.join(script).display()
            ),
            0o700,
        )
        .unwrap();
    }
}

#[path = "../support/local_graph.rs"]
mod local_graph;

mod private_identity {
    include!("../support/run_identity.rs");
}

impl Fixture {
    pub(super) fn execution(&self, run: &str) -> String {
        private_identity::current(&self.root.path("state"), run)
    }
    pub(super) fn private_snapshot(&self, run: &str) -> Value {
        private_identity::snapshot(&self.root.path("state"), run)
    }
}
