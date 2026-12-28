use std::sync::Arc;

use openengine_cluster_protocol::{RunProfileName, RunProfileScope};
use openengine_cluster_testkit::admission::graph_fixture;
use openengine_cluster_testkit::assertions::{AssertError, AssertValue};
use serde_json::json;

use super::super::credentials::test_support::{MemoryCredentialStore, MemoryDeviceCodeNotifier};
use super::*;

fn direct_target() -> TargetRecord {
    TargetRecord {
        allow_offline: false,
        id: "11111111-1111-4111-8111-111111111111".to_owned(),
        name: "vm".to_owned(),
        origin: "http://127.0.0.1:8080".to_owned(),
        access: TargetAccess::Direct,
    }
}

fn selector() -> RunProfileSelector {
    RunProfileSelector {
        scope: RunProfileScope::User,
        name: RunProfileName::new("contract").assert_value(),
    }
}

fn set_request() -> RunProfileSetRequest {
    RunProfileSetRequest {
        name: selector().name,
        scope: RunProfileScope::User,
        graph: graph_fixture("worker", json!({"kind":"null"})),
        runtime: serde_json::from_value(json!({
            "harness":"codex", "provider":"openai", "size":"small",
            "nodes":{"worker":{"kind":"agent","model":"opaque-model"}}
        }))
        .assert_value(),
        set_default: false,
    }
}

fn run_request() -> RunProfileRunRequest {
    serde_json::from_value(json!({
        "runId":"profile-contract-run",
        "profile":{"scope":"user","name":"contract"},
        "title":"Profile contract",
        "initialInput":null,
        "source":{
            "repository":"open-engine/zeroshot",
            "branch":"main",
            "revision":"0123456789abcdef0123456789abcdef01234567"
        },
        "submissionKey":"profile-contract",
        "connections":{}
    }))
    .assert_value()
}

#[test]
fn operations_select_their_exact_route_and_diagnostic_label() {
    let base = reqwest::Url::parse("https://target.example").assert_value();
    let routes = RunProfilesDescriptor {
        list: base.join("/profiles/list").assert_value(),
        show: base.join("/profiles/show").assert_value(),
        set: base.join("/profiles/set").assert_value(),
        delete: base.join("/profiles/delete").assert_value(),
        default: base.join("/profiles/default").assert_value(),
        run: base.join("/profiles/run").assert_value(),
    };
    for (operation, path, label) in [
        (ProfileOperation::List, "/profiles/list", "profile list"),
        (ProfileOperation::Show, "/profiles/show", "profile show"),
        (ProfileOperation::Set, "/profiles/set", "profile set"),
        (
            ProfileOperation::Delete,
            "/profiles/delete",
            "profile delete",
        ),
        (
            ProfileOperation::Default,
            "/profiles/default",
            "profile default",
        ),
        (ProfileOperation::Run, "/profiles/run", "profile run"),
    ] {
        assert_eq!(operation.route(&routes).path(), path);
        assert_eq!(operation.label(), label);
    }
}

#[tokio::test]
async fn direct_targets_discover_profile_support_before_sending_bodies() {
    let root =
        openengine_cluster_testkit::TemporaryDirectory::for_test("target-direct-profile-refusal");
    let authority = TargetHttpControlAuthority::with_dependencies(
        Arc::new(MemoryCredentialStore::default()),
        Arc::new(MemoryDeviceCodeNotifier::default()),
        root.path("locks"),
    );
    let authority: &dyn crate::native_v2_target::TargetControlAuthority = &authority;
    for (incompatible, expected) in [
        (
            false,
            "target does not advertise zeroshot.run-profiles/v1 profile management",
        ),
        (true, "run-profile discovery is incompatible"),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .assert_value();
        let mut target = direct_target();
        target.origin = format!("http://{}", listener.local_addr().assert_value());
        let serving = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut document =
                zeroshot_engine::native_v2_target_authority::TargetDiscoveryDocument::direct(
                    zeroshot_engine::native_v2_target_authority::TargetAuthentication::None,
                );
            if incompatible {
                document.extensions.run_profiles =
                    Some(openengine_cluster_protocol::TargetRunProfilesDiscovery {
                        kind: "zeroshot.run-profiles/v2".to_owned(),
                        base_url: "http://127.0.0.1".to_owned(),
                        route_templates: openengine_cluster_protocol::TargetRunProfileRoutes {
                            list: "/list".into(),
                            show: "/show".into(),
                            set: "/set".into(),
                            delete: "/delete".into(),
                            default: "/default".into(),
                            run: "/run".into(),
                        },
                    });
            }
            let body = serde_json::to_string(&document).assert_value();
            for _ in 0..6 {
                let (mut stream, _) = listener.accept().await.assert_value();
                let mut bytes = vec![0; 4096];
                let count = stream.read(&mut bytes).await.assert_value();
                let request = String::from_utf8_lossy(&bytes[..count]);
                assert!(request.starts_with("GET /.well-known/zeroshot-native-v2 "));
                assert!(!request.to_ascii_lowercase().contains("authorization:"));
                stream
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .assert_value();
            }
        });

        assert_eq!(
            authority
                .profile_list(
                    &target,
                    RunProfileListRequest {
                        scope: RunProfileScope::User,
                    },
                )
                .await
                .assert_error()
                .to_string(),
            expected
        );
        assert_eq!(
            authority
                .profile_show(&target, selector())
                .await
                .assert_error()
                .to_string(),
            expected
        );
        assert_eq!(
            authority
                .profile_set(&target, set_request())
                .await
                .assert_error()
                .to_string(),
            expected
        );
        assert_eq!(
            authority
                .profile_delete(&target, selector())
                .await
                .assert_error()
                .to_string(),
            expected
        );
        assert_eq!(
            authority
                .profile_default(
                    &target,
                    RunProfileDefaultRequest {
                        scope: RunProfileScope::User,
                        name: None,
                    },
                )
                .await
                .assert_error()
                .to_string(),
            expected
        );
        assert_eq!(
            authority
                .profile_run(&target, &run_request())
                .await
                .assert_error()
                .to_string(),
            expected
        );
        serving.await.assert_value();
    }
}
