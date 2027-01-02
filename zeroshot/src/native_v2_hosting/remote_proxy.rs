//! Attempt-scoped CONNECT bridge for an outbound runner. The local password only opens
//! this listener. Neither the runner bearer nor the remote grant enters child processes.
#[cfg(unix)]
pub(crate) mod cli;
pub(crate) mod mcp;
mod network;

use std::{
    collections::BTreeMap,
    io::{self, Write as _},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use futures_util::{SinkExt as _, StreamExt as _};
use hyper_util::client::proxy::matcher::Matcher;
use openengine_cluster_protocol::{RunId, UpstreamProxy};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader},
    net::{TcpListener, TcpStream},
    task::{JoinHandle, JoinSet},
};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest as _, protocol::Role},
};

const CA_SETTINGS: [&str; 5] = [
    "SSL_CERT_FILE",
    "GIT_SSL_CAINFO",
    "NODE_EXTRA_CA_CERTS",
    "REQUESTS_CA_BUNDLE",
    "CURL_CA_BUNDLE",
];

struct Upstream {
    origin: String,
    token: String,
    client: reqwest::Client,
    network: Matcher,
}
pub(crate) struct Attempt {
    mcp: Option<mcp::Bindings>,
    run: RunId,
    values: BTreeMap<String, String>,
    listener: JoinHandle<()>,
    launcher: Option<tempfile::TempDir>,
}
impl Drop for Attempt {
    fn drop(&mut self) {
        self.listener.abort();
    }
}
static SERVER: OnceLock<Arc<Upstream>> = OnceLock::new();
// Execution credentials belong to the physical attempt. The upstream registration is
// shared across reconnects, but a retry or sibling cannot replace an existing bridge.
static ACTIVE: Mutex<BTreeMap<RunId, Attempt>> = Mutex::new(BTreeMap::new());

pub(crate) fn is_runner() -> bool {
    SERVER.get().is_some() || ACTIVE.lock().is_ok_and(|active| !active.is_empty())
}

pub(crate) fn init_remote_proxy(
    origin: &str,
    runner_token: &str,
    client: reqwest::Client,
) -> Result<(), String> {
    SERVER
        .set(Arc::new(Upstream {
            origin: origin.trim_end_matches('/').into(),
            token: runner_token.into(),
            client,
            network: Matcher::from_env(),
        }))
        .map_err(|_| "runner transport already configured".to_owned())
}

pub(crate) fn environment(run: &RunId) -> BTreeMap<String, String> {
    let guard = ACTIVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.get(run).map(|a| a.values.clone()).unwrap_or_default()
}

/// Contained processes change UID. Give only the allocated writer access
/// to the login. Keep the executable and parent directory supervisor-owned.
#[cfg(unix)]
pub(super) fn authorize_writer(run: &RunId, uid: u32) -> io::Result<()> {
    use std::os::unix::fs::{chown, PermissionsExt as _};
    let guard = ACTIVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(root) = guard.get(run).and_then(|a| a.launcher.as_ref()) {
        chown(root.path().join("login.json"), Some(uid), None)?;
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o711))?;
    }
    Ok(())
}

/// Prepend only to workload processes. A checkout or a network request
/// must not have its executable search path replaced by the launcher.
pub(crate) fn add_cli(run: &RunId, environment: &mut BTreeMap<String, String>) {
    let guard = ACTIVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(path) = guard
        .get(run)
        .and_then(|a| a.launcher.as_ref())
        .and_then(|d| d.path().to_str())
    {
        let previous = environment
            .get("PATH")
            .cloned()
            .unwrap_or_else(|| "/usr/local/bin:/usr/bin:/bin".to_owned());
        environment.insert("PATH".into(), format!("{path}:{previous}"));
    }
}

pub(crate) fn finish(run: &RunId) {
    let mut guard = ACTIVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let retired = guard.remove(run);
    drop(guard);
    drop(retired);
}

pub(crate) struct Gateway {
    endpoint: String,
    upstream: Arc<Upstream>,
    scope: UpstreamProxy,
}

impl Gateway {
    pub(crate) fn new(run: &RunId, scope: UpstreamProxy) -> Result<Self, ()> {
        let upstream = SERVER.get().ok_or(())?.clone();
        Self::from_runner(run, scope, upstream)
    }

    fn from_runner(run: &RunId, scope: UpstreamProxy, upstream: Arc<Upstream>) -> Result<Self, ()> {
        if uuid::Uuid::parse_str(run.as_str()).is_err() {
            return Err(());
        }
        Ok(Self {
            endpoint: format!(
                "{}/api/v1/registered-targets/proxy/{}",
                upstream.origin,
                run.as_str()
            ),
            upstream,
            scope,
        })
    }
}

#[cfg(feature = "kubernetes")]
impl Gateway {
    pub(crate) fn worker_scope(&self, ticket: String) -> UpstreamProxy {
        UpstreamProxy {
            cli: self.scope.cli.clone(),
            hosts: self.scope.hosts.clone(),
            grant: ticket,
            mcp: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture(run: &RunId, scope: UpstreamProxy, origin: String) -> Result<Self, ()> {
        let upstream = Arc::new(Upstream {
            origin,
            token: "coordinator-only".into(),
            network: Matcher::builder().build(),
            client: reqwest::Client::builder()
                .http1_only()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .build()
                .map_err(|_| ())?,
        });
        Self::from_runner(run, scope, upstream)
    }
}

enum Route {
    Gateway(Gateway),
    #[cfg(feature = "kubernetes")]
    Relay(Box<crate::native_v2_kubernetes::relay::Worker>),
}

struct Bridge {
    route: Route,
    password: String,
}

impl Route {
    fn new(run: &RunId, scope: UpstreamProxy) -> Result<Self, ()> {
        #[cfg(feature = "kubernetes")]
        if SERVER.get().is_none() {
            return crate::native_v2_kubernetes::relay::Worker::from_env(run, scope)
                .map(Box::new)
                .map(Self::Relay);
        }
        Gateway::new(run, scope).map(Self::Gateway)
    }
}

pub(super) async fn prepare_submission(
    run: &RunId,
    scope: Option<UpstreamProxy>,
    mcp: Option<mcp::Bindings>,
) -> Result<(Option<Attempt>, bool), ()> {
    let Some(scope) = scope else {
        return Ok((None, false));
    };
    let activate = scope.cli.is_some();
    Ok((prepare(run, scope, mcp).await?, activate))
}

pub(crate) async fn prepare(
    run: &RunId,
    scope: UpstreamProxy,
    mcp: Option<mcp::Bindings>,
) -> Result<Option<Attempt>, ()> {
    if scope.hosts.is_empty()
        || scope.grant.is_empty()
        || uuid::Uuid::parse_str(run.as_str()).is_err()
    {
        return Err(());
    }
    if ACTIVE.lock().map_err(|_| ())?.contains_key(run) {
        return Ok(None);
    }
    #[cfg(unix)]
    let login = cli::validated(&scope)?;
    #[cfg(not(unix))]
    if scope.cli.is_some() {
        return Err(());
    }
    let bridge = Arc::new(Bridge {
        route: Route::new(run, scope)?,
        password: uuid::Uuid::now_v7().simple().to_string(),
    });
    let bundle = bridge.trust_bundle().await?;
    let file = bundle.path().to_str().ok_or(())?.to_owned();
    let socket = TcpListener::bind(("127.0.0.1", 0)).await.map_err(|_| ())?;
    let local = socket.local_addr().map_err(|_| ())?;
    let proxy = format!("http://run:{}@{local}", bridge.password);
    let mut values = BTreeMap::new();
    values.insert("NODE_USE_ENV_PROXY".into(), "1".into());
    for key in ["https_proxy", "HTTPS_PROXY"] {
        values.insert(key.into(), proxy.clone());
    }
    for key in CA_SETTINGS {
        values.insert(key.into(), file.clone());
    }
    for key in ["NO_PROXY", "no_proxy"] {
        values.insert(key.into(), "localhost,127.0.0.1,::1".into());
    }
    #[cfg(unix)]
    let launcher = login
        .map(|login| cli::install(login, proxy, file))
        .transpose()
        .map_err(|_| ())?;
    #[cfg(not(unix))]
    let launcher = None;
    let listener = tokio::spawn(async move {
        let _bundle = bundle;
        let mut streams = JoinSet::new();
        loop {
            tokio::select! {
                next=socket.accept(), if streams.len()<64 => {
                    let Ok((stream,_))=next else {break};
                    let owner=bridge.clone();
                    streams.spawn(async move {let _=owner.serve(stream).await;});
                }
                _=streams.join_next(), if !streams.is_empty()=>{}
            }
        }
    });
    Ok(Some(Attempt {
        mcp,
        launcher,
        run: run.clone(),
        values,
        listener,
    }))
}

impl Attempt {
    pub(crate) fn activate(self, run: &RunId) -> Result<(), ()> {
        if self.run != *run {
            return Err(());
        }
        let mut guard = ACTIVE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let std::collections::btree_map::Entry::Vacant(entry) = guard.entry(run.clone()) else {
            return Err(());
        };
        entry.insert(self);
        Ok(())
    }
}

fn trust_bundle(
    ca: &[u8],
    configured: impl IntoIterator<Item = std::path::PathBuf>,
) -> io::Result<tempfile::NamedTempFile> {
    let mut file = tempfile::NamedTempFile::new()?;
    // The public CA must also be readable by a contained writer under a different uid.
    for path in [
        "/etc/ssl/certs/ca-certificates.crt",
        "/etc/pki/tls/certs/ca-bundle.crt",
        "/etc/ssl/cert.pem",
    ] {
        if let Ok(pem) = std::fs::read(path) {
            file.write_all(&pem)?;
            file.write_all(b"\n")?;
            break;
        }
    }
    // A configured PEM can also contain private keys. Only publish certificates.
    let mut seen = std::collections::BTreeSet::new();
    for path in configured {
        if path.as_os_str().is_empty() || !seen.insert(path.clone()) {
            continue;
        }
        let blocks = pem::parse_many(std::fs::read(path)?).map_err(io::Error::other)?;
        for certificate in blocks.iter().filter(|block| block.tag() == "CERTIFICATE") {
            file.write_all(pem::encode(certificate).as_bytes())?;
        }
    }
    file.write_all(ca)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        file.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o644))?;
    }
    Ok(file)
}

fn destination(headers: &str, password: &str) -> Option<(String, u16)> {
    let mut lines = headers.split("\r\n");
    let mut method = lines.next()?.split_ascii_whitespace();
    if method.next()? != "CONNECT" {
        return None;
    }
    let (host, port) = method.next()?.rsplit_once(':')?;
    if !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port = port.parse::<u16>().ok().filter(|p| *p != 0)?;
    let host = if let Some(ip) = host.strip_prefix('[') {
        format!(
            "[{}]",
            ip.strip_suffix(']')?.parse::<std::net::Ipv6Addr>().ok()?
        )
    } else {
        let host = host.trim_end_matches('.');
        if host.is_empty()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        {
            return None;
        }
        host.to_ascii_lowercase()
    };
    let expected = format!(
        "Basic {}",
        crate::native_v2_delivery::git_auth::encode_user_password("run", password)
    );
    lines
        .any(|line| {
            line.split_once(':').is_some_and(|(k, v)| {
                k.eq_ignore_ascii_case("proxy-authorization") && v.trim() == expected
            })
        })
        .then_some((host, port))
}

impl Gateway {
    // Use the control client's network settings and redirect policy for both requests.
    fn credentials(&self) -> Result<HeaderMap, ()> {
        let mut headers = HeaderMap::new();
        let mut bearer =
            HeaderValue::from_str(&format!("Bearer {}", self.upstream.token)).map_err(|_| ())?;
        let mut grant = HeaderValue::from_str(&self.scope.grant).map_err(|_| ())?;
        bearer.set_sensitive(true);
        grant.set_sensitive(true);
        headers.insert(AUTHORIZATION, bearer);
        headers.insert("x-zeroshot-proxy", grant);
        Ok(headers)
    }

    pub(crate) async fn ca(&self) -> Result<Vec<u8>, ()> {
        let response = self
            .upstream
            .client
            .get(format!("{}/ca", self.endpoint))
            .timeout(Duration::from_secs(15))
            .headers(self.credentials()?)
            .send()
            .await
            .map_err(|_| ())?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(());
        }
        let ca = crate::http_body::bounded_body(response, 1024 * 1024)
            .await
            .map_err(|_| ())?;
        public_certificates(&ca)
    }
}

// Only a public CA bundle is suitable for the contained process or a worker
// relay. Do not pass through PEM headers, comments, or private key material.
fn public_certificates(bytes: &[u8]) -> Result<Vec<u8>, ()> {
    let blocks = pem::parse_many(bytes).map_err(|_| ())?;
    if blocks.is_empty() || blocks.iter().any(|block| block.tag() != "CERTIFICATE") {
        return Err(());
    }
    let mut result = Vec::new();
    for block in blocks {
        let cert = pem::Pem::new("CERTIFICATE", block.into_contents());
        result.extend_from_slice(pem::encode(&cert).as_bytes());
    }
    reqwest::Certificate::from_pem(&result).map_err(|_| ())?;
    Ok(result)
}

fn granted(scope: &UpstreamProxy, host: &str) -> bool {
    scope
        .hosts
        .iter()
        .any(|s| s.trim_end_matches('.').eq_ignore_ascii_case(host))
}

impl Bridge {
    async fn trust_bundle(&self) -> Result<tempfile::NamedTempFile, ()> {
        let ca = match &self.route {
            Route::Gateway(gateway) => gateway.ca().await?,
            #[cfg(feature = "kubernetes")]
            Route::Relay(relay) => relay.ca().await?,
        };
        let configured = CA_SETTINGS
            .into_iter()
            .filter_map(std::env::var_os)
            .map(Into::into);
        trust_bundle(&ca, configured).map_err(|_| ())
    }

    async fn serve(&self, stream: TcpStream) -> Result<(), ()> {
        let mut client = BufReader::new(stream);
        let mut headers = String::new();
        tokio::time::timeout(Duration::from_secs(10), async {
            let mut input = (&mut client).take(16384);
            while !headers.ends_with("\r\n\r\n") {
                if input.read_line(&mut headers).await.map_err(|_| ())? == 0 {
                    return Err(());
                }
            }
            Ok(())
        })
        .await
        .map_err(|_| ())??;
        let Some((host, port)) = destination(&headers, &self.password) else {
            client.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"run\"\r\nConnection: close\r\n\r\n").await.map_err(|_|())?;
            return Ok(());
        };
        let (scope, network) = match &self.route {
            Route::Gateway(gateway) => (&gateway.scope, &gateway.upstream.network),
            #[cfg(feature = "kubernetes")]
            Route::Relay(relay) => (&relay.scope, &relay.network),
        };
        if port != 443 || !granted(scope, &host) {
            // Only the runner's original network settings apply outside the grant.
            let destination = format!("https://{host}:{port}/").parse().map_err(|_| ())?;
            let mut direct = tokio::time::timeout(
                Duration::from_secs(30),
                network::connect(network, destination),
            )
            .await
            .map_err(|_| ())??;
            client
                .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                .await
                .map_err(|_| ())?;
            tokio::io::copy_bidirectional(&mut client, &mut direct)
                .await
                .map_err(|_| ())?;
            return Ok(());
        }
        match &self.route {
            Route::Gateway(gateway) => gateway.tunnel(client, &host).await,
            #[cfg(feature = "kubernetes")]
            Route::Relay(relay) => relay.tunnel(client, &host).await,
        }
    }
}

impl Gateway {
    pub(crate) async fn tunnel(
        &self,
        mut client: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
        host: &str,
    ) -> Result<(), ()> {
        // Verify on the credential owner, even when the request comes from a
        // separate worker. Never expose the ordinary network path to a relay.
        if !granted(&self.scope, host)
            || host.is_empty()
            || !host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b':' | b'[' | b']'))
        {
            return Err(());
        }
        let mut request = self
            .endpoint
            .replacen("http", "ws", 1)
            .into_client_request()
            .map_err(|_| ())?;
        request.headers_mut().extend(self.credentials()?);
        let connection = tokio::time::timeout(
            Duration::from_secs(30),
            crate::native_v2_target::upgrade_websocket(
                &self.upstream.client,
                &self.upstream.origin,
                request,
            ),
        )
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
        let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
            .max_frame_size(Some(65536))
            .max_message_size(Some(65536));
        let mut ws = WebSocketStream::from_raw_socket(connection, Role::Client, Some(config)).await;
        // Construct a clean request so the listener password never leaves the host.
        let connect = format!("CONNECT {host}:443 HTTP/1.1\r\nHost: {host}:443\r\n\r\n");
        ws.send(Message::binary(connect.into_bytes()))
            .await
            .map_err(|_| ())?;
        let mut buf = vec![0u8; 65536];
        loop {
            tokio::select! {
                read=client.read(&mut buf)=>{
                    let n=read.map_err(|_|())?;
                    if n==0 {break;}
                    ws.send(Message::binary(buf.get(..n).ok_or(())?.to_owned())).await.map_err(|_|())?;
                }
                msg=ws.next()=>match msg{
                    Some(Ok(Message::Binary(chunk)))=>client.write_all(&chunk).await.map_err(|_|())?,
                    Some(Ok(Message::Ping(_) | Message::Pong(_)))=>continue,
                    _=>break,
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
