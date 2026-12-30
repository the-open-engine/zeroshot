//! Real shipped CLI against local state and the persistent direct-target HTTP boundary.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use openengine_cluster_protocol::{
    FileAddress, FilePath, FileRequest, FileScope, IdempotencyKey, TARGET_FILES_MEDIA_TYPE,
};
use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};

struct Fixture {
    root: tempfile::TempDir,
}
impl Fixture {
    fn new() -> Self {
        Self {
            root: tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap(),
        }
    }
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_zeroshot"));
        command
            .env_remove("ZEROSHOT_API_KEY")
            .env_remove("ZEROSHOT_ORGANIZATION")
            .env("ZEROSHOT_STATE_DIR", self.root.path().join("state"))
            .env("ZEROSHOT_CONFIG_DIR", self.root.path().join("config"))
            .env("NO_PROXY", "127.0.0.1,localhost,::1")
            .kill_on_drop(true);
        command
    }
    async fn cli(&self, args: &[&str]) -> Value {
        let output =
            tokio::time::timeout(Duration::from_secs(30), self.command().args(args).output())
                .await
                .unwrap()
                .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
    fn source(&self) -> PathBuf {
        let path = self.root.path().join("source");
        for directory in ["a", "b", "empty"] {
            std::fs::create_dir_all(path.join(directory)).unwrap();
        }
        std::fs::write(path.join("a/same.bin"), binary_data()).unwrap();
        std::fs::write(path.join("b/same.bin"), [128, 42, 0]).unwrap();
        path
    }
    async fn serve(&self, listen: std::net::SocketAddr) -> Child {
        let mut command = self.command();
        let stderr = self.root.path().join("serve.stderr");
        let mut child = command
            .args([
                "target",
                "serve",
                "--listen",
                &listen.to_string(),
                "--public-origin",
                &format!("http://{listen}"),
                "--storage",
            ])
            .arg(self.root.path().join("volume"))
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&stderr).unwrap())
            .spawn()
            .unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Some(status) = child.try_wait().unwrap() {
                    panic!("direct target exited {status}: {}", startup_stderr(&stderr));
                }
                if client
                    .get(format!("http://{listen}/.well-known/zeroshot-native-v2"))
                    .send()
                    .await
                    .is_ok()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|error| {
            panic!(
                "direct target did not listen: {error}: {}",
                startup_stderr(&stderr)
            )
        });
        child
    }
}

fn startup_stderr(path: &Path) -> String {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .unwrap()
        .take(4096)
        .read_to_end(&mut bytes)
        .unwrap();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn binary_data() -> Vec<u8> {
    // Exceed the existing target JSON-body ceiling to exercise the separate binary route.
    [0, 255, 17, 0]
        .into_iter()
        .cycle()
        .take(4 * 1024 * 1024 + 17)
        .collect()
}

fn assert_tree(path: &Path) {
    assert_eq!(
        std::fs::read(path.join("a/same.bin")).unwrap(),
        binary_data()
    );
    assert_eq!(
        std::fs::read(path.join("b/same.bin")).unwrap(),
        [128, 42, 0]
    );
    assert!(path.join("empty").is_dir());
}

#[tokio::test]
async fn actual_cli_round_trips_local_binary_tree_empty_members_and_scopes() {
    let fixture = Fixture::new();
    let source = fixture.source();
    let private = fixture
        .cli(&["file", "stage", source.to_str().unwrap()])
        .await;
    assert_eq!(private["kind"], "staged");
    let replay = fixture
        .cli(&[
            "file",
            "stage",
            source.to_str().unwrap(),
            "--run-id",
            private["runId"].as_str().unwrap(),
            "--operation",
            private["operation"].as_str().unwrap(),
        ])
        .await;
    assert_eq!(replay, private);
    assert!(
        fixture.cli(&["file", "list"]).await["paths"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    fixture
        .cli(&[
            "file",
            "upload",
            source.to_str().unwrap(),
            "data/tree",
            "--operation",
            "upload-one",
        ])
        .await;
    fixture
        .cli(&[
            "file",
            "upload",
            source.join("a/same.bin").to_str().unwrap(),
            "binary",
            "--scope",
            "org",
        ])
        .await;
    let paths = fixture.cli(&["file", "list"]).await;
    assert_eq!(paths["paths"].as_array().unwrap().len(), 1);
    let entries = fixture.cli(&["file", "list", "data/tree"]).await;
    assert_eq!(entries["entries"].as_array().unwrap().len(), 6);
    let output = fixture.root.path().join("download");
    fixture
        .cli(&["file", "download", "data/tree", output.to_str().unwrap()])
        .await;
    assert_tree(&output);
    let empty = fixture.root.path().join("empty-download");
    fixture
        .cli(&[
            "file",
            "download",
            "data/tree",
            empty.to_str().unwrap(),
            "--member",
            "empty",
        ])
        .await;
    assert!(empty.is_dir());
    assert_eq!(std::fs::read_dir(empty).unwrap().count(), 0);
    let member = fixture.root.path().join("member");
    fixture
        .cli(&[
            "file",
            "download",
            "data/tree",
            member.to_str().unwrap(),
            "--member",
            "b/same.bin",
        ])
        .await;
    assert_eq!(std::fs::read(&member).unwrap(), [128, 42, 0]);
    let org = fixture.root.path().join("org");
    fixture
        .cli(&[
            "file",
            "download",
            "binary",
            org.to_str().unwrap(),
            "--scope",
            "org",
        ])
        .await;
    assert_eq!(std::fs::read(org).unwrap(), binary_data());
    fixture.cli(&["file", "remove", "data/tree"]).await;
    assert!(
        fixture.cli(&["file", "list"]).await["paths"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        fixture.cli(&["file", "list", "--scope", "org"]).await["paths"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let refused = fixture
        .command()
        .args([
            "file",
            "upload",
            source.to_str().unwrap(),
            "result",
            "--run",
            "one",
        ])
        .output()
        .await
        .unwrap();
    assert!(!refused.status.success());
}

// Use the public library as a downstream crate against the shipped target, without registering it.
#[tokio::test]
async fn explicit_client_lists_a_direct_target_without_cli_registration() {
    let (_fixture, mut child, address) = regressions::unregistered_target().await;
    let endpoint =
        zeroshot_engine::target_client::TargetEndpoint::direct(&format!("http://{address}"))
            .unwrap();
    let page = tokio::time::timeout(
        Duration::from_secs(15),
        endpoint.client().list(Default::default()),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(page.runs.is_empty());
    child.kill().await.unwrap();
}

#[tokio::test]
async fn actual_cli_direct_target_preserves_volume_after_process_restart_and_rejects_truncated_upload()
 {
    let fixture = Fixture::new();
    let source = fixture.source();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let listen = listener.local_addr().unwrap();
    drop(listener);
    let mut child = fixture.serve(listen).await;
    let added = fixture
        .command()
        .args([
            "target",
            "add",
            "disk",
            "--url",
            &format!("http://{listen}"),
            "--direct",
        ])
        .output()
        .await
        .unwrap();
    assert!(
        added.status.success(),
        "{}",
        String::from_utf8_lossy(&added.stderr)
    );
    let private = fixture
        .cli(&[
            "file",
            "stage",
            source.to_str().unwrap(),
            "--target",
            "disk",
        ])
        .await;
    assert_eq!(private["kind"], "staged");
    let replay = fixture
        .cli(&[
            "file",
            "stage",
            source.to_str().unwrap(),
            "--target",
            "disk",
            "--run-id",
            private["runId"].as_str().unwrap(),
            "--operation",
            private["operation"].as_str().unwrap(),
        ])
        .await;
    assert_eq!(replay, private);
    assert!(
        fixture.cli(&["file", "list", "--target", "disk"]).await["paths"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    fixture
        .cli(&[
            "file",
            "upload",
            source.to_str().unwrap(),
            "data/tree",
            "--target",
            "disk",
            "--operation",
            "upload-one",
        ])
        .await;
    fixture
        .cli(&[
            "file",
            "upload",
            source.to_str().unwrap(),
            "data/tree",
            "--target",
            "disk",
            "--operation",
            "upload-one",
        ])
        .await;
    // A known Content-Length followed by an incomplete binary tree cannot replace prior bytes.
    let request = FileRequest::Replace {
        address: FileAddress {
            scope: FileScope::User,
            path: FilePath::new("data/tree").unwrap(),
        },
        operation: IdempotencyKey::new("truncated").unwrap(),
    };
    let metadata = serde_json::to_vec(&request).unwrap();
    let mut socket = tokio::net::TcpStream::connect(listen).await.unwrap();
    socket.write_all(format!("POST /native-v2/files HTTP/1.1\r\nHost: {listen}\r\nContent-Type: {TARGET_FILES_MEDIA_TYPE}\r\nContent-Length: {}\r\n\r\n", metadata.len()+4+10000).as_bytes()).await.unwrap();
    socket
        .write_all(&(metadata.len() as u32).to_be_bytes())
        .await
        .unwrap();
    socket.write_all(&metadata).await.unwrap();
    socket.write_all(b"OEFILES1partial").await.unwrap();
    socket.shutdown().await.unwrap();
    drop(socket);
    child.kill().await.unwrap();
    child.wait().await.unwrap();
    let mut child = fixture.serve(listen).await;
    let entries = fixture
        .cli(&["file", "list", "data/tree", "--target", "disk"])
        .await;
    assert_eq!(entries["entries"].as_array().unwrap().len(), 6);
    let output = fixture.root.path().join("download");
    fixture
        .cli(&[
            "file",
            "download",
            "data/tree",
            output.to_str().unwrap(),
            "--target",
            "disk",
        ])
        .await;
    assert_tree(&output);
    assert!(
        fixture.cli(&["file", "list"]).await["paths"]
            .as_array()
            .unwrap()
            .is_empty(),
        "named transfer must not populate local library"
    );
    fixture
        .cli(&["file", "remove", "data/tree", "--target", "disk"])
        .await;
    child.kill().await.unwrap();
    child.wait().await.unwrap();
}

#[tokio::test]
async fn old_target_keeps_discovery_and_refuses_file_commands_before_transfer() {
    use tokio::io::AsyncReadExt;
    use openengine_cluster_protocol::{TargetDiscoveryDocument, TargetAuthentication};
    let fixture = Fixture::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let listen = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        for _ in 0..2 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            loop {
                let byte = socket.read_u8().await.unwrap();
                request.push(byte);
                if request.ends_with(b"\r\n\r\n") {
                    break;
                }
                assert!(request.len() <= 32768);
            }
            assert!(request.starts_with(b"GET /.well-known/zeroshot-native-v2 "));
            let document = TargetDiscoveryDocument::direct(TargetAuthentication::None)
                .with_run_sizes(zeroshot_engine::native_v2_hosting::host_run_sizes());
            let response = serde_json::to_vec(&document).unwrap();
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", response.len()).as_bytes()).await.unwrap();
            socket.write_all(&response).await.unwrap();
            socket.shutdown().await.unwrap();
        }
    });
    let added = fixture
        .command()
        .args([
            "target",
            "add",
            "older",
            "--url",
            &format!("http://{listen}"),
            "--direct",
        ])
        .output()
        .await
        .unwrap();
    assert!(
        added.status.success(),
        "{}",
        String::from_utf8_lossy(&added.stderr)
    );
    let refused = fixture
        .command()
        .args(["file", "list", "--target", "older"])
        .output()
        .await
        .unwrap();
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .contains("does not advertise openengine.target-files/v1")
    );
    server.await.unwrap();
}

#[path = "native_v2_files/regressions.rs"]
mod regressions;

#[path = "native_v2_files/failures.rs"]
mod failures;

#[tokio::test]
async fn cleanup_cli_retains_libraries_and_live_outputs_on_local_and_direct_disk_hosts() {
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use openengine_cluster_protocol::{FieldName, RunId, UnixTimestampMillis};
    use openengine_cluster_server::identity::{
        BindingAttributes, ConnectionIdentity, ConnectionIdentityConfig, PrincipalId, TenantId,
    };
    use zeroshot_engine::execution::driver::DriverCancellation;
    use zeroshot_engine::native_v2_files::{
        DiskFileStore, FileAccess, FilePublicationOwner, SingleAccountFiles,
    };
    use zeroshot_engine::native_v2_files::publication::FilePublication;
    for direct in [false, true] {
        let fixture = Fixture::new();
        let source = fixture.source();
        let principal = if direct { "direct-target" } else { "local" };
        let mut child = None;
        if direct {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let listen = listener.local_addr().unwrap();
            drop(listener);
            child = Some(fixture.serve(listen).await);
            let added = fixture
                .command()
                .args([
                    "target",
                    "add",
                    "disk",
                    "--url",
                    &format!("http://{listen}"),
                    "--direct",
                ])
                .output()
                .await
                .unwrap();
            assert!(
                added.status.success(),
                "{}",
                String::from_utf8_lossy(&added.stderr)
            );
        }
        let target_args: &[&str] = if direct { &["--target", "disk"] } else { &[] };
        let mut upload = vec![
            "file",
            "upload",
            source.to_str().unwrap(),
            "library",
            "--operation",
            "retained-library",
        ];
        upload.extend_from_slice(target_args);
        fixture.cli(&upload).await;
        let store_root = fixture.root.path().join(if direct {
            "volume/files"
        } else {
            "state/files"
        });
        let store = DiskFileStore::open(
            store_root,
            principal.to_owned(),
            Arc::new(SingleAccountFiles {
                principal: principal.to_owned(),
                tenant: principal.to_owned(),
            }),
        )
        .unwrap();
        let identity = ConnectionIdentity::new(ConnectionIdentityConfig {
            principal: PrincipalId::new(principal),
            tenant: TenantId::new(principal),
            issued_at_ms: None,
            expires_at_ms: u64::MAX,
            binding_attributes: BindingAttributes::default(),
        });
        let (_sender, cancellation) = tokio::sync::watch::channel(false);
        let selected = BTreeMap::from([(FieldName::new("tree").unwrap(), "source".to_owned())]);
        store
            .capture_publication(
                &FileAccess {
                    target: principal,
                    identity: &identity,
                },
                fixture.root.path(),
                &FilePublication {
                    public_run_id: None,
                    owner: FilePublicationOwner::Final {
                        run_id: RunId::new("retained-publication"),
                    },
                    paths: selected,
                    inputs: Vec::new(),
                    now: UnixTimestampMillis::new(1).unwrap(),
                    cancellation: DriverCancellation::new(cancellation),
                    preflight: Arc::new(|_| Ok(())),
                },
            )
            .unwrap();
        drop(store);
        let mut cleanup = vec!["cleanup"];
        cleanup.extend_from_slice(target_args);
        let first = fixture.cli(&cleanup).await;
        assert_eq!(first["publications"], 1);
        assert_eq!(first["checkpointLineages"], 0);
        assert_eq!(fixture.cli(&cleanup).await["publications"], 0);
        cleanup.push("--all");
        assert_eq!(fixture.cli(&cleanup).await["publications"], 0);
        let mut list = vec!["file", "list"];
        list.extend_from_slice(target_args);
        assert_eq!(
            fixture.cli(&list).await["paths"].as_array().unwrap().len(),
            1
        );
        assert_tree(&source); // The user's working files are never a cleanup selection.
        if let Some(child) = &mut child {
            child.kill().await.unwrap();
            child.wait().await.unwrap();
        }
    }
}
