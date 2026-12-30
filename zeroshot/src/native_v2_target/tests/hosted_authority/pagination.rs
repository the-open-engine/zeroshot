use super::*;
use super::runtime_lanes::RecordingTarget;
use super::super::fixtures::{hosted_target, temp_root, FakeDialer, MemoryRegistry};
use openengine_cluster_protocol::{
    HostedRunListPageParams, HOSTED_RUN_LIST_PAGE_KIND, HOSTED_RUN_LIST_PAGE_ROUTE, RunId,
    RunStatusParams,
};
use zeroshot_engine::native_v2_cli::{NativeV2CliBackend, parse_native_v2_args, execute_native_v2_cli};

#[tokio::test]
async fn unsupported_advertisements_refuse_before_inventory_with_and_without_flags() {
    let mut variants = vec![
        None,
        Some(json!(null)),
        Some(json!(true)),
        Some(json!({})),
        Some(json!({"kind":HOSTED_RUN_LIST_PAGE_KIND})),
        Some(json!({"kind":"future/v2","route":HOSTED_RUN_LIST_PAGE_ROUTE})),
        Some(
            json!({"kind":HOSTED_RUN_LIST_PAGE_KIND,"route":HOSTED_RUN_LIST_PAGE_ROUTE,"extra":1}),
        ),
    ];
    for route in [
        "/native-v2/runs",
        "native-v2/run-list-page",
        "/native-v2/run-list-page/",
        "/native-v2/./run-list-page",
        "/native-v2/%72un-list-page",
        "/native-v2/run-list-page?limit=20",
        "/native-v2/run-list-page#fragment",
        "https://other.example/native-v2/run-list-page",
        "//other.example/native-v2/run-list-page",
        "/other",
    ] {
        variants.push(Some(
            json!({"kind":HOSTED_RUN_LIST_PAGE_KIND,"route":route}),
        ));
    }
    for variant in variants {
        for explicit in [false, true] {
            let marker = variant.clone();
            let server = RecordingTarget::spawn(move |request, origin, tokens| {
                if request.path == "/.well-known/zeroshot-native-v2" {
                    let mut wire: serde_json::Value =
                        serde_json::from_str(&hosted_discovery(origin)).unwrap();
                    wire["extensions"]
                        .as_object_mut()
                        .unwrap()
                        .remove("hosted_run_list_page");
                    if let Some(marker) = &marker {
                        wire["extensions"]["hosted_run_list_page"] = marker.clone();
                    }
                    return ("200 OK", wire.to_string());
                }
                // This mock would ignore list query parameters, so request counters are essential.
                if request.path.split('?').next() == Some("/native-v2/runs") {
                    return ("200 OK", json!({"runs":[]}).to_string());
                }
                (
                    "200 OK",
                    authority_response(
                        request,
                        origin,
                        origin.trim_start_matches("http://").parse().unwrap(),
                        tokens,
                    ),
                )
            })
            .await;
            let root = temp_root();
            let (credentials, authority) = test_authority(&root);
            let target = hosted_target("prod", &server.origin);
            credentials.set(&target.id, "refresh-0").await.unwrap();
            let error = authority
                .hosted_run_list(
                    &target,
                    HostedRunListPageParams {
                        limit: explicit.then_some(1),
                        cursor: explicit.then(|| "older".into()),
                    },
                )
                .await
                .unwrap_err();
            assert!(
                error.to_string().contains("pagination is incompatible"),
                "{variant:?}: {error}"
            );
            // Malformed optional discovery must leave unrelated operations usable.
            authority
                .hosted_run_status(&target, RunStatusParams::new(RunId::new("run-hosted")))
                .await
                .unwrap();
            assert!(
                !server
                    .stop()
                    .iter()
                    .any(
                        |request| request.path.split('?').next() == Some("/native-v2/runs")
                            || request.path.starts_with(HOSTED_RUN_LIST_PAGE_ROUTE)
                    ),
                "{variant:?}"
            );
        }
    }
}

#[tokio::test]
async fn supported_cli_prints_one_page_and_forwards_only_effective_query() {
    for (flags, expected) in [
        (vec![], "/native-v2/run-list-page?limit=20"),
        (
            vec!["--limit", "1", "--cursor", "-older_1-Z"],
            "/native-v2/run-list-page?limit=1&cursor=-older_1-Z",
        ),
    ] {
        let page = json!({"nextCursor":"older_2", "runs":[{
            "runId":"public","title":"Queued","size":"medium","atCursor":"cloud:1","status":{"phase":"queued"}
        }]});
        let returned = page.clone();
        let server = RecordingTarget::spawn(move |request, origin, tokens| {
            if request.path.starts_with(HOSTED_RUN_LIST_PAGE_ROUTE) {
                assert_eq!(request.path, expected);
                assert_eq!(request.authorization.as_deref(), Some("Bearer access-1"));
                return ("200 OK", returned.to_string());
            }
            (
                "200 OK",
                authority_response(
                    request,
                    origin,
                    origin.trim_start_matches("http://").parse().unwrap(),
                    tokens,
                ),
            )
        })
        .await;
        let root = temp_root();
        let (credentials, authority) = test_authority(&root);
        let target = hosted_target("prod", &server.origin);
        credentials.set(&target.id, "refresh-0").await.unwrap();
        let registry = MemoryRegistry::default();
        registry.insert(target).unwrap();
        let dialer = FakeDialer::default();
        let backend = zeroshot_engine::native_v2_cli::oecp::NamedTargetCliBackend::new(
            NativeV2TargetConnector::new(registry, authority, dialer.clone()),
        );
        let command = parse_native_v2_args(
            ["list", "--target", "prod"]
                .into_iter()
                .chain(flags)
                .map(Into::into),
        )
        .unwrap();
        let mut output = Vec::new();
        execute_native_v2_cli(
            command,
            &backend,
            &mut zeroshot_engine::native_v2_cli::NeverDetach,
            &mut output,
        )
        .await
        .unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&output).unwrap(),
            page
        );
        assert!(dialer.sessions.lock().unwrap().is_empty());
        assert_eq!(
            server
                .stop()
                .iter()
                .filter(|request| request.path.starts_with(HOSTED_RUN_LIST_PAGE_ROUTE))
                .count(),
            1
        );
    }
}

#[tokio::test]
async fn page_failures_do_not_fallback_retry_or_print_partial_inventory() {
    let run = json!({"runId":"public","title":"Queued","size":"medium","atCursor":"cloud:1","status":{"phase":"queued"}});
    for (status, body) in [
        (
            "413 Payload Too Large",
            json!({"message":"try a smaller limit"}).to_string(),
        ),
        (
            "400 Bad Request",
            json!({"message":"invalid or stale cursor"}).to_string(),
        ),
        (
            "200 OK",
            json!({"runs":[run.clone(),run.clone()]}).to_string(),
        ),
        (
            "200 OK",
            json!({"runs":[run.clone()],"nextCursor":"anchor"}).to_string(),
        ),
        (
            "200 OK",
            json!({"runs":[],"nextCursor":"older"}).to_string(),
        ),
        ("200 OK", r#"{"runs":[],"runs":[]}"#.into()),
        ("200 OK", r#"{"runs":[]}{}"#.into()),
        ("200 OK", json!({"runs":[run.clone(),run]}).to_string()),
    ] {
        let server = RecordingTarget::spawn(move |request, origin, tokens| {
            if request.path.starts_with(HOSTED_RUN_LIST_PAGE_ROUTE) {
                return (status, body.clone());
            }
            (
                "200 OK",
                authority_response(
                    request,
                    origin,
                    origin.trim_start_matches("http://").parse().unwrap(),
                    tokens,
                ),
            )
        })
        .await;
        let root = temp_root();
        let (credentials, authority) = test_authority(&root);
        let target = hosted_target("prod", &server.origin);
        credentials.set(&target.id, "refresh-0").await.unwrap();
        let registry = MemoryRegistry::default();
        registry.insert(target).unwrap();
        let dialer = FakeDialer::default();
        let backend = zeroshot_engine::native_v2_cli::oecp::NamedTargetCliBackend::new(
            NativeV2TargetConnector::new(registry, authority, dialer.clone()),
        );
        let result = backend
            .run_list(
                Some("prod"),
                HostedRunListPageParams {
                    limit: Some(1),
                    cursor: Some("anchor".into()),
                },
            )
            .await;
        assert!(result.is_err());
        assert!(dialer.sessions.lock().unwrap().is_empty());
        let requests = server.stop();
        assert_eq!(
            requests
                .iter()
                .filter(|request| request.path.starts_with(HOSTED_RUN_LIST_PAGE_ROUTE))
                .count(),
            1
        );
        assert!(
            !requests
                .iter()
                .any(|request| request.path == "/native-v2/runs")
        );
    }
}
