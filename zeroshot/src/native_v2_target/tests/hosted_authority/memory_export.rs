use super::*;
use super::runtime_lanes::RecordingTarget;
use super::super::fixtures::{temp_root, direct_target, hosted_target};
use openengine_cluster_protocol::{
    MemoryExportRequest, MemoryExportResponse, MemoryExportLesson, MemoryExportScope,
    TargetDiscoveryDocument, MEMORY_EXPORT_KIND, MEMORY_EXPORT_PATH,
    MAX_MEMORY_EXPORT_RESPONSE_BYTES,
};
use serde_json::Value;

fn response(count: usize) -> MemoryExportResponse {
    MemoryExportResponse {
        format_version: 1,
        lessons: (0..count)
            .map(|i| MemoryExportLesson {
                id: format!("lesson-{i:05}"),
                revision: 1,
                scope: MemoryExportScope::Repository,
                repository_id: Some("repo:one".into()),
                repository: None,
                graph_hash: None,
                node_id: None,
                title: "Safe export".into(),
                recommendation: "x".repeat(640),
                created_at: None,
                updated_at: Some(1000),
            })
            .collect(),
    }
}

fn discovery(origin: &str, hosted: bool, marker: Value) -> String {
    let mut value = if hosted {
        serde_json::from_str(&hosted_discovery(origin)).unwrap()
    } else {
        serde_json::to_value(TargetDiscoveryDocument::direct(
            zeroshot_engine::native_v2_target_authority::TargetAuthentication::None,
        ))
        .unwrap()
    };
    value["extensions"]["memory_export"] = marker;
    value.to_string()
}

fn auth_response(
    request: &CapturedHttpRequest,
    origin: &str,
    tokens: &mut u8,
) -> (&'static str, String) {
    match request.path.as_str() {
        "/oauth/metadata" => ("200 OK", oauth_metadata(origin)),
        "/oauth/token" => ("200 OK", token_response(tokens)),
        "/session" => (
            "200 OK",
            json!({"kind":"openengine.target-session/v1","organization_id":"organization-1"})
                .to_string(),
        ),
        _ => panic!("unexpected route: {}", request.path),
    }
}

#[tokio::test]
async fn memory_export_direct_and_hosted_share_large_complete_snapshot_contract_and_authentication()
{
    for hosted in [false, true] {
        let root = temp_root();
        let exports = std::sync::atomic::AtomicUsize::new(0);
        let server =
            RecordingTarget::spawn(move |request, origin, tokens| match request.path.as_str() {
                "/.well-known/zeroshot-native-v2" => (
                    "200 OK",
                    discovery(origin, hosted, json!({"kind":MEMORY_EXPORT_KIND})),
                ),
                MEMORY_EXPORT_PATH => {
                    assert_eq!(request.method, "POST");
                    assert_eq!(request.body, "{}");
                    if exports.fetch_add(1, Ordering::SeqCst) > 0 {
                        return (
                            "403 Forbidden",
                            json!({"code":"forbidden","message":if hosted {"access-1"} else {"access denied"}}).to_string(),
                        );
                    }
                    ("200 OK", serde_json::to_string(&response(100)).unwrap())
                }
                _ => auth_response(request, origin, tokens),
            })
            .await;
        let (credentials, authority) = test_authority(&root);
        let record = if hosted {
            hosted_target("prod", server.origin.clone())
        } else {
            direct_target(server.origin.clone())
        };
        if hosted {
            credentials.set(&record.id, "refresh-0").await.unwrap();
        }
        let result = authority
            .memory_export(&record, Default::default())
            .await
            .unwrap();
        assert_eq!(result.lessons.len(), 100);
        assert!(serde_json::to_vec(&result).unwrap().len() > 64 * 1024);
        let denied = authority
            .memory_export(&record, Default::default())
            .await
            .unwrap_err();
        assert!(!format!("{denied:?}").contains("access-1"));
        let requests = server.stop();
        let export = requests
            .iter()
            .find(|r| r.path == MEMORY_EXPORT_PATH)
            .unwrap();
        assert_eq!(
            export.authorization.as_deref(),
            hosted.then_some("Bearer access-1")
        );
        assert!(!requests.iter().any(|r| r.path == "/native-v2/oecp-session"));
        assert!(
            requests
                .iter()
                .filter(|r| r.path == "/.well-known/zeroshot-native-v2")
                .all(|r| r.authorization.is_none())
        );
    }
}

#[tokio::test]
async fn memory_export_name_selection_never_trusts_a_display_label_for_identity() {
    let root = temp_root();
    let mut wrong_identity = response(1);
    wrong_identity.lessons[0].repository = Some("owner/repo".into());
    let server = RecordingTarget::spawn(move |request, origin, _| match request.path.as_str() {
        "/.well-known/zeroshot-native-v2" => (
            "200 OK",
            discovery(origin, false, json!({"kind":MEMORY_EXPORT_KIND})),
        ),
        MEMORY_EXPORT_PATH => ("200 OK", serde_json::to_string(&wrong_identity).unwrap()),
        _ => panic!("unexpected route"),
    })
    .await;
    let (_, authority) = test_authority(&root);
    let error = authority
        .memory_export(
            &direct_target(server.origin.clone()),
            MemoryExportRequest {
                repository: Some("owner/repo".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("identity mismatch"));
    assert_eq!(server.stop().len(), 2);
}

#[tokio::test]
async fn memory_export_missing_wrong_and_malformed_capabilities_refuse_before_credentials_or_post()
{
    for marker in [
        Value::Null,
        json!({"kind":"openengine.memory-export/v2"}),
        json!({"kind":7}),
        json!({"kind":MEMORY_EXPORT_KIND,"url":"https://evil.invalid"}),
    ] {
        let root = temp_root();
        let server = RecordingTarget::spawn(move |request, origin, _| {
            assert_eq!(request.path, "/.well-known/zeroshot-native-v2");
            ("200 OK", discovery(origin, true, marker.clone()))
        })
        .await;
        let (_, authority) = test_authority(&root);
        let error = authority
            .memory_export(
                &hosted_target("prod", server.origin.clone()),
                Default::default(),
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("does not advertise"));
        assert_eq!(server.stop().len(), 1);
    }
}

#[tokio::test]
async fn memory_export_rejects_partial_malformed_oversized_and_inconsistent_responses() {
    let valid = serde_json::to_string(&response(1)).unwrap();
    let mut wrong_filter = serde_json::to_value(response(1)).unwrap();
    wrong_filter["lessons"][0]["repository_id"] = json!("repo:other");
    let mut unsafe_alias = serde_json::to_value(response(1)).unwrap();
    unsafe_alias["lessons"][0]["repository"] = json!("https://secret@host/path");
    let mut missing = serde_json::to_value(response(1)).unwrap();
    missing["lessons"][0]
        .as_object_mut()
        .unwrap()
        .remove("created_at");
    let mut unordered = response(2);
    unordered.lessons.reverse();
    let cases = vec![
        ("206 Partial Content", valid.clone()),
        ("200 OK\r\nContent-Range: bytes 0-1/2", valid),
        (
            "200 OK",
            "{\"format_version\":1,\"lessons\":[],\"lessons\":[]}".into(),
        ),
        ("200 OK", "{\"format_version\":2,\"lessons\":[]}".into()),
        ("200 OK", "[]".into()),
        ("200 OK", missing.to_string()),
        ("200 OK", unsafe_alias.to_string()),
        ("200 OK", wrong_filter.to_string()),
        ("200 OK", serde_json::to_string(&unordered).unwrap()),
        ("200 OK", " ".repeat(MAX_MEMORY_EXPORT_RESPONSE_BYTES + 1)),
        (
            "403 Forbidden",
            "{\"code\":\"forbidden\",\"message\":\"access denied\"}".into(),
        ),
        (
            "401 Unauthorized",
            "{\"code\":\"unauthorized\",\"message\":\"access denied\"}".into(),
        ),
    ];
    for (status, body) in cases {
        let root = temp_root();
        let server =
            RecordingTarget::spawn(move |request, origin, _| match request.path.as_str() {
                "/.well-known/zeroshot-native-v2" => (
                    "200 OK",
                    discovery(origin, false, json!({"kind":MEMORY_EXPORT_KIND})),
                ),
                MEMORY_EXPORT_PATH => (status, body.clone()),
                _ => panic!("unexpected route"),
            })
            .await;
        let (_, authority) = test_authority(&root);
        let request = MemoryExportRequest {
            repository_id: Some("repo:one".into()),
            ..Default::default()
        };
        assert!(
            authority
                .memory_export(&direct_target(server.origin.clone()), request)
                .await
                .is_err()
        );
        assert_eq!(server.stop().len(), 2);
    }
}

#[tokio::test]
async fn memory_export_never_follows_cross_origin_redirects_with_hosted_credentials() {
    let root = temp_root();
    let trap =
        RecordingTarget::spawn(|_, _, _| panic!("credentials forwarded across origins")).await;
    let location = trap.origin.clone();
    // RecordingTarget accepts a static status; this response sends an external Location header.
    let redirect: &'static str =
        Box::leak(format!("302 Found\r\nLocation: {location}/steal").into_boxed_str());
    let server =
        RecordingTarget::spawn(move |request, origin, tokens| match request.path.as_str() {
            "/.well-known/zeroshot-native-v2" => (
                "200 OK",
                discovery(origin, true, json!({"kind":MEMORY_EXPORT_KIND})),
            ),
            MEMORY_EXPORT_PATH => (redirect, "{}".into()),
            _ => auth_response(request, origin, tokens),
        })
        .await;
    let (credentials, authority) = test_authority(&root);
    let record = hosted_target("prod", server.origin.clone());
    credentials.set(&record.id, "refresh-0").await.unwrap();
    assert!(
        authority
            .memory_export(&record, Default::default())
            .await
            .is_err()
    );
    assert!(
        server
            .stop()
            .iter()
            .any(|r| r.path == MEMORY_EXPORT_PATH && r.authorization.is_some())
    );
    assert!(trap.stop().is_empty());
}
