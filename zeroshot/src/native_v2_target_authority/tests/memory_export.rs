use super::*;
use crate::active_memory::{
    ActiveMemoryError, ActiveMemoryStore, LessonDraft, LessonEvidence, LessonMutation, LessonScope,
};
use openengine_cluster_protocol::{
    MemoryExportRequest, MemoryExportResponse, MEMORY_EXPORT_KIND, MEMORY_EXPORT_PATH,
};

struct MemoryFactory(std::path::PathBuf);
#[async_trait]
impl TargetControllerFactory for MemoryFactory {
    fn supports_memory_export(&self) -> bool {
        true
    }
    fn run_sizes(&self) -> Option<openengine_cluster_protocol::TargetRunSizesDiscovery> {
        Some(fixture_run_sizes())
    }
    async fn export_memory(
        &self,
        input: MemoryExportRequest,
    ) -> Result<MemoryExportResponse, ActiveMemoryError> {
        crate::native_v2_hosting::export_memory(&self.0, &input)
    }
    async fn create(&self) -> Result<Arc<NativeV2PlatformController>, TargetAuthorityError> {
        panic!("export started controller")
    }
    async fn submit(
        &self,
        _: &NativeV2PlatformController,
        _: TargetRunRequest,
    ) -> Result<TargetRunReceipt, TargetAuthorityError> {
        panic!("export submitted a run")
    }
}

fn draft(id: &str, repository: &str) -> LessonDraft {
    LessonDraft {
        id: id.into(),
        scope: LessonScope::Repository {
            repository: repository.into(),
            files: vec!["src.rs".into()],
            folders: vec![],
            identifiers: vec![],
            keyword_groups: vec![],
        },
        title: "Export safely".into(),
        recommendation: "Use the snapshot endpoint".into(),
        evidence: LessonEvidence {
            run_id: "run".into(),
            node_id: "worker".into(),
            references: vec!["event:1".into()],
            costly_recurring_reason: "Repeated manual exports cost time".into(),
        },
    }
}

#[tokio::test]
async fn direct_export_roundtrip_limits_filters_origins_and_ambiguity_without_controller() {
    for first in 0..2 {
        direct_export_roundtrip(first).await;
    }
}

async fn direct_export_roundtrip(first: usize) {
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let path = root.path().join("private").join("lessons.sqlite3");
    let mut store = ActiveMemoryStore::open(&path).unwrap();
    let keys = crate::native_v2_hosting::github_repository_keys("owner/repo").unwrap();
    store
        .apply_batch(&[LessonMutation::Upsert {
            expected_revision: None,
            draft: Box::new(draft("lesson-1", &keys[first])),
        }])
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = NativeV2TargetServer::new_direct(
        Arc::new(NativeV2TargetAuthority::new(Arc::new(MemoryFactory(path)))),
        identity(),
        format!("ws://{address}{OECP_PATH}"),
    )
    .unwrap()
    .with_memory_export()
    .unwrap();
    let serving = tokio::spawn(Arc::new(server).serve(listener));
    let client = reqwest::Client::new();
    let base = format!("http://{address}");
    let discovery: TargetDiscoveryDocument = client
        .get(format!("{base}{DISCOVERY_PATH}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        discovery.extensions.memory_export.unwrap().kind,
        MEMORY_EXPORT_KIND
    );
    let url = format!("{base}{MEMORY_EXPORT_PATH}");
    for size in [2, 8192, 8193] {
        let padded = format!("{{}}{}", " ".repeat(size - 2));
        let response = client
            .post(&url)
            .header("content-type", "application/json")
            .body(padded)
            .send()
            .await
            .unwrap();
        if size > 8192 {
            assert_eq!(response.status(), 400);
        } else {
            assert_eq!(response.status(), 200);
            assert_eq!(response.headers()["cache-control"], "no-store");
            let body: MemoryExportResponse = response.json().await.unwrap();
            body.validate(&Default::default()).unwrap();
            assert_eq!(body.lessons.len(), 1);
        }
    }
    for (name, value) in [
        ("origin", "http://elsewhere.invalid"),
        ("host", "rebound.invalid"),
        ("sec-fetch-site", "cross-site"),
    ] {
        let response = client
            .post(&url)
            .header(name, value)
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 403);
    }
    let response = client
        .post(&url)
        .header("origin", &base)
        .header("origin", &base)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 403);
    assert_eq!(
        client.post(&url).body("{}").send().await.unwrap().status(),
        415
    );
    for body in [
        r#"{"repository":null}"#,
        r#"{"scope":"graph","scope":"graph"}"#,
        r#"{"run_id":"private"}"#,
    ] {
        assert_eq!(
            client
                .post(&url)
                .header("content-type", "application/json")
                .body(body)
                .send()
                .await
                .unwrap()
                .status(),
            400
        );
    }
    let response = client
        .post(&url)
        .json(&json!({"repository":"owner/repo"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body: MemoryExportResponse = response.json().await.unwrap();
    assert_eq!(body.lessons[0].repository.as_deref(), Some("owner/repo"));
    assert_eq!(body.lessons[0].repository_id.as_ref(), Some(&keys[first]));
    let empty: MemoryExportResponse = client
        .post(&url)
        .json(&json!({"repository":"absent/repo"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(empty.lessons.is_empty());
    store
        .apply_batch(&[LessonMutation::Upsert {
            expected_revision: None,
            draft: Box::new(draft("lesson-2", &keys[1 - first])),
        }])
        .unwrap();
    let response = client
        .post(&url)
        .json(&json!({"repository":"owner/repo","scope":"graph"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 409);
    let error: Value = response.json().await.unwrap();
    assert_eq!(error["code"], "ambiguous_repository");
    assert!(!error.to_string().contains("lessons.sqlite3"));
    store
        .apply_batch(&[LessonMutation::Delete {
            id: "lesson-2".into(),
            expected_revision: 1,
        }])
        .unwrap();
    let response = client
        .post(&url)
        .json(&json!({"repository":"owner/repo","graph_hash":"a".repeat(64)}))
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        409,
        "retained identity must resolve before hash filters"
    );
    let exact: MemoryExportResponse = client
        .post(&url)
        .json(&json!({"repository_id":keys[first]}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(exact.lessons.len(), 1);
    assert_eq!(
        client
            .post(format!("{base}/memory/export"))
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    serving.abort();
}

#[tokio::test]
async fn private_hosted_and_unconfigured_direct_listeners_never_export_even_with_token() {
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    for kind in ["private", "hosted", "direct"] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let target = Arc::new(NativeV2TargetAuthority::new(Arc::new(MemoryFactory(
            root.path().join("absent"),
        ))));
        let endpoint = format!("ws://{address}{OECP_PATH}");
        let server = match kind {
            "private" => NativeV2TargetServer::new_private(
                target,
                identity(),
                endpoint,
                bootstrap_key(root.path()),
            ),
            "hosted" => NativeV2TargetServer::new_hosted(target, Arc::new(FakeSessions), endpoint),
            _ => NativeV2TargetServer::new_direct(target, identity(), endpoint),
        }
        .unwrap();

        // Mount attempts on private/hosted must also refuse, independently of auth tokens.
        if kind != "direct" {
            assert!(server.with_memory_export().is_err());
            // Construct again for transport verification.
            let target = Arc::new(NativeV2TargetAuthority::new(Arc::new(MemoryFactory(
                root.path().join("absent"),
            ))));
            let endpoint = format!("ws://{address}{OECP_PATH}");
            let server = if kind == "private" {
                NativeV2TargetServer::new_private(
                    target,
                    identity(),
                    endpoint,
                    bootstrap_key(root.path()),
                )
            } else {
                NativeV2TargetServer::new_hosted(target, Arc::new(FakeSessions), endpoint)
            }
            .unwrap();
            let serving = tokio::spawn(Arc::new(server).serve(listener));
            assert!(
                target_discovery(address)
                    .await
                    .extensions
                    .memory_export
                    .is_none()
            );
            let token = if kind == "private" {
                bootstrap_private_target(address).await
            } else {
                "control-token".into()
            };
            assert_eq!(
                reqwest::Client::new()
                    .post(format!("http://{address}{MEMORY_EXPORT_PATH}"))
                    .bearer_auth(&token)
                    .json(&json!({}))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                404
            );
            serving.abort();
        } else {
            let serving = tokio::spawn(Arc::new(server).serve(listener));
            assert_eq!(
                reqwest::Client::new()
                    .post(format!("http://{address}{MEMORY_EXPORT_PATH}"))
                    .json(&json!({}))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                404
            );
            serving.abort();
        }
    }
}

fn bootstrap_key(root: &std::path::Path) -> TargetBootstrapKey {
    let path = root.join("bootstrap.key");
    let mut file = crate::execution::platform::private_file(
        &path,
        crate::execution::platform::FileAccess::CreateNew,
    )
    .unwrap();
    use std::io::Write;
    file.write_all("07".repeat(32).as_bytes()).unwrap();
    drop(file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    TargetBootstrapKey::load_and_unlink(&path).unwrap()
}
