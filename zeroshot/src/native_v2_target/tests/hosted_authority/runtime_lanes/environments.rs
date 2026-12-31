use super::*;

#[tokio::test]
async fn saved_environment_requires_discovery_and_reaches_both_submission_routes() {
    use openengine_cluster_protocol::RunProfileRunRequest;
    const ID: &str = "0192af4c-7b8c-744f-92d3-21cfaa1bc671";
    const KIND: &str = "openengine.run-environments/v1";
    for marker in [None, Some("unknown/v1"), Some(KIND)] {
        let server = profile_target_with_extension("run_environments", marker).await;
        let root = temp_root();
        let (record, authority) = authenticated_authority(&root, &server.origin).await;
        let scoped = authority
            .with_saved_environment(format!("org:{ID}").parse().assert_value())
            .assert_value();
        let request: RunProfileRunRequest = serde_json::from_value(json!({
            "runId":"018f5e78-7f95-7c22-8d98-3f15af20c991",
            "profile":{"scope":"user","name":"saved-profile"},
            "title":"Environment", "initialInput":null,
            "submissionKey":"saved-environment", "connections":{}
        }))
        .assert_value();
        let result = scoped
            .submit(&record, &run_request(lane_free_binding()))
            .await;
        let profile = scoped.profile_run(&record, &request).await;
        let requests = server.stop();
        if marker != Some(KIND) {
            assert!(result.is_err() && profile.is_err());
            assert_eq!(routes(&requests), [DISCOVERY, DISCOVERY]);
            continue;
        }
        result.assert_value();
        profile.assert_value();
        let mut sent = 0;
        for request in requests
            .iter()
            .filter(|r| r.path == RUN.1 || r.path == "/native-v2/profiles/run")
        {
            let body: Value = serde_json::from_str(&request.body).assert_value();
            assert_eq!(body["environmentRef"], json!({"scope":"org","id":ID}));
            sent += 1;
        }
        assert_eq!(sent, 2);
    }
}
