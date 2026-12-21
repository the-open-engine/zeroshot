use super::*;
use crate::execution::platform::{private_file, FileAccess};
use openengine_cluster_server::ClusterBackend;
use openengine_cluster_server::admission::CancellationSignal;
use openengine_cluster_server::identity::{
    BindingAttributes, ConnectionBinding, ConnectionIdentity, ConnectionIdentityConfig,
    PrincipalId, StaticConnectionIdentityResolver, SystemConnectionTime, TenantId,
};
use openengine_cluster_server::stdio::{NdjsonIo, serve_ndjson_until_shutdown};
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A live controller as other modules' tests see it: the run's held lease and its endpoint,
/// answered by `backend` in place of a ledger and a runtime.
pub(crate) struct ServedEndpoint {
    _lease: ControllerLease,
    serving: tokio::task::JoinHandle<()>,
    connections: Arc<AtomicUsize>,
}

impl ServedEndpoint {
    pub(crate) fn start<B: ClusterBackend>(
        paths: &PortableControllerPaths,
        backend: Arc<B>,
    ) -> Self {
        let lease = ControllerLease::acquire(paths.lease()).unwrap();
        let listener = super::super::transport::Listener::bind(&paths.socket()).unwrap();
        let connections = Arc::new(AtomicUsize::new(0));
        let accepted = connections.clone();
        let serving = tokio::spawn(async move {
            while let Ok(stream) = listener.accept().await {
                accepted.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(serve_endpoint(stream, backend.clone()));
            }
        });
        Self {
            _lease: lease,
            serving,
            connections,
        }
    }

    pub(crate) fn connections(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }
}

async fn serve_endpoint<B: ClusterBackend>(
    stream: super::super::transport::Server,
    backend: Arc<B>,
) {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
    let (reader, mut writer) = tokio::io::split(stream);
    let mut reader = tokio::io::BufReader::new(reader);
    let mut first = String::new();
    if reader.read_line(&mut first).await.is_err() {
        return;
    }
    if serde_json::from_str::<serde_json::Value>(&first)
        .is_ok_and(|frame| frame["method"] == super::super::process::LOCAL_FORCE_METHOD)
    {
        let request: openengine_cluster_protocol::JsonRpcRequest<
            openengine_cluster_protocol::RunForceParams,
        > = serde_json::from_str(&first).unwrap();
        let response = match backend
            .run_force(
                &openengine_cluster_server::ConnectionContext::default(),
                request.params,
            )
            .await
        {
            Ok(result) => serde_json::json!({"jsonrpc":"2.0","id":request.id,"result":result}),
            Err(error) => serde_json::json!({"jsonrpc":"2.0","id":request.id,"error":{
                "code":openengine_cluster_protocol::APPLICATION_ERROR,"message":error.message,
                "data":{"code":error.code,"details":error.details}}}),
        };
        let _ = writer.write_all(format!("{response}\n").as_bytes()).await;
        return;
    }
    let identity = ConnectionIdentity::new(ConnectionIdentityConfig {
        principal: PrincipalId::new("local-controller"),
        tenant: TenantId::new("local-run"),
        issued_at_ms: None,
        expires_at_ms: u64::MAX,
        binding_attributes: BindingAttributes::default(),
    });
    let _ = serve_ndjson_until_shutdown(
        ConnectionBinding::new(
            backend,
            StaticConnectionIdentityResolver::new(identity),
            SystemConnectionTime,
            CancellationSignal::default(),
        ),
        NdjsonIo::new(
            std::io::Cursor::new(first.into_bytes()).chain(reader),
            writer,
            tokio::io::sink(),
        ),
        std::future::pending(),
    )
    .await;
}

impl Drop for ServedEndpoint {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

struct Fixture {
    _root: tempfile::TempDir,
    paths: PortableControllerPaths,
    id: RunId,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let storage = root.path().join("storage");
        platform::create_private_directory(&storage).unwrap();
        let paths = PortableControllerPaths::new(storage);
        let id = RunId::new("0199f33f-3b44-7d21-9000-000000000001");
        Self {
            _root: root,
            paths,
            id,
        }
    }

    fn ready(&self, pid: u32, lease: &ControllerLease) {
        let ready = PortableControllerReady {
            kind: "zeroshot.portable-controller-ready/v1".into(),
            run_id: self.id.clone(),
            socket: self.paths.socket(),
            pid,
            lease_identity: Some(lease.identity()),
        };
        let mut file = private_file(&self.paths.ready(), FileAccess::ReadWrite).unwrap();
        file.set_len(0).unwrap();
        file.write_all(&serde_json::to_vec(&ready).unwrap())
            .unwrap();
    }

    async fn state(&self) -> ControllerObservation {
        match check_controller(&self.paths, &self.id).await {
            ControllerAvailability::Unavailable { observation, .. } => observation,
            _ => panic!("expected an unavailable controller"),
        }
    }
}

fn exited_pid() -> u32 {
    // Run only the test listing in an owned process, then reap it on every platform.
    let mut child = Command::new(std::env::current_exe().unwrap())
        .arg("--list")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    assert!(child.wait().unwrap().success());
    pid
}

#[tokio::test]
async fn absence_requires_the_original_released_lease_and_absent_process() {
    let fixture = Fixture::new();
    assert_eq!(fixture.state().await.state, ControllerState::Unknown);
    assert!(!fixture.paths.lease().exists());
    let lease = ControllerLease::acquire(fixture.paths.lease()).unwrap();
    fixture.ready(exited_pid(), &lease);
    assert_eq!(
        fixture.state().await.state,
        ControllerState::Unknown,
        "held lease prevents a loss claim"
    );
    drop(lease);
    let before = std::fs::read(fixture.paths.ready()).unwrap();
    let observed = fixture.state().await;
    assert_eq!(observed.state, ControllerState::Lost);
    assert!(observed.observed_at.get() > 1);
    assert_eq!(before, std::fs::read(fixture.paths.ready()).unwrap());
}

#[tokio::test]
async fn live_or_reused_pid_and_replaced_lease_are_unknown() {
    let fixture = Fixture::new();
    let lease = ControllerLease::acquire(fixture.paths.lease()).unwrap();
    fixture.ready(std::process::id(), &lease);
    drop(lease);
    assert_eq!(fixture.state().await.state, ControllerState::Unknown);
    let lease = ControllerLease::acquire(fixture.paths.lease()).unwrap();
    fixture.ready(exited_pid(), &lease);
    std::fs::rename(
        fixture.paths.lease(),
        fixture.paths.storage().join("old.lock"),
    )
    .unwrap();
    let replacement = ControllerLease::acquire(fixture.paths.lease()).unwrap();
    drop(replacement);
    assert_eq!(fixture.state().await.state, ControllerState::Unknown);
    assert!(!lease.is_intact());
}

#[tokio::test]
async fn legacy_or_mismatched_readiness_is_unknown() {
    let fixture = Fixture::new();
    let lease = ControllerLease::acquire(fixture.paths.lease()).unwrap();
    fixture.ready(exited_pid(), &lease);
    drop(lease);
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(fixture.paths.ready()).unwrap()).unwrap();
    value.as_object_mut().unwrap().remove("leaseIdentity");
    std::fs::write(fixture.paths.ready(), serde_json::to_vec(&value).unwrap()).unwrap();
    assert_eq!(fixture.state().await.state, ControllerState::Unknown);
    value["runId"] = serde_json::json!("another-run");
    std::fs::write(fixture.paths.ready(), serde_json::to_vec(&value).unwrap()).unwrap();
    assert_eq!(fixture.state().await.state, ControllerState::Unknown);
}

#[tokio::test]
async fn stalled_endpoint_is_bounded_and_never_proves_loss() {
    let fixture = Fixture::new();
    let lease = ControllerLease::acquire(fixture.paths.lease()).unwrap();
    fixture.ready(std::process::id(), &lease);
    let listener = super::super::transport::Listener::bind(&fixture.paths.socket()).unwrap();
    let stalled = tokio::spawn(async move {
        let _stream = listener.accept().await.unwrap();
        std::future::pending::<()>().await;
    });
    let observed = tokio::time::timeout(PROBE_TIMEOUT + Duration::from_secs(2), fixture.state())
        .await
        .unwrap();
    assert_eq!(observed.state, ControllerState::Unknown);
    stalled.abort();
    let _ = stalled.await;
}

#[cfg(unix)]
#[tokio::test]
async fn permission_failures_are_unknown_and_read_only_leases_are_probeable() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let lease = ControllerLease::acquire(fixture.paths.lease()).unwrap();
    fixture.ready(exited_pid(), &lease);
    drop(lease);
    std::fs::set_permissions(
        fixture.paths.lease(),
        std::fs::Permissions::from_mode(0o400),
    )
    .unwrap();
    assert_eq!(fixture.state().await.state, ControllerState::Lost);
    std::fs::set_permissions(fixture.paths.lease(), std::fs::Permissions::from_mode(0o0)).unwrap();
    if unsafe { libc::geteuid() } != 0 {
        assert_eq!(fixture.state().await.state, ControllerState::Unknown);
    }
    std::fs::set_permissions(
        fixture.paths.lease(),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
}

#[tokio::test]
async fn control_connection_needs_an_accepting_endpoint_but_no_status_reply() {
    let fixture = Fixture::new();
    let lease = ControllerLease::acquire(fixture.paths.lease()).unwrap();
    fixture.ready(std::process::id(), &lease);
    // Readiness without an endpoint that accepts connects nothing.
    assert!(
        connect_controller(&fixture.paths, &fixture.id)
            .await
            .is_none()
    );
    let listener = super::super::transport::Listener::bind(&fixture.paths.socket()).unwrap();
    let silent = tokio::spawn(async move {
        let _stream = listener.accept().await.unwrap();
        std::future::pending::<()>().await;
    });
    // This endpoint never answers a status read, yet a control request can be sent to it.
    assert!(
        connect_controller(&fixture.paths, &fixture.id)
            .await
            .is_some()
    );
    assert!(
        connect_controller(&fixture.paths, &RunId::new("another-run"))
            .await
            .is_none()
    );
    silent.abort();
    let _ = silent.await;
}

#[tokio::test]
async fn answer_connection_sends_private_context_before_rpc() {
    use super::super::process::connect_answer_transport;
    use tokio::io::AsyncBufReadExt;

    let fixture = Fixture::new();
    let lease = ControllerLease::acquire(fixture.paths.lease()).unwrap();
    fixture.ready(std::process::id(), &lease);
    let listener = super::super::transport::Listener::bind(&fixture.paths.socket()).unwrap();
    assert!(matches!(
        connect_answer_transport(&fixture.paths, std::path::Path::new("relative")).await,
        Err(super::super::PortableControllerError::Path)
    ));
    let _transport = connect_answer_transport(&fixture.paths, fixture.paths.storage())
        .await
        .unwrap();
    let mut stream = tokio::io::BufReader::new(listener.accept().await.unwrap());
    let mut first = String::new();
    stream.read_line(&mut first).await.unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&first).unwrap(),
        serde_json::json!({"kind":"zeroshot.local-input-context/v1", "inputRoot":fixture.paths.storage()})
    );
}

#[cfg(windows)]
#[tokio::test]
async fn busy_windows_pipe_answer_connection_retries_before_sending_context() {
    use super::super::process::connect_answer_transport;
    use tokio::io::AsyncBufReadExt;

    let fixture = Fixture::new();
    let lease = ControllerLease::acquire(fixture.paths.lease()).unwrap();
    fixture.ready(std::process::id(), &lease);
    let listener = super::super::transport::Listener::bind(&fixture.paths.socket()).unwrap();
    // The preliminary control connection occupies the only listening instance.
    let _occupied = connect_transport(&fixture.paths).await.unwrap();
    let error = tokio::time::timeout(
        PROBE_TIMEOUT + Duration::from_secs(1),
        connect_answer_transport(&fixture.paths, fixture.paths.storage()),
    )
    .await
    .expect("a busy answer connection must have a deadline")
    .err()
    .expect("a permanently occupied pipe must fail");
    assert!(matches!(
        error,
        super::super::PortableControllerError::Io(error)
            if error.kind() == std::io::ErrorKind::TimedOut
    ));

    let pending = connect_answer_transport(&fixture.paths, fixture.paths.storage());
    tokio::pin!(pending);
    assert!(
        tokio::time::timeout(Duration::from_millis(50), &mut pending)
            .await
            .is_err()
    );
    let _accepted = listener.accept().await.unwrap();
    let _transport = pending.await.unwrap();
    let mut answer = tokio::io::BufReader::new(listener.accept().await.unwrap());
    let mut first = String::new();
    answer.read_line(&mut first).await.unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&first).unwrap(),
        serde_json::json!({"kind":"zeroshot.local-input-context/v1", "inputRoot":fixture.paths.storage()})
    );
}

#[cfg(windows)]
#[tokio::test]
async fn busy_windows_pipe_control_connection_keeps_its_existing_deadline() {
    let fixture = Fixture::new();
    let lease = ControllerLease::acquire(fixture.paths.lease()).unwrap();
    fixture.ready(std::process::id(), &lease);
    let listener = super::super::transport::Listener::bind(&fixture.paths.socket()).unwrap();
    // Occupy the sole instance before accept creates another one.
    let _occupied = connect_transport(&fixture.paths).await.unwrap();
    assert!(
        tokio::time::timeout(
            PROBE_TIMEOUT + Duration::from_secs(1),
            connect_controller(&fixture.paths, &fixture.id),
        )
        .await
        .unwrap()
        .is_none()
    );
    let pending = connect_controller(&fixture.paths, &fixture.id);
    tokio::pin!(pending);
    assert!(
        tokio::time::timeout(Duration::from_millis(50), &mut pending)
            .await
            .is_err()
    );
    let _accepted = listener.accept().await.unwrap();
    assert!(pending.await.is_some());
}

#[tokio::test]
async fn availability_keeps_longer_deadline_while_accept_is_delayed() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

    let fixture = Fixture::new();
    let lease = ControllerLease::acquire(fixture.paths.lease()).unwrap();
    fixture.ready(std::process::id(), &lease);
    let listener = super::super::transport::Listener::bind(&fixture.paths.socket()).unwrap();
    // Windows has no free pipe instance until accept advances past this connection.
    #[cfg(windows)]
    let _occupied = connect_transport(&fixture.paths).await.unwrap();
    let status = serde_json::json!({
        "runId": fixture.id,
        "title": "Busy controller",
        "size": "host",
        "atCursor": crate::v2_run_ledger::INITIAL_CURSOR,
        "status": {"phase": "admitted"}
    });
    let serving = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        #[cfg(windows)]
        let _occupied = listener.accept().await.unwrap();
        let mut stream = tokio::io::BufReader::new(listener.accept().await.unwrap());
        for method in ["initialize", openengine_cluster_protocol::RUN_STATUS_METHOD] {
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let request: serde_json::Value = serde_json::from_str(&line).unwrap();
            assert_eq!(request["method"], method);
            let result = if method == "initialize" {
                serde_json::to_value(openengine_cluster_protocol::InitializeResult::new(
                    Default::default(),
                    openengine_cluster_protocol::ClusterStatus::empty(),
                ))
                .unwrap()
            } else {
                status.clone()
            };
            let response =
                serde_json::json!({"jsonrpc":"2.0", "id":request["id"], "result":result});
            stream
                .get_mut()
                .write_all(format!("{response}\n").as_bytes())
                .await
                .unwrap();
        }
    });
    let observed =
        check_controller_with_timeout(&fixture.paths, &fixture.id, Duration::from_secs(3)).await;
    let ControllerAvailability::Responding(_, status) = observed else {
        panic!("contention beyond one second must retain the caller's three-second budget");
    };
    assert_eq!(status.run_id, fixture.id);
    serving.await.unwrap();
}
