#![cfg(unix)]

use super::*;
use openengine_cluster_protocol::{EnvironmentVariableName, PayloadType};
use openengine_cluster_testkit::fixture::python3_script;
use serde_json::{Value, json};
use crate::native_v2_candidate::test_support::{NodeRequestFixture, TestDirectory};
use crate::native_v2_runner::{NodeRole, NodeResponseContract};

async fn invocation(
    adapter: &ScriptAdapter,
    command: Vec<String>,
    input: Value,
) -> DriverInvocation {
    let binding = serde_json::from_value(json!({
        "kind": "script", "command": command, "connections": {"fixture": ["SCRIPT_TOKEN"]}
    }))
    .unwrap();
    let request = NodeRequestFixture {
        run_id: "script-test",
        node: "script",
        node_instance: 1,
        execution: 1,
        worker: "test.script@1",
        instructions: "unused",
        input,
        binding,
        environment: BTreeMap::from([(
            EnvironmentVariableName::new("SCRIPT_TOKEN").unwrap(),
            "private-script-fixture-key".to_owned(),
        )]),
    }
    .into_request();
    let mut node = request.invocation;
    node.instructions = None;
    let session = adapter.open(&node, &request.environment).await.unwrap();
    DriverInvocation {
        file_roots: Vec::new(),
        dispatch: Default::default(),
        host_context: None,
        node,
        role: NodeRole::Worker,
        response: NodeResponseContract::Worker {
            output: serde_json::from_value::<PayloadType>(json!({
                "kind": "record", "fields": {"result": {"type": {"kind":"string"}, "required":true}}
            }))
            .unwrap(),
        },
        environment: request.environment,
        session,
        provider_session_slot: crate::native_v2_contract::NodeInstanceId::new(1).unwrap(),
        provider_home_slot: crate::native_v2_contract::NodeInstanceId::new(1).unwrap(),
        auxiliary: false,
    }
}

async fn prepared(directory: &TestDirectory, source: &str) -> (ScriptAdapter, DriverInvocation) {
    let executable = directory.write_executable(
        "worker",
        &python3_script(&format!(
            "#!/usr/bin/env python3\nimport sys\nsys.stdin.read()\n{source}"
        )),
    );
    let adapter = ScriptAdapter::new(directory.path().to_owned(), None);
    let request = invocation(
        &adapter,
        vec![executable.to_string_lossy().into_owned()],
        json!({}),
    )
    .await;
    (adapter, request)
}

async fn run_script(
    adapter: &ScriptAdapter,
    invocation: DriverInvocation,
) -> (WorkerOutcome, crate::native_v2_runner::DurableOutput) {
    let (_cancel, control, durable) =
        crate::native_v2_runner::test_support::control_with_capacity(16);
    (adapter.run(invocation, control).await.unwrap(), durable)
}

fn verifier(mut invocation: DriverInvocation) -> DriverInvocation {
    let NodeResponseContract::Worker { output } = invocation.response else {
        panic!("expected worker fixture")
    };
    invocation.role = NodeRole::Verifier;
    invocation.response = NodeResponseContract::Verifier {
        output,
        signals: serde_json::from_value(json!({"status":["ready","logged_out"]})).unwrap(),
        diagnostic: PayloadType::Null,
    };
    invocation
}

#[tokio::test]
async fn script_verifier_returns_declared_signals_and_successful_timing() {
    let directory = TestDirectory::new("script-verifier");
    let (adapter, invocation) = prepared(&directory,
        "import os\nassert os.environ['ZEROSHOT_NODE_KIND'] == 'verifier'\nprint('{\"output\":{\"result\":\"ok\"},\"signals\":{\"status\":\"logged_out\"},\"diagnostic\":null}')\n").await;
    let (outcome, mut durable) = run_script(&adapter, verifier(invocation)).await;
    let WorkerOutcome::Verifier {
        output,
        signals,
        diagnostic,
        ..
    } = outcome
    else {
        panic!("expected verifier success: {outcome:?}")
    };
    assert_eq!(output, json!({"result":"ok"}));
    assert_eq!(
        serde_json::to_value(signals).unwrap(),
        json!({"status":"logged_out"})
    );
    assert_eq!(diagnostic, Value::Null);
    let report = durable.recv_output().await.unwrap();
    assert_eq!(report.stream, LiveOutputStream::System);
    assert_eq!(
        report.diagnostic,
        Some(openengine_cluster_protocol::FailureDiagnosticKind::Verifier)
    );
    assert_eq!(
        serde_json::from_str::<Value>(&report.text).unwrap(),
        json!({"signals":{"status":"logged_out"},"diagnostic":null})
    );
    let timing: Value = serde_json::from_str(&durable.recv_output().await.unwrap().text).unwrap();
    assert_eq!(timing["event"], "script_timing");
    assert_eq!(timing["succeeded"], true);
}

#[tokio::test]
async fn script_verifier_logs_redact_resolved_credentials_without_changing_results() {
    let secret = "private-script-\"quoted\nline\\secret";
    for padding in [0, openengine_cluster_protocol::MAX_LOG_MESSAGE_BYTES] {
        let directory = TestDirectory::new("script-verifier-secret");
        let (adapter, invocation) = prepared(&directory, &format!(
            "import json, os\nprint(json.dumps({{'output':{{'result':'ok'}},'signals':{{'status':'logged_out'}},'diagnostic':'x' * {padding} + os.environ['SCRIPT_TOKEN'] + ': login required'}}))\n"
        )).await;
        let mut invocation = verifier(invocation);
        let NodeResponseContract::Verifier { diagnostic, .. } = &mut invocation.response else {
            panic!("expected verifier fixture")
        };
        *diagnostic = PayloadType::String;
        invocation.environment = ResolvedEnvironment::exact(
            &invocation.node.binding,
            BTreeMap::from([(
                EnvironmentVariableName::new("SCRIPT_TOKEN").unwrap(),
                secret.to_owned(),
            )]),
        )
        .unwrap();
        let (outcome, mut durable) = run_script(&adapter, invocation).await;
        let WorkerOutcome::Verifier { diagnostic, .. } = outcome else {
            panic!("expected verifier success")
        };
        assert_eq!(
            diagnostic,
            format!("{}{secret}: login required", "x".repeat(padding))
        );
        let report = durable.recv_output().await.unwrap();
        assert_eq!(
            report.diagnostic,
            Some(openengine_cluster_protocol::FailureDiagnosticKind::Verifier)
        );
        assert!(report.text.len() <= openengine_cluster_protocol::MAX_LOG_MESSAGE_BYTES);
        assert!(!report.text.contains("private-script-"));
        assert!(!report.text.contains("quoted"));
        assert!(!report.text.contains("line"));
        if padding == 0 {
            assert_eq!(
                serde_json::from_str::<Value>(&report.text).unwrap(),
                json!({"signals":{"status":"logged_out"},"diagnostic":"[REDACTED]: login required"})
            );
        } else {
            assert!(report.text.contains("[middle truncated]"));
        }
    }
}

#[tokio::test]
async fn malformed_verifier_diagnostics_redact_escaped_credentials_before_truncation() {
    for secret in [
        "parser-secret-ordinary".to_owned(),
        "parser-secret-\"quoted\nline\\tail\r\t\u{8}\u{c}".to_owned(),
        "parser-secret-\"quoted\nline\\tail\r\t\u{8}\u{c}".repeat(400),
    ] {
        for (response, reports_value) in [
            ("os.environ['SCRIPT_TOKEN']", false),
            (
                "{'output':{'result':'ok'},'signals':os.environ['SCRIPT_TOKEN'],'diagnostic':None}",
                true,
            ),
        ] {
            let directory = TestDirectory::new("script-malformed-secret");
            let (adapter, invocation) = prepared(
                &directory,
                &format!("import json, os\nprint(json.dumps({response}))\n"),
            )
            .await;
            let mut invocation = verifier(invocation);
            invocation.environment = ResolvedEnvironment::exact(
                &invocation.node.binding,
                BTreeMap::from([(
                    EnvironmentVariableName::new("SCRIPT_TOKEN").unwrap(),
                    secret.clone(),
                )]),
            )
            .unwrap();
            let (outcome, mut durable) = run_script(&adapter, invocation).await;
            assert!(matches!(
                outcome,
                WorkerOutcome::Error {
                    code: WorkerErrorCode::Malformed,
                    ..
                }
            ));
            let diagnostic = durable.recv_output().await.unwrap();
            assert_eq!(diagnostic.stream, LiveOutputStream::Error);
            assert!(diagnostic.text.contains("violates declared schema"));
            assert_eq!(diagnostic.text.contains("[REDACTED]"), reports_value);
            assert!(!diagnostic.text.contains("parser-secret-"));
            assert!(!diagnostic.text.contains("quoted"));
            assert!(!diagnostic.text.contains("tail"));
            assert!(diagnostic.text.len() <= 8 * 1024);
        }
    }
}

#[tokio::test]
async fn script_verifier_rejects_malformed_results_and_preserves_crashes() {
    let valid = json!({"output":{"result":"ok"},"signals":{"status":"ready"},"diagnostic":null});
    let mut invalid = vec![
        json!(null),
        json!({"response":valid}),
        json!([valid]),
        json!([valid["output"], valid["signals"], valid["diagnostic"]]),
    ];
    for field in ["output", "signals", "diagnostic"] {
        let mut value = valid.clone();
        value.as_object_mut().unwrap().remove(field);
        invalid.push(value);
    }
    for (field, replacement) in [
        ("extra", json!(null)),
        ("signals", json!({})),
        ("signals", json!({"status":"ready","extra":"ready"})),
        ("signals", json!({"status":"unknown"})),
        ("signals", json!({"status":42})),
        ("output", json!({"result":42})),
        ("diagnostic", json!("wrong type")),
    ] {
        let mut value = valid.clone();
        value[field] = replacement;
        invalid.push(value);
    }
    let mut cases = invalid
        .into_iter()
        .map(|value| {
            (
                format!("print({:?})\n", value.to_string()),
                WorkerErrorCode::Malformed,
            )
        })
        .collect::<Vec<_>>();
    cases.extend([
        ("print('not json')\n".to_owned(), WorkerErrorCode::Malformed),
        (
            format!("print({:?})\nsys.exit(7)\n", valid.to_string()),
            WorkerErrorCode::Crash,
        ),
    ]);
    for (source, expected) in cases {
        let directory = TestDirectory::new("script-verifier-invalid");
        let (adapter, invocation) = prepared(&directory, &source).await;
        let (outcome, _durable) = run_script(&adapter, verifier(invocation)).await;
        assert!(
            matches!(outcome, WorkerOutcome::Error { code, .. } if code == expected),
            "{source}: {outcome:?}"
        );
    }
}

#[tokio::test]
async fn script_exchanges_large_json_preserves_literal_arguments_and_redacts_stderr() {
    let directory = TestDirectory::new("script-json");
    let executable = directory.write_executable("worker", &python3_script(
        "#!/usr/bin/env python3\nimport json, os, sys\npayload = json.load(sys.stdin)\nassert os.environ['ZEROSHOT_NODE_NAME'] == 'script'\nassert os.environ['ZEROSHOT_NODE_KIND'] == 'step'\nassert os.environ['ZEROSHOT_NODE_ATTEMPT'] == '1'\nprint(os.environ['SCRIPT_TOKEN'], file=sys.stderr)\nprint(json.dumps({'result': payload['text'] + sys.argv[1]}))\n"
    ));
    let adapter = ScriptAdapter::new(directory.path().to_owned(), None);
    let literal = "$(touch must-not-exist); literal argument";
    let data = "x".repeat(512 * 1024);
    let mut invocation = invocation(
        &adapter,
        vec![
            executable.to_string_lossy().into_owned(),
            literal.to_owned(),
        ],
        json!({"text":data}),
    )
    .await;
    invocation.environment = invocation.environment.with_variables(&BTreeMap::from([(
        EnvironmentVariableName::new("PREFIX").unwrap(),
        "private-script-".to_owned(),
    )]));
    let (result, mut durable) = run_script(&adapter, invocation).await;
    let WorkerOutcome::Verified { output, .. } = result else {
        panic!("expected script success")
    };
    assert_eq!(output["result"], format!("{data}{literal}"));
    assert!(!directory.child("must-not-exist").exists());
    assert_eq!(
        durable.recv_usage().await.unwrap(),
        Some(crate::native_v2_contract::TokenUsageDelta {
            input_tokens: Default::default(),
            output_tokens: Default::default(),
            cache_read_input_tokens: Some(Default::default()),
            cache_creation_input_tokens: Some(Default::default()),
        })
    );
    let log = durable.recv_output().await.unwrap();
    assert!(!log.text.contains("private-script-fixture-key"));
    assert!(!log.text.contains("fixture-key"));
    assert!(log.text.contains("[REDACTED]"));
}

#[tokio::test]
async fn script_usage_preserves_agent_cache_totals_in_the_run_ledger() {
    use openengine_cluster_protocol::{IdempotencyKey, Sha256Digest, TokenCount, TokenUsage};
    use crate::native_v2_contract::TokenUsageDelta;
    use crate::native_v2_runner::test_support::{admitted, node_started, request};
    use crate::v2_run_ledger::{CreateRun, RunLedger, sqlite::SqliteRunLedger};

    let directory = TestDirectory::new("script-usage");
    let (adapter, invocation) = prepared(&directory, "print('{\"result\":\"ok\"}')\n").await;
    let script_reference = invocation.node.reference.clone();
    let run_id = script_reference.run_id.clone();
    let (outcome, mut durable) = run_script(&adapter, invocation).await;
    assert!(matches!(outcome, WorkerOutcome::Verified { .. }));
    let script_usage = durable.recv_usage().await.unwrap();
    let agent_reference = request(run_id.as_str(), "worker", (2, 2))
        .invocation
        .reference;
    let agent_usage = TokenUsageDelta {
        input_tokens: TokenCount::new(13).unwrap(),
        output_tokens: TokenCount::new(5).unwrap(),
        cache_read_input_tokens: Some(TokenCount::new(8).unwrap()),
        cache_creation_input_tokens: Some(TokenCount::new(3).unwrap()),
    };
    let ledger = SqliteRunLedger::open_in_memory().unwrap();
    ledger
        .create_or_get(CreateRun {
            run_id: run_id.clone(),
            submission_key: IdempotencyKey::new("script-usage").unwrap(),
            submission_digest: Sha256Digest::new("a".repeat(64)).unwrap(),
            admitted: admitted(),
        })
        .await
        .unwrap();
    let stored = ledger
        .append(
            &run_id,
            vec![
                RunEvent::RunStarted,
                node_started(&agent_reference, Value::Null),
                RunEvent::TokenUsageObserved {
                    execution: agent_reference.execution,
                    usage: Some(agent_usage),
                },
                RunEvent::NodeCompleted {
                    completion: NodeCompletion {
                        reference: agent_reference,
                        outcome: WorkerOutcome::Verified {
                            output: Value::Null,
                            artifacts: vec![],
                        },
                    },
                },
                node_started(&script_reference, json!({})),
                RunEvent::TokenUsageObserved {
                    execution: script_reference.execution,
                    usage: script_usage,
                },
                RunEvent::NodeCompleted {
                    completion: NodeCompletion {
                        reference: script_reference,
                        outcome,
                    },
                },
            ],
        )
        .await
        .unwrap();
    assert_eq!(
        stored.snapshot.token_usage,
        Some(TokenUsage {
            input_tokens: agent_usage.input_tokens,
            output_tokens: agent_usage.output_tokens,
            cache_read_input_tokens: agent_usage.cache_read_input_tokens,
            cache_creation_input_tokens: agent_usage.cache_creation_input_tokens,
            complete: true,
        })
    );
}

#[tokio::test]
async fn invalid_json_wrong_schema_nonzero_exit_and_oversized_output_fail() {
    for (label, source, expected) in [
        ("json", "print('not JSON')\n", WorkerErrorCode::Malformed),
        (
            "schema",
            "print('{\"result\":42}')\n",
            WorkerErrorCode::Malformed,
        ),
        (
            "exit",
            "import sys\nprint('{\"result\":\"ok\"}')\nsys.exit(7)\n",
            WorkerErrorCode::Crash,
        ),
        (
            "size",
            "print('x' * (8 * 1024 * 1024 + 1))\n",
            WorkerErrorCode::Malformed,
        ),
    ] {
        let directory = TestDirectory::new(label);
        let (adapter, invocation) = prepared(&directory, source).await;
        let (result, _durable) = run_script(&adapter, invocation).await;
        assert!(
            matches!(result, WorkerOutcome::Error { code, .. } if code == expected),
            "{label}: {result:?}"
        );
        result.validate().unwrap();
    }
}

#[tokio::test]
async fn cancellation_settles_the_owned_script_process() {
    use std::time::Duration;
    for is_verifier in [false, true] {
        let directory = TestDirectory::new("script-cancel");
        let (adapter, invocation) = prepared(
            &directory,
            "import pathlib, time\npathlib.Path('started').write_text('ready')\ntime.sleep(60)\n",
        )
        .await;
        let invocation = if is_verifier {
            verifier(invocation)
        } else {
            invocation
        };
        let (cancel, control, _durable) =
            crate::native_v2_runner::test_support::control_with_capacity(16);
        let task = tokio::spawn(async move { adapter.run(invocation, control).await });
        tokio::time::timeout(Duration::from_secs(5), async {
            while !directory.child("started").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        cancel.send(true).unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(10), task)
                .await
                .unwrap()
                .unwrap(),
            Err(NodeRunnerError::Cancelled)
        ));
    }
}

#[tokio::test]
async fn truncated_stderr_cannot_publish_a_credential_fragment() {
    let directory = TestDirectory::new("script-truncated-secret");
    let (adapter, invocation) = prepared(&directory,
        "import os\nprint(os.environ['SCRIPT_TOKEN'] + 'x' * (64 * 1024 - 8), file=sys.stderr)\nprint('{\"result\":\"ok\"}')\n").await;
    let (outcome, mut durable) = run_script(&adapter, invocation).await;
    assert!(matches!(outcome, WorkerOutcome::Verified { .. }));
    let diagnostic = durable.recv_output().await.unwrap();
    assert!(diagnostic.text.contains("diagnostics omitted"));
    assert!(!diagnostic.text.contains("ture-key"));
    assert!(!diagnostic.text.contains("xxxxxxxx"));
}

#[tokio::test]
async fn transfer_errors_drain_pending_stderr_once_before_returning() {
    use std::time::Duration;
    for mode in ["stdin", "stdout", "closed-stderr"] {
        let directory = TestDirectory::new("script-transfer-stderr");
        let source = format!(
            r#"#!/usr/bin/env python3
import os,sys
if {mode:?} == 'closed-stderr': os.close(2)
else:
    sys.stderr.write('{{"event":"progress"}}\nstartup-error '+os.environ['SCRIPT_TOKEN']+'\ntrailing-diagnostic')
    sys.stderr.flush()
if {mode:?} == 'stdin':
    os.close(0)
    sys.exit(1)
sys.stdin.read()
sys.stdout.buffer.write(b'x' * (8 * 1024 * 1024 + 1))
"#
        );
        let executable = directory.write_executable("worker", &python3_script(&source));
        let adapter = ScriptAdapter::new(directory.path().to_owned(), None);
        let invocation = invocation(
            &adapter,
            vec![executable.to_string_lossy().into_owned()],
            json!({"data":"x".repeat(256 * 1024)}),
        )
        .await;
        let input = serde_json::to_vec(&invocation.node.input).unwrap();
        let (_cancel, control, mut durable) =
            crate::native_v2_runner::test_support::control_with_capacity(1);
        let specification = adapter.specification(&invocation, &control).await.unwrap();
        let task =
            tokio::spawn(
                async move { run_process(specification, &input, &invocation, &control).await },
            );
        // Hold the consumer while the child rejects input or exceeds stdout's limit. The
        // pending stderr frame must survive that failure, including its normal-EOF suffix.
        tokio::time::sleep(Duration::from_secs(2)).await;
        let mut records = Vec::new();
        while let Ok(record) = tokio::time::timeout(Duration::from_secs(10), durable.recv_output())
            .await
            .unwrap()
        {
            records.push((record.stream, record.text));
        }
        let output = task.await.unwrap().unwrap();
        let (code, message) = output.transfer.unwrap_err();
        assert!(output.process.cleanup.proves_tree_empty());
        assert_eq!(
            (code, message),
            if mode == "stdin" {
                (
                    WorkerErrorCode::Crash,
                    "script stdin did not accept complete JSON input",
                )
            } else {
                (WorkerErrorCode::Malformed, "script output exceeds 8 MiB")
            }
        );
        assert_eq!(
            records,
            if mode == "closed-stderr" {
                vec![]
            } else {
                vec![
                    (
                        LiveOutputStream::Output,
                        "{\"event\":\"progress\"}".to_owned(),
                    ),
                    (
                        LiveOutputStream::Error,
                        "startup-error [REDACTED]".to_owned(),
                    ),
                    (LiveOutputStream::Error, "trailing-diagnostic".to_owned()),
                ]
            },
            "{mode}"
        );
    }
}

#[tokio::test]
async fn stderr_frames_fragmented_utf8_and_discards_whole_oversized_lines() {
    use crate::v2_run_ledger::MAX_SAFE_LOG_BYTES;
    let (_cancel, control, mut durable) =
        crate::native_v2_runner::test_support::control_with_capacity(16);
    let mut lines = stderr::StderrLines::new(&stderr_environment(&[]));
    for byte in "é🙂\n".as_bytes() {
        lines.push(&[*byte], &control).await.unwrap();
    }
    lines
        .push(&vec![b'x'; MAX_SAFE_LOG_BYTES], &control)
        .await
        .unwrap();
    lines.push(b"\n", &control).await.unwrap();
    for suffix in [b"\n".as_slice(), b"".as_slice()] {
        lines
            .push(&vec![b's'; MAX_SAFE_LOG_BYTES], &control)
            .await
            .unwrap();
        lines.push(b"secret-fragment", &control).await.unwrap();
        lines.push(suffix, &control).await.unwrap();
    }
    // This last oversized line is terminated by EOF, not a newline.
    lines.publish(&control).await.unwrap();
    assert_eq!(durable.recv_output().await.unwrap().text, "é🙂");
    assert_eq!(
        durable.recv_output().await.unwrap().text,
        "x".repeat(MAX_SAFE_LOG_BYTES)
    );
    for _ in 0..2 {
        assert_eq!(
            durable.recv_output().await.unwrap().text,
            "script stderr line exceeded 16 KiB (diagnostics omitted)"
        );
    }
    // A fresh framer also preserves trailing partial lines and bounds lossy UTF-8 expansion.
    let mut lines = stderr::StderrLines::new(&stderr_environment(&[]));
    lines
        .push(&vec![0xff; MAX_SAFE_LOG_BYTES], &control)
        .await
        .unwrap();
    lines.publish(&control).await.unwrap();
    let text = durable.recv_output().await.unwrap().text;
    assert!(text.len() <= MAX_SAFE_LOG_BYTES);
    assert!(text.contains("[middle truncated]"));
}

#[tokio::test]
async fn stderr_routes_only_redacted_top_level_progress_and_action_objects() {
    let (_cancel, control, mut durable) =
        crate::native_v2_runner::test_support::control_with_capacity(16);
    let mut lines = stderr::StderrLines::new(&stderr_environment(&[]));
    for (line, stream) in [
        (r#"{"event":"progress"}"#, LiveOutputStream::Output),
        (r#"{"event":"action"}"#, LiveOutputStream::Output),
        (r#"{"event":"other"}"#, LiveOutputStream::Error),
        (r#"[{"event":"progress"}]"#, LiveOutputStream::Error),
        (r#"{"nested":{"event":"action"}}"#, LiveOutputStream::Error),
        (r#"{"event":"progress""#, LiveOutputStream::Error),
        ("plain text", LiveOutputStream::Error),
        ("", LiveOutputStream::Error),
    ] {
        lines
            .push(format!("{line}\n").as_bytes(), &control)
            .await
            .unwrap();
        let output = durable.recv_output().await.unwrap();
        assert_eq!(output.stream, stream, "{line}");
        assert_eq!(output.text, line);
    }
}

#[tokio::test]
async fn script_stderr_streams_before_exit_for_steps_and_verifiers() {
    use std::time::Duration;
    for is_verifier in [false, true] {
        let directory = TestDirectory::new("script-live");
        let result = if is_verifier {
            r#"{"output":{"result":"ok"},"signals":{"status":"ready"},"diagnostic":null}"#
        } else {
            r#"{"result":"ok"}"#
        };
        let (adapter, invocation) = prepared(&directory, &format!(
            "import pathlib,time\nprint('live-progress',file=sys.stderr,flush=True)\nwhile not pathlib.Path('release').exists(): time.sleep(0.01)\nsys.stderr.write('trailing-partial')\nprint('{result}')\n"
        )).await;
        let invocation = if is_verifier {
            verifier(invocation)
        } else {
            invocation
        };
        let (cancel, control, mut durable) =
            crate::native_v2_runner::test_support::control_with_capacity(16);
        let task = tokio::spawn(async move { adapter.run(invocation, control).await });
        let live = tokio::time::timeout(Duration::from_secs(10), durable.recv_output()).await;
        // Always unblock the process before asserting the before-exit observation.
        let still_running = !task.is_finished();
        std::fs::write(directory.child("release"), "ready").unwrap();
        if live.is_err() {
            cancel.send(true).unwrap();
        }
        let outcome = tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(live.unwrap().unwrap().text, "live-progress");
        assert!(still_running);
        assert!(outcome.unwrap().error_code().is_none());
        assert_eq!(
            durable.recv_output().await.unwrap().text,
            "trailing-partial"
        );
    }
}

#[tokio::test]
async fn script_stderr_redacts_multiline_overlapping_and_escaped_credentials() {
    use openengine_cluster_protocol::EnvironmentVariableName as Name;
    let directory = TestDirectory::new("script-live-redaction");
    let (adapter, mut invocation) = prepared(&directory,
        "import os,json\na=os.environ['SCRIPT_TOKEN']\nb=os.environ['SCRIPT_OTHER']\nfor text in [a+'\\n',json.dumps(a)+'\\n',a[:5]+b+'\\n']:\n for byte in text.encode():\n  os.write(2,bytes([byte]))\nprint('{\"result\":\"ok\"}')\n"
    ).await;
    invocation.node.binding = serde_json::from_value(json!({
        "kind":"script","command":[directory.child("worker")],
        "connections":{"fixture":["SCRIPT_TOKEN","SCRIPT_OTHER"]}
    }))
    .unwrap();
    let secret = "left-private\"\\\nright-private\r\t\u{8}\u{c}";
    invocation.environment = ResolvedEnvironment::exact(
        &invocation.node.binding,
        BTreeMap::from([
            (Name::new("SCRIPT_TOKEN").unwrap(), secret.to_owned()),
            (
                Name::new("SCRIPT_OTHER").unwrap(),
                "private-overlap".to_owned(),
            ),
        ]),
    )
    .unwrap();
    let (outcome, mut durable) = run_script(&adapter, invocation).await;
    assert!(outcome.error_code().is_none());
    let mut texts = Vec::new();
    while let Ok(output) = durable.recv_output().await {
        texts.push(output.text);
    }
    let text = texts.join("\n");
    for fragment in ["left-private", "right-private", "private-overlap"] {
        assert!(!text.contains(fragment), "credential leaked");
    }
    assert!(text.contains("[REDACTED]"));

    let (_cancel, control, mut durable) =
        crate::native_v2_runner::test_support::control_with_capacity(16);
    let mut lines = stderr::StderrLines::new(&stderr_environment(&[("TOKEN", secret)]));
    lines
        .push(format!("{secret:?}\n").as_bytes(), &control)
        .await
        .unwrap();
    assert_eq!(durable.recv_output().await.unwrap().text, "\"[REDACTED]\"");

    // Partial overlaps and self-overlapping occurrences are masked in the original line.
    let (_cancel, control, mut durable) =
        crate::native_v2_runner::test_support::control_with_capacity(16);
    let mut lines = stderr::StderrLines::new(&stderr_environment(&[
        ("SCRIPT_TOKEN", "ababa"),
        ("SCRIPT_OTHER", "babac"),
    ]));
    lines.push(b"abababac\n", &control).await.unwrap();
    assert_eq!(durable.recv_output().await.unwrap().text, "[REDACTED]");

    // Routing reads the redacted object, so a credential used as an event value grants no
    // structured-progress classification. Redaction expansion is bounded after masking.
    let mut lines = stderr::StderrLines::new(&stderr_environment(&[
        ("TOKEN", "progress"),
        ("SHORT", "x"),
    ]));
    lines
        .push(b"{\"event\":\"progress\"}\n", &control)
        .await
        .unwrap();
    assert_eq!(
        durable.recv_output().await.unwrap().stream,
        LiveOutputStream::Error
    );
    lines
        .push("x ".repeat(8000).as_bytes(), &control)
        .await
        .unwrap();
    lines.publish(&control).await.unwrap();
    let output = durable.recv_output().await.unwrap();
    assert!(output.text.len() <= crate::v2_run_ledger::MAX_SAFE_LOG_BYTES);
    assert!(output.text.contains("[middle truncated]"));
    assert!(!output.text.contains('x'));
}

fn stderr_environment(values: &[(&str, &str)]) -> ResolvedEnvironment {
    let names = values.iter().map(|(name, _)| *name).collect::<Vec<_>>();
    let connections = if names.is_empty() {
        json!({})
    } else {
        json!({"fixture":names})
    };
    let binding = serde_json::from_value(json!({"kind":"script","command":["unused"],
        "connections":connections}))
    .unwrap();
    ResolvedEnvironment::exact(
        &binding,
        values
            .iter()
            .map(|(name, value)| {
                (
                    EnvironmentVariableName::new(*name).unwrap(),
                    (*value).to_owned(),
                )
            })
            .collect(),
    )
    .unwrap()
}

#[tokio::test]
async fn stderr_redacts_decoded_json_keys_strings_and_multiline_pieces() {
    let unicode = "credential-é-🔐-tail";
    let multiline = "first-\"\\\nsecond-quote\"\\end";
    let environment = stderr_environment(&[
        ("UNICODE", unicode),
        ("MULTILINE", multiline),
        ("LEFT", "ababa"),
        ("RIGHT", "babac"),
        ("SLASH", "private/path"),
    ]);
    let text = json!({
        "event":"progress", "token":format!("prefix {unicode} suffix"),
        "pieces":multiline.split('\n').collect::<Vec<_>>(),
        "nested":[{(unicode):multiline.split('\n').nth(1).unwrap()}],
        "overlap":"abababac", "slash":"private/path",
    })
    .to_string()
    .replace('é', r"\u00e9")
    .replace('🔐', r"\uD83D\uDD10")
    .replace("abababac", r"ab\u0061babac")
    .replace("private/path", r"private\/path");
    let (_cancel, control, mut durable) =
        crate::native_v2_runner::test_support::control_with_capacity(16);
    let mut lines = stderr::StderrLines::new(&environment);
    lines
        .push(format!("{text}\n").as_bytes(), &control)
        .await
        .unwrap();
    let output = durable.recv_output().await.unwrap();
    assert_eq!(output.stream, LiveOutputStream::Output);
    assert_eq!(
        serde_json::from_str::<Value>(&output.text).unwrap(),
        json!({
            "event":"progress", "token":"prefix [REDACTED] suffix",
            "pieces":["[REDACTED]","[REDACTED]"],
            "nested":[{"[REDACTED]":"[REDACTED]"}],
            "overlap":"[REDACTED]", "slash":"[REDACTED]",
        })
    );

    // Event routing also uses decoded redaction. Raw credentials that include JSON syntax
    // must not prevent an independently escaped credential from being masked.
    for (environment, text, keeps_progress) in [
        (
            stderr_environment(&[("EVENT", "progress")]),
            r#"{"event":"\u0070rogress"}"#.to_owned(),
            false,
        ),
        (
            stderr_environment(&[("QUOTE", "\""), ("UNICODE", unicode)]),
            text,
            true,
        ),
        (
            stderr_environment(&[("DOCUMENT", "{\"event\":\"progress\"}")]),
            "{\"event\":\"progress\"}".to_owned(),
            false,
        ),
    ] {
        let mut lines = stderr::StderrLines::new(&environment);
        lines
            .push(format!("{text}\n").as_bytes(), &control)
            .await
            .unwrap();
        let output = durable.recv_output().await.unwrap();
        assert_eq!(output.stream, LiveOutputStream::Error);
        assert_eq!(output.text.contains("progress"), keeps_progress);
        assert!(!output.text.contains("credential-"));
    }
}

#[tokio::test]
async fn stderr_redacts_prefixed_escaped_pieces_and_deep_json_without_losing_context() {
    let unicode = "credential-é-🔐-tail";
    let multiline = "first-\"\\\nsecond-quote\"\\end\r\t\u{8}\u{c}";
    let environment = stderr_environment(&[
        ("UNICODE", unicode),
        ("MULTILINE", multiline),
        ("LEFT", "ababa"),
        ("RIGHT", "babac"),
    ]);
    let (_cancel, control, mut durable) =
        crate::native_v2_runner::test_support::control_with_capacity(32);
    let mut lines = stderr::StderrLines::new(&environment);
    for piece in std::iter::once(multiline).chain(multiline.split('\n')) {
        let debug = format!("{piece:?}");
        let json = serde_json::to_string(piece).unwrap();
        for quoted in [debug, json] {
            // Bare escaped fragments and quoted strings both occur in prefixed diagnostics.
            for escaped in [&quoted[1..quoted.len() - 1], &quoted] {
                let text = format!("diagnostic={escaped}\n");
                // A complete multiline value's debug/JSON spellings stay on one line.
                lines.push(text.as_bytes(), &control).await.unwrap();
                let output = durable.recv_output().await.unwrap();
                assert_eq!(output.stream, LiveOutputStream::Error);
                assert!(matches!(
                    output.text.as_str(),
                    "diagnostic=[REDACTED]" | "diagnostic=\"[REDACTED]\""
                ));
            }
        }
    }
    for (text, expected) in [
        (
            r"é🙂 diagnostic=credential-\u00e9-\ud83d\udd10-tail / done",
            "é🙂 diagnostic=[REDACTED] / done",
        ),
        (
            r#"malformed={"token":"credential-\u00e9-\uD83D\uDD10-tail""#,
            "malformed={\"token\":\"[REDACTED]\"",
        ),
        (r"overlap=ab\u0061babac", "overlap=[REDACTED]"),
        (
            r"invalid=\uD83D-credential-\u00e9-\ud83d\udd10-tail-\uZZZZ",
            r"invalid=\uD83D-[REDACTED]-\uZZZZ",
        ),
    ] {
        lines
            .push(format!("{text}\n").as_bytes(), &control)
            .await
            .unwrap();
        assert_eq!(durable.recv_output().await.unwrap().text, expected);
    }
    for depth in [140, 4000] {
        let start = format!("{{\"event\":\"progress\",\"value\":{}", "[".repeat(depth));
        let end = format!("{}}}", "]".repeat(depth));
        let text = format!("{start}\"credential-\\u00e9-\\ud83d\\udd10-tail\"{end}\n");
        assert!(text.len() < crate::v2_run_ledger::MAX_SAFE_LOG_BYTES);
        lines.push(text.as_bytes(), &control).await.unwrap();
        let output = durable.recv_output().await.unwrap();
        assert_eq!(output.text, format!("{start}\"[REDACTED]\"{end}"));
        assert_eq!(output.stream, LiveOutputStream::Output);
    }
}

#[tokio::test]
async fn stderr_overflow_drains_output_and_preserves_terminal_records() {
    use crate::native_v2_runner::DURABLE_OUTPUT_CAPACITY;
    use std::time::Duration;
    const { assert!(stderr::MAX_STDERR_LINES + 4 < DURABLE_OUTPUT_CAPACITY) };
    for is_verifier in [false, true] {
        let directory = TestDirectory::new("script-stderr-overflow");
        let end = if is_verifier {
            "print('{\"output\":{\"result\":\"ok\"},\"signals\":{\"status\":\"ready\"},\"diagnostic\":null}')"
        } else {
            "sys.exit(1)"
        };
        let (adapter, invocation) = prepared(&directory, &format!(
            "sys.stderr.write('x' * (16 * 1024 + 1) + '\\n')\nfor _ in range(20000): sys.stderr.write('drain-progress' * 8 + '\\n')\n{end}\n"
        )).await;
        let invocation = if is_verifier {
            verifier(invocation)
        } else {
            invocation
        };
        let (_cancel, control, mut durable) =
            crate::native_v2_runner::test_support::control_with_capacity(DURABLE_OUTPUT_CAPACITY);
        // Deliberately leave the durable queue undrained until the child finishes.
        let outcome =
            tokio::time::timeout(Duration::from_secs(20), adapter.run(invocation, control))
                .await
                .unwrap()
                .unwrap();
        assert_eq!(
            outcome.error_code(),
            if is_verifier {
                None
            } else {
                Some(WorkerErrorCode::Crash)
            }
        );
        let mut outputs = Vec::new();
        while let Ok(output) = durable.recv_output().await {
            outputs.push(output);
        }
        assert_eq!(outputs.len(), stderr::MAX_STDERR_LINES + 3);
        assert!(outputs[0].text.contains("line exceeded"));
        assert!(
            outputs[stderr::MAX_STDERR_LINES]
                .text
                .contains("live line limit exceeded")
        );
        assert!(outputs.last().unwrap().text.contains("script_timing"));
        assert_eq!(
            outputs
                .iter()
                .filter(|output| output.text.contains("live line limit exceeded"))
                .count(),
            1
        );
        assert!(
            outputs[stderr::MAX_STDERR_LINES + 1]
                .text
                .contains(if is_verifier {
                    "signals"
                } else {
                    "process failed"
                })
        );
    }
}

#[tokio::test]
async fn cancellation_stops_saturated_live_stderr_and_cleans_descendants() {
    use std::time::Duration;
    let directory = TestDirectory::new("script-stderr-cancel");
    let (adapter, invocation) = prepared(&directory,
        "import os,pathlib,subprocess\nchild=subprocess.Popen([sys.executable,'-c','import time; time.sleep(60)'])\npathlib.Path('pids.tmp').write_text(str(os.getpid())+' '+str(child.pid))\npathlib.Path('pids.tmp').replace('pids')\nwhile True: sys.stderr.write('saturated-output\\n'); sys.stderr.flush()\n"
    ).await;
    let (cancel, control, mut durable) =
        crate::native_v2_runner::test_support::control_with_capacity(1);
    let task = tokio::spawn(async move { adapter.run(invocation, control).await });
    tokio::time::timeout(Duration::from_secs(10), async {
        while !directory.child("pids").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    durable.wait_until_saturated().await;
    cancel.send(true).unwrap();
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .unwrap()
            .unwrap(),
        Err(NodeRunnerError::Cancelled)
    ));
    let pids = std::fs::read_to_string(directory.child("pids")).unwrap();
    for pid in pids
        .split_whitespace()
        .map(|pid| pid.parse::<i32>().unwrap())
    {
        assert_eq!(
            unsafe { libc::kill(pid, 0) },
            -1,
            "script descendant survived cancellation"
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }
    while let Ok(output) = durable.recv_output().await {
        assert!(!output.text.contains("saturated-output"));
    }
}

#[tokio::test]
async fn schema_diagnostics_redact_credentials_before_truncation() {
    let directory = TestDirectory::new("script-schema-secret");
    let (adapter, mut invocation) = prepared(
        &directory,
        "import json, os\nprint(json.dumps('x' * 8000 + os.environ['SCRIPT_TOKEN']))\n",
    )
    .await;
    invocation.response = NodeResponseContract::Worker {
        output: serde_json::from_value(json!({"kind":"enum", "values":["allowed"]})).unwrap(),
    };
    invocation.environment = ResolvedEnvironment::exact(
        &invocation.node.binding,
        BTreeMap::from([(
            EnvironmentVariableName::new("SCRIPT_TOKEN").unwrap(),
            "private-script-fixture-key".repeat(16),
        )]),
    )
    .unwrap();
    let (outcome, mut durable) = run_script(&adapter, invocation).await;
    assert!(matches!(
        outcome,
        WorkerOutcome::Error {
            code: WorkerErrorCode::Malformed,
            ..
        }
    ));
    let diagnostic = durable.recv_output().await.unwrap();
    assert!(diagnostic.text.contains("violates declared schema"));
    assert!(diagnostic.text.contains("[REDACTED]"));
    assert!(!diagnostic.text.contains("private-script-fixture"));
}

#[tokio::test]
async fn output_at_the_serialized_event_boundary_persists_or_becomes_malformed() {
    use openengine_cluster_protocol::{IdempotencyKey, Sha256Digest};
    use crate::native_v2_runner::test_support::{admitted, node_started};
    use crate::v2_run_ledger::{CreateRun, MAX_EVENT_BYTES, RunLedger, sqlite::SqliteRunLedger};

    for is_verifier in [false, true] {
        for excess in [0, 1, 256] {
            let directory = TestDirectory::new("script-event-size");
            let (adapter, invocation) = prepared(
                &directory,
                "import json\nprint(json.dumps({'result':'x' * 1}))\n",
            )
            .await;
            let reference = invocation.node.reference;
            let empty_event = RunEvent::NodeCompleted {
                completion: NodeCompletion {
                    reference: reference.clone(),
                    outcome: if is_verifier {
                        WorkerOutcome::Verifier {
                            output: json!({"result":""}),
                            signals: serde_json::from_value(json!({"status":"ready"})).unwrap(),
                            diagnostic: Value::Null,
                            artifacts: vec![],
                        }
                    } else {
                        WorkerOutcome::Verified {
                            output: json!({"result":""}),
                            artifacts: vec![],
                        }
                    },
                },
            };
            let envelope = serde_json::to_vec(&empty_event).unwrap().len();
            let response = if is_verifier {
                "{'output':payload,'signals':{'status':'ready'},'diagnostic':None}"
            } else {
                "payload"
            };
            let source = format!(
                "import json\npayload = {{'result':'x' * {}}}\nprint(json.dumps({response}))\n",
                MAX_EVENT_BYTES - envelope + excess,
            );
            let (_, invocation) = prepared(&directory, &source).await;
            let invocation = if is_verifier {
                verifier(invocation)
            } else {
                invocation
            };
            let (outcome, _durable) = run_script(&adapter, invocation).await;
            if excess == 0 {
                assert!(matches!(
                    outcome,
                    WorkerOutcome::Verified { .. } | WorkerOutcome::Verifier { .. }
                ));
            } else {
                assert!(matches!(
                    outcome,
                    WorkerOutcome::Error {
                        code: WorkerErrorCode::Malformed,
                        ..
                    }
                ));
            }
            let ledger = SqliteRunLedger::open_in_memory().unwrap();
            ledger
                .create_or_get(CreateRun {
                    run_id: reference.run_id.clone(),
                    submission_key: IdempotencyKey::new("script-size").unwrap(),
                    submission_digest: Sha256Digest::new("a".repeat(64)).unwrap(),
                    admitted: admitted(),
                })
                .await
                .unwrap();
            let expected = outcome.clone();
            let stored = ledger
                .append(
                    &reference.run_id,
                    vec![
                        RunEvent::RunStarted,
                        node_started(&reference, json!({})),
                        RunEvent::NodeCompleted {
                            completion: NodeCompletion {
                                reference: reference.clone(),
                                outcome,
                            },
                        },
                    ],
                )
                .await
                .unwrap();
            assert_eq!(
                stored.snapshot.executions[&reference.execution].outcome(),
                Some(&expected)
            );
        }
    }
}

async fn effect_invocation(
    adapter: &ScriptAdapter,
    executable: &std::path::Path,
    key: &str,
    payload: i32,
) -> DriverInvocation {
    let mut invocation = invocation(
        adapter,
        vec![executable.to_string_lossy().into_owned()],
        json!({"action": key, "payload": payload}),
    )
    .await;
    invocation.node.binding = serde_json::from_value(json!({
        "kind":"script", "command":[executable],
        "effect":{"namespace":"fixture.send", "keyField":"action"}
    }))
    .unwrap();
    invocation
}

#[tokio::test]
async fn script_effects_replay_confirmed_output_and_hold_an_unknown_result_across_runs() {
    let directory = TestDirectory::new("effect-worker");
    let journal = TestDirectory::new("effect-store");
    let executable = directory.write_executable("worker", &python3_script(
        "#!/usr/bin/env python3\nimport json,sys\nrequest=json.load(sys.stdin)\nwith open('calls','a') as f: f.write('called\\n')\nif request['action']=='uncertain': sys.exit(1)\nprint(json.dumps({'result':'ok'}))\n"));
    let build = || {
        ScriptAdapter::new(directory.path().to_owned(), None)
            .with_effects_root(Some(journal.path().to_owned()))
    };
    let first = build();
    let (a, b) = tokio::join!(
        effect_invocation(&first, &executable, "success", 9),
        effect_invocation(&first, &executable, "success", 9)
    );
    let (a, b) = tokio::join!(run_script(&first, a), run_script(&first, b));
    assert!(a.0.error_code().is_none() || b.0.error_code().is_none());
    let restarted = build();
    let replay = effect_invocation(&restarted, &executable, "success", 9).await;
    assert!(
        run_script(&restarted, replay)
            .await
            .0
            .error_code()
            .is_none()
    );
    let conflicting = effect_invocation(&restarted, &executable, "success", 10).await;
    assert_eq!(
        run_script(&restarted, conflicting).await.0.error_code(),
        Some(WorkerErrorCode::Refusal)
    );
    let uncertain = effect_invocation(&first, &executable, "uncertain", 9).await;
    assert_eq!(
        run_script(&first, uncertain).await.0.error_code(),
        Some(WorkerErrorCode::Crash)
    );
    let retry = effect_invocation(&restarted, &executable, "uncertain", 9).await;
    assert_eq!(
        run_script(&restarted, retry).await.0.error_code(),
        Some(WorkerErrorCode::Refusal)
    );
    assert_eq!(
        std::fs::read_to_string(directory.path().join("calls")).unwrap(),
        "called\ncalled\n"
    );
}

#[tokio::test]
async fn script_effect_stop_while_waiting_for_the_journal_never_launches_the_provider() {
    use crate::script_effects;
    let directory = TestDirectory::new("effect-cancel-worker");
    let journal = TestDirectory::new("effect-cancel-store");
    let executable = directory.write_executable("worker", "#!/bin/sh\ntouch called\n");
    let adapter = ScriptAdapter::new(directory.path().to_owned(), None)
        .with_effects_root(Some(journal.path().to_owned()));
    let request = effect_invocation(&adapter, &executable, "pending", 1).await;
    let NodeRuntimeBinding::Script {
        effect: Some(effect),
        ..
    } = &request.node.binding
    else {
        panic!("expected effect")
    };
    script_effects::reserve(Some(journal.path()), effect, &json!({"action":"seed"}))
        .await
        .unwrap();
    let db = rusqlite::Connection::open(journal.path().join("journal.sqlite3")).unwrap();
    db.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let (cancel, control, _output) =
        crate::native_v2_runner::test_support::control_with_capacity(16);
    let run = adapter.execute(&request, &control);
    tokio::pin!(run);
    tokio::select! {
        biased;
        _ = &mut run => panic!("reservation completed while the journal was locked"),
        () = std::future::ready(()) => {}
    }
    cancel.send(true).unwrap();
    db.execute_batch("COMMIT").unwrap();
    assert!(matches!(run.await, Err(NodeRunnerError::Cancelled)));
    assert!(!directory.path().join("called").exists());
    assert!(matches!(
        script_effects::reserve(Some(journal.path()), effect, &request.node.input).await,
        Err(script_effects::EffectError::Held)
    ));
}
