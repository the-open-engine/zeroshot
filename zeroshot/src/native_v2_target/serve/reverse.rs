//! An authenticated outbound carrier for the ordinary direct target server.
//! Runner identity is bound to one origin and never becomes part of a run request.
use std::{path::Path, sync::Arc, time::Duration};

use futures_util::{SinkExt, StreamExt};
use reqwest::{
    Client,
    header::{AUTHORIZATION, HeaderValue},
};
use serde::{Deserialize, Serialize};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        client::IntoClientRequest,
        protocol::{Role, WebSocketConfig},
    },
};
use uuid::Uuid;

use crate::execution::platform::{self, FileAccess};
use crate::native_v2_cli::{ReverseTargetConfig, TargetServe};
use crate::native_v2_files::{
    WorkspaceFiles,
    registered::{RunnerFiles, clear_staging},
};
use crate::native_v2_target_authority::{NativeV2TargetAuthority, OperatorDiagnosticOutput};

use super::{TargetServeError, normalize_origin, prepare_target};
use super::super::{contract::validate_bearer_token, oecp::upgrade};

#[path = "reverse/streams.rs"]
mod streams;

const API: &str = "/api/v1/registered-targets";
const TIMEOUT: Duration = Duration::from_secs(30);
type Error = TargetServeError;

#[derive(Deserialize, Serialize)]
struct Identity {
    origin: String,
    credential: Credential,
    #[serde(default)]
    initialized: bool,
}

impl Identity {
    fn storage(&self, root: &Path) -> Result<std::path::PathBuf, Error> {
        let id = Uuid::parse_str(&self.credential.target_id)
            .map_err(|_| Error::Registration("invalid target identity"))?;
        let root = root.join(format!("runner-{id}"));
        if self.initialized && !root.join("runs.sqlite3").is_file() {
            return Err(Error::Registration(
                "runner ledger missing. Restore the original volume",
            ));
        }
        Ok(root)
    }

    fn persist(&self, directory: &Path, replace: bool) -> Result<(), Error> {
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(&mut file, self)
            .map_err(|_| Error::Registration("cannot save identity"))?;
        file.as_file().sync_all()?;
        let path = directory.join("identity.json");
        if replace {
            file.persist(&path).map_err(|e| e.error)?;
        } else {
            file.persist_noclobber(&path).map_err(|e| e.error)?;
        }
        #[cfg(unix)]
        std::fs::File::open(directory)?.sync_all()?;
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Credential {
    target_id: String,
    token: String,
}

fn origin(input: &str) -> Result<String, Error> {
    let invalid = Error::Registration("expected an HTTPS origin (HTTP only for loopback)");
    let normalized = normalize_origin(input).map_err(|_| Error::Registration("invalid origin"))?;
    let url =
        reqwest::Url::parse(&normalized).map_err(|_| Error::Registration("invalid origin"))?;
    if url.scheme() == "https"
        || matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
    {
        Ok(normalized)
    } else {
        Err(invalid)
    }
}

fn validate_token(token: &str) -> Result<(), Error> {
    validate_bearer_token(token).map_err(|_| Error::Registration("invalid registration token"))
}

fn check_registration(credential: &Credential, config: &ReverseTargetConfig) -> Result<(), Error> {
    let id = Uuid::parse_str(&credential.target_id)
        .map_err(|_| Error::Registration("invalid enrollment target identity"))?;
    if config.registration.is_some_and(|expected| expected != id) {
        return Err(Error::Registration(
            "target identity does not match --registration",
        ));
    }
    Ok(())
}

fn enrollment_code(config: &ReverseTargetConfig) -> Result<String, Error> {
    let code = match (&config.enrollment_file, &config.enrollment_code) {
        (Some(path), None) => std::fs::read_to_string(path)?,
        (None, Some(code)) => code
            .0
            .to_str()
            .ok_or(Error::Registration("invalid enrollment code"))?
            .to_owned(),
        _ => {
            return Err(Error::Registration(
                "provide --enrollment-code or --enrollment-file for the first connection",
            ));
        }
    };
    validate_token(code.trim())?;
    Ok(code)
}

async fn identity(
    client: &Client,
    storage: &Path,
    config: &ReverseTargetConfig,
) -> Result<Identity, Error> {
    let directory = storage.join("registered");
    let origin = origin(&config.origin)?;
    let path = directory.join("identity.json");
    let previous = if path.try_exists()? {
        let identity: Identity =
            serde_json::from_reader(platform::private_file(&path, FileAccess::Read)?)
                .map_err(|_| Error::Registration("invalid stored runner identity"))?;
        if identity.origin != origin {
            return Err(Error::Registration(
                "runner storage belongs to another origin",
            ));
        }
        check_registration(&identity.credential, config)?;
        validate_token(&identity.credential.token)?;
        identity.storage(storage)?;
        if !config.rotate {
            return Ok(identity);
        }
        Some(identity)
    } else if config.rotate {
        return Err(Error::Registration("no stored registration to rotate"));
    } else {
        None
    };
    let code = enrollment_code(config)?;
    let credential: Credential = client
        .post(format!("{origin}{API}/enroll"))
        .timeout(TIMEOUT)
        .bearer_auth(code.trim())
        .json(&serde_json::json!({}))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| Error::Registration("enrollment failed. Check the endpoint and one-use code"))?
        .json()
        .await
        .map_err(|_| Error::Registration("invalid enrollment response"))?;
    validate_token(&credential.token)?;
    check_registration(&credential, config)?;
    if previous
        .as_ref()
        .is_some_and(|prior| prior.credential.target_id != credential.target_id)
    {
        return Err(Error::Registration(
            "rotation must use the original target identity",
        ));
    }
    let identity = Identity {
        origin,
        credential,
        initialized: previous.is_some_and(|prior| prior.initialized),
    };
    identity.persist(&directory, config.rotate)?;
    Ok(identity)
}

fn prepare_storage(root: &Path, contained: bool) -> Result<std::path::PathBuf, Error> {
    // Contained workers need execute permission on the volume and their run's parents.
    // The credential directory is a private sibling and never grants that permission.
    if contained {
        crate::native_v2_hosting::prepare_storage_parent(root)?;
    }
    let directory = root.join("registered");
    platform::private_directory(&directory)?;
    Ok(directory)
}

pub(crate) fn runner_files(storage: &Path) -> Result<WorkspaceFiles, Error> {
    let (host, identity, _) = crate::native_v2_cli::files::local_file_store_at(storage)
        .map_err(|_| Error::Registration("cannot open registered file store"))?;
    let directory = storage.join("workspace-inputs");
    crate::native_v2_files::reclaim_transfers(&directory.join("transfers"))?;
    Ok(WorkspaceFiles {
        target: host.target().to_owned(),
        host: Arc::new(host.with_runner_staging()),
        identity,
        directory,
    })
}

fn restore_runner_files(
    storage: &Path,
    reverse: &ReverseTargetConfig,
) -> Result<Option<WorkspaceFiles>, Error> {
    let capabilities = RunnerFiles::new(&reverse.policy, reverse.contained);
    if reverse.contained
        || (!capabilities.inputs && !capabilities.library && !storage.join("files").try_exists()?)
    {
        return Ok(None);
    }
    let files = runner_files(storage)?;
    // Previous attempts can still own pins after a policy change. Keep the store
    // for cleanup, while admission and transport use the new policy.
    if !capabilities.inputs {
        clear_staging(&files, None)?;
    }
    Ok(Some(files))
}

pub(super) async fn serve(
    config: &TargetServe,
    reverse: &ReverseTargetConfig,
    output: Option<OperatorDiagnosticOutput>,
) -> Result<(), Error> {
    let directory = prepare_storage(&config.storage, reverse.contained)?;
    let lock = platform::private_file(&directory.join("runner.lock"), FileAccess::ReadWrite)?;
    fs2::FileExt::try_lock_exclusive(&lock)
        .map_err(|_| Error::Registration("runner storage already in use"))?;
    let client = Client::builder()
        .http1_only()
        .connect_timeout(TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| Error::Registration("cannot create HTTP client"))?;
    let mut identity = identity(&client, &config.storage, reverse).await?;
    let mut scoped = config.clone();
    scoped.storage = identity.storage(&config.storage)?;
    let capabilities = RunnerFiles::new(&reverse.policy, reverse.contained);
    let answers = reverse
        .policy
        .offers(crate::native_v2_cli::OptionalCapability::Checkpoints);
    let files = if answers {
        Some(runner_files(&scoped.storage)?)
    } else {
        restore_runner_files(&scoped.storage, reverse)?
    };
    let (target, _controller) = prepare_target(&scoped, output, files.clone()).await?;
    let staging = files.filter(|_| capabilities.inputs || answers);
    // Persist the marker before accepting work. Losing a previously active ledger must
    // never turn a retry into a second execution under the same runner credential.
    if !identity.initialized {
        identity.initialized = true;
        identity.persist(&directory, true)?;
    }
    crate::native_v2_hosting::remote_proxy::init_remote_proxy(
        &identity.origin,
        &identity.credential.token,
        client.clone(),
    )
    .map_err(|_| Error::Registration("cannot initialize runner proxy"))?;
    let mut delay = 1;
    loop {
        if let Some(files) = staging.clone() {
            reset_staging(&target, files).await?;
        }
        let hello = advertise(reverse, |_capabilities| {
            #[cfg(feature = "kubernetes")]
            if let Some(k) = &target.kubernetes {
                k.advertise(_capabilities);
            }
        })?;
        if let Ok(socket) = connect(&client, &identity).await {
            delay = 1;
            eprintln!(
                "Connected registered target {}",
                identity.credential.target_id
            );
            session(socket, &target, staging.clone(), hello).await;
        }
        eprintln!("Target disconnected. Reconnecting in {delay}s.");
        tokio::time::sleep(Duration::from_secs(delay)).await;
        delay = (delay * 2).min(30);
    }
}

type Socket = WebSocketStream<reqwest::Upgraded>;

async fn reset_staging(
    target: &NativeV2TargetAuthority,
    files: WorkspaceFiles,
) -> Result<(), Error> {
    let _turn = target.submission_turn().await;
    tokio::task::spawn_blocking(move || clear_staging(&files, None))
        .await
        .map_err(std::io::Error::other)??;
    Ok(())
}

async fn connect(client: &Client, identity: &Identity) -> Result<Socket, Error> {
    let endpoint = identity.origin.replacen("http", "ws", 1);
    let mut request = format!("{endpoint}{API}/connect")
        .into_client_request()
        .map_err(|_| Error::Registration("invalid websocket endpoint"))?;
    let mut bearer = HeaderValue::from_str(&format!("Bearer {}", identity.credential.token))
        .map_err(|_| Error::Registration("invalid runner credential"))?;
    bearer.set_sensitive(true);
    request.headers_mut().insert(AUTHORIZATION, bearer);
    let connection = tokio::time::timeout(TIMEOUT, upgrade(client, &identity.origin, request))
        .await
        .map_err(|_| Error::Registration("connection timeout"))?
        .map_err(|_| Error::Registration("websocket upgrade failed"))?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(streams::FRAME_BYTES))
        .max_frame_size(Some(streams::FRAME_BYTES));
    Ok(WebSocketStream::from_raw_socket(connection, Role::Client, Some(config)).await)
}

// Memory is an optional placement hint. On Linux, account for the runner's
// cgroup and its parents so an image does not advertise all of the node's RAM.
#[cfg(target_os = "linux")]
fn memory_mib() -> Option<u64> {
    let mut bytes = std::fs::read_to_string("/proc/meminfo")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?
        .split_whitespace()
        .next()?
        .parse::<u64>()
        .ok()?
        .checked_mul(1024)?;
    let groups = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    for entry in groups.lines() {
        let mut parts = entry.splitn(3, ':');
        let (_, controllers, group) = (parts.next()?, parts.next()?, parts.next()?);
        let (base, filename) = if controllers.is_empty() {
            ("/sys/fs/cgroup", "memory.max")
        } else if controllers.split(',').any(|item| item == "memory") {
            ("/sys/fs/cgroup/memory", "memory.limit_in_bytes")
        } else {
            continue;
        };
        let relative = Path::new(group.strip_prefix('/')?);
        for parent in relative.ancestors() {
            let path = Path::new(base).join(parent).join(filename);
            if let Ok(limit) = std::fs::read_to_string(path)
                && let Ok(limit) = limit.trim().parse::<u64>()
            {
                bytes = bytes.min(limit);
            }
        }
    }
    let mib = bytes / (1024 * 1024);
    (mib > 0).then_some(mib)
}

#[cfg(test)]
fn greeting(config: &ReverseTargetConfig) -> Result<Message, Error> {
    advertise(config, |_| {})
}

fn advertise(
    config: &ReverseTargetConfig,
    configure: impl FnOnce(&mut crate::target_client::RunnerCapabilities),
) -> Result<Message, Error> {
    use crate::target_client::{
        RunnerAdvertisement, RunnerCapabilities, RUNNER_ADVERTISEMENT_VERSION, RUNNER_FRAME_BYTES,
    };
    use crate::native_v2_cli::OptionalCapability as Cap;
    let policy = &config.policy;
    let files = RunnerFiles::new(policy, config.contained);
    let mut providers = if !policy.offers(Cap::NativeLogin) {
        Vec::new()
    } else if config.contained {
        crate::native_v2_codex::DirectChatGpt::for_target_image()
            .ok()
            .flatten()
            .filter(|login| login.has_credentials())
            .map(|_| vec!["codex/openai".to_owned()])
            .unwrap_or_default()
    } else {
        crate::native_v2_local::registered_providers()
    };
    providers.retain(|name| policy.provider(name));
    let mut connection_fields = if config.contained || !policy.offers(Cap::Connections) {
        std::collections::BTreeMap::new()
    } else {
        crate::native_v2_cli::local::connections::registered_keys().unwrap_or_default()
    };
    connection_fields.retain(|key, _| policy.connection(key));
    let mut capabilities = RunnerCapabilities {
        runner_version: env!("CARGO_PKG_VERSION").into(),
        contained: config.contained,
        os: std::env::consts::OS.into(),
        architecture: std::env::consts::ARCH.into(),
        cpu: std::thread::available_parallelism()
            .map_or(1, |n| n.get().try_into().unwrap_or(u32::MAX)),
        slots: 1,
        execution: true,
        native_login: !providers.is_empty(),
        native_providers: providers,
        connections: connection_fields.keys().cloned().collect(),
        connection_fields,
        history: policy.offers(Cap::History),
        checkpoints: policy.offers(Cap::Checkpoints)
            && crate::native_v2_supervisor::checkpoints::restic::ResticProgram::discover().is_ok(),
        memory: policy.offers(Cap::Memory),
        upstream_proxy: policy.offers(Cap::UpstreamProxy),
        enforced_egress: false,
        managed_mcp: policy.offers(Cap::ManagedMcp),
        run_workspaces: files.workspaces,
        file_inputs: files.inputs,
        files: files.library,
        gpu_count: policy.gpu_count,
        labels: policy.labels.iter().cloned().collect(),
        #[cfg(target_os = "linux")]
        memory_mib: memory_mib(),
        #[cfg(not(target_os = "linux"))]
        memory_mib: None,
    };
    configure(&mut capabilities);
    let hello = serde_json::to_string(&RunnerAdvertisement {
        version: RUNNER_ADVERTISEMENT_VERSION,
        transport: crate::target_client::RunnerTransport {
            receive_window: std::num::NonZeroUsize::new(streams::WINDOW),
            ..Default::default()
        },
        capabilities,
    })
    .map_err(|_| Error::Registration("cannot serialize runner capabilities"))?;
    if hello.len() > RUNNER_FRAME_BYTES {
        return Err(Error::Registration(
            "runner advertisement exceeds the frame size. Reduce labels or advertised connections",
        ));
    }
    Ok(Message::text(hello))
}

async fn session(
    mut socket: Socket,
    target: &Arc<NativeV2TargetAuthority>,
    staging: Option<WorkspaceFiles>,
    hello: Message,
) {
    if socket.send(hello).await.is_err() {
        return;
    }
    let (mut streams, mut outgoing) = streams::Streams::new(target.clone(), staging);
    let (mut sink, mut source) = socket.split();
    let writer = async {
        while let Some(frame) = outgoing.recv().await {
            if !matches!(
                tokio::time::timeout(TIMEOUT, sink.send(frame)).await,
                Ok(Ok(()))
            ) {
                return;
            }
        }
    };
    let reader = async {
        while let Ok(Some(Ok(frame))) = tokio::time::timeout(TIMEOUT * 2, source.next()).await {
            if !matches!(
                tokio::time::timeout(TIMEOUT, streams.dispatch(frame)).await,
                Ok(Ok(()))
            ) {
                return;
            }
        }
    };
    tokio::select! { () = writer => {}, () = reader => {} }
}

#[cfg(test)]
#[path = "reverse/tests.rs"]
mod tests;
