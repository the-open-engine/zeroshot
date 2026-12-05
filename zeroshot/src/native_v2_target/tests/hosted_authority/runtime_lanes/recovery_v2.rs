use super::*;
use crate::native_v2_target::TargetRegistry;
use crate::native_v2_target::{
    NativeV2TargetConnector,
    tests::fixtures::{FakeDialer, MemoryRegistry},
};
use zeroshot_engine::native_v2_cli::{
    NeverDetach, execute_native_v2_cli, oecp::NamedTargetCliBackend, parse_native_v2_args,
};

fn discovery(origin: &str, kind: Option<&str>) -> Value {
    let mut wire: Value =
        serde_json::from_str(&include_str!("hosted-recovery-v1.json").replace("ORIGIN", origin))
            .unwrap();
    if let Some(kind) = kind {
        wire["extensions"]["hosted_workspace_recovery"]["kind"] = json!(kind);
        if kind == "openengine.hosted-workspace-recovery/v2" {
            wire["extensions"]["workspace_preservation"] =
                json!({"kind":"openengine.workspace-preservation/v1"});
        }
    } else {
        wire["extensions"]
            .as_object_mut()
            .unwrap()
            .remove("hosted_workspace_recovery");
    }
    wire
}

async fn cli(origin: &str, args: &[&str]) -> Result<Value, String> {
    let root = temp_root();
    let (record, authority) = authenticated_authority(&root, origin).await;
    let registry = MemoryRegistry::default();
    registry.insert(record).unwrap();
    let backend = NamedTargetCliBackend::new(NativeV2TargetConnector::new(
        registry,
        authority,
        FakeDialer::default(),
    ));
    let command = parse_native_v2_args(
        args.iter()
            .chain([&"--target", &"prod"])
            .map(std::ffi::OsString::from),
    )
    .unwrap();
    let mut receipt = Vec::new();
    execute_native_v2_cli(command, &backend, &mut NeverDetach, &mut receipt)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::from_slice(&receipt).map_err(|e| e.to_string())
}

fn receipt() -> String {
    json!({"runId":"logical", "currentPartId":"private-next", "resumedFromPartId":"private-before"})
        .to_string()
}

#[tokio::test]
async fn frozen_v1_refuses_unavailable_recovery_choices_before_mutation() {
    for key in [false, true] {
        let target = RecordingTarget::spawn(move |request, origin, tokens| match (request.method.as_str(), request.path.as_str()) {
            DISCOVERY => ("200 OK", discovery(origin, Some("openengine.hosted-workspace-recovery/v1")).to_string()),
            ("GET", "/native-v2/runs/logical") => ("200 OK", json!({
                "runId":"logical","partId":"private-before","currentPartId":"private-before","title":"Legacy", "size":"medium", "atCursor":"v2:1",
                "workspaceRecovery":{"recoverable":true},"status":{"phase":"finished","terminalResult":{"status":"failed","reason":"worker_failed"}}
            }).to_string()),
            ("POST", "/native-v2/runs/logical/resume") => ("200 OK", receipt()),
            _ => hosted_response(request, origin, tokens, false),
        }).await;
        let result = if key {
            cli(
                &target.origin,
                &["resume", "logical", "--restart", "--operation-key", "retry"],
            )
            .await
        } else {
            cli(&target.origin, &["resume", "logical", "--restart"]).await
        };
        let requests = target.stop();
        if key {
            assert!(
                result
                    .unwrap_err()
                    .contains("requires hosted workspace recovery v2")
            );
            assert!(
                requests
                    .iter()
                    .all(|r| !r.path.starts_with("/native-v2/runs/"))
            );
        } else {
            assert!(
                result
                    .unwrap_err()
                    .contains("cannot preserve the current workspace")
            );
            assert!(requests.iter().all(|r| !r.path.ends_with("/resume")));
        }
    }
}

#[tokio::test]
async fn v2_without_workspace_preservation_continues_suspensions_and_refuses_failed_runs() {
    let paused = json!({"phase":"suspended","reason":"command","node":"work","createdAt":1000});
    let due = json!({"phase":"suspended","reason":"wait","node":"pause","createdAt":1000,"wait":{"dueAt":2000}});
    let failed =
        json!({"phase":"finished","terminalResult":{"status":"failed","reason":"worker_failed"}});
    for (status, continues) in [(paused, true), (due, true), (failed, false)] {
        // The CLI and the Python bridge, which always supplies a retained operation key.
        for sdk in [false, true] {
            let status = status.clone();
            let target = RecordingTarget::spawn(move |request, origin, tokens| match (request.method.as_str(), request.path.as_str()) {
                DISCOVERY => {
                    // A host on an engine older than openengine.workspace-preservation/v1.
                    let mut wire = discovery(origin, Some("openengine.hosted-workspace-recovery/v2"));
                    wire["extensions"].as_object_mut().unwrap().remove("workspace_preservation");
                    ("200 OK", wire.to_string())
                }
                ("GET", "/native-v2/runs/logical") => ("200 OK", json!({
                    "runId":"logical","partId":"private-before","currentPartId":"private-before","title":"Older host", "size":"medium", "atCursor":"v2:1",
                    "workspaceRecovery":{"recoverable":true},"status":status
                }).to_string()),
                ("POST", "/native-v2/runs/logical/resume") => ("200 OK", receipt()),
                _ => hosted_response(request, origin, tokens, false),
            }).await;
            let mut args = vec!["resume", "logical"];
            if sdk {
                args.extend(["--api-require-operation-key", "--operation-key", "retained"]);
            }
            let result = cli(&target.origin, &args).await;
            let posts: Vec<Value> = target
                .stop()
                .iter()
                .filter(|r| r.path.ends_with("/resume"))
                .map(|r| serde_json::from_str(&r.body).unwrap())
                .collect();
            if continues {
                assert_eq!(result.unwrap()["runId"], "logical");
                assert_eq!(posts.len(), 1);
                // The unadvertised field is never sent, and status never becomes a pin.
                for field in ["discardWorkspaceChanges", "from", "partId"] {
                    assert!(posts[0].get(field).is_none(), "{}", posts[0]);
                }
            } else {
                assert!(
                    result
                        .unwrap_err()
                        .contains("cannot preserve the current workspace")
                );
                assert!(posts.is_empty(), "an older host would restore files");
            }
        }
    }
}

#[tokio::test]
async fn v2_without_workspace_preservation_repeats_an_accepted_continuation_by_its_key() {
    let phase = Arc::new(Mutex::new("suspended"));
    let reported = phase.clone();
    let target = RecordingTarget::spawn(move |request, origin, tokens| match (request.method.as_str(), request.path.as_str()) {
        DISCOVERY => {
            let mut wire = discovery(origin, Some("openengine.hosted-workspace-recovery/v2"));
            wire["extensions"].as_object_mut().unwrap().remove("workspace_preservation");
            ("200 OK", wire.to_string())
        }
        ("GET", "/native-v2/runs/logical") => {
            let status = match *reported.lock().unwrap() {
                "suspended" => json!({"phase":"suspended","reason":"command","node":"work","createdAt":1000}),
                "running" => json!({"phase":"running","activeExecutions":[]}),
                _ => json!({"phase":"finished","terminalResult":{"status":"failed","reason":"worker_failed"}}),
            };
            ("200 OK", json!({
                "runId":"logical","partId":"private-before","currentPartId":"private-before","title":"Older host", "size":"medium", "atCursor":"v2:1",
                "workspaceRecovery":{"recoverable":true},"status":status
            }).to_string())
        }
        ("POST", "/native-v2/runs/logical/resume") => ("200 OK", receipt()),
        _ => hosted_response(request, origin, tokens, false),
    }).await;
    let args = ["resume", "logical", "--operation-key", "retained"];
    assert_eq!(
        cli(&target.origin, &args).await.unwrap()["runId"],
        "logical"
    );
    // The reply was lost and the accepted continuation is running: the same request is sent
    // again, so the host can return the receipt it stored for the key.
    *phase.lock().unwrap() = "running";
    assert_eq!(
        cli(&target.origin, &args).await.unwrap()["runId"],
        "logical"
    );
    // Without a retained key nothing could be a repeat, and a running run needs no recovery.
    let fresh = cli(&target.origin, &["resume", "logical"])
        .await
        .unwrap_err();
    assert!(fresh.contains("no recovery was submitted"), "{fresh}");
    // Once the run has failed, an older host would restore files for a key it does not know.
    *phase.lock().unwrap() = "failed";
    let refused = cli(&target.origin, &args).await.unwrap_err();
    assert!(
        refused.contains("this request was not sent") && refused.contains("read its status"),
        "{refused}"
    );
    let posts: Vec<Value> = target
        .stop()
        .iter()
        .filter(|r| r.path.ends_with("/resume"))
        .map(|r| serde_json::from_str(&r.body).unwrap())
        .collect();
    assert_eq!(posts.len(), 2);
    assert_eq!(posts[0], posts[1]);
    assert!(
        posts[0].get("discardWorkspaceChanges").is_none(),
        "{}",
        posts[0]
    );
}

#[tokio::test]
async fn v2_replay_after_lost_rewind_response_preserves_later_progress_and_stale_pin() {
    let accepted = Arc::new(Mutex::new(
        std::collections::BTreeMap::<String, Value>::new(),
    ));
    let surviving = Arc::new(Mutex::new(vec!["C1", "C2", "C3"]));
    let receipts = accepted.clone();
    let points = surviving.clone();
    let target = RecordingTarget::spawn(move |request, origin, tokens| match (request.method.as_str(), request.path.as_str()) {
        DISCOVERY => ("200 OK", discovery(origin, Some("openengine.hosted-workspace-recovery/v2")).to_string()),
        ("POST", "/native-v2/runs/logical/resume") => {
            let body: Value = serde_json::from_str(&request.body).unwrap();
            let mut expected = json!({"discardWorkspaceChanges":false,"runId":"logical", "operationKey":body["operationKey"], "from":{"kind":"checkpoint","checkpointId":"C1"}});
            if body["operationKey"] == "lost-reply" { expected["partId"] = json!("private-before"); }
            assert_eq!(body, expected);
            let key = body["operationKey"].as_str().unwrap().to_owned();
            let mut receipts = receipts.lock().unwrap();
            if let Some(original) = receipts.get(&key) {
                assert_eq!(original, &body);
                return ("200 OK", receipt());
            }
            points.lock().unwrap().truncate(1);
            receipts.insert(key, body);
            if receipts.len() == 1 { ("", String::new()) } else { ("200 OK", receipt()) }
        }
        _ => hosted_response(request, origin, tokens, false),
    }).await;
    let args = [
        "resume",
        "logical",
        "--part",
        "private-before",
        "--from-checkpoint",
        "C1",
        "--operation-key",
        "lost-reply",
    ];
    assert!(cli(&target.origin, &args).await.is_err());
    surviving.lock().unwrap().push("C4");
    // A new connector/process has no observed head or in-memory receipt cache.
    assert_eq!(
        cli(&target.origin, &args).await.unwrap()["runId"],
        "logical"
    );
    assert_eq!(*surviving.lock().unwrap(), ["C1", "C4"]);
    cli(
        &target.origin,
        &[
            "resume",
            "logical",
            "--from-checkpoint",
            "C1",
            "--operation-key",
            "intentional-rewind",
        ],
    )
    .await
    .unwrap();
    assert_eq!(*surviving.lock().unwrap(), ["C1"]);
    assert_eq!(accepted.lock().unwrap().len(), 2);
    let requests = target.stop();
    assert!(
        requests
            .iter()
            .all(|r| r.method != "GET" || !r.path.contains("/runs/")),
        "v2 must not resolve or pin the physical head"
    );
}

#[tokio::test]
async fn v2_defaults_answers_optional_pins_and_malformed_receipts_never_downgrade() {
    for invalid_receipt in [
        None,
        Some("{}"),
        Some(r#"["logical","private-new","private-old"]"#),
        Some(
            r#"{"runId":"other","runId":"logical","currentPartId":"private-new","resumedFromPartId":"private-old"}"#,
        ),
    ] {
        let target = RecordingTarget::spawn(move |request, origin, tokens| {
            match (request.method.as_str(), request.path.as_str()) {
                DISCOVERY => (
                    "200 OK",
                    discovery(origin, Some("openengine.hosted-workspace-recovery/v2")).to_string(),
                ),
                ("POST", "/native-v2/runs/logical/resume") => (
                    "200 OK",
                    invalid_receipt.map_or_else(receipt, str::to_owned),
                ),
                ("POST", "/native-v2/runs/logical/checkpoints") => (
                    "200 OK",
                    json!({"runId":"logical","checkpoints":[]}).to_string(),
                ),
                _ => hosted_response(request, origin, tokens, false),
            }
        })
        .await;
        let root = temp_root();
        let file = root.path("answer.json");
        std::fs::write(
            &file,
            r#"{"signals":{"decision":"yes"},"output":{"value":"accepted"}}"#,
        )
        .unwrap();
        for args in [
            vec!["resume", "logical"],
            vec!["resume", "logical", "--restart", "--operation-key", "root"],
            vec![
                "answer",
                "logical",
                "--request-id",
                "question",
                "--input",
                file.to_str().unwrap(),
            ],
            vec![
                "answer",
                "logical",
                "--part",
                "explicit-pin",
                "--request-id",
                "question",
                "--input",
                file.to_str().unwrap(),
            ],
        ] {
            assert_eq!(
                cli(&target.origin, &args).await.is_err(),
                invalid_receipt.is_some()
            );
        }
        assert_eq!(
            cli(&target.origin, &["checkpoints", "logical"])
                .await
                .unwrap(),
            json!({"runId":"logical","checkpoints":[]})
        );
        let requests = target.stop();
        let posts: Vec<Value> = requests
            .iter()
            .filter(|r| r.path.ends_with("/resume"))
            .map(|r| serde_json::from_str(&r.body).unwrap())
            .collect();
        assert_eq!(posts.len(), 4);
        assert!(posts[0]["operationKey"].as_str().is_some());
        assert!(posts[0].get("from").is_none());
        assert_eq!(posts[1]["from"], json!({"kind":"restart"}));
        assert_eq!(
            posts[2],
            json!({"discardWorkspaceChanges":false,"runId":"logical","from":{"kind":"answer","requestId":"question","signals":{"decision":"yes"},"output":{"value":"accepted"}}})
        );
        assert_eq!(posts[3]["partId"], "explicit-pin");
        for body in &posts {
            assert!(body.get("successorPartId").is_none());
        }
        assert!(
            requests
                .iter()
                .all(|r| r.method != "GET" || !r.path.contains("/runs/"))
        );
    }
}

#[tokio::test]
async fn sdk_v2_requires_a_retained_operation_key_before_status_or_write() {
    let target = RecordingTarget::spawn(move |request, origin, tokens| {
        if (request.method.as_str(), request.path.as_str()) == DISCOVERY {
            (
                "200 OK",
                discovery(origin, Some("openengine.hosted-workspace-recovery/v2")).to_string(),
            )
        } else {
            hosted_response(request, origin, tokens, false)
        }
    })
    .await;
    for selector in [vec![], vec!["--from-checkpoint", "C1"], vec!["--restart"]] {
        let mut args = vec!["resume", "logical", "--api-require-operation-key"];
        args.extend(selector);
        assert!(
            cli(&target.origin, &args)
                .await
                .unwrap_err()
                .contains("requires operation_key")
        );
    }
    assert!(target.stop().iter().all(|r| !r.path.contains("/runs/")));
}

#[tokio::test]
async fn v2_checkpoint_receipt_requires_an_object_envelope() {
    let target = RecordingTarget::spawn(move |request, origin, tokens| {
        match (request.method.as_str(), request.path.as_str()) {
            DISCOVERY => (
                "200 OK",
                discovery(origin, Some("openengine.hosted-workspace-recovery/v2")).to_string(),
            ),
            ("POST", "/native-v2/runs/logical/checkpoints") => {
                ("200 OK", r#"["logical",[]]"#.into())
            }
            _ => hosted_response(request, origin, tokens, false),
        }
    })
    .await;
    assert!(
        cli(&target.origin, &["checkpoints", "logical"])
            .await
            .is_err()
    );
    let requests = target.stop();
    assert_eq!(
        requests
            .iter()
            .filter(|r| r.path.ends_with("/checkpoints"))
            .count(),
        1
    );
    assert!(
        requests
            .iter()
            .all(|r| r.method != "GET" || !r.path.contains("/runs/"))
    );
}

#[tokio::test]
async fn unknown_and_missing_recovery_capabilities_refuse_before_status_or_mutation() {
    for kind in [None, Some("openengine.hosted-workspace-recovery/v99")] {
        let target = RecordingTarget::spawn(move |request, origin, tokens| {
            if (request.method.as_str(), request.path.as_str()) == DISCOVERY {
                ("200 OK", discovery(origin, kind).to_string())
            } else {
                hosted_response(request, origin, tokens, false)
            }
        })
        .await;
        assert!(
            cli(&target.origin, &["resume", "logical"])
                .await
                .unwrap_err()
                .contains("supported hosted workspace recovery")
        );
        assert!(target.stop().iter().all(|r| !r.path.contains("/runs/")));
    }
}

#[tokio::test]
async fn sdk_observed_guard_is_dropped_only_after_v2_discovery() {
    for v2 in [false, true] {
        let target = RecordingTarget::spawn(move |request, origin, tokens| match (request.method.as_str(), request.path.as_str()) {
            DISCOVERY => ("200 OK", discovery(origin, Some(if v2 {
                "openengine.hosted-workspace-recovery/v2"
            } else {
                "openengine.hosted-workspace-recovery/v1"
            })).to_string()),
            ("GET", path) if path.starts_with("/native-v2/runs/logical") => ("200 OK", json!({
                "runId":"logical","partId":"new-head","currentPartId":"new-head","title":"Legacy", "size":"medium", "atCursor":"v2:1",
                "workspaceRecovery":{"recoverable":true},"status":{"phase":"finished","terminalResult":{"status":"failed","reason":"worker_failed"}}
            }).to_string()),
            ("POST", "/native-v2/runs/logical/resume") => ("200 OK", receipt()),
            _ => hosted_response(request, origin, tokens, false),
        }).await;
        let result = cli(
            &target.origin,
            &[
                "resume",
                "logical",
                "--restart",
                "--api-observed-part",
                "observed-head",
            ],
        )
        .await;
        let requests = target.stop();
        if v2 {
            assert_eq!(result.unwrap()["runId"], "logical");
            let posts: Vec<Value> = requests
                .iter()
                .filter(|r| r.path.ends_with("/resume"))
                .map(|r| serde_json::from_str(&r.body).unwrap())
                .collect();
            assert_eq!(posts.len(), 1);
            assert!(posts[0].get("partId").is_none());
            assert!(
                requests
                    .iter()
                    .all(|r| r.method != "GET" || !r.path.contains("/runs/"))
            );
        } else {
            assert!(result.unwrap_err().contains("current run part is new-head"));
            assert!(requests.iter().all(|r| !r.path.ends_with("/resume")));
        }
    }
}
