use super::*;

#[tokio::test]
async fn oversized_entry_refusal_diagnostics_do_not_stop_following_entries() {
    for provider in ["source.github", "source.gitlab", "source.forgejo"] {
        for status in [400, 404, 409, 410, 422, 423] {
            for length in [850, 5000] {
                let fixture = fixture(provider, Arc::new(Store::default())).await;
                fixture.status.store(status, Ordering::SeqCst);
                *fixture.message.lock().unwrap() =
                    format!("refused fixture-token {}", "x".repeat(length));
                let path = if provider == "source.gitlab" {
                    "-/issues"
                } else {
                    "issues"
                };
                let error = run(
                    &fixture.adapter,
                    json!({"issues":[
                        {"url":format!("{REPO}/{path}/9"),"comments":["refused"]},
                        {"url":REPO,"title":"following"}
                    ]}),
                )
                .await
                .unwrap_err()
                .to_string();
                assert!(
                    error.contains(&format!("entry 1: forge HTTP {status}:")),
                    "{error}"
                );
                assert!(!error.contains("forge unusable"), "{error}");
                assert!(error.contains("refused [REDACTED]"), "{error}");
                assert!(!error.contains("fixture-token"), "{error}");
                assert_eq!(error.contains("[truncated]"), length == 5000, "{error}");
                let calls = fixture.calls.lock().unwrap();
                assert_eq!(calls.len(), 2, "{provider} {status} {length}: {error}");
                assert!(calls[1].1.ends_with("/issues"));
            }
        }
    }
}

#[tokio::test]
async fn incomplete_entry_refusals_stop_even_after_diagnostic_capture_is_full() {
    for provider in ["source.github", "source.gitlab", "source.forgejo"] {
        for status in [StatusCode::FORBIDDEN, StatusCode::UNPROCESSABLE_ENTITY] {
            for length in [850, 5000] {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let origin = format!("http://{}/", listener.local_addr().unwrap());
                let calls = Arc::new(AtomicUsize::new(0));
                let requests = calls.clone();
                let server = tokio::spawn(serve_supported(listener, provider, move |_| {
                    requests.fetch_add(1, Ordering::SeqCst);
                    let body = serde_json::to_vec(&json!({"message":format!(
                        "Issue is locked fixture-token {}", "x".repeat(length)
                    )}))
                    .unwrap();
                    let declared = body.len() + 100;
                    http_fixture::Response::raw(body)
                        .status(status)
                        .content_length(declared)
                }));
                let mut adapter = adapter(provider, Arc::new(Store::default()));
                adapter.api = adapter.api.with_test_endpoint(&origin);
                let path = if provider == "source.gitlab" {
                    "-/issues"
                } else {
                    "issues"
                };
                let error = run(
                    &adapter,
                    json!({"issues":[
                        {"url":format!("{REPO}/{path}/9"),"comments":["refused"]},
                        {"url":REPO,"title":"following"}
                    ]}),
                )
                .await
                .unwrap_err()
                .to_string();
                assert!(
                    error.contains("forge unusable") && error.contains("response incomplete"),
                    "{error}"
                );
                assert!(!error.contains("fixture-token"), "{error}");
                assert_eq!(
                    calls.load(Ordering::SeqCst),
                    1,
                    "{provider} {length}: {error}"
                );
                server.abort();
            }
        }
    }
}

#[tokio::test]
async fn forbidden_refusals_use_complete_protocol_before_diagnostic_truncation() {
    for provider in ["source.github", "source.gitlab", "source.forgejo"] {
        for length in [850, 5000] {
            let padding = "x".repeat(length);
            let message = if provider == "source.gitlab" {
                "403 Forbidden"
            } else {
                "Issue is locked for discussion"
            };
            let message = serde_json::to_string(message).unwrap();
            let ordinary =
                format!(r#"{{"message":{message},"padding":"{padding} fixture-token"}}"#);
            let late_message =
                format!(r#"{{"padding":"{padding} fixture-token","message":{message}}}"#);
            let late_error = format!(
                r#"{{"message":{message},"padding":"{padding}","error":"insufficient_scope"}}"#
            );
            let mut invalid_utf8 = ordinary.as_bytes().to_vec();
            invalid_utf8.push(0xff);
            for (body, stop) in [
                (ordinary.as_bytes().to_vec(), false),
                (late_message.into_bytes(), false),
                (late_error.into_bytes(), true),
                (ordinary.as_bytes()[..ordinary.len() - 1].to_vec(), true),
                (invalid_utf8, true),
            ] {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let origin = format!("http://{}/", listener.local_addr().unwrap());
                let calls = Arc::new(AtomicUsize::new(0));
                let requests = calls.clone();
                let server = tokio::spawn(serve_supported(listener, provider, move |request| {
                    requests.fetch_add(1, Ordering::SeqCst);
                    if request.uri.path().contains("/issues/9/") {
                        http_fixture::Response::raw(body.clone()).status(StatusCode::FORBIDDEN)
                    } else {
                        Json(json!({"iid":10,"number":10})).into_response()
                    }
                }));
                let mut adapter = adapter(provider, Arc::new(Store::default()));
                adapter.api = adapter.api.with_test_endpoint(&origin);
                let path = if provider == "source.gitlab" {
                    "-/issues"
                } else {
                    "issues"
                };
                let error = run(
                    &adapter,
                    json!({"issues":[
                        {"url":format!("{REPO}/{path}/9"),"comments":["refused"]},
                        {"url":REPO,"title":"following"}
                    ]}),
                )
                .await
                .unwrap_err()
                .to_string();
                assert!(error.contains("entry 1: forge HTTP 403:"), "{error}");
                assert_eq!(
                    error.contains("forge unusable"),
                    stop,
                    "{provider} {length}: {error}"
                );
                assert_eq!(
                    calls.load(Ordering::SeqCst),
                    if stop { 1 } else { 2 },
                    "{provider} {length}: {error}"
                );
                assert!(!error.contains("fixture-token"), "{error}");
                server.abort();
            }
        }
    }
}

#[tokio::test]
async fn gitlab_resource_forbidden_continues_but_authentication_and_rate_limits_stop() {
    for (provider, token, status, body, header, stop) in [
        (
            "source.gitlab",
            "fixture-token",
            403,
            json!({"message":"403 Forbidden"}),
            None,
            false,
        ),
        (
            "source.gitlab",
            "403 Forbidden",
            403,
            json!({"message":"403 Forbidden"}),
            None,
            false,
        ),
        (
            "source.gitlab",
            "message",
            403,
            json!({"message":"403 Forbidden"}),
            None,
            false,
        ),
        (
            "source.gitlab",
            "fixture-token",
            401,
            json!({"message":"401 Unauthorized"}),
            None,
            true,
        ),
        (
            "source.gitlab",
            "insufficient_scope",
            403,
            json!({"message":"403 Forbidden","error":"insufficient_scope"}),
            None,
            true,
        ),
        (
            "source.gitlab",
            "fixture-token",
            429,
            json!({"message":"403 Forbidden"}),
            None,
            true,
        ),
        (
            "source.gitlab",
            "fixture-token",
            403,
            json!({"message":"403 Forbidden"}),
            Some("retry-after"),
            true,
        ),
        (
            "source.gitlab",
            "fixture-token",
            403,
            json!({"message":"403 Forbidden"}),
            Some("ratelimit-remaining"),
            true,
        ),
        (
            "source.gitlab",
            "fixture-token",
            403,
            json!({"message":"403 Forbidden","padding":"x".repeat(5000)}),
            None,
            false,
        ),
        (
            "source.gitlab",
            "fixture-token",
            401,
            json!({"message":"fixture-token".repeat(500)}),
            None,
            true,
        ),
        (
            "source.gitlab",
            "fixture-token",
            429,
            json!({"message":"fixture-token".repeat(500)}),
            None,
            true,
        ),
        (
            "source.gitlab",
            "fixture-token",
            503,
            json!({"message":"fixture-token".repeat(500)}),
            None,
            true,
        ),
        (
            "source.gitlab",
            "fixture-token",
            422,
            json!({"message":"fixture-token".repeat(500)}),
            Some("retry-after"),
            true,
        ),
        (
            "source.gitlab",
            "fixture-token",
            422,
            json!({"message":"fixture-token".repeat(500)}),
            Some("ratelimit-remaining"),
            true,
        ),
        (
            "source.github",
            "fixture-token",
            403,
            json!({"message":"403 Forbidden"}),
            None,
            true,
        ),
        (
            "source.forgejo",
            "fixture-token",
            403,
            json!({"message":"403 Forbidden"}),
            None,
            true,
        ),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}/", listener.local_addr().unwrap());
        let calls = Arc::new(AtomicUsize::new(0));
        let requests = calls.clone();
        let server = tokio::spawn(serve_supported(listener, provider, move |request| {
            requests.fetch_add(1, Ordering::SeqCst);
            assert!(
                request
                    .headers
                    .get("private-token")
                    .or_else(|| request.headers.get("authorization"))
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .ends_with(token)
            );
            if request.uri.path().contains("/issues/9/") {
                let mut response =
                    (StatusCode::from_u16(status).unwrap(), Json(body.clone())).into_response();
                if let Some(header) = header {
                    response =
                        response.header(header, if header == "retry-after" { "1" } else { "0" });
                }
                return response;
            }
            Json(json!({"iid":10})).into_response()
        }));
        let mut adapter = adapter(provider, Arc::new(Store::default()));
        adapter.api = adapter.api.with_test_endpoint(&origin);
        let path = if provider == "source.gitlab" {
            "-/issues"
        } else {
            "issues"
        };
        let mut invocation = invocation(&adapter, json!({"issues":[{"url":format!("{REPO}/{path}/9"),"comments":["refused"]},{"url":REPO,"title":"following"}]})).await;
        invocation.environment = ResolvedEnvironment::exact(
            &invocation.node.binding,
            BTreeMap::from([(
                EnvironmentVariableName::new(adapter.api.credential_field().unwrap()).unwrap(),
                token.into(),
            )]),
        )
        .unwrap();
        let (_cancel, control, _durable) =
            crate::native_v2_runner::test_support::control_with_capacity(32);
        let error = adapter
            .run(invocation, control)
            .await
            .unwrap_err()
            .to_string();
        assert_eq!(
            error.contains("forge unusable"),
            stop,
            "{provider}: {error}"
        );
        assert_eq!(
            calls.load(Ordering::SeqCst),
            if stop { 1 } else { 2 },
            "{provider}: {error}"
        );
        assert!(!error.contains(token), "unredacted credential: {error}");
        server.abort();
    }
}

#[tokio::test]
async fn every_batch_failure_survives_durable_log_replay_with_a_bounded_summary() {
    use crate::native_v2_observability::NativeV2Observability;
    use openengine_cluster_protocol::{FailureDiagnosticKind, RunLogsParams, TerminalResult};

    let mut fixture = fixture("source.gitlab", Arc::new(Store::default())).await;
    fixture.status.store(422, Ordering::SeqCst);
    let reason = format!(
        "refusal-start {} refusal-end fixture-token",
        "x".repeat(850)
    );
    *fixture.message.lock().unwrap() = reason.clone();
    let mut entries = (1..=20).map(|index| json!({"url":format!("{REPO}/-/issues/9"),"comments":[format!("note {index}")]})).collect::<Vec<_>>();
    entries.push(json!({"url":REPO,"title":"following"}));
    let mut invocation = invocation(&fixture.adapter, json!({"issues":entries})).await;
    if let NodeRuntimeBinding::IssueDelivery { max_issues, .. } = &mut invocation.node.binding {
        *max_issues = 30;
    }
    let (_cancel, control, mut durable) =
        crate::native_v2_runner::test_support::control_with_capacity(32);
    let error = fixture
        .adapter
        .run(invocation, control)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.len() < crate::native_v2_runner::MAX_LIVE_OUTPUT_BYTES / 2);
    assert!(error.contains("middle truncated") && error.contains("see run logs"));
    assert!(!error.contains("fixture-token"));
    let mut failures = Vec::new();
    while let Ok(output) = durable.recv_output().await {
        if output.diagnostic == Some(FailureDiagnosticKind::Failure) {
            failures.push(output.text);
        }
    }
    assert_entry_failures(&failures, &reason);
    assert_eq!(fixture.calls.lock().unwrap().len(), 21);

    fixture.calls.lock().unwrap().clear();
    fixture.adapter.store = Arc::new(Store::default());
    let input = issue_input_schema().unwrap();
    let submission = serde_json::from_value(json!({
        "title":"Issue failure logs","submissionKey":"issue-supervisor",
        "graph":{"profile":"openengine.graph.full/v1","initialInput":input,
            "policy":{"policy":"policy.native-v2@1","default":"deny"},
            "root":{"kind":"seq","name":"root","state":input,"children":[
                {"kind":"verifier","name":"issues","worker":ISSUE_DELIVERY_WORKER_REF,
                 "input":input,"output":issue_result_schema().unwrap(),"signals":{},"diagnostic":{"kind":"null"},
                 "inputBindings":[{"target":["issues"],"value":{"source":"state","path":["issues"]}}],"writeBindings":[],"attempts":1},
                {"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}],"promotedStatePaths":[]}},
        "initialInput":{"issues":entries},
        "runtime":{"harness":"codex","provider":"openai","size":"medium","workspaceCheckpoints":false,
            "nodes":{"issues":{"kind":"issue_delivery","maxIssues":30,"connections":{"forge":["GITLAB_TOKEN"]}}}},
        "source":{"repository":"acme/project","branch":"main","revision":"0123456789abcdef0123456789abcdef01234567",
            "remote":{"url":format!("{REPO}.git"),"forge":forge("source.gitlab")}}
    })).unwrap();
    let (ledger, stored) = supervise_submission(&mut fixture, submission).await;
    assert!(matches!(
        stored.snapshot.terminal,
        Some(TerminalResult::Failed { .. })
    ));
    assert_eq!(fixture.calls.lock().unwrap().len(), 21);
    let (_, mut logs) = NativeV2Observability::new(ledger)
        .logs(RunLogsParams {
            part_id: None,
            run_id: stored.snapshot.run_id,
            from_cursor: None,
            execution: None,
        })
        .await
        .unwrap();
    let mut failures = Vec::new();
    let mut wrote = false;
    while let Some(record) = logs.recv().await.unwrap() {
        let message = record.record.message.as_str();
        assert!(!message.contains("fixture-token"));
        if message.starts_with("issues entry ") {
            failures.push(message.to_owned());
        }
        wrote |= message.starts_with(&format!("Issue delivery wrote {REPO}/-/issues/"));
    }
    assert!(wrote);
    assert_entry_failures(&failures, &reason);
}

fn assert_entry_failures(failures: &[String], reason: &str) {
    assert_eq!(failures.len(), 20);
    let reason = reason.replace("fixture-token", "[REDACTED]");
    for (index, message) in failures.iter().enumerate() {
        assert!(
            message.starts_with(&format!("issues entry {}: forge HTTP 422:", index + 1)),
            "{message}"
        );
        assert!(message.contains(&reason), "{message}");
    }
}
