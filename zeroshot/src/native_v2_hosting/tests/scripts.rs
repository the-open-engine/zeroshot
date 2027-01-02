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

#[cfg(target_os = "linux")]
fn registered_factory(
    root: &TestDirectory,
) -> (ProductionHostingConfig, ProductionTargetControllerFactory) {
    let mut config = capsule_config(root.path().to_owned());
    config.run_sizes = Some(host_run_sizes());
    let factory = ProductionTargetControllerFactory::new(config.clone()).registered(false);
    (config, factory)
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn registered_native_scripts_checkpoint_replay_and_reject_a_second_attempt() {
    use openengine_cluster_protocol::{RunCheckpointsParams, RunStatusParams, RunStatus};
    let root = TestDirectory::new("registered-native");
    let (config, factory) = registered_factory(&root);
    let controller = factory.create_controller().await.assert_value();
    let mut request = target_request(script_run(
        r#"set -eu
        test "$SCRIPT_TOKEN" = fixture-credential
        printf '%s' 'first-worker' > worker-home
        sleep 0.5
        printf null
    "#,
    ));
    request.connections =
        serde_json::from_value(json!({"private":{"SCRIPT_TOKEN":"fixture-credential"}}))
            .assert_value();
    if !factory.supports_workspace_checkpoints() {
        let error = factory.submit(&controller, request).await.assert_error();
        assert!(error.message().contains("Restic"));
        assert!(controller.list().await.assert_value().is_empty());
        return;
    }
    let receipt = factory
        .submit(&controller, request.clone())
        .await
        .assert_value();
    let mut other = request.clone();
    other.run_id = RunId::new(uuid::Uuid::now_v7().to_string());
    other.submission.submission_key =
        openengine_cluster_protocol::IdempotencyKey::new("another-attempt").assert_value();
    let busy = factory.submit(&controller, other).await.assert_error();
    assert_eq!(busy.kind(), TargetAuthorityErrorKind::Busy);
    // Losing a reply must not depend on continued availability of transient credentials.
    request.connections.clear();
    let replay = factory
        .submit(&controller, request.clone())
        .await
        .assert_value();
    assert_eq!(replay.run_id, receipt.run_id);
    tokio::time::timeout(Duration::from_secs(45), async {
        controller.wait_runtime_settled(&receipt.run_id).await;
        let status = controller
            .status(RunStatusParams::new(receipt.run_id.clone()))
            .await
            .assert_value();
        assert!(
            matches!(
                status.status,
                RunStatus::Finished {
                    terminal_result: TerminalResult::Succeeded { .. },
                    ..
                }
            ),
            "{status:?}"
        );
    })
    .await
    .assert_value();
    drop(controller);
    let factory = ProductionTargetControllerFactory::new(config).registered(false);
    let reopened = factory.create_controller().await.assert_value();
    let replay = factory.submit(&reopened, request).await.assert_value();
    assert_eq!(replay.run_id, receipt.run_id);
    assert_eq!(reopened.list().await.assert_value().len(), 1);
    let checkpoints = reopened
        .checkpoints(RunCheckpointsParams::new(replay.run_id))
        .await
        .assert_value();
    // The supervisor collects a successful run's recovery state at completion.
    assert!(checkpoints.checkpoints.is_empty());

    let mut failure = target_request(script_run("exit 1"));
    failure.run_id = RunId::new(uuid::Uuid::now_v7().to_string());
    failure.submission.submission_key =
        openengine_cluster_protocol::IdempotencyKey::new("failed-attempt").assert_value();
    failure.connections =
        serde_json::from_value(json!({"private":{"SCRIPT_TOKEN":"fixture-credential"}}))
            .assert_value();
    let failed = factory.submit(&reopened, failure).await.assert_value();
    tokio::time::timeout(
        Duration::from_secs(45),
        reopened.wait_runtime_settled(&failed.run_id),
    )
    .await
    .assert_value();
    let checkpoints = reopened
        .checkpoints(RunCheckpointsParams::new(failed.run_id))
        .await
        .assert_value();
    assert!(!checkpoints.checkpoints.is_empty());
}

#[test]
fn registered_native_login_preserves_authored_provider_bindings() {
    let factory = ProductionTargetControllerFactory::new(ProductionHostingConfig::default())
        .registered(false);
    for fields in [
        BTreeSet::new(),
        BTreeSet::from([environment_name("OPENAI_API_KEY")]),
    ] {
        let implicit = fields.is_empty();
        let plan = runtime(fields);
        let binding = plan.nodes().values().next().assert_value();
        assert_eq!(
            crate::native_v2_cli::image_login_compatible(binding, &plan.lane()),
            implicit
        );
        let mut image = plan.clone();
        select_image_login(&mut image).assert_value();
        assert_eq!(image != plan, implicit);
        let mut request = target_request(submission(
            plan.clone(),
            &"a".repeat(40),
            "native-admission",
        ));
        factory
            .prepare_submission_files(&mut request)
            .assert_value();
        assert_eq!(request.submission.runtime, plan);
    }
}

#[test]
fn registered_targets_require_checkpoints_for_suspending_nodes() {
    for worker in [
        crate::native_v2_wait::WAIT_WORKER_REF,
        crate::native_v2_request::ASK_WORKER_REF,
        crate::native_v2_request::inbox::INBOX_WORKER_REF,
    ] {
        let mut request = target_request(script_run("true"));
        let mut graph = serde_json::to_value(&request.submission.graph).assert_value();
        graph["root"]["children"][1]["worker"] = json!(worker);
        request.submission.graph = serde_json::from_value(graph).assert_value();
        for contained in [false, true] {
            let factory =
                ProductionTargetControllerFactory::new(ProductionHostingConfig::default())
                    .registered(contained);
            request.submission.runtime.workspace_checkpoints = false;
            let refusal = factory
                .prepare_submission_files(&mut request)
                .assert_error();
            assert!(refusal.message().contains("require workspace checkpoints"));
            request.submission.runtime.workspace_checkpoints = true;
            if factory.supports_workspace_checkpoints() {
                factory
                    .prepare_submission_files(&mut request)
                    .assert_value();
            }
        }
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn registered_native_workspace_seeds_and_filepath_inputs_are_available_before_startup() {
    use crate::native_v2_files::{FileAccess, FileReplaceRequest};
    use openengine_cluster_protocol::{
        FileAddress, FilePath, FileScope, FileSelection, IdempotencyKey, PayloadType, RunStatus,
        RunStatusParams,
    };

    let root = TestDirectory::new("registered-files");
    let mut config = capsule_config(root.path().to_owned());
    config.run_sizes = Some(host_run_sizes());
    let files = crate::native_v2_cli::files::workspace_files(&config.storage_root).assert_value();
    let mut request = target_request(script_run(
        r#"set -eu
        cat >/dev/null
        test ! -d .git
        test "$(cat report.txt)" = seed
        test "$(cat startup-read)" = input
        printf recorded > worker-home
        printf null"#,
    ));
    request.submission.runtime.workspace_checkpoints = false;
    request.submission.environment = Some(
        serde_json::from_value(json!({
            "startup": r#"set -eu
        test "$(cat report.txt)" = seed
        find "$ZEROSHOT_INPUTS" -type f -exec cat {} \; > startup-read"#
        }))
        .assert_value(),
    );
    request.connections =
        serde_json::from_value(json!({"private":{"SCRIPT_TOKEN":"fixture-credential"}}))
            .assert_value();
    let upload = |name: &str, data: &str| {
        let source = root.child(data);
        fs::write(&source, data).assert_value();
        let mut bytes = Vec::new();
        crate::native_v2_files::pack(&source, &mut bytes).assert_value();
        let address = FileAddress {
            scope: FileScope::Org,
            path: FilePath::new(name).assert_value(),
        };
        files
            .host
            .replace(
                &FileAccess {
                    target: &files.target,
                    identity: &files.identity,
                },
                &FileReplaceRequest {
                    address: address.clone(),
                    operation: IdempotencyKey::new(data).assert_value(),
                },
                &mut std::io::Cursor::new(bytes),
            )
            .assert_value();
        FileSelection {
            address,
            member: FilePath::new("").assert_value(),
        }
    };
    let seed = upload("library/report.txt", "seed");
    let input = upload(
        &format!(
            ".zeroshot-staging/{}/0/accepted-input",
            request.run_id.as_str()
        ),
        "input",
    );
    request
        .submission
        .workspace
        .as_mut()
        .assert_value()
        .seeds
        .push(seed.clone());
    let graph = &mut request.submission.graph;
    graph.initial_input = PayloadType::Filepath;
    if let openengine_cluster_protocol::GraphNode::Seq(root) = &mut graph.root {
        root.state = graph.initial_input.clone();
    }
    request.submission.initial_input = json!({"kind": "target", "selection": input});
    config.workspace_files = Some(files.clone());
    let factory = ProductionTargetControllerFactory::new(config).registered(false);
    let controller = factory.create_controller().await.assert_value();
    // A failed proxy bootstrap must not pin inputs or consume the workspace key.
    let mut blocked = request.clone();
    blocked.upstream_proxy = Some(openengine_cluster_protocol::UpstreamProxy {
        cli: None,
        grant: String::new(),
        hosts: vec!["docs.example".into()],
        mcp: None,
    });
    let failure = factory.submit(&controller, blocked).await.assert_error();
    assert!(
        failure
            .message()
            .contains("upstream credential proxy unavailable")
    );
    let catalog: serde_json::Value =
        serde_json::from_slice(&fs::read(root.child("files/catalog.json")).assert_value())
            .assert_value();
    assert_eq!(catalog["pins"], json!({}));
    let receipt = factory
        .submit(&controller, request)
        .await
        .unwrap_or_else(|error| panic!("{}", error.message()));
    tokio::time::timeout(
        Duration::from_secs(45),
        controller.wait_runtime_settled(&receipt.run_id),
    )
    .await
    .assert_value();
    let status = controller
        .status(RunStatusParams::new(receipt.run_id))
        .await
        .assert_value();
    assert!(
        matches!(
            status.status,
            RunStatus::Finished {
                terminal_result: TerminalResult::Succeeded { .. },
                ..
            }
        ),
        "{status:?}"
    );
    let access = FileAccess {
        target: &files.target,
        identity: &files.identity,
    };
    files.host.list_members(&access, &seed).assert_value();
    assert!(files.host.list_members(&access, &input).is_err());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn registered_native_inbox_survives_restart_and_reuses_exact_workspace() {
    use crate::native_v2_request::inbox;
    use openengine_cluster_protocol::{
        RegisteredDecision, RegisteredRecovery as Command, RegisteredRecoveryReply as Reply,
        RunResumeParams, RunStatus, RunStatusParams,
    };
    let root = TestDirectory::new("registered-native-inbox");
    let (config, factory) = registered_factory(&root);
    if !factory.supports_workspace_checkpoints() {
        return;
    }
    let mut request = target_request(script_run(
        r#"set -eu
        test "$(cat)" = null
        test ! -f worker-home
        printf 'first-worker' > worker-home
        printf null"#,
    ));
    let hooks = root.child("hook-order");
    request.submission.environment = Some(
        serde_json::from_value(json!({
            "variables": {"HOOK_LOG": hooks},
            "setup": "echo setup >> \"$HOOK_LOG\"",
            "startup": "echo startup >> \"$HOOK_LOG\"",
            "teardown": "echo teardown >> \"$HOOK_LOG\""
        }))
        .unwrap(),
    );
    let mut graph = serde_json::to_value(&request.submission.graph).unwrap();
    graph["root"]["children"].as_array_mut().unwrap().insert(1,json!({
        "kind":"verifier","name":"inbox","worker":inbox::INBOX_WORKER_REF,
        "input":inbox::input_schema().unwrap(),"output":inbox::output_schema().unwrap(),
        "signals":inbox::signal_labels().unwrap(),"diagnostic":crate::native_v2_wait::diagnostic_schema().unwrap(),
        "inputBindings":[],"writeBindings":[],"attempts":1
    }));
    request.submission.graph = serde_json::from_value(graph).unwrap();
    let mut runtime = serde_json::to_value(&request.submission.runtime).unwrap();
    runtime["nodes"]["inbox"] = json!({"kind":"request"});
    request.submission.runtime = serde_json::from_value(runtime).unwrap();
    request.connections =
        serde_json::from_value(json!({"private":{"SCRIPT_TOKEN":"fixture-credential"}})).unwrap();
    let run = request.run_id.clone();
    let observe = || Command::Workflow {
        run_id: run.clone(),
        part: run.clone(),
    };
    let before = tokio::time::timeout(Duration::from_secs(45), async {
        let controller = factory.create_controller().await.unwrap();
        factory.submit(&controller, request).await.unwrap();
        loop {
            let Reply::Workflow(state) = controller.registered_command(observe()).await.unwrap()
            else {
                panic!()
            };
            if state.parked {
                return state;
            }
            if let Some(entry) = state.entry {
                controller
                    .registered_command(Command::Stamp {
                        run_id: run.clone(),
                        part: run.clone(),
                        entry,
                        entered_at: crate::native_v2_runner::current_timestamp(),
                    })
                    .await
                    .unwrap();
            }
            let status = controller
                .status(RunStatusParams::new(run.clone()))
                .await
                .unwrap();
            assert!(
                !matches!(status.status, RunStatus::Finished { .. }),
                "{status:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let attempt = "setup\nstartup\nteardown\n";
    assert_eq!(fs::read_to_string(&hooks).unwrap(), attempt);
    drop(factory);
    let reopened = ProductionTargetControllerFactory::new(config)
        .registered(false)
        .create_controller()
        .await
        .unwrap();
    assert_eq!(
        reopened.registered_command(observe()).await.unwrap(),
        Reply::Workflow(before.clone())
    );
    let successor = RunId::new(uuid::Uuid::now_v7().to_string());
    let mut params = RunResumeParams::new(run.clone());
    params.if_revision = Some(before.cursor);
    params.connections =
        serde_json::from_value(json!({"private":{"SCRIPT_TOKEN":"renewed"}})).unwrap();
    let frontier = before.inbox.unwrap();
    let decision = RegisteredDecision {
        sequence: 1,
        resolution: None,
        revoked: false,
        inbox: Some(json!({
            "acceptedCut":frontier["ledgerCut"],"outcomes":[{"occurrenceId":frontier["activeHolds"][0]["occurrenceId"],"status":"timeout"}]
        })),
    };
    let reply = reopened
        .registered_command(Command::Wake {
            previous: run.clone(),
            successor: successor.clone(),
            params: Box::new(params),
            upstream_proxy: None,
            decisions: vec![decision],
        })
        .await
        .unwrap();
    assert_eq!(
        reply,
        Reply::Accepted {
            successor: successor.clone()
        }
    );
    reopened
        .registered_command(Command::Activate {
            run_id: run,
            part: successor.clone(),
        })
        .await
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(45),
        reopened.wait_runtime_settled(&successor),
    )
    .await
    .unwrap();
    assert_eq!(fs::read_to_string(hooks).unwrap(), attempt.repeat(2));
    let status = reopened
        .status(RunStatusParams::new(successor))
        .await
        .unwrap();
    assert!(
        matches!(
            status.status,
            RunStatus::Finished {
                terminal_result: TerminalResult::Succeeded { .. },
                ..
            }
        ),
        "{status:?}"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn registered_native_two_slots_keep_workspaces_and_cancellation_separate() {
    use openengine_cluster_protocol::{IdempotencyKey, RunForceParams, RunStatus, RunStatusParams};
    let root = TestDirectory::new("registered-native-slots");
    let (_, factory) = registered_factory(&root);
    let mut policy = factory.target_policy.clone();
    policy.max_concurrent_runs = Some(2);
    let factory = factory.with_target_policy(policy);
    let controller = factory.create_controller().await.assert_value();
    let request = |key: &str| {
        let mut request = target_request(script_run(
            r#"set -eu
            cat >/dev/null
            test ! -e worker-home
            printf '%s' "$SCRIPT_TOKEN" > worker-home
            pwd > "../../../ready-$SCRIPT_TOKEN"
            timeout=600
            while [ ! -f ../../../release ]; do
                timeout=$((timeout - 1))
                test "$timeout" -gt 0
                sleep 0.05
            done
            test "$(cat worker-home)" = "$SCRIPT_TOKEN"
            printf null"#,
        ));
        request.run_id = RunId::new(uuid::Uuid::now_v7().to_string());
        request.submission.submission_key = IdempotencyKey::new(key).assert_value();
        request.submission.runtime.workspace_checkpoints = false;
        request.submission.environment = None;
        request.connections =
            serde_json::from_value(json!({"private":{"SCRIPT_TOKEN":key}})).assert_value();
        request
    };
    let first = request("first");
    let second = request("second");
    let third = request("third");
    let first_run = factory
        .submit(&controller, first.clone())
        .await
        .assert_value();
    let (second_result, third_result) = tokio::join!(
        factory.submit(&controller, second.clone()),
        factory.submit(&controller, third.clone()),
    );
    let (sibling, queued, busy) = match (second_result, third_result) {
        (Ok(run), Err(error)) => (run, third, error),
        (Err(error), Ok(run)) => (run, second, error),
        other => panic!("expected exactly one free slot, got {other:?}"),
    };
    assert_eq!(busy.kind(), TargetAuthorityErrorKind::Busy);
    let mut replay = first.clone();
    replay.connections.clear();
    assert_eq!(
        factory
            .submit(&controller, replay)
            .await
            .assert_value()
            .run_id,
        first_run.run_id
    );
    let mut conflict = first;
    conflict.submission.title =
        openengine_cluster_protocol::RunTitle::new("Changed").assert_value();
    assert_eq!(
        factory
            .submit(&controller, conflict)
            .await
            .assert_error()
            .kind(),
        TargetAuthorityErrorKind::Conflict
    );
    assert_eq!(controller.list().await.assert_value().len(), 2);
    tokio::time::timeout(Duration::from_secs(30), async {
        let sibling_ready = if queued.submission.submission_key.as_str() == "third" {
            "ready-second"
        } else {
            "ready-third"
        };
        while !root.child("ready-first").exists() || !root.child(sibling_ready).exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_ne!(root.read("ready-first"), root.read(sibling_ready));
        controller
            .force(RunForceParams::new(first_run.run_id))
            .await
            .assert_value();
        let next = factory.submit(&controller, queued).await.assert_value();
        root.write("release", "go");
        for run in [sibling.run_id, next.run_id] {
            controller.wait_runtime_settled(&run).await;
            let status = controller
                .status(RunStatusParams::new(run))
                .await
                .assert_value();
            assert!(
                matches!(
                    status.status,
                    RunStatus::Finished {
                        terminal_result: TerminalResult::Succeeded { .. },
                        ..
                    }
                ),
                "{status:?}"
            );
        }
    })
    .await
    .assert_value();
}
