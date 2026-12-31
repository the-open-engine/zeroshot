//! Portable subprocess fixtures exercise the adapter's real process supervisor without a shell.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufRead, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use fs2::FileExt;

use super::*;
use crate::execution::driver::WorkspaceCapability;
use crate::execution::process::HostedProcessScope;
use crate::execution::WorkspaceAccessMode;
use crate::native_v2_candidate::test_support::TestDirectory;
use crate::native_v2_runner::{DurableNodeEvent, LiveOutputStream, test_support};

const FIXTURE_TEST: &str = "native_v2_codex::process::tests::settlement::codex_process_fixture";
const MODE: &str = "ZEROSHOT_CODEX_SETTLEMENT_FIXTURE";
const ROOT: &str = "ZEROSHOT_CODEX_SETTLEMENT_ROOT";
const SECRET: &str = "private-teardown-token";

#[test]
fn codex_process_fixture() {
    let Ok(mode) = std::env::var(MODE) else {
        return;
    };
    let root = std::env::var_os(ROOT).assert_value();
    let root = Path::new(&root);
    if mode == "descendant" {
        let lock = File::create(root.join("descendant.lock")).assert_value();
        lock.lock_exclusive().assert_value();
        fs::write(root.join("descendant.ready"), b"ready").assert_value();
        loop {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    for line in std::io::stdin().lock().lines() {
        let request: serde_json::Value = serde_json::from_str(&line.assert_value()).assert_value();
        let id = request["id"].clone();
        if mode == "delayed-startup" && request.get("id").is_some() {
            fs::write(root.join(format!("request-{id}")), b"ready").assert_value();
            while !root.join(format!("release-{id}")).exists() {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        match request["method"].as_str().unwrap_or_default() {
            "initialize" => println!("{}", serde_json::json!({"id":id,"result":{}})),
            "account/login/start" => println!("{}", serde_json::json!({"id":id,"result":{}})),
            "thread/start" | "thread/resume" => {
                println!(
                    "{}",
                    serde_json::json!({"id":id,"result":{"thread":{"id":"settled-thread"}}})
                );
                if mode == "blocked-input" {
                    break;
                }
            }
            "turn/start" => {
                fs::write(root.join("turn.json"), request.to_string()).assert_value();
                println!(
                    "{}",
                    serde_json::json!({"id":id,"result":{"turn":{"id":"settled-turn"}}})
                );
                break;
            }
            _ => {}
        }
        std::io::stdout().flush().assert_value();
    }
    let mut descendant = None;
    if matches!(mode.as_str(), "hang" | "descendant-exit") {
        descendant = Some(
            Command::new(std::env::current_exe().assert_value())
                .args(["--exact", FIXTURE_TEST, "--nocapture"])
                .env(MODE, "descendant")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .assert_value(),
        );
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while !root.join("descendant.ready").exists() {
            assert!(std::time::Instant::now() < end, "descendant did not start");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    for event in [
        serde_json::json!({"method":"turn/started","params":{"threadId":"settled-thread","turn":{"id":"settled-turn"}}}),
        serde_json::json!({"method":"item/completed","params":{"threadId":"settled-thread","turnId":"settled-turn","item":{"type":"agentMessage","text":"done"}}}),
        serde_json::json!({"method":"thread/tokenUsage/updated","params":{"threadId":"settled-thread","turnId":"settled-turn","tokenUsage":{"total":{"inputTokens":17,"outputTokens":9}}}}),
        serde_json::json!({"method":"turn/completed","params":{"threadId":"settled-thread","turn":{"id":"settled-turn","status":"completed"}}}),
    ] {
        println!("{event}");
    }
    std::io::stdout().flush().assert_value();
    if !matches!(mode.as_str(), "clean" | "delayed-startup") {
        eprintln!("teardown detail {SECRET}");
    }
    match mode.as_str() {
        "clean" | "delayed-startup" | "descendant-exit" => std::process::exit(0),
        "eof" | "delayed-exit" | "release-signal" => {
            let mut tail = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin().lock(), &mut tail).assert_value();
            fs::write(root.join("stdin-closed"), b"ready").assert_value();
            if mode == "delayed-exit" {
                std::thread::sleep(Duration::from_millis(400));
            }
            if mode != "release-signal" {
                std::process::exit(0);
            }
            while !root.join("kill").exists() {
                std::thread::sleep(Duration::from_millis(1));
            }
            terminate_fixture();
        }
        "exit" => std::process::exit(1),
        "signal" => terminate_fixture(),
        "closed-stdout" => {
            #[cfg(unix)]
            // SAFETY: only the fixture's stdout is closed; its process deliberately stays alive.
            unsafe {
                libc::close(libc::STDOUT_FILENO);
            }
            #[cfg(windows)]
            // SAFETY: only the fixture's standard output handle is closed.
            unsafe {
                use windows_sys::Win32::{
                    Foundation::CloseHandle,
                    System::Console::{GetStdHandle, STD_OUTPUT_HANDLE},
                };
                CloseHandle(GetStdHandle(STD_OUTPUT_HANDLE));
            }
        }
        "hang" | "blocked-input" => {}
        _ => panic!("unknown fixture mode"),
    }
    if let Some(mut child) = descendant {
        let _ = child.wait();
    }
    loop {
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn terminate_fixture() -> ! {
    #[cfg(unix)]
    // SAFETY: this dedicated fixture process terminates only itself.
    unsafe {
        libc::raise(libc::SIGKILL);
    }
    #[cfg(windows)]
    // SAFETY: the pseudo-handle denotes only this dedicated fixture process.
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        TerminateProcess(GetCurrentProcess(), 1);
    }
    panic!("fixture termination returned");
}

#[tokio::test]
async fn each_startup_request_gets_its_own_response_timeout() {
    for resume in [None, Some("settled-thread")] {
        let directory = TestDirectory::new("codex-delayed-startup");
        let (_cancel, control, _durable) = test_support::control_with_capacity(16);
        let process = open_fixture(&directory, &control, "delayed-startup").await;
        let task = start_delayed_turn(process, control, resume);
        // Each individual reply arrives within 30 seconds, but the complete startup takes 80.
        for id in [0, 4, 1, 2] {
            wait_for_request(&directory, id, &task).await;
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(20)).await;
            tokio::time::resume();
            assert!(
                !task.is_finished(),
                "request {id} expired before its response window"
            );
            fs::write(directory.child(&format!("release-{id}")), b"reply").assert_value();
        }
        let (output, cleanup, _) = task.await.assert_value();
        let output = output.assert_value();
        assert_eq!(output.final_message().assert_value(), "done");
        assert!(
            output.failure_message().is_none(),
            "{:?}",
            output.failure_message()
        );
        assert!(cleanup.cleanup.proves_tree_empty());
    }
}

#[tokio::test]
async fn an_unanswered_startup_request_still_times_out_and_cleans_up() {
    let directory = TestDirectory::new("codex-stalled-startup");
    let (_cancel, control, _durable) = test_support::control_with_capacity(16);
    let process = open_fixture(&directory, &control, "delayed-startup").await;
    let task = start_delayed_turn(process, control, None);
    wait_for_request(&directory, 0, &task).await;
    fs::write(directory.child("release-0"), b"reply").assert_value();
    wait_for_request(&directory, 4, &task).await;
    tokio::time::pause();
    tokio::time::advance(REQUEST_TIMEOUT + Duration::from_secs(1)).await;
    tokio::time::resume();
    let (output, cleanup, _) = task.await.assert_value();
    assert!(
        output
            .assert_value()
            .failure_message()
            .assert_value()
            .contains("request timed out")
    );
    assert!(cleanup.cleanup.proves_tree_empty());
}

type DelayedTurn = tokio::task::JoinHandle<(
    Result<CodexOutput, NodeRunnerError>,
    ProcessSessionOutput,
    bool,
)>;

fn start_delayed_turn(
    mut process: CodexProcess,
    control: DriverControl,
    resume: Option<&'static str>,
) -> DelayedTurn {
    // Exercise the native login step without giving libtest Codex-only CLI arguments.
    process.api_key = Some("private-startup-key".to_owned());
    tokio::spawn(async move {
        let session = CodexSession::new();
        let invocation = test_support::null_worker_invocation(
            test_support::request("startup", "worker", (1, 1)),
            Arc::new(CodexSession::new()),
        );
        let output = exchange_turn(
            &mut process,
            "prompt",
            &ProcessTurnContext {
                control: &control,
                session: &session,
                resumed: resume.is_some(),
                resume,
                invocation: &invocation,
            },
            &mut Vec::new(),
        )
        .await;
        (
            output,
            process.wait().await.assert_value(),
            process.forced_on_release(),
        )
    })
}

async fn wait_for_request(directory: &TestDirectory, id: u8, task: &DelayedTurn) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !directory.child(&format!("request-{id}")).exists() {
            assert!(
                !task.is_finished(),
                "turn ended before startup request {id}"
            );
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .assert_value_with("fixture did not receive the startup request");
}

async fn open_fixture(
    directory: &TestDirectory,
    control: &DriverControl,
    mode: &str,
) -> CodexProcess {
    let files = Arc::new(
        ProviderExecutionFiles::for_test(directory.path(), HostedProcessScope::WriterExecution(1))
            .assert_value(),
    );
    let command = ProcessSessionCommand {
        program: std::env::current_exe()
            .assert_value()
            .to_str()
            .assert_value()
            .to_owned(),
        argv: vec![
            "--exact".to_owned(),
            FIXTURE_TEST.to_owned(),
            "--nocapture".to_owned(),
            "--quiet".to_owned(),
        ],
        environment: BTreeMap::from([
            (MODE.to_owned(), mode.to_owned()),
            (
                ROOT.to_owned(),
                directory.path().to_str().assert_value().to_owned(),
            ),
        ]),
        workspace: WorkspaceCapability {
            current_dir: directory.path().to_owned(),
            mode: WorkspaceAccessMode::ReadWrite,
        },
        deadline: None,
    };
    let mut process = open_process(files, command, control).await.assert_value();
    // libtest emits its header before entering the private protocol fixture. The
    // fixture waits for initialize, so consuming this test-only header cannot eat RPC.
    let mut header = String::new();
    while !header.contains("running 1 test\n") {
        let chunk = process.recv_stdout().await.assert_value();
        header.push_str(&String::from_utf8_lossy(chunk.as_slice()));
    }
    process
}

#[tokio::test]
async fn completed_turn_settles_with_usage_and_one_redacted_teardown_log() {
    for mode in [
        "clean",
        "eof",
        "delayed-exit",
        "descendant-exit",
        "exit",
        "signal",
        "hang",
        "closed-stdout",
    ] {
        let directory = TestDirectory::new("codex-completed-settlement");
        let (_cancel, control, mut durable) = test_support::control_with_capacity(16);
        let mut process = open_fixture(&directory, &control, mode).await;
        let session = CodexSession::new();
        let output = tokio::time::timeout(
            Duration::from_secs(15),
            exchange_turn(
                &mut process,
                "prompt",
                &ProcessTurnContext {
                    control: &control,
                    session: &session,
                    resumed: false,
                    resume: None,
                    invocation: &test_support::null_worker_invocation(
                        test_support::request("settlement", "worker", (1, 1)),
                        Arc::new(CodexSession::new()),
                    ),
                },
                &mut vec![SECRET.to_owned()],
            ),
        )
        .await
        .assert_value_with("completed turn must settle without process exit")
        .assert_value();
        assert_eq!(output.final_message().assert_value(), "done");
        assert!(output.failure_message().is_none());
        let completion = process.wait().await.assert_value();
        assert!(completion.cleanup.proves_tree_empty());
        assert_eq!(
            process.forced_on_release(),
            matches!(mode, "hang" | "closed-stdout"),
            "{mode}: {completion:?}"
        );
        if matches!(mode, "hang" | "descendant-exit") {
            let lock = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(directory.child("descendant.lock"))
                .assert_value();
            lock.try_lock_exclusive()
                .assert_value_with("descendant must release its lock before completion");
        }
        drop(control);
        let mut diagnostics = Vec::new();
        let mut usages = Vec::new();
        let mut answers = Vec::new();
        let mut settlements = Vec::new();
        while let Ok(event) = durable.recv().await {
            match event {
                DurableNodeEvent::Output { output, .. }
                    if output.stream == LiveOutputStream::Error =>
                {
                    diagnostics.push(output.text)
                }
                DurableNodeEvent::TokenUsage(usage) => usages.push(usage),
                DurableNodeEvent::Output { output, .. }
                    if output.stream == LiveOutputStream::Output =>
                {
                    answers.push(output.text)
                }
                DurableNodeEvent::Output { output, .. }
                    if output.text.starts_with("Codex process settlement") =>
                {
                    assert_eq!(output.stream, LiveOutputStream::System);
                    assert!(output.diagnostic.is_none());
                    settlements.push(output.text);
                }
                _ => {}
            }
        }
        assert_eq!(answers, ["done"], "{mode}");
        assert_eq!(usages.len(), 1);
        let usage = usages[0].assert_value();
        assert_eq!(usage.input_tokens.get(), 17);
        assert_eq!(usage.output_tokens.get(), 9);
        if matches!(mode, "hang" | "closed-stdout") {
            assert!(diagnostics.is_empty());
            assert_eq!(settlements.len(), 1);
            assert!(settlements[0].contains("release wait expired; tree empty"));
            assert!(settlements[0].contains("teardown detail [REDACTED]"));
            assert!(!settlements[0].contains(SECRET));
            #[cfg(unix)]
            assert!(settlements[0].contains("terminated by signal 9"));
            #[cfg(windows)]
            assert!(settlements[0].contains("exited with status 1"));
        } else if matches!(mode, "clean" | "eof" | "delayed-exit" | "descendant-exit") {
            assert!(diagnostics.is_empty());
            assert!(settlements.is_empty());
        } else {
            assert_eq!(diagnostics.len(), 1, "{mode}: {diagnostics:?}");
            assert!(diagnostics[0].contains("teardown failed after the completed turn"));
            assert!(diagnostics[0].contains("teardown detail [REDACTED]"));
            assert!(!diagnostics[0].contains(SECRET));
        }
    }
}

#[tokio::test]
async fn completed_turn_bounds_stalled_input_and_keeps_input_failure_fatal() {
    let directory = TestDirectory::new("codex-stalled-completed-input");
    let (_cancel, control, _durable) = test_support::control_with_capacity(16);
    let mut process = open_fixture(&directory, &control, "blocked-input").await;
    let session = CodexSession::new();
    let prompt = "x".repeat(9 * 1024 * 1024);
    let invocation = test_support::null_worker_invocation(
        test_support::request("settlement", "worker", (1, 1)),
        Arc::new(CodexSession::new()),
    );
    let output = tokio::time::timeout(
        Duration::from_secs(15),
        exchange_turn(
            &mut process,
            &prompt,
            &ProcessTurnContext {
                control: &control,
                session: &session,
                resumed: false,
                resume: None,
                invocation: &invocation,
            },
            &mut Vec::new(),
        ),
    )
    .await
    .assert_value_with("stalled stdin must remain bounded")
    .assert_value();
    assert!(
        output
            .failure_message()
            .assert_value()
            .contains("provider process input")
    );
    assert!(
        process
            .wait()
            .await
            .assert_value()
            .cleanup
            .proves_tree_empty()
    );
}

#[tokio::test]
async fn cancellation_after_completed_turn_still_confirms_cleanup() {
    let directory = TestDirectory::new("codex-cancel-completed-settlement");
    let (cancel, control, mut durable) = test_support::control_with_capacity(16);
    let mut process = open_fixture(&directory, &control, "hang").await;
    let session = CodexSession::new();
    let context = ProcessTurnContext {
        control: &control,
        session: &session,
        resumed: false,
        resume: None,
        invocation: &test_support::null_worker_invocation(
            test_support::request("settlement", "worker", (1, 1)),
            Arc::new(CodexSession::new()),
        ),
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(15), async {
        let mut redactions = Vec::new();
        tokio::join!(
            exchange_turn(&mut process, "prompt", &context, &mut redactions),
            async {
                loop {
                    let output = durable.recv_output().await.assert_value();
                    if output.text == "Codex turn completed" {
                        cancel.send_replace(true);
                        break;
                    }
                }
            },
        )
    })
    .await
    .assert_value_with("cancellation must settle after confirmed cleanup");
    assert!(matches!(result, Err(NodeRunnerError::Cancelled)));
    assert!(
        process
            .wait()
            .await
            .assert_value()
            .cleanup
            .proves_tree_empty()
    );
    drop(control);
    assert_eq!(
        durable
            .recv_usage()
            .await
            .assert_value()
            .assert_value()
            .input_tokens
            .get(),
        17
    );
    assert!(durable.recv().await.is_err());
}

#[tokio::test]
async fn effort_is_sent_on_every_turn_including_resume_and_native_default() {
    use crate::native_v2_contract::NodeRuntimeBinding;
    use crate::worker_catalog::ReasoningEffort;
    for effort in [
        None,
        Some(ReasoningEffort::Low),
        Some(ReasoningEffort::Medium),
        Some(ReasoningEffort::High),
        Some(ReasoningEffort::Xhigh),
        Some(ReasoningEffort::Max),
    ] {
        for resume in [None, Some("settled-thread")] {
            let directory = TestDirectory::new("codex-turn-effort");
            let (_cancel, control, _durable) = test_support::control_with_capacity(16);
            let mut process = open_fixture(&directory, &control, "eof").await;
            let session = CodexSession::new();
            let mut invocation = test_support::null_worker_invocation(
                test_support::request("effort", "worker", (1, 1)),
                Arc::new(CodexSession::new()),
            );
            let NodeRuntimeBinding::Agent {
                effort: selected, ..
            } = &mut invocation.node.binding
            else {
                panic!("expected agent");
            };
            *selected = effort;
            let output = exchange_turn(
                &mut process,
                "prompt",
                &ProcessTurnContext {
                    control: &control,
                    session: &session,
                    resumed: resume.is_some(),
                    resume,
                    invocation: &invocation,
                },
                &mut Vec::new(),
            )
            .await
            .assert_value();
            assert!(output.is_completed());
            let request: Value = serde_json::from_str(&directory.read("turn.json")).assert_value();
            assert_eq!(
                request["params"]["effort"],
                json!(effort.map(crate::native_v2_capsule::provider_process::effort_token))
            );
        }
    }
}

#[tokio::test]
async fn independent_kill_after_release_request_retains_failure_evidence() {
    let directory = TestDirectory::new("codex-release-independent-kill");
    let (_cancel, control, _durable) = test_support::control_with_capacity(16);
    let process = open_fixture(&directory, &control, "release-signal").await;
    // The fixture accepts a normal turn but waits for an external test command to terminate.
    let task = start_delayed_turn(process, control, None);
    tokio::time::timeout(Duration::from_secs(5), async {
        while !directory.child("stdin-closed").exists() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .assert_value();
    // Freeze the adapter's wait, then advance just its 250ms grace. Keep the executor active
    // so paused time cannot automatically expire the supervisor's separate one-second wait.
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
    tokio::time::pause();
    tokio::time::advance(COMPLETED_TURN_GRACE + Duration::from_millis(1)).await;
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
    fs::write(directory.child("kill"), b"kill").assert_value();
    let end = std::time::Instant::now() + Duration::from_secs(10);
    while !task.is_finished() {
        assert!(
            std::time::Instant::now() < end,
            "independent kill did not settle"
        );
        tokio::task::yield_now().await;
    }
    tokio::time::resume();
    let (output, completion, forced_on_release) = task.await.assert_value();
    assert!(output.assert_value().is_completed());
    assert!(!forced_on_release, "{completion:?}");
    assert!(completion.cleanup.proves_tree_empty());
    assert!(
        cleanup_failure_diagnostic(&Ok(completed_output()), &Ok(completion), None, &[])
            .assert_value()
            .contains("teardown failed")
    );
}
