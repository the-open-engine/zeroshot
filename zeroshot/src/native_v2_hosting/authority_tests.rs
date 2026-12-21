use super::*;
use crate::native_v2_target_authority::{
    NativeV2TargetServer, OperatorDiagnosticOutput, TargetBootstrapKey,
    OPERATOR_DIAGNOSTICS_PATH_PREFIX, OECP_PATH,
};
use openengine_cluster_protocol::{TargetOperatorDiagnostics, TARGET_PRIVATE_BOOTSTRAP_PATH};
use openengine_cluster_server::identity::{
    ConnectionIdentity, ConnectionIdentityConfig, PrincipalId, TenantId,
};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use tokio::net::TcpListener;

#[tokio::test]
async fn composed_factory_diagnostics_keep_private_ownership_and_access() {
    let root = tempfile::tempdir().unwrap();
    let key_path = root.path().join("bootstrap-key");
    std::fs::write(&key_path, "07".repeat(32)).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let bootstrap_key = TargetBootstrapKey::load_and_unlink(&key_path).unwrap();
    let (output, mut receiver) = OperatorDiagnosticOutput::channel();
    let factory = ProductionTargetControllerFactory::new(ProductionHostingConfig {
        operator_diagnostic_output: Some(output),
        run_sizes: Some(host_run_sizes()),
        ..ProductionHostingConfig::default()
    });
    let authority = Arc::new(factory.target_authority());
    let task = RunId::new("0192b3c4-d5e6-7f80-9123-456789abcdef");
    let public = RunId::new("0192b3c4-d5e6-7f80-9123-456789abcdee");
    // The same producer used by factory checkout failures writes after composition.
    repository::RepositoryInstallError::Deadline
        .record_diagnostic(&task, &factory.operator_diagnostics);
    let diagnostic = receiver.try_recv().unwrap();
    assert_eq!(diagnostic.run_id, task);
    repository::RepositoryInstallError::Deadline.record_diagnostic(
        &RunId::new("0192b3c4-d5e6-7f80-9123-456789abcded"),
        &factory.operator_diagnostics,
    );
    let identity = ConnectionIdentity::new(ConnectionIdentityConfig {
        principal: PrincipalId::new("private-host"),
        tenant: TenantId::new("private-target"),
        issued_at_ms: None,
        expires_at_ms: u64::MAX,
        binding_attributes: Default::default(),
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = Arc::new(
        NativeV2TargetServer::new_private(
            authority.clone(),
            identity.clone(),
            format!("ws://{address}{OECP_PATH}"),
            bootstrap_key,
        )
        .unwrap(),
    );
    let server_task = tokio::spawn(server.serve(listener));
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let url = format!(
        "http://{address}{OPERATOR_DIAGNOSTICS_PATH_PREFIX}{}",
        task.as_str()
    );
    let token = "ab".repeat(32);
    for bearer in [None, Some(token.as_str())] {
        let mut request = client.get(&url);
        if let Some(bearer) = bearer {
            request = request.bearer_auth(bearer);
        }
        assert_eq!(request.send().await.unwrap().status(), 401);
    }
    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &[7; 32]).unwrap());
    let mut ciphertext = token.as_bytes().to_vec();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key([11; 12]),
        Aad::from(b"zeroshot-capsule-bootstrap-v1"),
        &mut ciphertext,
    )
    .unwrap();
    let encode = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let bootstrap = client
        .post(format!("http://{address}{TARGET_PRIVATE_BOOTSTRAP_PATH}"))
        .json(&serde_json::json!({"nonce":encode(&[11; 12]), "ciphertext":encode(&ciphertext)}))
        .send()
        .await
        .unwrap();
    assert_eq!(bootstrap.status(), 204);
    for bearer in [None, Some("wrong-token")] {
        let mut request = client.get(&url);
        if let Some(bearer) = bearer {
            request = request.bearer_auth(bearer);
        }
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), 401);
        assert!(
            !response
                .text()
                .await
                .unwrap()
                .contains(diagnostic.code.as_str())
        );
    }
    let response = client.get(&url).bearer_auth(&token).send().await.unwrap();
    assert_eq!(response.status(), 200);
    let snapshot: TargetOperatorDiagnostics = response.json().await.unwrap();
    assert_eq!(snapshot.diagnostics, vec![diagnostic]);
    let response = client
        .get(format!(
            "http://{address}{OPERATOR_DIAGNOSTICS_PATH_PREFIX}{}",
            public.as_str()
        ))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let snapshot: TargetOperatorDiagnostics = response.json().await.unwrap();
    assert!(snapshot.diagnostics.is_empty());
    server_task.abort();
    let _ = server_task.await;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = Arc::new(
        NativeV2TargetServer::new_direct(authority, identity, format!("ws://{address}{OECP_PATH}"))
            .unwrap(),
    );
    let server_task = tokio::spawn(server.serve(listener));
    let response = client
        .get(format!(
            "http://{address}{OPERATOR_DIAGNOSTICS_PATH_PREFIX}{}",
            task.as_str()
        ))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 404);
    server_task.abort();
    let _ = server_task.await;
}
