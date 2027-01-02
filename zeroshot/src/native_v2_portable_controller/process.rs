use std::io::{self, Read, Write};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use openengine_cluster_client::NdjsonTransport;
use openengine_cluster_protocol::{GitTransportCredentials, RunConnectionValues, RunId, RunSubmission};
use openengine_cluster_server::admission::CancellationSignal;
use openengine_cluster_server::identity::{
    BindingAttributes, ConnectionBinding, ConnectionIdentity, ConnectionIdentityConfig,
    PrincipalId, StaticConnectionIdentityResolver, SystemConnectionTime, TenantId,
};
use serde::{Deserialize, Serialize};

use crate::execution::process::write_new_file;
use crate::native_v2_admission::DeliveryPolicy;
use crate::native_v2_supervisor::RunEnvironment;

use super::controller::PortableRunController;
use super::engine::PortableRuntime;
use super::{
    PortableControllerBootstrap, PortableControllerError, PortableControllerPaths,
    PortableControllerReady,
};

mod shutdown;
#[path = "process/startup_failure.rs"]
mod startup_failure;
use startup_failure::{record_startup_failure, startup_paths};
pub(crate) use startup_failure::{LocalRuntimeFailureReport, read_runtime_failure, startup_redactions};
pub use startup_failure::{record_unloaded_startup_failure, take_startup_failure};

const BOOTSTRAP_MAX_BYTES: u64 = 4 * 1024 * 1024;
const READY_MAX_BYTES: u64 = 16 * 1024;
pub(crate) const LOCAL_FORCE_METHOD: &str = "zeroshot.local.force/v5";
const READY_KIND: &str = "zeroshot.portable-controller-ready/v1";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct PortableBootstrapDocument {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    public_run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    original_input: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    predecessor: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request_resolution: Option<openengine_cluster_protocol::RequestResolution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delivery_receipt: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checkpoint: Option<crate::native_v2_supervisor::checkpoints::CheckpointRestore>,
    #[serde(default)]
    preparation_timeout_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wait_in_place_threshold_ms: Option<u64>,
    run_id: RunId,
    delivery_run_id: RunId,
    adopt_existing_delivery: bool,
    submission: RunSubmission,
    connections: RunConnectionValues,
    #[serde(default)]
    native_environment: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    github_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    github_token_file: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delivery_validator: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    git_credentials: Option<GitTransportCredentials>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    local_branch: Option<String>,
    workspace: PathBuf,
    workspace_lease: PathBuf,
    checkpoint_repository: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    memory_storage: Option<PathBuf>,
    storage: PathBuf,
    delivery_policy: DeliveryPolicy,
}

impl PortableBootstrapDocument {
    fn validate(self) -> Result<PortableControllerBootstrap, PortableControllerError> {
        validate_bootstrap_paths(
            &self.workspace,
            &self.workspace_lease,
            &self.checkpoint_repository,
            &self.storage,
        )?;
        let environment = RunEnvironment::exact_for_submission(&self.submission, self.connections)?;
        let github_token_file = self
            .github_token_file
            .map(|path| {
                crate::native_v2_delivery::TrustedGitHubTokenFile::new(path, &self.workspace)
            })
            .transpose()
            .map_err(|_| PortableControllerError::Bootstrap)?;
        let delivery_validator = self
            .delivery_validator
            .map(|path| {
                crate::native_v2_delivery::validation::TrustedDeliveryValidator::new(
                    path,
                    &self.workspace,
                )
            })
            .transpose()
            .map_err(|_| PortableControllerError::Bootstrap)?;
        if self.preparation_timeout_ms == 0
            || self
                .wait_in_place_threshold_ms
                .is_some_and(|ms| !(1..=crate::native_v2_wait::MAX_WAIT_MILLIS).contains(&ms))
        {
            return Err(PortableControllerError::Bootstrap);
        }
        Ok(PortableControllerBootstrap {
            public_run_id: self.public_run_id,
            original_input: self.original_input,
            predecessor: self.predecessor,
            request_resolution: self.request_resolution,
            delivery_receipt: self.delivery_receipt,
            local_branch: self.local_branch,
            checkpoint: self.checkpoint,
            preparation_timeout: Duration::from_millis(self.preparation_timeout_ms),
            wait_in_place_threshold: self.wait_in_place_threshold_ms.map(Duration::from_millis),
            run_id: self.run_id,
            delivery_run_id: self.delivery_run_id,
            adopt_existing_delivery: self.adopt_existing_delivery,
            submission: self.submission,
            environment,
            native_environment: self.native_environment,
            github_token: self.github_token,
            github_token_file,
            delivery_validator,
            git_credentials: self.git_credentials,
            workspace: self.workspace,
            workspace_lease: self.workspace_lease,
            checkpoint_repository: self.checkpoint_repository,
            memory_storage: self.memory_storage,
            storage: self.storage,
            delivery_policy: self.delivery_policy,
        })
    }
}

pub type PortableControllerTransport = NdjsonTransport<
    tokio::io::ReadHalf<super::transport::Client>,
    tokio::io::WriteHalf<super::transport::Client>,
>;

/// Private local socket preface. Public OECP does not accept filesystem roots or answer identity.
pub(crate) async fn connect_answer_transport(
    paths: &PortableControllerPaths,
    input_root: &Path,
) -> Result<Arc<PortableControllerTransport>, PortableControllerError> {
    use tokio::io::AsyncWriteExt;
    require_absolute(input_root)?;
    let ready = read_ready(paths)?;
    let mut stream = tokio::time::timeout(
        Duration::from_secs(1),
        super::transport::connect(&ready.socket),
    )
    .await
    .map_err(|_| {
        PortableControllerError::Io(io::Error::new(
            io::ErrorKind::TimedOut,
            "controller answer connection timed out",
        ))
    })?
    .map_err(PortableControllerError::Io)?;
    let preface =
        serde_json::json!({"kind":"zeroshot.local-input-context/v1", "inputRoot":input_root});
    let mut bytes = serde_json::to_vec(&preface).map_err(|_| PortableControllerError::Bootstrap)?;
    bytes.push(b'\n');
    stream
        .write_all(&bytes)
        .await
        .map_err(PortableControllerError::Io)?;
    stream.flush().await.map_err(PortableControllerError::Io)?;
    let (reader, writer) = tokio::io::split(stream);
    Ok(Arc::new(NdjsonTransport::new(reader, writer)))
}

pub async fn connect_transport(
    paths: &PortableControllerPaths,
) -> Result<Arc<PortableControllerTransport>, PortableControllerError> {
    let ready = read_ready(paths)?;
    let stream = super::transport::connect(&ready.socket)
        .await
        .map_err(PortableControllerError::Io)?;
    let (reader, writer) = tokio::io::split(stream);
    Ok(Arc::new(NdjsonTransport::new(reader, writer)))
}

pub fn read_ready(
    paths: &PortableControllerPaths,
) -> Result<PortableControllerReady, PortableControllerError> {
    let bytes = read_bounded_regular_file(&paths.ready(), READY_MAX_BYTES)?;
    let ready: PortableControllerReady =
        openengine_cluster_protocol::bounded_json_from_slice(&bytes)
            .map_err(|_| PortableControllerError::Readiness)?;
    if ready.kind != READY_KIND || ready.socket != paths.socket() {
        return Err(PortableControllerError::Readiness);
    }
    Ok(ready)
}

pub async fn wait_ready(
    paths: &PortableControllerPaths,
    run_id: &RunId,
    deadline: Duration,
) -> Result<PortableControllerReady, PortableControllerError> {
    tokio::time::timeout(deadline, async {
        loop {
            if let Ok(ready) = read_ready(paths) {
                if &ready.run_id == run_id {
                    return ready;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .map_err(|_| PortableControllerError::Readiness)
}

/// Prepares the private controller process before any controller work. On Windows the
/// controller's console interrupts are ignored; startup fails rather than running unguarded.
pub fn guard_controller_process() -> Result<(), PortableControllerError> {
    crate::execution::platform::guard_controller_console()
        .map_err(PortableControllerError::ConsoleGuard)
}

/// Runs the private one-run controller child used by the shipped executable's re-exec path.
/// The bootstrap is consumed before any durable controller effect and is never retained.
pub async fn run_controller_process(bootstrap_path: &Path) -> Result<(), PortableControllerError> {
    let paths = startup_paths(bootstrap_path);
    let shutdown = shutdown::ControllerShutdown::install()
        .inspect_err(|error| record_startup_failure(&paths, error, &[]))?;
    let bootstrap = load_bootstrap_file(bootstrap_path)
        .inspect_err(|error| record_startup_failure(&paths, error, &[]))?;
    if super::has_local_teardown(bootstrap.submission.environment.as_ref()) {
        shutdown.reserve_teardown();
    }
    let redactions = startup_redactions(&bootstrap);
    let server = start_controller_process(bootstrap, shutdown.requested.clone())
        .await
        .inspect_err(|error| record_startup_failure(&paths, error, &redactions))?;
    let controller = server.controller.clone();
    let result = server
        .serve_until_terminal(shutdown.requested.clone())
        .await;
    if let Err(error) = &result {
        controller
            .inner
            .report_local_runtime_failure(&startup_failure::error_chain(error))
            .await;
    }
    result
}

async fn start_controller_process(
    bootstrap: PortableControllerBootstrap,
    stopping: tokio::sync::watch::Receiver<bool>,
) -> Result<PortableControllerServer, PortableControllerError> {
    let workspace = bootstrap.workspace.clone();
    let delivery_receipt = bootstrap.delivery_receipt.clone();
    let storage = bootstrap.storage.clone();
    let local_branch = bootstrap.local_branch.clone();
    let delivery_run_id = bootstrap.delivery_run_id.clone();
    let adopt_existing_delivery = bootstrap.adopt_existing_delivery;
    let github_token = bootstrap.github_token.clone();
    let github_token_file = bootstrap.github_token_file.clone();
    let delivery_validator = bootstrap.delivery_validator.clone();
    let git_credentials = bootstrap.git_credentials.clone();
    let native_environment = bootstrap.native_environment.clone();
    let authority = crate::native_v2_cli::local::LaunchAuthority {
        environment: bootstrap.environment.clone(),
        github_token: bootstrap.github_token.clone(),
        git_credentials: bootstrap.git_credentials.clone(),
        delivery_validator: bootstrap.delivery_validator.clone(),
    };
    let memory_storage = bootstrap.memory_storage.clone();
    let controller = Arc::new(
        PortableRunController::start_with_shutdown(
            bootstrap,
            async move |admitted, preparation| {
                crate::native_v2_local::check_lane_versions(
                    &admitted.runtime,
                    &native_environment,
                    &workspace,
                    Some(preparation),
                )
                .await?;
                let launch_controller = crate::native_v2_cli::local::launch_controller(
                    admitted,
                    &workspace,
                    &storage,
                    (&native_environment, authority),
                )?;
                let file_publisher = local_file_publisher(admitted, &workspace, &storage)?;
                crate::native_v2_local::build_local_process_candidate(
                    crate::native_v2_local::LocalProcessCandidateRequest {
                        delivery_receipt,
                        local_branch: local_branch.clone(),
                        admitted,
                        delivery_run_id: delivery_run_id.clone(),
                        adopt_existing_delivery,
                        workspace: &workspace,
                        storage: &storage,
                        memory_storage: memory_storage.as_deref(),
                        github_token,
                        github_token_file,
                        delivery_validator,
                        git_credentials,
                        native_environment: &native_environment,
                    },
                )
                .map(|runner| {
                    let mut runtime = PortableRuntime::new(runner);
                    runtime.file_publisher = Some(file_publisher);
                    runtime.launch_controller = launch_controller;
                    runtime
                })
            },
            Some(stopping),
        )
        .await?,
    );
    controller.bind().await
}

fn local_file_publisher(
    admitted: &crate::native_v2_contract::AdmittedRun,
    workspace: &Path,
    storage: &Path,
) -> Result<
    Arc<dyn crate::native_v2_files::publication::RunFilePublisher>,
    crate::native_v2_local::LocalCompositionError,
> {
    use crate::native_v2_files::publication::{LocalFilePublisher, ManagedFilePublisher};
    use crate::native_v2_local::LocalCompositionError;

    if admitted
        .workspace
        .as_ref()
        .is_some_and(|workspace| !workspace.is_in_place())
        || storage
            .join(crate::native_v2_cli::local::CAPTURE_LAUNCH_OUTPUT)
            .try_exists()
            .map_err(|_| LocalCompositionError::Storage)?
    {
        let state = storage
            .parent()
            .and_then(Path::parent)
            .ok_or(LocalCompositionError::Storage)?;
        let (store, identity, _) = crate::native_v2_cli::files::local_file_store_at(state)
            .map_err(|_| LocalCompositionError::Storage)?;
        Ok(Arc::new(ManagedFilePublisher {
            workspace: workspace.to_owned(),
            store: Arc::new(store),
            identity,
        }))
    } else {
        Ok(Arc::new(LocalFilePublisher {
            workspace: workspace.to_owned(),
            inputs: local_input_store(admitted, storage)?,
        }))
    }
}

/// In-place runs capture only files under input roots, which exist only beside a file store.
fn local_input_store(
    admitted: &crate::native_v2_contract::AdmittedRun,
    storage: &Path,
) -> Result<
    Option<crate::native_v2_files::publication::InputPublicationStore>,
    crate::native_v2_local::LocalCompositionError,
> {
    use crate::native_v2_local::LocalCompositionError;

    let Some(state) = storage.parent().and_then(Path::parent) else {
        return Ok(None);
    };
    let live = crate::native_v2_request::has_live_file_answers(&admitted.graph.root);
    if crate::native_v2_cli::files::run_input_files(state, live)
        .map_err(|_| LocalCompositionError::Storage)?
        .is_none()
    {
        return Ok(None);
    }
    let (store, identity, _) = crate::native_v2_cli::files::local_file_store_at(state)
        .map_err(|_| LocalCompositionError::Storage)?;
    Ok(Some((Arc::new(store), identity)))
}

pub fn load_bootstrap_file(
    path: &Path,
) -> Result<PortableControllerBootstrap, PortableControllerError> {
    let file = validate_private_bootstrap(path)?;
    let bytes = read_bounded_file(file, BOOTSTRAP_MAX_BYTES)?;
    let parsed =
        openengine_cluster_protocol::bounded_json_from_slice::<PortableBootstrapDocument>(&bytes)
            .map_err(|_| PortableControllerError::Bootstrap)
            .and_then(PortableBootstrapDocument::validate);
    std::fs::remove_file(path).map_err(|_| PortableControllerError::BootstrapCleanup)?;
    parsed
}

pub fn write_bootstrap_file(
    path: &Path,
    bootstrap: &PortableControllerBootstrap,
) -> Result<(), PortableControllerError> {
    let bytes = encode_bootstrap(bootstrap)?;
    prepare_bootstrap_parent(path)?;
    write_private_new_file(path, &bytes)
}

fn encode_bootstrap(
    bootstrap: &PortableControllerBootstrap,
) -> Result<Vec<u8>, PortableControllerError> {
    validate_bootstrap_paths(
        &bootstrap.workspace,
        &bootstrap.workspace_lease,
        &bootstrap.checkpoint_repository,
        &bootstrap.storage,
    )?;
    let environment = RunEnvironment::exact_for_submission(
        &bootstrap.submission,
        bootstrap.environment.bootstrap_values(),
    )?;
    let preparation_timeout_ms = u64::try_from(bootstrap.preparation_timeout.as_millis())
        .ok()
        .filter(|milliseconds| *milliseconds > 0)
        .ok_or(PortableControllerError::Bootstrap)?;
    let document = PortableBootstrapDocument {
        original_input: bootstrap.original_input.clone(),
        public_run_id: bootstrap.public_run_id.clone(),
        predecessor: bootstrap.predecessor.clone(),
        request_resolution: bootstrap.request_resolution.clone(),
        delivery_receipt: bootstrap.delivery_receipt.clone(),
        checkpoint: bootstrap.checkpoint.clone(),
        preparation_timeout_ms,
        wait_in_place_threshold_ms: bootstrap
            .wait_in_place_threshold
            .map(|duration| {
                u64::try_from(duration.as_millis())
                    .ok()
                    .filter(|ms| (1..=crate::native_v2_wait::MAX_WAIT_MILLIS).contains(ms))
                    .ok_or(PortableControllerError::Bootstrap)
            })
            .transpose()?,
        run_id: bootstrap.run_id.clone(),
        delivery_run_id: bootstrap.delivery_run_id.clone(),
        adopt_existing_delivery: bootstrap.adopt_existing_delivery,
        submission: bootstrap.submission.clone(),
        connections: environment.bootstrap_values(),
        native_environment: bootstrap.native_environment.clone(),
        github_token: bootstrap.github_token.clone(),
        github_token_file: bootstrap
            .github_token_file
            .as_ref()
            .map(|file| file.path().to_owned()),
        delivery_validator: bootstrap
            .delivery_validator
            .as_ref()
            .map(|validator| validator.path().to_owned()),
        git_credentials: bootstrap.git_credentials.clone(),
        local_branch: bootstrap.local_branch.clone(),
        workspace: bootstrap.workspace.clone(),
        workspace_lease: bootstrap.workspace_lease.clone(),
        checkpoint_repository: bootstrap.checkpoint_repository.clone(),
        memory_storage: bootstrap.memory_storage.clone(),
        storage: bootstrap.storage.clone(),
        delivery_policy: bootstrap.delivery_policy,
    };
    let bytes = serde_json::to_vec(&document).map_err(|_| PortableControllerError::Bootstrap)?;
    if bytes.len() as u64 > BOOTSTRAP_MAX_BYTES {
        return Err(PortableControllerError::Bootstrap);
    }
    Ok(bytes)
}

fn validate_bootstrap_paths(
    workspace: &Path,
    workspace_lease: &Path,
    checkpoint_repository: &Path,
    storage: &Path,
) -> Result<(), PortableControllerError> {
    for path in [workspace, workspace_lease, checkpoint_repository, storage] {
        require_absolute(path)?;
    }
    Ok(())
}

fn prepare_bootstrap_parent(path: &Path) -> Result<(), PortableControllerError> {
    require_absolute(path)?;
    let parent = path.parent().ok_or(PortableControllerError::Path)?;
    crate::execution::platform::private_directory(parent).map_err(PortableControllerError::Io)?;
    let metadata = std::fs::symlink_metadata(parent).map_err(PortableControllerError::Io)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(PortableControllerError::Bootstrap);
    }
    Ok(())
}

pub struct PortableControllerServer {
    // Drop the endpoint before releasing controller ownership to a successor.
    listener: super::transport::Listener,
    controller: Arc<PortableRunController>,
}

/// A live submitting CLI connects within moments of readiness. One that was interrupted never
/// does, and nothing else needs the controller once the run ended or suspended.
const UNOBSERVED_TERMINAL_GRACE: Duration = if cfg!(test) {
    Duration::from_secs(3)
} else {
    Duration::from_secs(5)
};

#[derive(Default)]
struct ServerLifecycle {
    accepted: bool,
    terminal: bool,
}

impl ServerLifecycle {
    fn accepted(&mut self) {
        self.accepted = true;
    }

    fn terminal(&mut self) {
        self.terminal = true;
    }

    fn is_complete(&self) -> bool {
        self.accepted && self.terminal
    }
}

impl PortableControllerServer {
    pub(super) async fn bind(
        controller: Arc<PortableRunController>,
    ) -> Result<Self, PortableControllerError> {
        let socket = controller.paths().socket();
        let listener =
            super::transport::Listener::bind(&socket).map_err(PortableControllerError::Io)?;
        write_ready(&controller)?;
        Ok(Self {
            controller,
            listener,
        })
    }

    pub async fn serve(self) -> io::Result<()> {
        loop {
            self.accept().await?;
        }
    }

    /// Serves one active local run until its durable terminal result exists. If a very short run
    /// finishes before the submitting CLI reaches the socket, one connection is still accepted so
    /// readiness cannot race normal startup, but only within a bounded grace: an interrupted
    /// submitter must not keep the controller and its workspace lease. Later observation reopens
    /// the durable ledger.
    async fn serve_until_terminal(
        self,
        mut stopping: tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), PortableControllerError> {
        let mut lifecycle = ServerLifecycle::default();
        let mut connections = tokio::task::JoinSet::new();
        let (shutdown, _) = tokio::sync::watch::channel(());
        let mut unobserved = None;
        let stop_requested = {
            // One wait spans every connection, so observers cannot restart its bound.
            let terminal = self.controller.wait_terminal();
            tokio::pin!(terminal);
            loop {
                if lifecycle.is_complete() {
                    break Ok(false);
                }
                tokio::select! {
                    Ok(()) = async { stopping.wait_for(|requested| *requested).await.map(|_| ()) } => {
                        // An ended or suspended run has no work left to stop, and forcing a
                        // suspension would discard what it retains.
                        break Ok(!lifecycle.terminal);
                    }
                    accepted = self.listener.accept() => {
                        let stream = match accepted {
                            Ok(stream) => stream,
                            Err(error) => break Err(PortableControllerError::Io(error)),
                        };
                        let mut stopped = shutdown.subscribe();
                        connections.spawn(serve_connection(self.controller.clone(), stream, async move {
                            let _ = stopped.changed().await;
                        }));
                        lifecycle.accepted();
                    }
                    _ = connections.join_next(), if !connections.is_empty() => {}
                    result = &mut terminal, if !lifecycle.terminal => {
                        if let Err(error) = result {
                            break Err(error);
                        }
                        lifecycle.terminal();
                        unobserved =
                            Some(tokio::time::Instant::now() + UNOBSERVED_TERMINAL_GRACE);
                    }
                    () = tokio::time::sleep_until(
                        unobserved.unwrap_or_else(tokio::time::Instant::now),
                    ), if unobserved.is_some() => {
                        break Ok(false);
                    }
                }
            }
        };
        // The stop runs only now that the block above has dropped the terminal wait. The ledger
        // grants its one connection in request order: left pending but unpolled beside the stop,
        // that wait would keep its turn and every later ledger operation would queue behind it.
        let result = match stop_requested {
            Ok(true) => self.controller.stop_for_shutdown().await,
            Ok(false) => Ok(()),
            Err(error) => Err(error),
        };
        drop(self.listener);
        drop(shutdown);
        // Each connection runs the existing request cleanup before the runtime can close.
        while connections.join_next().await.is_some() {}
        result
    }

    async fn accept(&self) -> io::Result<()> {
        let stream = self.listener.accept().await?;
        tokio::spawn(serve_connection(
            self.controller.clone(),
            stream,
            std::future::pending(),
        ));
        Ok(())
    }
}

async fn serve_connection(
    controller: Arc<PortableRunController>,
    mut stream: super::transport::Server,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) {
    let human_steering = super::transport::peer_pid(&stream)
        .and_then(crate::execution::process::authority::require_human)
        .is_ok();
    use tokio::io::AsyncReadExt;
    let mut shutdown = Box::pin(shutdown);
    let first = tokio::select! {
        () = &mut shutdown => return,
        first = tokio::time::timeout(Duration::from_secs(10), async {
        let mut frame = Vec::new();
        loop {
            let byte = stream.read_u8().await?;
            frame.push(byte);
            if byte == b'\n' { return Ok::<_, io::Error>(frame); }
            if frame.len() > 16 * 1024 { return Err(io::Error::other("local context too large")); }
        }
        }) => first,
    };
    let Ok(Ok(mut first)) = first else { return };
    // This private, version-specific first frame can queue before the stopped process wakes.
    // Public OECP still requires initialization. Older controllers reject this unknown method.
    if let Ok(frame) = serde_json::from_slice::<serde_json::Value>(&first)
        && frame["method"] == LOCAL_FORCE_METHOD
    {
        use tokio::io::AsyncWriteExt;
        if let Ok(request) = serde_json::from_slice::<
            openengine_cluster_protocol::JsonRpcRequest<
                openengine_cluster_protocol::RunForceParams,
            >,
        >(&first)
        {
            let response = match controller.queued_force(request.params).await {
                Ok(mut result) => {
                    if frame["includeProviderRetries"] != true {
                        result.status.omit_provider_retries();
                    }
                    if frame["includeDeliveryStatus"] != true {
                        result.delivery_status = None;
                    }
                    serde_json::json!({"jsonrpc":"2.0", "id":request.id, "result":result})
                }
                Err(error) => {
                    serde_json::json!({"jsonrpc":"2.0", "id":request.id, "error":{"code":openengine_cluster_protocol::APPLICATION_ERROR,"message":error.message,"data":{"code":error.code,"details":error.details}}})
                }
            };
            let _ = stream.write_all(format!("{response}\n").as_bytes()).await;
        }
        return;
    }
    let input_root = serde_json::from_slice::<serde_json::Value>(&first)
        .ok()
        .and_then(|frame| {
            (frame["kind"] == "zeroshot.local-input-context/v1")
                .then(|| frame["inputRoot"].as_str().map(str::to_owned))
                .flatten()
        });
    if let Some(root) = &input_root {
        if !Path::new(root).is_absolute() {
            return;
        }
        first.clear();
    }
    let (reader, writer) = tokio::io::split(stream);
    let reader = tokio::io::AsyncReadExt::chain(std::io::Cursor::new(first), reader);
    let _ = openengine_cluster_server::stdio::serve_ndjson_until_shutdown(
        local_binding_with_root(controller, human_steering, input_root),
        openengine_cluster_server::stdio::NdjsonIo::new(reader, writer, tokio::io::sink()),
        shutdown,
    )
    .await;
}

#[cfg(test)]
#[path = "process/shutdown_tests.rs"]
mod shutdown_tests;

fn local_binding_with_root(
    controller: Arc<PortableRunController>,
    human_steering: bool,
    input_root: Option<String>,
) -> ConnectionBinding<PortableRunController, StaticConnectionIdentityResolver, SystemConnectionTime>
{
    let mut attributes = BTreeMap::from([(
        crate::execution::process::authority::HUMAN_STEERING_ATTRIBUTE.into(),
        human_steering.to_string(),
    )]);
    if let Some(root) = input_root {
        attributes.insert("zeroshot.local.input-root".into(), root);
    }
    let identity = ConnectionIdentity::new(ConnectionIdentityConfig {
        principal: PrincipalId::new("local-controller"),
        tenant: TenantId::new("local-run"),
        issued_at_ms: None,
        expires_at_ms: u64::MAX,
        binding_attributes: BindingAttributes::new(attributes),
    });
    ConnectionBinding::new(
        controller,
        StaticConnectionIdentityResolver::new(identity),
        SystemConnectionTime,
        CancellationSignal::default(),
    )
}

pub(super) fn require_absolute(path: &Path) -> Result<(), PortableControllerError> {
    (path.is_absolute() && !path.as_os_str().is_empty())
        .then_some(())
        .ok_or(PortableControllerError::Path)
}

pub(super) fn validate_ledger_path(path: &Path) -> Result<(), PortableControllerError> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(PortableControllerError::LedgerPath),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(PortableControllerError::LedgerPath),
    }
}

pub(super) fn validate_existing_storage(path: &Path) -> Result<(), PortableControllerError> {
    validate_existing_path(path, std::fs::Metadata::is_dir)
}

pub(super) fn validate_existing_ledger_path(path: &Path) -> Result<(), PortableControllerError> {
    validate_existing_path(path, std::fs::Metadata::is_file)
}

fn validate_existing_path(
    path: &Path,
    expected: fn(&std::fs::Metadata) -> bool,
) -> Result<(), PortableControllerError> {
    let metadata = std::fs::symlink_metadata(path).map_err(PortableControllerError::Io)?;
    if expected(&metadata) && !metadata.file_type().is_symlink() {
        Ok(())
    } else {
        Err(PortableControllerError::LedgerPath)
    }
}

pub(super) fn clear_stale_endpoint(
    paths: &PortableControllerPaths,
) -> Result<(), PortableControllerError> {
    remove_existing_socket(&paths.socket())?;
    remove_existing_regular_file(&paths.ready())
}

fn remove_existing_socket(path: &Path) -> Result<(), PortableControllerError> {
    super::transport::remove_endpoint(path).map_err(|_| PortableControllerError::EndpointPath)
}

fn remove_existing_regular_file(path: &Path) -> Result<(), PortableControllerError> {
    remove_existing_endpoint(path, std::fs::FileType::is_file)
}

fn remove_existing_endpoint(
    path: &Path,
    expected: impl FnOnce(&std::fs::FileType) -> bool,
) -> Result<(), PortableControllerError> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if expected(&metadata.file_type()) => {
            std::fs::remove_file(path).map_err(PortableControllerError::Io)
        }
        Ok(_) => Err(PortableControllerError::EndpointPath),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(PortableControllerError::Io(error)),
    }
}

fn read_bounded_regular_file(
    path: &Path,
    maximum: u64,
) -> Result<Vec<u8>, PortableControllerError> {
    let file = crate::execution::platform::private_file(
        path,
        crate::execution::platform::FileAccess::Read,
    )
    .map_err(PortableControllerError::Io)?;
    read_bounded_file(file, maximum)
}

fn read_bounded_file(
    file: std::fs::File,
    maximum: u64,
) -> Result<Vec<u8>, PortableControllerError> {
    let metadata = file.metadata().map_err(PortableControllerError::Io)?;
    if !metadata.is_file() || metadata.len() > maximum {
        return Err(PortableControllerError::Bootstrap);
    }
    let mut bytes = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0));
    file.take(maximum + 1)
        .read_to_end(&mut bytes)
        .map_err(PortableControllerError::Io)?;
    if bytes.len() as u64 > maximum {
        return Err(PortableControllerError::Bootstrap);
    }
    Ok(bytes)
}

fn validate_private_bootstrap(path: &Path) -> Result<std::fs::File, PortableControllerError> {
    require_absolute(path)?;
    crate::execution::platform::private_file(path, crate::execution::platform::FileAccess::Read)
        .map_err(|_| PortableControllerError::BootstrapPermissions)
}

fn write_private_new_file(path: &Path, bytes: &[u8]) -> Result<(), PortableControllerError> {
    write_new_file(path, bytes, 0o600).map_err(PortableControllerError::Io)
}

fn write_ready(controller: &PortableRunController) -> Result<(), PortableControllerError> {
    let ready = PortableControllerReady {
        kind: READY_KIND.to_owned(),
        run_id: controller.run_id().clone(),
        socket: controller.paths().socket(),
        pid: std::process::id(),
        lease_identity: Some(controller.lease_identity()),
    };
    let bytes = serde_json::to_vec(&ready).map_err(|_| PortableControllerError::Readiness)?;
    let mut random = [0_u8; 8];
    getrandom::fill(&mut random).map_err(|_| PortableControllerError::Readiness)?;
    let suffix = random
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let temporary = controller
        .paths()
        .storage()
        .join(format!(".controller.ready-{suffix}.tmp"));
    let result = (|| {
        let mut file = crate::execution::platform::private_file(
            &temporary,
            crate::execution::platform::FileAccess::CreateNew,
        )
        .map_err(PortableControllerError::Io)?;
        file.write_all(&bytes)
            .map_err(PortableControllerError::Io)?;
        file.sync_all().map_err(PortableControllerError::Io)?;
        drop(file);
        crate::execution::platform::commit_file(
            &temporary,
            &controller.paths().ready(),
            controller.paths().storage(),
        )
        .map_err(PortableControllerError::Io)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
#[path = "process/tests.rs"]
mod tests;
