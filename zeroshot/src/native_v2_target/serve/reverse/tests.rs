use super::*;
use crate::native_v2_target::TargetEndpoint;
use openengine_cluster_testkit::assertions::AssertValue;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

async fn enrollment_fixture() -> (tempfile::TempDir, std::path::PathBuf, TcpListener, String) {
    let root = tempfile::tempdir().assert_value();
    let directory = prepare_storage(root.path(), false).assert_value();
    let listener = TcpListener::bind("127.0.0.1:0").await.assert_value();
    let endpoint = format!("http://{}", listener.local_addr().assert_value());
    (root, directory, listener, endpoint)
}

fn config(origin: &str) -> ReverseTargetConfig {
    ReverseTargetConfig {
        origin: origin.to_owned(),
        registration: None,
        enrollment_code: None,
        enrollment_file: None,
        rotate: false,
        contained: false,
    }
}

#[test]
fn registered_origin_validation_confines_credentials() {
    assert!(origin("http://unencrypted.example").is_err());
    assert!(origin("https://platform.example/path").is_err());
    assert!(origin("https://name:pw@platform.example").is_err());
    assert!(origin("http://127.0.0.1:8100").is_ok());
    assert!(origin("https://platform.example").is_ok());
    for other in [
        "http://localhost:42",
        "http://127.0.0.1:0",
        "http://127.0.0.1:42@other",
        "https://example.org",
    ] {
        assert!(TargetEndpoint::reverse(other, "token").is_err());
    }
    assert!(TargetEndpoint::reverse("http://127.0.0.1:42", "secret\nheader").is_err());
}

#[tokio::test]
async fn registered_identity_is_private_restartable_and_bound_to_one_origin() {
    let (root, directory, listener, endpoint) = enrollment_fixture().await;
    let mut registration = config(&endpoint);
    let code = root.path().join("enroll");
    std::fs::write(&code, "one-use\n").assert_value();
    registration.enrollment_file = Some(code.clone());
    let cli = Client::builder().no_proxy().build().assert_value();
    let exchange = async {
        let (mut socket, _) = listener.accept().await.assert_value();
        let mut buffer = vec![0; 4096];
        let n = socket.read(&mut buffer).await.assert_value();
        let head = String::from_utf8_lossy(&buffer[..n]).to_ascii_lowercase();
        assert!(head.contains("post /api/v1/registered-targets/enroll"));
        assert!(head.contains("authorization: bearer one-use"));
        let json = serde_json::json!({"targetId":Uuid::now_v7().to_string(), "token":"second"})
            .to_string();
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
            json.len()
        );
        socket.write_all(reply.as_bytes()).await.assert_value();
    };
    let (_, enrolled) = tokio::join!(exchange, identity(&cli, root.path(), &registration));
    assert_eq!(enrolled.assert_value().credential.token, "second");
    std::fs::remove_file(code).assert_value();
    let mut loaded = identity(&cli, root.path(), &registration)
        .await
        .assert_value();
    assert_eq!(loaded.credential.token, "second");
    loaded.initialized = true;
    loaded.persist(&directory, true).assert_value();
    assert!(identity(&cli, root.path(), &registration).await.is_err());
    assert!(
        identity(&cli, root.path(), &config("https://other.example"))
            .await
            .is_err()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = directory
            .join("identity.json")
            .metadata()
            .assert_value()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

fn registered_config() -> (tempfile::TempDir, TargetServe) {
    let root = tempfile::tempdir().assert_value();
    let mut options = super::super::tests::loopback_config(root.path().to_owned());
    options.reverse = Some(config("https://platform.example"));
    (root, options)
}

#[tokio::test]
async fn runner_enforces_its_advertised_transport_limit() {
    use crate::target_client::RunnerAdvertisement;
    let (_root, mut options) = registered_config();
    options.policy = policy(&["--max-concurrent-runs", "4"]);
    let (target, _) = prepare_target(&options, None, None).await.assert_value();
    let hello = greeting(&target).assert_value().into_text().assert_value();
    let advertised: RunnerAdvertisement = serde_json::from_str(&hello).assert_value();
    assert_eq!(advertised.version, 1);
    assert_eq!(advertised.capabilities.slots, 4);
    assert_eq!(
        openengine_cluster_protocol::TargetExecutionCapabilities::try_from(advertised.capabilities)
            .assert_value(),
        target
            .execution_capabilities()
            .assert_value()
            .assert_value()
    );
    let (mut service, mut output) = streams::Streams::new(target, None);
    let overflow = u32::try_from(advertised.transport.max_streams).assert_value() + 1;
    for id in 1..=overflow {
        let mut bytes = id.to_be_bytes().to_vec();
        bytes.push(1);
        bytes.extend_from_slice(b"http://127.0.0.1:8100");
        service
            .dispatch(Message::binary(bytes))
            .await
            .assert_value();
    }
    let close = tokio::time::timeout(Duration::from_secs(5), output.recv())
        .await
        .assert_value()
        .assert_value()
        .into_data();
    assert_eq!(&close[..4], &overflow.to_be_bytes());
    assert_eq!(&close[4..], &[3]);
}

#[tokio::test]
async fn registered_stream_dispatches_existing_discovery_and_rejects_non_relay_origins() {
    let (_root, options) = registered_config();
    let (target, _) = prepare_target(&options, None, None).await.assert_value();
    let (mut service, mut output) = streams::Streams::new(target, None);
    let wire = |id: u8, tag: u8, data: &[u8]| {
        let mut bytes = vec![0, 0, 0, id, tag];
        bytes.extend_from_slice(data);
        Message::binary(bytes)
    };
    assert!(
        service
            .dispatch(wire(1, 1, b"https://example.com"))
            .await
            .is_err()
    );
    service
        .dispatch(wire(2, 1, b"http://127.0.0.1:8100"))
        .await
        .assert_value();
    let mut slow = service.stall(3);
    for _ in 0..streams::WINDOW {
        service
            .dispatch(wire(3, 2, b"waiting"))
            .await
            .assert_value();
    }
    tokio::time::sleep(Duration::from_millis(150)).await;
    let request = b"GET /.well-known/zeroshot-native-v2 HTTP/1.1\r\nHost: 127.0.0.1:8100\r\n\r\n";
    for part in request.chunks(16) {
        service.dispatch(wire(2, 2, part)).await.assert_value();
    }
    let mut credits = 0;
    let mut reply = Vec::new();
    loop {
        let next = tokio::time::timeout(Duration::from_secs(5), output.recv())
            .await
            .assert_value()
            .assert_value();
        let bytes = next.into_data();
        assert_eq!(&bytes[..4], &[0, 0, 0, 2]);
        if bytes[4] == 3 {
            break;
        }
        if bytes[4] == 4 {
            assert_eq!(bytes.len(), 5);
            credits += 1;
        } else {
            reply.extend_from_slice(&bytes[5..]);
        }
    }
    assert_eq!(credits, request.chunks(16).count());
    for _ in 0..streams::WINDOW {
        assert_eq!(slow.try_recv().assert_value(), b"waiting");
    }
    assert!(!slow.is_closed());
    let response = String::from_utf8(reply).assert_value();
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    let (_, body) = response.split_once("\r\n\r\n").assert_value();
    let document: openengine_cluster_protocol::TargetDiscoveryDocument =
        serde_json::from_str(body).assert_value();
    assert!(document.extensions.deferred_provider_access.is_some());
    assert!(document.extensions.workspace_recovery.is_none());
    assert!(document.extensions.run_profiles.is_none());
    assert!(document.extensions.memory_export.is_none());
    assert!(document.extensions.run_suspension.is_none());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn registered_contained_writers_can_traverse_workspaces_but_not_runner_credentials() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = tempfile::tempdir().assert_value();
    let credentials = prepare_storage(root.path(), true).assert_value();
    let identity = Identity {
        origin: "https://platform.example".to_owned(),
        credential: Credential {
            target_id: Uuid::now_v7().to_string(),
            token: "runner-only".to_owned(),
        },
        initialized: false,
    };
    identity.persist(&credentials, false).assert_value();
    let scoped = identity.storage(root.path()).assert_value();
    let mut options = super::super::tests::loopback_config(scoped.clone());
    let mut registration = config(&identity.origin);
    registration.contained = true;
    options.reverse = Some(registration);
    let (_target, _controller) = prepare_target(&options, None, None).await.assert_value();
    let mode = |path: &Path| path.metadata().assert_value().permissions().mode() & 0o777;
    assert_eq!(mode(&credentials), 0o700);
    assert_eq!(mode(&credentials.join("identity.json")), 0o600);
    assert_eq!(mode(&scoped.join("runs.sqlite3")), 0o600);
    let runs = scoped.join("runs");
    for path in runs.ancestors().take_while(|p| p.starts_with(root.path())) {
        assert_eq!(mode(path), 0o711);
    }
}

fn policy(flags: &[&str]) -> crate::native_v2_cli::TargetPolicy {
    use crate::native_v2_cli::{NativeV2CliCommand, parse_native_v2_args};
    let args = [
        "target",
        "serve",
        "--connect",
        "https://example.org",
        "--storage",
        "runner",
    ];
    let result =
        parse_native_v2_args(args.iter().chain(flags).map(std::ffi::OsString::from)).assert_value();
    let NativeV2CliCommand::TargetServe(serve) = result else {
        panic!("expected target serve")
    };
    serve.policy
}

fn hello(policy: &crate::native_v2_cli::TargetPolicy, contained: bool) -> Result<Message, Error> {
    use crate::native_v2_hosting::{ProductionHostingConfig, ProductionTargetControllerFactory};
    let factory = ProductionTargetControllerFactory::new(ProductionHostingConfig {
        memory_storage: Some(Default::default()),
        ..Default::default()
    })
    .registered(contained)
    .with_target_policy(policy.clone());
    greeting(&factory.target_authority())
}

#[test]
fn registered_policy_can_only_reduce_discovered_features() {
    let cfg = policy(&[
        "--disable-capability",
        "history,upstream-proxy,checkpoints",
        "--disable-capability",
        "connections,memory,native-login",
    ]);
    for contained in [false, true] {
        let hello = hello(&cfg, contained)
            .assert_value()
            .into_text()
            .assert_value();
        let parsed: serde_json::Value = serde_json::from_str(&hello).assert_value();
        assert_eq!(
            parsed["transport"],
            serde_json::json!({"maxStreams":32, "receiveWindow":16})
        );
        let c = &parsed["capabilities"];
        assert!(c.get("maxStreams").is_none());
        assert_eq!(c["execution"], true);
        assert_eq!(c["slots"], 1);
        for k in [
            "nativeLogin",
            "history",
            "memory",
            "upstreamProxy",
            "managedMcp",
            "checkpoints",
        ] {
            assert_eq!(c[k], false, "{k}");
        }
        assert_eq!(c["connections"], serde_json::json!([]));
        assert_eq!(c["connectionFields"], serde_json::json!({}));
        assert_eq!(c["nativeProviders"], serde_json::json!([]));
    }
}

#[test]
fn registered_policy_allows_selective_fallback() {
    use crate::native_v2_cli::OptionalCapability as Cap;
    let policy = policy(&[
        "--hide-provider",
        "codex/openai",
        "--hide-connection",
        "github",
        "--disable-capability",
        "managed-mcp",
    ]);
    assert!(!policy.provider("codex/openai"));
    assert!(policy.provider("pi/openai"));
    assert!(!policy.connection("github"));
    assert!(policy.connection("other"));
    assert!(policy.offers(Cap::UpstreamProxy));
    assert!(!policy.offers(Cap::ManagedMcp));
    assert!(policy.offers(Cap::Memory));
    assert!(policy.offers(Cap::History));
}

#[test]
fn registered_policy_rejects_invalid_overrides() {
    for (flag, value) in [
        ("--hide-provider", "openai"),
        ("--hide-connection", ""),
        ("--disable-capability", "execution"),
        ("--label", "empty="),
        ("--label", "secret=two words"),
        ("--gpu-count", "65536"),
        ("--max-concurrent-runs", "0"),
        ("--max-concurrent-runs", "32768"),
    ] {
        let args = [
            "target",
            "serve",
            "--connect",
            "https://example.org",
            "--storage",
            "runner",
            flag,
            value,
        ];
        assert!(
            crate::native_v2_cli::parse_native_v2_args(args.map(std::ffi::OsString::from)).is_err()
        );
    }
}

#[test]
fn registered_policy_advertises_large_label_sets() {
    let flags: Vec<_> = (0..256).map(|i| format!("--label=key{i}=zone")).collect();
    let cfg = policy(&flags.iter().map(String::as_str).collect::<Vec<_>>());
    let body = hello(&cfg, false).assert_value().into_text().assert_value();
    let value = serde_json::from_str::<serde_json::Value>(&body).assert_value();
    let labels = &value["capabilities"]["labels"];
    assert_eq!(labels.as_object().assert_value().len(), 256);
    assert_eq!(labels["key255"], "zone");
}

#[test]
fn registered_policy_reports_only_declared_resources() {
    let caps = |cfg: &crate::native_v2_cli::TargetPolicy| {
        let body = hello(cfg, false).assert_value().into_text().assert_value();
        serde_json::from_str::<serde_json::Value>(&body).assert_value()["capabilities"].clone()
    };
    let original = caps(&Default::default());
    assert!(original.get("gpuCount").is_none() && original.get("labels").is_none());
    let cfg = policy(&[
        "--label",
        "zone=eu-1",
        "--gpu-count",
        "2",
        "--label",
        "pool=lab",
    ]);
    let caps = caps(&cfg);
    assert_eq!(caps["gpuCount"], 2);
    assert_eq!(
        caps["labels"],
        serde_json::json!({"zone":"eu-1","pool":"lab"})
    );
    assert_eq!(caps["slots"], 1);
    let args = [
        "target",
        "serve",
        "--connect",
        "https://example.org",
        "--storage",
        "runner",
        "--label",
        "a=b",
        "--label",
        "a=c",
    ];
    assert!(
        crate::native_v2_cli::parse_native_v2_args(args.map(std::ffi::OsString::from)).is_err()
    );
}

#[test]
fn registered_workspaces_and_file_capabilities_follow_target_policy() {
    for (contained, disabled, expected) in [
        (true, "", [false, false, false]),
        (false, "", [true, true, true]),
        (false, "run-workspaces", [false, true, true]),
        (false, "file-inputs", [true, false, true]),
        (false, "files", [true, true, false]),
        (false, "files,file-inputs", [true, false, false]),
        (
            false,
            "run-workspaces,file-inputs,files",
            [false, false, false],
        ),
    ] {
        let cfg = if disabled.is_empty() {
            Default::default()
        } else {
            policy(&["--disable-capability", disabled])
        };
        let body = hello(&cfg, contained)
            .assert_value()
            .into_text()
            .assert_value();
        let doc: serde_json::Value = serde_json::from_str(&body).assert_value();
        for (name, value) in ["runWorkspaces", "fileInputs", "files"]
            .into_iter()
            .zip(expected)
        {
            assert_eq!(doc["capabilities"][name], value);
        }
    }
}

#[path = "file_tests.rs"]
mod file_tests;

#[path = "enrollment_tests.rs"]
mod enrollment_tests;

#[test]
fn oversized_advertisement_is_rejected_before_connecting() {
    let mut cfg = crate::native_v2_cli::TargetPolicy::default();
    cfg.labels = (0..1024)
        .map(|i| (format!("k{i}"), "v".repeat(64)))
        .collect();
    assert!(
        matches!(hello(&cfg, false),Err(Error::Registration(message)) if message.contains("frame size"))
    );
}
