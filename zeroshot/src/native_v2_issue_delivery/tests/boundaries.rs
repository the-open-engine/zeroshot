use super::*;

#[test]
fn legacy_confirmed_issue_urls_preserve_the_hosted_storage_limit() {
    let prefix = "https://gitlab.example/";
    for size in [2049, 8192, 8193] {
        let url = format!("{prefix}{}", "a".repeat(size - prefix.len()));
        let bytes = serde_json::to_vec(&url).unwrap();
        let record: IssuePublication = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(record.validate().is_ok(), size <= 8192);
    }
    let control = IssuePublication::Confirmed(format!("{prefix}issue\n1"));
    assert!(control.validate().is_err());
}

#[tokio::test]
async fn local_issue_records_reject_corruption_and_failed_commits_without_acknowledging() {
    use crate::execution::platform::{self, FileAccess};
    use std::io::Write;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("records");
    let store = LocalIssuePublicationStore::new(root.clone());
    let key = digest(&json!("write"));
    let url = "https://forge.example/prefix/acme/project/issues/1";
    for invalid in ["../escape".to_owned(), "g".repeat(64)] {
        assert!(store.load(&invalid).await.is_err());
        assert!(
            store
                .compare_and_set(
                    &invalid,
                    None,
                    Some(&IssuePublication::Confirmed(url.into()))
                )
                .await
                .is_err()
        );
    }
    assert!(!root.exists());
    assert_eq!(store.load(&key).await.unwrap(), None);
    store.compare_and_set(&key, None, None).await.unwrap();

    platform::private_directory(&root).unwrap();
    let path = root.join(format!("{key}.json"));
    for bytes in [b"{".as_slice(), &[0xff]] {
        let mut file = platform::private_file(&path, FileAccess::CreateNew).unwrap();
        file.write_all(bytes).unwrap();
        drop(file);
        assert!(store.load(&key).await.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::remove_file(&path).unwrap();
    }

    std::fs::create_dir(&path).unwrap();
    assert!(store.load(&key).await.is_err());
    assert!(
        store
            .compare_and_set(&key, None, Some(&IssuePublication::Confirmed(url.into())))
            .await
            .is_err()
    );
    assert!(path.is_dir());
    assert!(root.join(format!("{key}.lock")).is_file());
    std::fs::remove_dir(&path).unwrap();
    store
        .compare_and_set(&key, None, Some(&IssuePublication::Confirmed(url.into())))
        .await
        .unwrap();
    assert_eq!(
        LocalIssuePublicationStore::new(root)
            .load(&key)
            .await
            .unwrap(),
        Some(IssuePublication::Confirmed(url.into()))
    );

    let blocked = temp.path().join("blocked");
    let mut file = platform::private_file(&blocked, FileAccess::CreateNew).unwrap();
    file.write_all(b"preserved").unwrap();
    drop(file);
    let store = LocalIssuePublicationStore::new(blocked.clone());
    assert!(
        store
            .compare_and_set(&key, None, Some(&IssuePublication::Confirmed(url.into())))
            .await
            .is_err()
    );
    assert_eq!(std::fs::read(blocked).unwrap(), b"preserved");
}

#[tokio::test]
async fn malformed_forgejo_label_catalogues_stop_before_any_issue_write() {
    for (body, reason) in [
        (json!({}), "invalid Forgejo labels response"),
        (json!([{"name":false,"id":1}]), "invalid Forgejo label name"),
        (json!([{"name":"bug","id":0}]), "invalid Forgejo label ID"),
        (json!([{"name":"bug","id":"1"}]), "invalid Forgejo label ID"),
    ] {
        let (listener, origin) = http_fixture::loopback().await;
        let calls = Arc::new(StdMutex::new(Vec::new()));
        let received = calls.clone();
        let server = tokio::spawn(serve_supported(
            listener,
            "source.forgejo",
            move |request| {
                received.lock().unwrap().push(request.method);
                Json(body.clone()).into_response()
            },
        ));
        let store = Arc::new(Store::default());
        let mut adapter = adapter("source.forgejo", store.clone());
        adapter.api = adapter.api.with_test_endpoint(&origin);
        let error = run(
            &adapter,
            json!({"issues":[
                {"url":REPO,"title":"not filed","labels":["bug"]},
                {"url":REPO,"title":"not attempted"}
            ]}),
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(error.contains(reason), "{error}");
        assert!(error.contains("forge unusable"), "{error}");
        assert_eq!(*calls.lock().unwrap(), [Method::GET]);
        assert!(store.values.lock().unwrap().is_empty());
        server.abort();
    }
}

#[test]
fn issue_api_refuses_invalid_instance_and_network_configuration() {
    let mut source = forge("source.forgejo");
    source.base_url = None;
    assert!(
        IssueApi::new(&source, ForgeNetwork::default())
            .err()
            .unwrap()
            .contains("requires an instance base URL")
    );

    source = forge("source.github");
    source.base_url = Some(SourceForgeBaseUrl::new("https://github.com/prefix").unwrap());
    assert!(
        IssueApi::new(&source, ForgeNetwork::default())
            .err()
            .unwrap()
            .contains("GitHub Cloud requires its root instance URL")
    );

    let temp = tempfile::tempdir().unwrap();
    let network = ForgeNetwork::from_snapshot(&BTreeMap::from([(
        "SSL_CERT_FILE".to_owned(),
        temp.path().join("missing.pem").display().to_string(),
    )]));
    assert!(
        IssueApi::new(&forge("source.github"), network)
            .err()
            .unwrap()
            .contains("cannot read certificate path")
    );
}

#[test]
fn issue_driver_retains_only_the_selected_source_as_the_legacy_default() {
    let mut admitted = crate::native_v2_runner::test_support::admitted();
    for provider in ["source.github", "source.gitlab", "source.forgejo"] {
        admitted.source = Some(serde_json::from_value(json!({"repository":"acme/project","branch":"main","revision":"a".repeat(40),"remote":{"url":format!("{REPO}.git"),"forge":forge(provider)}})).unwrap());
        let driver = IssueDriver::new(
            &admitted,
            Arc::new(Store::default()),
            ForgeNetwork::default(),
            &openengine_cluster_protocol::RunId::new("test"),
        );
        assert_eq!(driver.source, Some(forge(provider)));
    }
    admitted.source = None;
    assert!(
        IssueDriver::new(
            &admitted,
            Arc::new(Store::default()),
            ForgeNetwork::default(),
            &openengine_cluster_protocol::RunId::new("test")
        )
        .source
        .is_none()
    );
}

#[tokio::test]
async fn invalid_invocations_and_missing_tokens_cannot_reach_the_forge() {
    let fixture = fixture("source.github", Arc::new(Store::default())).await;
    let input = json!({"issues":[{"url":REPO,"title":"never filed"}]});
    for invalid in 0..5 {
        let mut invocation = invocation(&fixture.adapter, input.clone()).await;
        let (_cancel, control, _durable) =
            crate::native_v2_runner::test_support::control_with_capacity(16);
        match invalid {
            0 => invocation.role = NodeRole::Worker,
            1 => invocation.node.worker = WorkerRef::new("builtin.other@1").unwrap(),
            2 => {
                invocation.response = NodeResponseContract::Verifier {
                    output: openengine_cluster_protocol::PayloadType::Null,
                    signals: BTreeMap::new(),
                    diagnostic: openengine_cluster_protocol::PayloadType::Null,
                }
            }
            3 => {
                invocation.node.binding = serde_json::from_value(json!({
                    "kind":"comment_delivery"
                }))
                .unwrap()
            }
            _ => {
                invocation.environment =
                    ResolvedEnvironment::exact(&binding(), BTreeMap::new()).unwrap()
            }
        }
        assert!(fixture.adapter.run(invocation, control).await.is_err());
    }
    let mut invocation = invocation(&fixture.adapter, input).await;
    for worker in [true, false] {
        if worker {
            invocation.node.worker = WorkerRef::new("builtin.other@1").unwrap();
        } else {
            invocation.node.worker = WorkerRef::new(ISSUE_DELIVERY_WORKER_REF).unwrap();
            invocation.node.binding = serde_json::from_value(json!({
                "kind":"comment_delivery"
            }))
            .unwrap();
        }
        assert!(matches!(
            fixture
                .adapter
                .open(&invocation.node, &invocation.environment)
                .await,
            Err(NodeRunnerError::InvalidRole)
        ));
    }
    assert!(fixture.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn malformed_successful_creates_stop_without_records_and_can_be_retried() {
    for provider in ["source.github", "source.gitlab", "source.forgejo"] {
        for (body, incomplete, reason) in [
            (b"{".to_vec(), false, "invalid issue API response"),
            (b"{}".to_vec(), true, "response incomplete"),
            (
                br#"{"number":0,"iid":0}"#.to_vec(),
                false,
                "no issue number",
            ),
        ] {
            let (listener, origin) = http_fixture::loopback().await;
            let calls = Arc::new(AtomicUsize::new(0));
            let received = calls.clone();
            let server = tokio::spawn(serve_supported(listener, provider, move |request| {
                let call = received.fetch_add(1, Ordering::SeqCst);
                if call == 0 {
                    let response = http_fixture::Response::raw(body.clone());
                    return if incomplete {
                        response.content_length(body.len() + 10)
                    } else {
                        response
                    };
                }
                if request.uri.path().ends_with("/issues") {
                    Json(json!({"number":10+call,"iid":10+call})).into_response()
                } else {
                    Json(json!({})).into_response()
                }
            }));
            let store = Arc::new(Store::default());
            let mut adapter = adapter(provider, store.clone());
            adapter.api = adapter.api.with_test_endpoint(&origin);
            let input = json!({"issues":[
                {"url":REPO,"title":"first","comments":["after confirmed create"]},
                {"url":REPO,"title":"following"}
            ]});
            let error = run(&adapter, input.clone()).await.unwrap_err().to_string();
            assert!(
                error.contains(reason) && error.contains("forge unusable"),
                "{error}"
            );
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            assert_eq!(store.values.lock().unwrap().len(), 1);
            assert!(run(&adapter, input).await.is_err());
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            server.abort();
        }
    }
}

#[tokio::test]
async fn a_lost_durable_log_cannot_duplicate_a_confirmed_create() {
    for provider in ["source.github", "source.gitlab", "source.forgejo"] {
        let store = Arc::new(Store::default());
        let fixture = fixture(provider, store.clone()).await;
        let input = json!({"issues":[{"url":REPO,"title":"unrecorded"}]});
        let (_cancel, control, durable) =
            crate::native_v2_runner::test_support::control_with_capacity(16);
        drop(durable);
        assert!(
            fixture
                .adapter
                .run(invocation(&fixture.adapter, input.clone()).await, control)
                .await
                .is_err()
        );
        assert_eq!(fixture.calls.lock().unwrap().len(), 1);
        run(&fixture.adapter, input).await.unwrap();
        assert_eq!(fixture.calls.lock().unwrap().len(), 1);
        assert_eq!(store.values.lock().unwrap().len(), 1);
    }
}
