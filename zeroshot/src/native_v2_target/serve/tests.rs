use super::*;
use openengine_cluster_testkit::assertions::{AssertError, AssertValue};

#[cfg(unix)]
use futures_util::FutureExt;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Storage(std::path::PathBuf);

#[cfg(unix)]
const DIRECT_SERVE_CHILD: &str = "ZEROSHOT_TEST_DIRECT_SERVE_CHILD";
#[cfg(unix)]
const DIRECT_SERVE_LISTEN: &str = "ZEROSHOT_TEST_DIRECT_SERVE_LISTEN";

impl Drop for Storage {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn relative_storage_has_an_initialized_ledger_before_accepting_connections() {
    let storage = Storage(
        std::path::PathBuf::from("target").join(format!("target-serve-{}", uuid::Uuid::now_v7())),
    );
    let config = TargetServe {
        listen: "127.0.0.1:0".parse().assert_value(),
        public_origin: "http://127.0.0.1:8080".to_owned(),
        storage: storage.0.clone(),
        operator_diagnostics_json: false,
        policy: Default::default(),
        reverse: None,
        bootstrap_key_file: None,
    };
    let (server, listener) = prepare_server(&config, &config.public_origin)
        .await
        .assert_value();
    assert!(storage.0.join("runs.sqlite3").is_file());
    let ledger = zeroshot_engine::v2_run_ledger::sqlite::SqliteRunLedger::open_read_only(
        storage.0.join("runs.sqlite3"),
    )
    .assert_value();
    use zeroshot_engine::v2_run_ledger::RunLedger;
    assert!(ledger.list().await.assert_value().is_empty());
    drop(ledger);
    let discovery: serde_json::Value = discovery(server, listener).await;
    let caps: openengine_cluster_protocol::TargetExecutionCapabilities =
        serde_json::from_value(discovery["extensions"]["execution_capabilities"].clone())
            .assert_value();
    caps.validate().assert_value();
    assert!(caps.contained && caps.run_workspaces && caps.files && caps.file_inputs);
    assert!(caps.history && caps.memory && caps.checkpoints);
    assert!(caps.connections.is_empty() && caps.connection_fields.is_empty());
    assert!(!caps.upstream_proxy && !caps.managed_mcp);
    assert_eq!(caps.slots, None);
    for (key, kind) in [
        ("request_wait", "openengine.request-wait/v1"),
        ("run_suspension", "openengine.run-suspension/v1"),
        ("run_vectors", "openengine.run-vectors/v1"),
        ("steering", "openengine.steering/v1"),
    ] {
        assert_eq!(
            discovery["extensions"][key],
            serde_json::json!({"kind":kind})
        );
    }
}

#[test]
fn target_serve_derives_only_same_authority_websocket_endpoints() {
    assert_eq!(
        oecp_endpoint("http://127.0.0.1:8080").assert_value(),
        "ws://127.0.0.1:8080/native-v2/oecp"
    );
    assert_eq!(
        oecp_endpoint("https://target.example").assert_value(),
        "wss://target.example/native-v2/oecp"
    );
    assert_eq!(
        oecp_endpoint("http://[::1]:8080").assert_value(),
        "ws://[::1]:8080/native-v2/oecp"
    );
    for invalid in [
        "not a URL",
        "ftp://target.example",
        "ws://target.example",
        "file:///target",
    ] {
        assert_eq!(
            oecp_endpoint(invalid).assert_error().to_string(),
            "public target origin is invalid"
        );
    }

    let identity = direct_identity();
    assert_eq!(identity.principal().as_str(), "direct-target");
    assert_eq!(identity.tenant().as_str(), "direct-target");
    assert_eq!(identity.issued_at_ms(), None);
    assert_eq!(identity.expires_at_ms(), u64::MAX);
    assert!(identity.binding_attributes().iter().next().is_none());
}

#[tokio::test]
async fn direct_serve_rejects_an_invalid_public_origin_before_preparing_storage() {
    let storage =
        openengine_cluster_testkit::TemporaryDirectory::for_test("target-serve-invalid-origin");
    for (case, origin) in [
        ("non-loopback-http", "http://target.example"),
        ("credentials", "https://user@target.example"),
        ("path", "https://target.example/private"),
        ("query", "https://target.example?token=private"),
    ] {
        let path = storage.path(case);
        let error = serve_direct_target(TargetServe {
            listen: "127.0.0.1:0".parse().assert_value(),
            public_origin: origin.to_owned(),
            storage: path.clone(),
            operator_diagnostics_json: false,
            policy: Default::default(),
            reverse: None,
            bootstrap_key_file: None,
        })
        .await
        .assert_error();
        assert!(matches!(error, TargetServeError::InvalidOrigin(_)));
        assert!(!path.exists(), "invalid origin prepared storage for {case}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn direct_serve_shuts_down_cleanly_on_process_signal() {
    if let Some(storage) = std::env::var_os(DIRECT_SERVE_CHILD) {
        serve_direct_target(TargetServe {
            listen: std::env::var(DIRECT_SERVE_LISTEN)
                .assert_value()
                .parse()
                .assert_value(),
            public_origin: "http://127.0.0.1:8080".to_owned(),
            storage: storage.into(),
            operator_diagnostics_json: false,
            policy: Default::default(),
            reverse: None,
            bootstrap_key_file: None,
        })
        .await
        .assert_value();
        return;
    }

    let root =
        openengine_cluster_testkit::TemporaryDirectory::for_test("target-serve-signal-shutdown");
    for (case, signal, await_listener) in [
        ("preparing", libc::SIGTERM, false),
        ("listening", libc::SIGINT, true),
    ] {
        let storage = root.path(case);
        let listen = if await_listener {
            let reservation = std::net::TcpListener::bind("127.0.0.1:0").assert_value();
            let address = reservation.local_addr().assert_value();
            drop(reservation);
            address
        } else {
            "127.0.0.1:0".parse().assert_value()
        };
        let mut command = tokio::process::Command::new(std::env::current_exe().assert_value());
        let null_stdio = std::process::Stdio::null;
        command
            .arg("direct_serve_shuts_down_cleanly_on_process_signal")
            .env(DIRECT_SERVE_CHILD, &storage)
            .env(DIRECT_SERVE_LISTEN, listen.to_string())
            .stdin(null_stdio())
            .stdout(null_stdio())
            .stderr(null_stdio())
            .kill_on_drop(true);
        let mut child = command.spawn().assert_value();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                let ready = if await_listener {
                    direct_target_responds(listen).await
                } else {
                    storage.join("runs.sqlite3").is_file()
                };
                if ready {
                    break;
                }
                assert!(
                    child.try_wait().assert_value().is_none(),
                    "direct target stopped while {case}"
                );
                tokio::task::yield_now().await;
            }
        })
        .await
        .assert_value();

        let pid = i32::try_from(child.id().assert_value()).assert_value();
        // SAFETY: pid identifies the live child owned by this test; both signals are handled.
        assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(2), child.wait())
                .await
                .assert_value()
                .assert_value()
                .success()
        );
    }
}

#[cfg(unix)]
async fn direct_target_responds(listen: std::net::SocketAddr) -> bool {
    let Ok(mut connection) = tokio::net::TcpStream::connect(listen).await else {
        return false;
    };
    if connection
        .write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .await
        .is_err()
    {
        return false;
    }
    let mut response = [0_u8; 16];
    connection
        .read(&mut response)
        .await
        .is_ok_and(|read| read > 0)
}

#[cfg(unix)]
#[tokio::test]
async fn shutdown_waits_for_an_explicit_process_signal() {
    assert!(shutdown_signal().assert_value().now_or_never().is_none());
}

#[tokio::test]
async fn direct_serve_surfaces_hosting_preparation_failures() {
    let root =
        openengine_cluster_testkit::TemporaryDirectory::for_test("target-serve-hosting-refusal");
    let storage = root.path("storage-blocker");
    std::fs::write(&storage, b"not a storage directory").assert_value();

    let error = serve_direct_target(TargetServe {
        listen: "127.0.0.1:0".parse().assert_value(),
        public_origin: "http://127.0.0.1:8080".to_owned(),
        storage,
        operator_diagnostics_json: false,
        policy: Default::default(),
        reverse: None,
        bootstrap_key_file: None,
    })
    .await
    .assert_error();
    assert!(
        matches!(
            error,
            TargetServeError::Hosting(ProductionHostingError::Storage)
        ),
        "unexpected storage preparation error: {error:?}"
    );
}

#[tokio::test]
async fn preparation_fails_closed_before_hosting_for_invalid_private_inputs() {
    let root = openengine_cluster_testkit::TemporaryDirectory::for_test(
        "target-serve-preparation-refusal",
    );
    let occupied = TcpListener::bind("127.0.0.1:0").await.assert_value();
    let cases = [
        (
            TargetServe {
                listen: "127.0.0.1:0".parse().assert_value(),
                public_origin: "http://127.0.0.1:8080".to_owned(),
                storage: root.path("missing-key-storage"),
                operator_diagnostics_json: false,
                policy: Default::default(),
                reverse: None,
                bootstrap_key_file: Some(root.path("missing-bootstrap-key")),
            },
            "authority",
        ),
        (
            TargetServe {
                listen: occupied.local_addr().assert_value(),
                public_origin: "http://127.0.0.1:8080".to_owned(),
                storage: root.path("occupied-listener-storage"),
                operator_diagnostics_json: false,
                policy: Default::default(),
                reverse: None,
                bootstrap_key_file: None,
            },
            "io",
        ),
        (
            TargetServe {
                listen: "127.0.0.1:0".parse().assert_value(),
                public_origin: "ftp://127.0.0.1:8080".to_owned(),
                storage: root.path("invalid-endpoint-storage"),
                operator_diagnostics_json: false,
                policy: Default::default(),
                reverse: None,
                bootstrap_key_file: None,
            },
            "authority",
        ),
    ];
    for (config, expected) in cases {
        let error = prepare_server(&config, &config.public_origin)
            .await
            .assert_error();
        assert!(
            matches!(
                (&error, expected),
                (TargetServeError::Authority(_), "authority") | (TargetServeError::Io(_), "io")
            ),
            "unexpected {expected} error: {error}"
        );
        assert!(!config.storage.exists());
    }
}

#[tokio::test]
async fn private_preparation_consumes_the_bootstrap_key_before_serving() {
    let root = openengine_cluster_testkit::TemporaryDirectory::for_test(
        "target-serve-private-preparation",
    );
    let bootstrap_key = root.path("bootstrap-key");
    std::fs::write(&bootstrap_key, "07".repeat(32)).assert_value();
    #[cfg(unix)]
    std::fs::set_permissions(&bootstrap_key, std::fs::Permissions::from_mode(0o600)).assert_value();
    let config = TargetServe {
        listen: "127.0.0.1:0".parse().assert_value(),
        public_origin: "http://127.0.0.1:8080".to_owned(),
        storage: root.path("storage"),
        operator_diagnostics_json: false,
        policy: Default::default(),
        reverse: None,
        bootstrap_key_file: Some(bootstrap_key.clone()),
    };

    let (server, listener) = prepare_server(&config, &config.public_origin)
        .await
        .assert_value();
    assert!(!bootstrap_key.exists());
    assert!(config.storage.join("runs.sqlite3").is_file());
    drop(listener);
    drop(server);
}

pub(super) fn loopback_config(storage: std::path::PathBuf) -> TargetServe {
    TargetServe {
        listen: "127.0.0.1:0".parse().assert_value(),
        public_origin: "http://127.0.0.1:8080".to_owned(),
        storage,
        operator_diagnostics_json: false,
        policy: Default::default(),
        reverse: None,
        bootstrap_key_file: None,
    }
}

#[tokio::test]
async fn prepared_target_reaches_a_live_listener_and_remains_active_until_cancelled() {
    let root =
        openengine_cluster_testkit::TemporaryDirectory::for_test("target-serve-live-listener");
    let storage = root.path("storage");
    let config = loopback_config(storage.clone());
    let (server, listener) = prepare_server(&config, &config.public_origin)
        .await
        .assert_value();
    let listen = listener.local_addr().assert_value();
    let task = tokio::spawn(serve_prepared(server, listener, std::future::pending()));

    let stream = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            match tokio::net::TcpStream::connect(listen).await {
                Ok(stream) => return stream,
                Err(_) if !task.is_finished() => tokio::task::yield_now().await,
                Err(error) => panic!("direct target stopped before listening: {error}"),
            }
        }
    })
    .await
    .assert_value();
    assert!(storage.join("runs.sqlite3").is_file());
    assert!(!task.is_finished());
    drop(stream);

    task.abort();
    assert!(task.await.assert_error().is_cancelled());
}

#[cfg(all(unix, feature = "ui"))]
#[tokio::test]
async fn direct_target_keeps_ui_profiles_private_to_the_target_account() {
    let root =
        openengine_cluster_testkit::TemporaryDirectory::for_test("target-serve-private-profiles");
    let storage = root.path("storage");
    let mode = |name: &str| {
        std::fs::metadata(storage.join(name))
            .assert_value()
            .permissions()
            .mode()
            & 0o777
    };
    let config = loopback_config(storage.clone());
    let (server, listener) = prepare_server(&config, &config.public_origin)
        .await
        .assert_value();
    let address = listener.local_addr().assert_value();
    let task = tokio::spawn(serve_prepared(server, listener, std::future::pending()));

    // Save one profile the way the browser does: from a catalog template, under the workspace id.
    // Requests reach the bound port while presenting the public origin's authority.
    let client = reqwest::Client::new();
    let host = "127.0.0.1:8080";
    let bootstrap: serde_json::Value = client
        .get(format!("http://{address}/ui/api/bootstrap"))
        .header(reqwest::header::HOST, host)
        .send()
        .await
        .assert_value()
        .json()
        .await
        .assert_value();
    let template = bootstrap["templates"]
        .as_array()
        .assert_value()
        .iter()
        .find(|template| template["id"] == "single-worker:none")
        .assert_value();
    let saved = client
        .post(format!("http://{address}/ui/api/profiles"))
        .header(reqwest::header::HOST, host)
        .header(
            "x-zeroshot-workspace",
            bootstrap["workspace"]["id"].as_str().assert_value(),
        )
        .json(&serde_json::json!({
            "name": "private-profile",
            "graph": template["graph"],
            "runtime": {
                "harness": "codex", "provider": "openai", "size": "small",
                "nodes": {"worker": {"kind": "agent", "model": "opaque-model"}}
            },
            "expectedRevision": null
        }))
        .send()
        .await
        .assert_value();
    assert_eq!(saved.status(), reqwest::StatusCode::OK);
    task.abort();
    let _ = task.await;

    // Run identities can traverse the storage root, so its fixed names must stay owner-only.
    for name in ["profiles.json", "profiles.lock"] {
        assert_eq!(
            mode(name) & 0o077,
            0,
            "{name} is accessible to other accounts"
        );
    }

    // A store written by an earlier target is repaired when the target starts again.
    std::fs::set_permissions(
        storage.join("profiles.json"),
        std::fs::Permissions::from_mode(0o644),
    )
    .assert_value();
    let (server, listener) = prepare_server(&config, &config.public_origin)
        .await
        .assert_value();
    assert_eq!(
        mode("profiles.json"),
        0o600,
        "existing profiles.json was not repaired at target start"
    );
    drop(listener);
    drop(server);
}

#[tokio::test]
async fn direct_target_policy_limits_both_discovery_and_mounted_services() {
    use crate::native_v2_cli::{NativeV2CliCommand, parse_native_v2_args};
    let root = tempfile::tempdir().assert_value();
    let args = [
        "target",
        "serve",
        "--listen",
        "127.0.0.1:0",
        "--public-origin",
        "http://127.0.0.1:8080",
        "--storage",
        root.path().to_str().assert_value(),
        "--max-concurrent-runs",
        "3",
        "--disable-capability",
        "checkpoints,files,run-workspaces,history,memory",
        "--hide-provider",
        "codex/openai",
        "--label",
        "pool=lab",
        "--gpu-count",
        "2",
    ];
    let NativeV2CliCommand::TargetServe(config) =
        parse_native_v2_args(args.map(std::ffi::OsString::from)).assert_value()
    else {
        panic!("expected target serve")
    };
    assert!(config.reverse.is_none());
    let (server, listener) = prepare_server(&config, &config.public_origin)
        .await
        .assert_value();
    let doc: openengine_cluster_protocol::TargetDiscoveryDocument =
        discovery(server, listener).await;
    let ext = doc.extensions;
    assert!(ext.files.is_none() && ext.memory_export.is_none());
    assert!(ext.run_workspaces.is_none() && ext.workspace_checkpoints.is_none());
    assert!(ext.workspace_recovery.is_none() && ext.run_suspension.is_none());
    assert!(ext.workspace_checkpoint_opt_out.is_some());
    let caps = ext.execution_capabilities.assert_value();
    assert_eq!(caps.slots, Some(3));
    assert_eq!(caps.gpu_count, Some(2));
    assert_eq!(caps.labels["pool"], "lab");
    assert!(caps.contained && caps.connections.is_empty());
    assert!(!caps.run_workspaces && !caps.files && !caps.file_inputs);
    assert!(!caps.history && !caps.memory && !caps.checkpoints);
    assert!(!caps.native_login && caps.native_providers.is_empty());
}

async fn discovery<T: serde::de::DeserializeOwned>(
    server: Arc<NativeV2TargetServer>,
    listener: TcpListener,
) -> T {
    let address = listener.local_addr().assert_value();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let serving = tokio::spawn(serve_prepared(server, listener, async {
        let _ = stopped.await;
    }));
    let discovery = reqwest::get(format!("http://{address}/.well-known/zeroshot-native-v2"))
        .await
        .assert_value()
        .json()
        .await
        .assert_value();
    stop.send(()).assert_value();
    serving.await.assert_value().assert_value();
    discovery
}
