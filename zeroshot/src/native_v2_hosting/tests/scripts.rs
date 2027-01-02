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
#[tokio::test]
async fn registered_native_scripts_checkpoint_replay_and_reject_a_second_attempt() {
    use openengine_cluster_protocol::{RunCheckpointsParams, RunStatusParams, RunStatus};
    let root = TestDirectory::new("registered-native");
    let mut config = capsule_config(root.path().to_owned());
    config.run_sizes = Some(host_run_sizes());
    let factory = ProductionTargetControllerFactory::new(config.clone()).registered(false);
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
fn registered_targets_reject_suspending_nodes_before_allocation() {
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
            let refusal = factory
                .prepare_submission_files(&mut request)
                .assert_error();
            assert!(refusal.message().contains("wait or request nodes"));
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
async fn registered_native_handoff_keeps_workspace_across_restart_and_claims_once() {
    use crate::native_v2_candidate::test_support::allocation_request;
    use crate::native_v2_hosting::allocator::NativeAllocator;
    use crate::native_v2_platform::{RetainedAllocationRequest, RetainedWorkspaceReservation};
    use crate::native_v2_supervisor::checkpoints::CheckpointRestoreSelection;

    let root = TestDirectory::new("registered-continuation");
    let config = capsule_config(prepare_storage_root(root.path()).assert_value());
    let mut request = target_request(script_run("true"));
    let mut runtime = serde_json::to_value(&request.submission.runtime).assert_value();
    runtime["nodes"]["work"]["connections"] = json!({});
    request.submission.runtime = serde_json::from_value(runtime).assert_value();
    request.submission.runtime.workspace_checkpoints = false;
    request.submission.environment = Some(
        serde_json::from_value(json!({"startup": "printf x >> startup-count"})).assert_value(),
    );
    let mut admitted = admit(request.submission).await;
    let source = &request.run_id;
    let next = RunId::new(uuid::Uuid::now_v7().to_string());
    let other = RunId::new(uuid::Uuid::now_v7().to_string());
    let host = capsule_allocator(config.clone()).assert_value();
    let before = host.run_path(source);
    let after = host.run_path(&next);
    let native = NativeAllocator::new(host);
    let capsule = native
        .allocate(allocation_request(source, &admitted, None))
        .await
        .assert_value();
    fs::write(before.join("runtime/temporary"), "scratch").assert_value();
    fs::write(before.join("workspace/keep"), "kept").assert_value();
    capsule
        .cleanup
        .destroy_or_confirm_absent(RunRuntimeExit::Suspended)
        .await
        .assert_value();
    assert!(!before.join("runtime").exists());
    drop(capsule);
    drop(native);

    let native = NativeAllocator::new(capsule_allocator(config).assert_value());
    assert!(native.workspace_recovery(source).await.recoverable);
    let selection = CheckpointRestoreSelection::Continue;
    for (run_id, accepted) in [(&next, true), (&other, false)] {
        let claim = native
            .reserve_retained_workspace(RetainedWorkspaceReservation {
                source_run_id: source,
                run_id,
                selection: &selection,
                restore_workspace: false,
            })
            .await;
        assert_eq!(claim.is_ok(), accepted);
    }
    assert!(!before.exists());
    assert_eq!(
        native.committed_recovery(source).await.successor_run_id,
        Some(next.clone())
    );
    admitted.public_run_id = Some(source.clone());
    let preparation = allocation_request(&next, &admitted, None).preparation;
    let capsule = native
        .allocate_from_retained(RetainedAllocationRequest {
            run_id: &next,
            source_run_id: source,
            admitted: &admitted,
            preparation,
            selection,
            restore_workspace: false,
            github_token: None,
            git_credentials: None,
            commit_identity: None,
            commit_co_author: None,
        })
        .await
        .assert_value();
    assert_eq!(
        fs::read_to_string(after.join("workspace/keep")).assert_value(),
        "kept"
    );
    assert_eq!(
        fs::read_to_string(after.join("workspace/startup-count")).assert_value(),
        "x"
    );
    assert_eq!(
        fs::metadata(&after).assert_value().permissions().mode() & 0o777,
        0o700
    );
    capsule
        .cleanup
        .destroy_or_confirm_absent(RunRuntimeExit::Completed)
        .await
        .assert_value();
    assert!(!after.exists());
}
