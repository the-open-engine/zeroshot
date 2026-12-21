use super::*;
use crate::native_v2_candidate::test_support::{full_graph, success_node};
#[cfg(target_os = "linux")]
use openengine_cluster_protocol::TerminalResult;
use openengine_cluster_protocol::{RunResumeRuntime, SCRIPT_EFFECTS_LOCAL_ONLY};

fn script_run(command: &str) -> RunSubmission {
    let runtime = serde_json::from_value(json!({
        "harness":"codex", "provider":"openai", "size":"host", "nodes":{
            "work":{"kind":"script", "command":["sh","-c",command],
                    "connections":{"private":["SCRIPT_TOKEN"]}},
            "check":{"kind":"script", "command":["sh","-ec",r#"
                test "$(cat)" = null
                test "$ZEROSHOT_NODE_KIND" = verifier
                test -z "$SCRIPT_TOKEN"
                test -s worker-home
                test "$HOME" != "$(cat worker-home)"
                printf '%s' '{"output":null,"signals":{"result":"ok"},"diagnostic":null}'
            "#]}
        }
    }))
    .assert_value();
    let mut run = submission(runtime, &"a".repeat(40), "hosted-scripts");
    run.source = None;
    run.environment = Some(
        serde_json::from_value(json!({"variables":{"NO_PROXY":"*", "PUBLIC_MODE":"normal"}}))
            .assert_value(),
    );
    run.workspace = Some(serde_json::from_value(json!({"placement":"managed"})).assert_value());
    run.graph = full_graph(vec![
        json!({"kind":"step","name":"work","worker":"test.work@1",
            "input":{"kind":"null"},"output":{"kind":"null"},
            "inputBindings":[],"writeBindings":[],"attempts":1}),
        json!({"kind":"verifier","name":"check","worker":"test.check@1",
            "input":{"kind":"null"},"output":{"kind":"null"},
            "inputBindings":[],"writeBindings":[],"attempts":1,
            "signals":{"result":["ok","bad"]},"diagnostic":{"kind":"null"}}),
        success_node(),
    ]);
    run
}

#[test]
fn hosted_script_effects_are_rejected_on_submission_and_resume() {
    let registry = crate::harnesses::HarnessRegistry::core();
    let mut run = script_run("true");
    #[cfg(target_os = "linux")]
    prepare_contained_submission(&mut run, false, &registry).assert_value();
    assert!(run.runtime.lanes().is_empty());
    let mut runtime = serde_json::to_value(&run.runtime).assert_value();
    runtime["nodes"]["work"]["effect"] = json!({"namespace":"billing","keyField":"id"});
    run.runtime = serde_json::from_value(runtime).assert_value();
    let refused = prepare_contained_submission(&mut run, false, &registry).assert_error();
    assert_eq!(refused.message(), SCRIPT_EFFECTS_LOCAL_ONLY);
    let mut replacement = RunResumeRuntime::Exact {
        runtime: run.runtime,
    };
    let refused =
        prepare_contained_resume_runtime(&mut replacement, false, &registry).assert_error();
    assert_eq!(refused.message(), SCRIPT_EFFECTS_LOCAL_ONLY);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn root_hosted_scripts_use_the_writer_and_isolate_declared_connections() {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let status = run_scripts(
        r#"set -eu
        test "$(cat)" = null
        test "$ZEROSHOT_NODE_KIND" = step
        test "$(id -u)" != 0
        test "$(id -u)" = "$(stat -c %u .)"
        test -f ../../../runs.sqlite3
        test ! -r ../../../runs.sqlite3
        test "$(stat -c %a "$HOME")" = 700
        test -w "$HOME"
        test -w "$TMPDIR"
        test "${PATH%%:*}" = "$ZEROSHOT_TOOLS/bin"
        test "$HTTPS_PROXY" = http://proxy.test
        test "$NO_PROXY" = localhost
        test "$PUBLIC_MODE" = normal
        test -z "${GH_TOKEN:-}"
        test -z "${ZEROSHOT_API_KEY:-}"
        test "$SCRIPT_TOKEN" = fixture-credential
        printf '%s' "$HOME" > worker-home
        echo "credential: $SCRIPT_TOKEN" >&2
        printf null
    "#,
        false,
    )
    .await;
    assert!(
        matches!(status, TerminalResult::Succeeded { .. }),
        "{status:?}"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn root_hosted_scripts_cancel_the_child_process_tree() {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let status = run_scripts(
        r#"cat >/dev/null; sleep 90 & echo "child=$!" >&2; wait"#,
        true,
    )
    .await;
    assert!(
        matches!(status, TerminalResult::Failed { ref reason, .. } if reason.as_str() == "force_stopped"),
        "{status:?}"
    );
}

#[cfg(target_os = "linux")]
async fn run_scripts(command: &str, cancel: bool) -> TerminalResult {
    use openengine_cluster_protocol::{RunForceParams, RunLogsParams, RunStatus, RunStatusParams};
    let root = TestDirectory::new("hosted-scripts");
    let mut config = capsule_config(root.path().to_owned());
    config.script_transport = [
        ("HTTPS_PROXY".into(), "http://proxy.test".into()),
        ("NO_PROXY".into(), "localhost".into()),
    ]
    .into();
    config.forge_network = [("HTTPS_PROXY".into(), "http://private.test".into())].into();
    let factory = ProductionTargetControllerFactory::new(config);
    let controller = factory.create_controller().await.assert_value();
    let mut request = target_request(script_run(command));
    request.connections =
        serde_json::from_value(json!({"private":{"SCRIPT_TOKEN":"fixture-credential"}}))
            .assert_value();
    let run = factory
        .submit(&controller, request)
        .await
        .unwrap_or_else(|error| panic!("script admission: {}", error.message()))
        .run_id;
    let (_, mut logs) = controller
        .logs(RunLogsParams::new(run.clone()))
        .await
        .assert_value();
    tokio::time::timeout(Duration::from_secs(30), async {
        let mut witnessed = false;
        let mut messages = Vec::new();
        while let Some(log) = logs.recv().await.assert_value() {
            let message = log.record.message.as_str();
            assert!(!message.contains("fixture-credential"));
            messages.push(message.to_owned());
            if cancel && let Some(pid) = message.strip_prefix("child=") {
                let pid = pid.parse::<u32>().assert_value();
                let child = std::path::PathBuf::from(format!("/proc/{pid}"));
                assert!(child.exists());
                controller
                    .force(RunForceParams::new(run.clone()))
                    .await
                    .assert_value();
                assert!(!child.exists());
                witnessed = true;
            } else if !cancel && message.contains("credential:") {
                witnessed = true;
            }
        }
        controller.wait_runtime_settled(&run).await;
        let status = controller
            .status(RunStatusParams::new(run))
            .await
            .assert_value()
            .status;
        assert!(witnessed, "{status:?} {messages:?}");
        let RunStatus::Finished {
            terminal_result, ..
        } = status
        else {
            panic!("script did not settle: {status:?}");
        };
        terminal_result
    })
    .await
    .assert_value()
}
