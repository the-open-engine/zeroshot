use super::*;

#[tokio::test]
async fn pull_requests_at_issue_urls_cannot_be_edited_labeled_commented_or_closed() {
    for provider in ["source.github", "source.forgejo"] {
        let (listener, origin) = http_fixture::loopback().await;
        let calls = Arc::new(StdMutex::new(Vec::new()));
        let captured = calls.clone();
        let server = tokio::spawn(http_fixture::serve(listener, move |request| {
            captured.lock().unwrap().push(request.method.clone());
            let value = match request.uri.path() {
                "/meta" => json!({"installed_version":"3.22.2"}),
                "/version" => json!({"version":"17.0.2"}),
                "/repos/acme/project/labels" => json!([{"id":1,"name":"bug"}]),
                "/repos/acme/project/issues/3" => json!({"number":3,"pull_request":{}}),
                path => panic!("unexpected path {path}"),
            };
            Json(value).into_response()
        }));
        let mut adapter = adapter(provider, Arc::new(Store::default()));
        adapter.api = adapter.api.with_test_endpoint(origin.trim_end_matches('/'));
        for change in [
            json!({"title":"edit"}),
            json!({"labels":["bug"]}),
            json!({"comments":["note"]}),
            json!({"close":true}),
        ] {
            let mut entry = change;
            entry["url"] = json!(format!("{REPO}/issues/3"));
            let error = run(&adapter, json!({"issues":[entry]})).await.unwrap_err();
            assert!(
                error.to_string().contains("not the requested issue"),
                "{error}"
            );
        }
        assert!(
            calls
                .lock()
                .unwrap()
                .iter()
                .all(|method| method == Method::GET)
        );
        server.abort();
    }
}

#[tokio::test]
async fn github_dropped_labels_fail_and_continuation_repairs_the_recorded_issue() {
    let (listener, origin) = http_fixture::loopback().await;
    let creates = Arc::new(AtomicUsize::new(0));
    let count = creates.clone();
    let labels = StdMutex::new(Vec::<Value>::new());
    let server = tokio::spawn(http_fixture::serve(listener, move |request| {
        let mut labels = labels.lock().unwrap();
        let response = match (request.method.as_str(), request.uri.path()) {
            ("GET", "/meta") => json!({"installed_version":"3.22.2"}),
            ("POST", "/repos/acme/project/issues") => {
                count.fetch_add(1, Ordering::SeqCst);
                json!({"number":4,"labels":[]})
            }
            ("GET", "/repos/acme/project/issues/4") => json!({"number":4,"labels":*labels}),
            ("POST", "/repos/acme/project/issues/4/labels") => {
                labels.push(json!({"name":"Bug"}));
                json!(*labels)
            }
            ("DELETE", "/repos/acme/project/issues/4/labels/bug") => json!(*labels),
            request => panic!("unexpected request {request:?}"),
        };
        Json(response).into_response()
    }));
    let mut adapter = adapter("source.github", Arc::new(Store::default()));
    adapter.api = adapter.api.with_test_endpoint(origin.trim_end_matches('/'));
    let create = json!({"issues":[{"url":REPO,"title":"test","labels":["bug"]}]});
    let error = run(&adapter, create.clone()).await.unwrap_err().to_string();
    assert!(
        error.contains("did not apply the requested label bug"),
        "{error}"
    );
    run(&adapter, create).await.unwrap();
    assert_eq!(creates.load(Ordering::SeqCst), 1);
    let remove = json!({"issues":[{"url":format!("{REPO}/issues/4"),"removeLabels":["bug"]}]});
    let error = run(&adapter, remove).await.unwrap_err().to_string();
    assert!(
        error.contains("did not remove the requested label bug"),
        "{error}"
    );
    server.abort();
}
