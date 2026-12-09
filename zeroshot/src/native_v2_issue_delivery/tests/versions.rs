use super::*;

const SERVERS: [(&str, &str, &str, &str); 3] = [
    ("source.github", "installed_version", "3.22.2", "3.22.1"),
    ("source.gitlab", "version", "19.5.1-ee", "19.5.0-ee"),
    ("source.forgejo", "version", "16.0.0+gitea", "15.0.9"),
];

fn issue_input(provider: &str) -> Value {
    let route = if provider == "source.gitlab" {
        "-/issues"
    } else {
        "issues"
    };
    json!({"issues":[
        {"url":format!("{REPO}/{route}/9"),"labels":["bug"],"removeLabels":["old"],"comments":["note"],"close":true},
        {"url":REPO,"title":"not filed","labels":["bug"],"comments":["note"]}
    ]})
}

#[tokio::test]
async fn unsupported_and_unknown_servers_refuse_issue_writes() {
    for (provider, field, _, old) in SERVERS {
        for version in [json!(old), json!("unknown"), Value::Null, json!(42)] {
            let (listener, origin) = http_fixture::loopback().await;
            let calls = Arc::new(StdMutex::new(Vec::new()));
            let received = calls.clone();
            let server = tokio::spawn(http_fixture::serve(listener, move |request| {
                received.lock().unwrap().push(request.method.clone());
                Json(json!({field:version})).into_response()
            }));
            let store = Arc::new(Store::default());
            let mut adapter = adapter(provider, store.clone());
            adapter.api = adapter.api.with_test_endpoint(&origin);
            let error = run(&adapter, issue_input(provider))
                .await
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("server version check failed"),
                "{provider}: {error}"
            );
            assert!(error.contains("required"), "{provider}: {error}");
            assert_eq!(*calls.lock().unwrap(), [Method::GET]);
            assert!(store.values.lock().unwrap().is_empty());
            server.abort();
        }
    }
}

#[tokio::test]
async fn supported_versions_precede_writes_and_are_cached_with_installation_prefixes() {
    for (provider, field, version, _) in SERVERS {
        let (listener, origin) = http_fixture::loopback().await;
        let calls = Arc::new(StdMutex::new(Vec::new()));
        let received = calls.clone();
        let suffix = match provider {
            "source.github" => "prefix/api/v3/",
            "source.gitlab" => "prefix/api/v4/",
            _ => "prefix/api/v1/",
        };
        let route = if provider == "source.github" {
            "meta"
        } else {
            "version"
        };
        let version_path = format!("/{suffix}{route}");
        let server = tokio::spawn(http_fixture::serve(listener, move |request| {
            assert_eq!(request.headers["authorization"], "Bearer fixture-token");
            received
                .lock()
                .unwrap()
                .push((request.method.clone(), request.uri.path().to_owned()));
            if request.method == Method::GET && request.uri.path() != version_path {
                let (_, number) = request.uri.path().rsplit_once("/issues/").unwrap();
                Json(json!({"number":number.parse::<u64>().unwrap()})).into_response()
            } else if request.method == Method::GET {
                Json(json!({field:version})).into_response()
            } else {
                Json(json!({"iid":10,"number":10})).into_response()
            }
        }));
        let mut adapter = adapter(provider, Arc::new(Store::default()));
        adapter.api = adapter
            .api
            .with_test_endpoint(format!("{origin}{suffix}").trim_end_matches('/'));
        let input = json!({"issues":[{"url":REPO,"title":"one"}]});
        run(&adapter, input.clone()).await.unwrap();
        run(&adapter, input).await.unwrap();
        let route = if provider == "source.gitlab" {
            "-/issues"
        } else {
            "issues"
        };
        run(
            &adapter,
            json!({"issues":[{"url":format!("{REPO}/{route}/9"),"close":true}]}),
        )
        .await
        .unwrap();
        let methods = calls
            .lock()
            .unwrap()
            .iter()
            .map(|call| call.0.clone())
            .collect::<Vec<_>>();
        let expected = if provider == "source.gitlab" {
            vec![Method::GET, Method::POST, Method::PUT]
        } else {
            vec![
                Method::GET,
                Method::POST,
                Method::GET,
                Method::GET,
                Method::PATCH,
            ]
        };
        assert_eq!(methods, expected);
        server.abort();
    }
}

#[tokio::test]
async fn failed_version_checks_can_be_retried_without_recording_writes() {
    for (provider, field, version, old) in SERVERS {
        let (listener, origin) = http_fixture::loopback().await;
        let supported = Arc::new(AtomicBool::new(false));
        let upgraded = supported.clone();
        let calls = Arc::new(StdMutex::new(Vec::new()));
        let received = calls.clone();
        let server = tokio::spawn(http_fixture::serve(listener, move |request| {
            received.lock().unwrap().push(request.method.clone());
            Json(if request.uri.path().ends_with("/issues/10") {
                json!({"number":10})
            } else if request.method == Method::GET {
                json!({field:if upgraded.load(Ordering::SeqCst) {version} else {old}})
            } else {
                json!({"iid":10,"number":10})
            })
            .into_response()
        }));
        let store = Arc::new(Store::default());
        let mut adapter = adapter(provider, store.clone());
        adapter.api = adapter.api.with_test_endpoint(&origin);
        let input = json!({"issues":[{"url":REPO,"title":"one"}]});
        assert!(run(&adapter, input.clone()).await.is_err());
        assert!(store.values.lock().unwrap().is_empty());
        supported.store(true, Ordering::SeqCst);
        run(&adapter, input.clone()).await.unwrap();
        run(&adapter, input).await.unwrap();
        let mut expected = vec![Method::GET, Method::GET, Method::POST];
        if provider != "source.gitlab" {
            expected.push(Method::GET);
        }
        assert_eq!(*calls.lock().unwrap(), expected);
        server.abort();
    }
}

#[tokio::test]
async fn version_probe_failures_stop_before_any_issue_write() {
    for (provider, _, _, _) in SERVERS {
        for status in [401, 403, 404, 429, 500] {
            let (listener, origin) = http_fixture::loopback().await;
            let calls = Arc::new(StdMutex::new(Vec::new()));
            let received = calls.clone();
            let server = tokio::spawn(http_fixture::serve(listener, move |request| {
                received.lock().unwrap().push(request.method.clone());
                Json(json!({"message":"fixture-token unavailable"}))
                    .into_response()
                    .status(StatusCode::from_u16(status).unwrap())
            }));
            let mut adapter = adapter(provider, Arc::new(Store::default()));
            adapter.api = adapter.api.with_test_endpoint(&origin);
            let error = run(&adapter, issue_input(provider))
                .await
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("forge unusable") && error.contains("server version check failed"),
                "{error}"
            );
            assert!(!error.contains("fixture-token"), "{error}");
            assert_eq!(*calls.lock().unwrap(), [Method::GET]);
            server.abort();
        }
    }
}

#[tokio::test]
async fn cancellation_drops_a_stalled_version_probe_before_writing() {
    for (provider, _, _, _) in SERVERS {
        let (listener, origin) = http_fixture::loopback().await;
        let started = Arc::new(tokio::sync::Notify::new());
        let arrived = started.clone();
        let disconnected = Arc::new(tokio::sync::Notify::new());
        let ended = disconnected.clone();
        let server = tokio::spawn(http_fixture::serve(listener, move |request| {
            assert_eq!(request.method, Method::GET);
            arrived.notify_one();
            http_fixture::Response::stall_until_disconnect(ended.clone())
        }));
        let store = Arc::new(Store::default());
        let mut adapter = adapter(provider, store.clone());
        adapter.api = adapter.api.with_test_endpoint(&origin);
        let invocation = invocation(&adapter, issue_input(provider)).await;
        let (cancel, control, _durable) =
            crate::native_v2_runner::test_support::control_with_capacity(4096);
        let execution = adapter.run(invocation, control);
        tokio::pin!(execution);
        tokio::select! {
            _ = &mut execution => panic!("version probe settled before cancellation"),
            _ = started.notified() => {}
        }
        cancel.send_replace(true);
        let error = tokio::time::timeout(Duration::from_secs(1), execution)
            .await
            .unwrap()
            .unwrap_err();
        assert!(matches!(error, NodeRunnerError::Cancelled), "{error}");
        tokio::time::timeout(Duration::from_secs(1), disconnected.notified())
            .await
            .unwrap();
        assert!(store.values.lock().unwrap().is_empty());
        server.abort();
    }
}

#[tokio::test]
async fn empty_lists_and_local_refusals_do_not_probe_the_server() {
    for (provider, _, _, _) in SERVERS {
        let (listener, origin) = http_fixture::loopback().await;
        let calls = Arc::new(AtomicUsize::new(0));
        let received = calls.clone();
        let server = tokio::spawn(http_fixture::serve(listener, move |_| {
            received.fetch_add(1, Ordering::SeqCst);
            Json(json!({})).into_response()
        }));
        let mut adapter = adapter(provider, Arc::new(Store::default()));
        adapter.api = adapter.api.with_test_endpoint(&origin);
        run(&adapter, json!({"issues":[]})).await.unwrap();
        let error = run(&adapter,json!({"issues":[{"url":REPO,"title":"one"},{"url":REPO,"title":"two","unknown":true}]})).await.unwrap_err().to_string();
        assert!(error.contains("entry 2"), "{error}");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        server.abort();
    }
}

#[tokio::test]
async fn github_cloud_issue_writes_do_not_require_enterprise_metadata() {
    for base in ["https://github.com", "https://tenant.ghe.com"] {
        let (listener, origin) = http_fixture::loopback().await;
        let calls = Arc::new(AtomicUsize::new(0));
        let received = calls.clone();
        let server = tokio::spawn(http_fixture::serve(listener, move |request| {
            assert_eq!(request.method, Method::POST);
            received.fetch_add(1, Ordering::SeqCst);
            Json(json!({"number":10})).into_response()
        }));
        let mut adapter = adapter("source.github", Arc::new(Store::default()));
        adapter.forge.base_url = Some(SourceForgeBaseUrl::new(base).unwrap());
        adapter.api = IssueApi::new(&adapter.forge, ForgeNetwork::default())
            .unwrap()
            .with_test_endpoint(&origin);
        run(
            &adapter,
            json!({"issues":[{"url":format!("{base}/acme/project"),"title":"one"}]}),
        )
        .await
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        server.abort();
    }
}

#[tokio::test]
async fn version_credentials_do_not_change_validation_or_appear_in_diagnostics() {
    for (provider, field, version, old) in SERVERS {
        for accepted in [false, true] {
            let (listener, origin) = http_fixture::loopback().await;
            let server = tokio::spawn(http_fixture::serve(listener, move |request| {
                Json(if request.method == Method::GET {
                    json!({field:if accepted { version } else { old }})
                } else {
                    json!({"number":10,"iid":10})
                })
                .into_response()
            }));
            let mut adapter = adapter(provider, Arc::new(Store::default()));
            adapter.api = adapter.api.with_test_endpoint(&origin);
            let mut invocation =
                invocation(&adapter, json!({"issues":[{"url":REPO,"title":"one"}]})).await;
            let token = version.split(['+', '-']).next().unwrap();
            invocation.environment = ResolvedEnvironment::exact(
                &invocation.node.binding,
                BTreeMap::from([(
                    EnvironmentVariableName::new(adapter.api.credential_field().unwrap()).unwrap(),
                    token.to_owned(),
                )]),
            )
            .unwrap();
            let (_cancel, control, _durable) =
                crate::native_v2_runner::test_support::control_with_capacity(4096);
            let result = adapter.run(invocation, control).await;
            if accepted {
                result.unwrap();
            } else {
                let error = result.unwrap_err().to_string();
                assert!(error.contains("server version check failed"), "{error}");
                assert!(!error.contains(token), "{error}");
                assert!(error.contains("[REDACTED]"), "{error}");
            }
            server.abort();
        }
    }
}
