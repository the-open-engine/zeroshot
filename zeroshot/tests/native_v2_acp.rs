#![cfg(unix)]

use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_client_protocol::{self as acp, Agent as _};
use async_trait::async_trait;
use fs2::FileExt;
use openengine_cluster_protocol::{GraphSpec, RunId, RunSubmission, RuntimePlan};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
#[cfg(feature = "ui")]
use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio_util::compat::{TokioAsyncReadCompatExt as _, TokioAsyncWriteCompatExt as _};
use zeroshot_engine::v2_run_ledger::{sqlite::SqliteRunLedger, RunLedger};

#[path = "native_v2_acp/versions.rs"]
mod versions;

#[derive(Default)]
struct RecordingClient {
    messages: Mutex<Vec<String>>,
}

#[async_trait(?Send)]
impl acp::Client for RecordingClient {
    async fn request_permission(
        &self,
        _request: acp::RequestPermissionRequest,
    ) -> acp::Result<acp::RequestPermissionResponse> {
        Err(acp::Error::method_not_found())
    }

    async fn session_notification(
        &self,
        notification: acp::SessionNotification,
    ) -> acp::Result<()> {
        if let acp::SessionUpdate::AgentMessageChunk(chunk) = notification.update {
            if let acp::ContentBlock::Text(text) = chunk.content {
                self.messages.lock().unwrap().push(text.text);
            }
        }
        Ok(())
    }
}

#[tokio::test(flavor = "current_thread")]
async fn acp_initial_and_later_turns_accept_explicit_or_omitted_host_size() {
    for size in [Some("host"), None] {
        let fixture = AcpFixture::new();
        fixture.install_profile_with_size(None, size);
        let (run_ids, messages) = fixture.run_session().await;

        assert_eq!(messages, ["first", "second"]);
        assert_eq!(run_ids.len(), 2);
        assert_ne!(run_ids[0], run_ids[1]);
        let capture = std::fs::read_to_string(&fixture.capture).unwrap();
        assert_eq!(capture.matches("rpc=thread/resume\n").count(), 1);
        assert_eq!(capture.matches("thread=acp-test-thread\n").count(), 2);
        fixture.assert_durable_runs(&run_ids).await;
    }
}

#[tokio::test(flavor = "current_thread")]
async fn acp_plain_folder_cwd_ignores_ambient_git_repository_redirects() {
    let fixture = AcpFixture::new();
    fixture.install_profile();
    let selected = fixture._root.path().join("plain-selected");
    std::fs::create_dir(&selected).unwrap();
    let mut command = fixture.server_command(&fixture.workspace, &fixture.path);
    command
        .env("GIT_DIR", fixture.workspace.join(".git"))
        .env("GIT_COMMON_DIR", fixture.workspace.join(".git"))
        .env("GIT_WORK_TREE", &fixture.workspace);
    let (run_ids, messages) = fixture
        .run_session_at(command.spawn().unwrap(), selected.clone(), false)
        .await;
    assert_eq!(messages, ["first", "second"]);
    let capture = std::fs::read_to_string(&fixture.capture).unwrap();
    let expected = format!("cwd={}", selected.canonicalize().unwrap().display());
    let starts: Vec<_> = capture
        .lines()
        .filter(|line| line.starts_with("cwd="))
        .collect();
    assert_eq!(starts, [expected.as_str(), expected.as_str()]);
    for run_id in run_ids {
        let output = Command::new(&fixture.executable)
            .args(["status", &run_id])
            .envs(fixture.environment())
            .output()
            .unwrap();
        assert!(output.status.success());
        let status: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(
            status["source"].is_null(),
            "plain ACP folder acquired source: {status}"
        );
    }
    assert!(!selected.join(".git").exists());
}

#[derive(Clone, Copy, Debug)]
enum Interruption {
    Cancel,
    LoseWorkspace,
}

#[tokio::test(flavor = "current_thread")]
async fn active_turn_interruption_is_terminal_and_bounded() {
    for interruption in [Interruption::Cancel, Interruption::LoseWorkspace] {
        let fixture = AcpFixture::new();
        fixture.install_profile();
        let started = fixture._root.path().join("provider-started");
        let mut child = fixture.spawn_stalled_server();
        let outgoing = child.stdin.take().unwrap();
        let incoming = child.stdout.take().unwrap();
        let workspace = fixture.workspace.clone();
        let state = fixture.state.clone();

        tokio::task::LocalSet::new()
            .run_until(async move {
                let (connection, io, session_id) = open_session(
                    outgoing,
                    incoming,
                    workspace,
                    Arc::new(RecordingClient::default()),
                )
                .await;
                let mut prompt = Box::pin(connection.prompt(acp::PromptRequest::new(
                    session_id.clone(),
                    vec!["interrupt me".into()],
                )));
                tokio::select! {
                    () = wait_for_file(&started) => {}
                    result = &mut prompt => {
                        panic!("prompt finished before {interruption:?}: {result:?}")
                    }
                }

                let competing_lease = match interruption {
                    Interruption::Cancel => {
                        connection
                            .cancel(acp::CancelNotification::new(session_id.clone()))
                            .await
                            .unwrap();
                        None
                    }
                    Interruption::LoseWorkspace => {
                        let lease = exclusive_workspace_lease(&state.join("workspaces"));
                        std::fs::remove_file(&lease).unwrap();
                        let replacement = OpenOptions::new()
                            .create_new(true)
                            .read(true)
                            .write(true)
                            .open(&lease)
                            .unwrap();
                        replacement.try_lock_exclusive().unwrap();
                        Some(replacement)
                    }
                };

                let response = tokio::time::timeout(Duration::from_secs(5), &mut prompt)
                    .await
                    .expect("interrupted prompt did not finish")
                    .unwrap();
                let (stop_reason, failure) = match interruption {
                    Interruption::Cancel => (acp::StopReason::Cancelled, "force_stopped"),
                    Interruption::LoseWorkspace => (acp::StopReason::EndTurn, "runtime_lost"),
                };
                assert_eq!(response.stop_reason, stop_reason);
                assert_eq!(
                    response.meta.unwrap()["zeroshot"]["rawOutput"]["failed"],
                    failure
                );
                drop(prompt);
                if matches!(interruption, Interruption::LoseWorkspace) {
                    assert!(
                        connection
                            .prompt(acp::PromptRequest::new(
                                session_id.clone(),
                                vec!["must be rejected".into()],
                            ))
                            .await
                            .is_err()
                    );
                }
                connection
                    .close_session(acp::CloseSessionRequest::new(session_id))
                    .await
                    .unwrap();
                drop(competing_lease);
                drop(connection);
                disconnect_client(io).await;
            })
            .await;
        assert_server_exits(&mut child).await;
    }
}

#[tokio::test(flavor = "current_thread")]
async fn startup_checks_lane_executables_after_the_profile_gate() {
    for (lane, error) in [
        (
            json!({"harness":"claude","provider":"anthropic"}),
            "lane claude/anthropic needs the `claude` executable on PATH",
        ),
        (
            json!({"harness":"copilot","provider":"github"}),
            "lane copilot/github needs the `copilot` executable on PATH",
        ),
        (
            json!({"harness":"pi","provider":"anthropic"}),
            "lane pi/anthropic needs the `pi` executable on PATH",
        ),
        #[cfg(feature = "contributed-harnesses")]
        (
            json!({"harness":"opencode","provider":"openai"}),
            "lane opencode/openai needs the `opencode` executable on PATH",
        ),
    ] {
        let fixture = AcpFixture::new();
        fixture.install_profile_with_worker_lane(Some(lane));
        let output = fixture.start_with_fixture_path_only().await;

        assert!(!output.status.success());
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            format!("zeroshot: {error}\n")
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn sessions_check_lane_executables_against_their_own_workspace() {
    let fixture = AcpFixture::new();
    fixture
        .install_profile_with_worker_lane(Some(json!({"harness":"claude","provider":"anthropic"})));
    let launch = fixture._root.path().join("launch");
    std::fs::create_dir(&launch).unwrap();
    let path = format!(
        "bin:{}:/usr/bin:/bin",
        fixture._root.path().join("bin").display()
    );
    let mut child = fixture.spawn_server_in(&launch, &path);
    let outgoing = child.stdin.take().unwrap();
    let incoming = child.stdout.take().unwrap();
    let workspace = fixture.workspace.clone();

    tokio::task::LocalSet::new()
        .run_until(async move {
            let (connection, io) =
                connect(outgoing, incoming, Arc::new(RecordingClient::default())).await;
            install_fake_claude(&launch.join("bin"));
            let error = connection
                .new_session(acp::NewSessionRequest::new(workspace.clone()))
                .await
                .unwrap_err();
            assert_eq!(error.code, acp::ErrorCode::InvalidParams);
            assert_eq!(
                error.message,
                "lane claude/anthropic needs the `claude` executable on PATH"
            );

            install_fake_claude(&workspace.join("bin"));
            let session = connection
                .new_session(acp::NewSessionRequest::new(workspace))
                .await
                .unwrap();
            connection
                .close_session(acp::CloseSessionRequest::new(session.session_id))
                .await
                .unwrap();
            drop(connection);
            disconnect_client(io).await;
        })
        .await;
    assert_server_exits(&mut child).await;
}

#[cfg(feature = "ui")]
#[tokio::test(flavor = "current_thread")]
async fn active_acp_turn_streams_through_the_workspace_ui() {
    let fixture = AcpFixture::new();
    fixture.install_profile();
    let mut acp_server = fixture.spawn_stalled_server();
    let outgoing = acp_server.stdin.take().unwrap();
    let incoming = acp_server.stdout.take().unwrap();
    let mut ui_server = fixture.spawn_ui();
    let origin = read_ui_origin(&mut ui_server).await;
    let workspace = fixture.workspace.clone();
    let state = fixture.state.clone();
    let started = fixture._root.path().join("provider-started");
    let release = fixture._root.path().join("provider-release");

    tokio::task::LocalSet::new()
        .run_until(async move {
            let client = Arc::new(RecordingClient::default());
            let (connection, io, session_id) =
                open_session(outgoing, incoming, workspace, client).await;
            let request = acp::PromptRequest::new(session_id.clone(), vec!["show this run".into()]);
            let mut prompt = Box::pin(connection.prompt(request));
            tokio::select! {
                () = wait_for_file(&started) => {}
                result = &mut prompt => panic!("prompt finished before UI inspection: {result:?}"),
            }
            let run_id = only_file(&state.join("runs"))
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned();
            let (client, events, mut body) = open_live_ui_run(&origin, &run_id).await;

            std::fs::write(release, []).unwrap();
            let response = tokio::time::timeout(Duration::from_secs(5), &mut prompt)
                .await
                .expect("ACP prompt did not finish")
                .unwrap();
            assert_eq!(response.stop_reason, acp::StopReason::EndTurn);
            body.push_str(
                &tokio::time::timeout(Duration::from_secs(5), events.text())
                    .await
                    .expect("UI live history did not close after the terminal event")
                    .unwrap(),
            );
            assert!(body.contains("\"kind\":\"terminal\""));
            assert!(!body.contains("event: history_error\n"));

            let finished: Value = client
                .get(format!("{origin}/ui/api/runs/{run_id}"))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(finished["phase"], "finished");
            assert_eq!(finished["terminal"]["status"], "succeeded");
            assert_eq!(finished["profileName"], "acp-test");
            assert!(finished.get("environmentName").is_none());
            connection
                .close_session(acp::CloseSessionRequest::new(session_id))
                .await
                .unwrap();
            drop(prompt);
            drop(connection);
            disconnect_client(io).await;
        })
        .await;
    assert_server_exits(&mut acp_server).await;
    ui_server.start_kill().unwrap();
    ui_server.wait().await.unwrap();
}

struct AcpFixture {
    _root: tempfile::TempDir,
    workspace: PathBuf,
    config: PathBuf,
    state: PathBuf,
    capture: PathBuf,
    executable: PathBuf,
    path: String,
}

impl AcpFixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("workspace");
        let config = root.path().join("config");
        let state = root.path().join("state");
        let bin = root.path().join("bin");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&config).unwrap();
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        initialize_workspace(&workspace);

        let capture = root.path().join("codex-invocations");
        let provider_state = root.path().join("codex-state");
        install_fake_codex(&bin, &capture, &provider_state);
        let executable = PathBuf::from(env!("CARGO_BIN_EXE_zeroshot"));
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        Self {
            _root: root,
            workspace,
            config,
            state,
            capture,
            executable,
            path,
        }
    }

    fn environment(&self) -> [(&'static str, &OsStr); 3] {
        [
            ("ZEROSHOT_CONFIG_DIR", self.config.as_os_str()),
            ("ZEROSHOT_STATE_DIR", self.state.as_os_str()),
            ("PATH", self.path.as_ref()),
        ]
    }

    fn install_profile(&self) {
        self.install_profile_with_worker_lane(None);
    }

    fn install_profile_with_worker_lane(&self, lane: Option<Value>) {
        self.install_profile_with_size(lane, Some("host"));
    }

    fn install_profile_with_size(&self, lane: Option<Value>, size: Option<&str>) {
        let (graph, runtime) = write_profile_files(self._root.path(), lane, size);
        let profile = Command::new(&self.executable)
            .args([
                "profile",
                "set",
                "acp-test",
                "--graph",
                graph.to_str().unwrap(),
                "--runtime-config",
                runtime.to_str().unwrap(),
            ])
            .current_dir(&self.workspace)
            .envs(self.environment())
            .output()
            .unwrap();
        assert!(
            profile.status.success(),
            "profile setup failed: {}",
            String::from_utf8_lossy(&profile.stderr)
        );
        let stored: openengine_cluster_protocol::RunProfileMutationResult =
            serde_json::from_slice(&profile.stdout).unwrap();
        assert_eq!(
            stored.profile.runtime.size().map(|size| size.as_str()),
            size
        );
    }

    fn spawn_server(&self) -> tokio::process::Child {
        self.spawn_server_in(&self.workspace, &self.path)
    }

    fn spawn_server_in(&self, directory: &Path, path: &str) -> tokio::process::Child {
        self.server_command(directory, path).spawn().unwrap()
    }

    fn server_command(&self, directory: &Path, path: &str) -> tokio::process::Command {
        let mut command = tokio::process::Command::new(&self.executable);
        command
            .args(["acp", "--profile", "local:acp-test"])
            .current_dir(directory)
            .envs(self.environment())
            .env("PATH", path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        command
    }

    fn spawn_stalled_server(&self) -> tokio::process::Child {
        std::fs::write(self._root.path().join("provider-gate-enabled"), []).unwrap();
        self.spawn_server()
    }

    async fn start_with_fixture_path_only(&self) -> std::process::Output {
        let mut command = tokio::process::Command::new(&self.executable);
        command
            .args(["acp", "--profile", "local:acp-test"])
            .current_dir(&self.workspace)
            .envs(self.environment())
            .env("PATH", self._root.path().join("bin"))
            .env_remove("ZEROSHOT_ERROR_FORMAT")
            .stdin(Stdio::null())
            .kill_on_drop(true);
        tokio::time::timeout(Duration::from_secs(30), command.output())
            .await
            .expect("ACP server did not exit after its startup checks")
            .unwrap()
    }

    #[cfg(feature = "ui")]
    fn spawn_ui(&self) -> tokio::process::Child {
        let mut command = tokio::process::Command::new(&self.executable);
        command
            .args(["ui", "--listen", "127.0.0.1:0"])
            .current_dir(&self.workspace)
            .envs(self.environment())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        command.spawn().unwrap()
    }

    async fn run_session(&self) -> (Vec<String>, Vec<String>) {
        self.run_session_at(self.spawn_server(), self.workspace.clone(), true)
            .await
    }

    async fn run_session_at(
        &self,
        mut child: tokio::process::Child,
        session_workspace: PathBuf,
        advance_source: bool,
    ) -> (Vec<String>, Vec<String>) {
        let outgoing = child.stdin.take().unwrap();
        let incoming = child.stdout.take().unwrap();
        let client = Arc::new(RecordingClient::default());
        let result = tokio::task::LocalSet::new()
            .run_until(async move {
                let (connection, io, session_id) = open_session(
                    outgoing,
                    incoming,
                    session_workspace.clone(),
                    client.clone(),
                )
                .await;
                connection
                    .cancel(acp::CancelNotification::new(session_id.clone()))
                    .await
                    .unwrap();
                tokio::time::sleep(Duration::from_millis(20)).await;
                let mut run_ids = Vec::new();
                for (index, (task, expected)) in
                    [("first task", "first"), ("second task", "second")]
                        .into_iter()
                        .enumerate()
                {
                    let response = connection
                        .prompt(acp::PromptRequest::new(
                            session_id.clone(),
                            vec![task.into()],
                        ))
                        .await
                        .unwrap();
                    assert_eq!(response.stop_reason, acp::StopReason::EndTurn);
                    let meta = response.meta.unwrap();
                    let zeroshot = meta.get("zeroshot").unwrap();
                    run_ids.push(zeroshot["runId"].as_str().unwrap().to_owned());
                    assert_eq!(zeroshot["rawOutput"]["response"], expected, "{zeroshot}");
                    if index == 0 && advance_source {
                        std::fs::write(session_workspace.join("turn.txt"), "second revision\n")
                            .unwrap();
                        run(&session_workspace, "git", &["add", "turn.txt"]);
                        run(
                            &session_workspace,
                            "git",
                            &["commit", "-m", "test: advance source"],
                        );
                    }
                }
                drop(connection);
                disconnect_client(io).await;
                let messages = client.messages.lock().unwrap().clone();
                (run_ids, messages)
            })
            .await;
        assert_server_exits(&mut child).await;
        result
    }

    async fn assert_durable_runs(&self, run_ids: &[String]) {
        let graph: GraphSpec =
            serde_json::from_slice(&std::fs::read(self._root.path().join("graph.json")).unwrap())
                .unwrap();
        let runtime: RuntimePlan =
            serde_json::from_slice(&std::fs::read(self._root.path().join("runtime.json")).unwrap())
                .unwrap();
        let mut revisions = Vec::new();
        for (run_id, expected) in run_ids.iter().zip(["first", "second"]) {
            let output = Command::new(&self.executable)
                .args(["status", run_id])
                .current_dir(&self.workspace)
                .envs(self.environment())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "status failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let status: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(status["size"], "host");
            assert_eq!(
                status["status"]["terminalResult"]["output"]["response"],
                expected
            );
            revisions.push(status["source"]["revision"].as_str().unwrap().to_owned());
            let path = self.state.join("runs").join(run_id).join("runs.sqlite3");
            let ledger = SqliteRunLedger::open_read_only(path).unwrap();
            let stored = ledger.get(&RunId::new(run_id)).await.unwrap().unwrap();
            assert_eq!(
                stored
                    .admitted
                    .profile_name
                    .as_ref()
                    .map(|name| name.as_str()),
                Some("acp-test")
            );
            assert!(stored.admitted.environment_name.is_none());
            // Reconstruct the existing identity without the display snapshots.
            let authored = RunSubmission {
                profile_name: None,
                environment_name: None,
                workspace: None,
                context_sources: Vec::new(),
                title: stored.admitted.title,
                graph: graph.clone(),
                initial_input: stored.admitted.initial_input,
                runtime: runtime.clone(),
                environment: stored.admitted.environment,
                source: stored.admitted.source,
                submission_key: stored.submission_key,
            };
            let expected_digest = format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&authored).unwrap())
            );
            assert_eq!(stored.submission_digest.as_str(), expected_digest);
        }
        assert_ne!(revisions[0], revisions[1]);
    }
}

async fn open_session(
    outgoing: tokio::process::ChildStdin,
    incoming: tokio::process::ChildStdout,
    workspace: PathBuf,
    client: Arc<RecordingClient>,
) -> (
    acp::ClientSideConnection,
    tokio::task::JoinHandle<acp::Result<()>>,
    acp::SessionId,
) {
    let (connection, io) = connect(outgoing, incoming, client).await;
    let session = connection
        .new_session(acp::NewSessionRequest::new(workspace))
        .await
        .unwrap();
    (connection, io, session.session_id)
}

async fn connect(
    outgoing: tokio::process::ChildStdin,
    incoming: tokio::process::ChildStdout,
    client: Arc<RecordingClient>,
) -> (
    acp::ClientSideConnection,
    tokio::task::JoinHandle<acp::Result<()>>,
) {
    let (connection, io) = acp::ClientSideConnection::new(
        client,
        outgoing.compat_write(),
        incoming.compat(),
        |future| {
            tokio::task::spawn_local(future);
        },
    );
    let io = tokio::task::spawn_local(io);
    let initialized = connection
        .initialize(acp::InitializeRequest::new(acp::ProtocolVersion::V1))
        .await
        .unwrap();
    assert_eq!(initialized.protocol_version, acp::ProtocolVersion::V1);
    (connection, io)
}

#[cfg(feature = "ui")]
async fn read_ui_origin(child: &mut tokio::process::Child) -> String {
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(line) = lines.next_line().await.unwrap() {
            if let Some(url) = line.strip_prefix("Zeroshot UI: ") {
                return url.trim_end_matches("/ui/").to_owned();
            }
        }
        panic!("UI exited before publishing its address");
    })
    .await
    .expect("UI did not publish its address")
}

#[cfg(feature = "ui")]
async fn open_live_ui_run(
    origin: &str,
    run_id: &str,
) -> (reqwest::Client, reqwest::Response, String) {
    let client = reqwest::Client::new();
    let listed: Value = client
        .get(format!("{origin}/ui/api/runs"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listed["runs"][0]["runId"], run_id);
    assert_eq!(listed["runs"][0]["phase"], "running");
    let detail: Value = client
        .get(format!("{origin}/ui/api/runs/{run_id}"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(detail["title"], "ACP turn");
    assert_eq!(detail["graph"]["root"]["name"], "root");

    let obsolete = client
        .get(format!("{origin}/ui/api/runs/{run_id}/events?after=v2%3A0"))
        .send()
        .await
        .unwrap();
    assert_eq!(obsolete.status(), reqwest::StatusCode::BAD_REQUEST);

    let mut events = client
        .get(format!("{origin}/ui/api/runs/{run_id}/events"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let body = tokio::time::timeout(Duration::from_secs(2), async {
        let mut body = String::new();
        while !body.contains("event: history\n") && !body.contains("event: history_error\n") {
            let chunk = events
                .chunk()
                .await
                .unwrap()
                .expect("UI closed the live history stream");
            body.push_str(std::str::from_utf8(&chunk).unwrap());
        }
        body
    })
    .await
    .expect("UI did not send the initial live history page");
    assert!(body.contains("event: history\n"));
    assert!(!body.contains("event: history_error\n"));
    (client, events, body)
}

async fn wait_for_file(path: &Path) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !path.is_file() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {}", path.display()));
}

fn exclusive_workspace_lease(directory: &Path) -> PathBuf {
    let mut owned = Vec::new();
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        let probe = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        match FileExt::try_lock_shared(&probe) {
            Ok(()) => FileExt::unlock(&probe).unwrap(),
            Err(error) => {
                assert_eq!(
                    error.raw_os_error(),
                    fs2::lock_contended_error().raw_os_error()
                );
                owned.push(path);
            }
        }
    }
    assert_eq!(owned.len(), 1, "workspace must have one exclusive lease");
    owned.pop().unwrap()
}

#[cfg(feature = "ui")]
fn only_file(directory: &Path) -> PathBuf {
    let files = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    assert_eq!(
        files.len(),
        1,
        "expected one file in {}",
        directory.display()
    );
    files.into_iter().next().unwrap()
}

async fn disconnect_client(io: tokio::task::JoinHandle<acp::Result<()>>) {
    io.abort();
    assert!(io.await.unwrap_err().is_cancelled());
}

async fn assert_server_exits(child: &mut tokio::process::Child) {
    let status = tokio::time::timeout(Duration::from_secs(5), child.wait())
        .await
        .expect("ACP server did not exit after stdin EOF")
        .unwrap();
    assert!(status.success());
}

fn initialize_workspace(workspace: &Path) {
    run(workspace, "git", &["init", "--initial-branch=main"]);
    run(workspace, "git", &["config", "user.name", "ACP Test"]);
    run(
        workspace,
        "git",
        &["config", "user.email", "acp@example.invalid"],
    );
    std::fs::write(workspace.join("README.md"), "fixture\n").unwrap();
    run(workspace, "git", &["add", "README.md"]);
    run(workspace, "git", &["commit", "-m", "test: initialize"]);
    run(
        workspace,
        "git",
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/open-engine/zeroshot.git",
        ],
    );
}

fn run(directory: &Path, program: &str, arguments: &[&str]) {
    let status = Command::new(program)
        .args(arguments)
        .current_dir(directory)
        .status()
        .unwrap();
    assert!(status.success(), "{program} {arguments:?} failed");
}

fn install_fake_codex(bin: &Path, capture: &Path, state: &Path) {
    let root = state.parent().unwrap();
    let gate = root.join("provider-gate-enabled");
    let started = root.join("provider-started");
    let release = root.join("provider-release");
    let script = format!(
        r#"#!/bin/sh
set -eu
if [ "${{1-}}" = --version ]; then printf 'codex-cli 0.178.0\n'; exit 0; fi
if [ "${{CODEX_FIXTURE_INSPECTION-}}" = true ]; then
  exit 1
fi
PATH=/usr/bin:/bin
cat >/dev/null
if [ -e {gate:?} ]; then
  : > {started:?}
  while [ ! -e {release:?} ]; do sleep 0.02; done
fi
{{
  printf 'rpc=%s\nthread=%s\n' "$CODEX_FIXTURE_REQUEST" "$CODEX_FIXTURE_THREAD"
  printf 'cwd=%s\n' "$(pwd -P)"
  for argument in "$@"; do printf 'arg=%s\n' "$argument"; done
  printf '%s\n' '---'
}} >> {capture:?}
printf '%s\n' '{{"type":"thread.started","thread_id":"acp-test-thread"}}'
if [ -e {state:?} ]; then
  response=second
else
  : > {state:?}
  response=first
fi
printf '%s%s%s%s\n' \
  '{{"type":"item.completed","item":{{"type":"agent_message",' \
  '"text":"{{\"response\":{{\"response\":\"' \
  "$response" \
  '\"}}}}"}}}}'
printf '%s\n' '{{"type":"turn.completed"}}'
"#,
        capture = capture,
        state = state,
        gate = gate,
        started = started,
        release = release,
    );
    let executable = bin.join("codex");
    openengine_cluster_testkit::fixture::write_executable(
        &executable,
        openengine_cluster_testkit::fixture::codex_app_server_script(&script),
        0o755,
    )
    .unwrap();
}

fn install_fake_claude(bin: &Path) {
    std::fs::create_dir_all(bin).unwrap();
    openengine_cluster_testkit::fixture::write_executable(
        &bin.join("claude"),
        "#!/bin/sh\nif [ \"$*\" = --version ]; then printf '2.1.310 (Claude Code)\\n'; exit 0; fi\nexit 1\n",
        0o755,
    )
    .unwrap();
}

fn write_profile_files(
    root: &Path,
    worker_lane: Option<Value>,
    size: Option<&str>,
) -> (PathBuf, PathBuf) {
    let string = || json!({"kind":"string"});
    let field = || json!({"type":string(),"required":true});
    let state = json!({"kind":"record","fields":{
        "task":field(),
        "response":field()
    }});
    let graph = json!({
        "profile":"openengine.graph.full/v1",
        "initialInput":{"kind":"record","fields":{"task":field()}},
        "policy":{"policy":"policy.native-v2@1","default":"deny"},
        "root":{
            "kind":"seq","name":"root","state":state,
            "children":[
                {
                    "kind":"step","name":"worker","worker":"agent.worker@1",
                    "instructions":"Return a concise response to the task.",
                    "input":{"kind":"record","fields":{"task":field()}},
                    "output":{"kind":"record","fields":{"response":field()}},
                    "inputBindings":[{
                        "target":["task"],
                        "value":{"source":"state","path":["task"]}
                    }],
                    "writeBindings":[{
                        "target":["response"],
                        "value":{"node":"worker","channel":"out","path":["response"]}
                    }],
                    "attempts":1
                },
                {
                    "kind":"succeed","name":"done",
                    "output":{"kind":"record","fields":{"response":field()}},
                    "bindings":[{
                        "target":["response"],
                        "value":{"source":"state","path":["response"]}
                    }]
                }
            ],
            "promotedStatePaths":[]
        }
    });
    let mut runtime = json!({
        "harness":"codex",
        "provider":"openai",
        "nodes":{"worker":{
            "kind":"agent",
            "model":"test-model",
            "sessionScope":"node_instance"
        }}
    });
    if let Some(size) = size {
        runtime["size"] = json!(size);
    }
    if let Some(lane) = worker_lane {
        runtime["nodes"]["worker"]["lane"] = lane;
    }
    let graph_path = root.join("graph.json");
    let runtime_path = root.join("runtime.json");
    std::fs::write(&graph_path, serde_json::to_vec(&graph).unwrap()).unwrap();
    std::fs::write(&runtime_path, serde_json::to_vec(&runtime).unwrap()).unwrap();
    (graph_path, runtime_path)
}
