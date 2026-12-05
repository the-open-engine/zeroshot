use super::*;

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
        assert!(store.lookup(&invalid).await.is_err());
        assert!(store.record(&invalid, url).await.is_err());
    }
    assert!(!root.exists());
    assert_eq!(store.lookup(&key).await.unwrap(), None);

    platform::private_directory(&root).unwrap();
    let path = root.join(format!("{key}.json"));
    for bytes in [b"{".as_slice(), &[0xff]] {
        let mut file = platform::private_file(&path, FileAccess::CreateNew).unwrap();
        file.write_all(bytes).unwrap();
        drop(file);
        assert!(store.lookup(&key).await.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::remove_file(&path).unwrap();
    }

    std::fs::create_dir(&path).unwrap();
    assert!(store.lookup(&key).await.is_err());
    assert!(store.record(&key, url).await.is_err());
    assert!(path.is_dir());
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
    std::fs::remove_dir(&path).unwrap();
    store.record(&key, url).await.unwrap();
    assert_eq!(
        LocalIssuePublicationStore::new(root)
            .lookup(&key)
            .await
            .unwrap(),
        Some(url.to_owned())
    );

    let blocked = temp.path().join("blocked");
    let mut file = platform::private_file(&blocked, FileAccess::CreateNew).unwrap();
    file.write_all(b"preserved").unwrap();
    drop(file);
    let store = LocalIssuePublicationStore::new(blocked.clone());
    assert!(store.record(&key, url).await.is_err());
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
            .contains("root HTTPS instance URL")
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
