//! Private, opt-in egress for Kubernetes attempts. A single ephemeral TLS
//! listener multiplexes grants by attempt ID. Only the worker receives its
//! random proof and the listener's pinned certificate over private admission.
//! The coordinator never dials a destination supplied by the worker.
use std::{
    collections::{BTreeMap, btree_map::Entry},
    sync::{Arc, Mutex},
    time::Duration,
};

use hyper_util::client::proxy::matcher::Matcher;
use openengine_cluster_protocol::{RunId, UpstreamProxy};
use ring::hmac;
use rustls::{ClientConfig, RootCertStore, ServerConfig, pki_types::ServerName};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{Semaphore, watch},
    task::{JoinHandle, JoinSet},
    time::timeout,
};
use tokio_rustls::{TlsAcceptor, TlsConnector, client::TlsStream};

use crate::native_v2_hosting::remote_proxy::Gateway;

const NAME: &str = "zeroshot-relay.invalid";
const HANDSHAKE: Duration = Duration::from_secs(15);
const MAX_STREAMS: usize = 512;
const ATTEMPT_STREAMS: usize = 64;
const MAX_HOST: usize = 253;
const MAX_CA: usize = 1024 * 1024;

type Registry = Arc<Mutex<BTreeMap<RunId, Arc<Grant>>>>;

struct Grant {
    gateway: Gateway,
    key: hmac::Key,
    ca: Vec<u8>,
    slots: Semaphore,
    revoked: watch::Receiver<()>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ticket {
    proof: [u8; 32],
    certificate: Vec<u8>,
}

/// The dispatch owner retains this until the attempt ends. Removing the grant
/// prevents new connections and closing its sender interrupts blocked streams.
pub(crate) struct Lease {
    run: RunId,
    grants: Registry,
    scope: UpstreamProxy,
    _revoker: watch::Sender<()>,
}

impl Lease {
    pub(crate) fn worker(&self) -> UpstreamProxy {
        self.scope.clone()
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.grants
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.run);
    }
}

pub(crate) struct Relay {
    grants: Registry,
    certificate: Vec<u8>,
    listener: JoinHandle<()>,
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

impl Relay {
    pub(crate) async fn listen(port: u16) -> Result<Self, ()> {
        let socket = TcpListener::bind(("0.0.0.0", port)).await.map_err(|_| ())?;
        Self::serve(socket)
    }

    fn serve(socket: TcpListener) -> Result<Self, ()> {
        let key = rcgen::generate_simple_self_signed(vec![NAME.into()]).map_err(|_| ())?;
        let config =
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .map_err(|_| ())?
                .with_no_client_auth()
                .with_single_cert(
                    vec![key.cert.der().clone()],
                    key.key_pair.serialize_der().try_into().map_err(|_| ())?,
                )
                .map_err(|_| ())?;
        let grants = Registry::default();
        let listener = tokio::spawn(serve(
            socket,
            TlsAcceptor::from(Arc::new(config)),
            grants.clone(),
        ));
        Ok(Self {
            grants,
            certificate: key.cert.der().to_vec(),
            listener,
        })
    }

    pub(crate) async fn bind(&self, run: &RunId, scope: UpstreamProxy) -> Result<Lease, ()> {
        if scope.mcp.is_some() || scope.hosts.is_empty() || scope.grant.is_empty() {
            return Err(());
        }
        self.install(run, Gateway::new(run, scope)?).await
    }

    async fn install(&self, run: &RunId, gateway: Gateway) -> Result<Lease, ()> {
        let ca = gateway.ca().await?;
        let key = hmac::Key::generate(hmac::HMAC_SHA256, &ring::rand::SystemRandom::new())
            .map_err(|_| ())?;
        let proof = hmac::sign(&key, run.as_str().as_bytes());
        let ticket = serde_json::to_string(&Ticket {
            proof: proof.as_ref().try_into().map_err(|_| ())?,
            certificate: self.certificate.clone(),
        })
        .map_err(|_| ())?;
        let scope = gateway.worker_scope(ticket);
        let (revoker, revoked) = watch::channel(());
        let mut grants = self.grants.lock().map_err(|_| ())?;
        let Entry::Vacant(entry) = grants.entry(run.clone()) else {
            return Err(());
        };
        entry.insert(Arc::new(Grant {
            gateway,
            key,
            ca,
            slots: Semaphore::new(ATTEMPT_STREAMS),
            revoked,
        }));
        Ok(Lease {
            run: run.clone(),
            grants: self.grants.clone(),
            scope,
            _revoker: revoker,
        })
    }
}

async fn serve(socket: TcpListener, tls: TlsAcceptor, grants: Registry) {
    let mut workers = JoinSet::new();
    loop {
        tokio::select! {
            next = socket.accept(), if workers.len() < MAX_STREAMS => {
                let Ok((stream, _)) = next else { break };
                workers.spawn(serve_one(stream, tls.clone(), grants.clone()));
            }
            _ = workers.join_next(), if !workers.is_empty() => {}
        }
    }
}

async fn serve_one(stream: TcpStream, tls: TlsAcceptor, grants: Registry) -> Result<(), ()> {
    let (mut stream, grant, host) = timeout(HANDSHAKE, async {
        let mut stream = tls.accept(stream).await.map_err(|_| ())?;
        let (grant, host) = authenticate(&mut stream, grants).await?;
        Ok::<_, ()>((stream, grant, host))
    })
    .await
    .map_err(|_| ())??;
    let _slot = grant.slots.try_acquire().map_err(|_| ())?;
    let mut revoked = grant.revoked.clone();
    tokio::select! {
        biased;
        _ = revoked.changed() => Err(()),
        result = async {
            if host.is_empty() {
                let len = u32::try_from(grant.ca.len()).map_err(|_| ())?;
                stream.write_u32(len).await.map_err(|_| ())?;
                stream.write_all(&grant.ca).await.map_err(|_| ())
            } else {
                grant.gateway.tunnel(stream, &host).await
            }
        } => result,
    }
}

// Each TLS stream starts with a 16-byte UUID, a 32-byte private proof and a
// u16 big-endian hostname length. Zero requests the grant's public trust CA.
// The only other operation is one gateway-validated CONNECT on port 443.
async fn authenticate(
    stream: &mut (impl AsyncRead + Unpin),
    grants: Registry,
) -> Result<(Arc<Grant>, String), ()> {
    let mut run = [0; 16];
    let mut proof = [0; 32];
    stream.read_exact(&mut run).await.map_err(|_| ())?;
    stream.read_exact(&mut proof).await.map_err(|_| ())?;
    let run = RunId::new(uuid::Uuid::from_bytes(run).to_string());
    let grant = grants
        .lock()
        .map_err(|_| ())?
        .get(&run)
        .cloned()
        .ok_or(())?;
    hmac::verify(&grant.key, run.as_str().as_bytes(), &proof).map_err(|_| ())?;
    let len = usize::from(stream.read_u16().await.map_err(|_| ())?);
    if len > MAX_HOST {
        return Err(());
    }
    let mut host = vec![0; len];
    stream.read_exact(&mut host).await.map_err(|_| ())?;
    Ok((grant, String::from_utf8(host).map_err(|_| ())?))
}

pub(crate) struct Worker {
    pub(crate) scope: UpstreamProxy,
    pub(crate) network: Matcher,
    tls: TlsConnector,
    endpoint: String,
    run: uuid::Uuid,
    proof: [u8; 32],
}

impl Worker {
    pub(crate) fn from_env(run: &RunId, scope: UpstreamProxy) -> Result<Self, ()> {
        if std::env::var("ZEROSHOT_KUBERNETES_WORKER").as_deref() != Ok("1") {
            return Err(());
        }
        let endpoint = std::env::var("ZEROSHOT_KUBERNETES_RELAY").map_err(|_| ())?;
        Self::new(run, scope, endpoint)
    }

    fn new(run: &RunId, mut scope: UpstreamProxy, endpoint: String) -> Result<Self, ()> {
        if scope.mcp.is_some() || scope.grant.len() > 8192 || endpoint.is_empty() {
            return Err(());
        }
        let ticket: Ticket = serde_json::from_str(&scope.grant).map_err(|_| ())?;
        scope.grant.clear();
        let mut roots = RootCertStore::empty();
        roots.add(ticket.certificate.into()).map_err(|_| ())?;
        let config =
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .map_err(|_| ())?
                .with_root_certificates(roots)
                .with_no_client_auth();
        Ok(Self {
            scope,
            network: Matcher::from_env(),
            tls: TlsConnector::from(Arc::new(config)),
            endpoint,
            run: uuid::Uuid::parse_str(run.as_str()).map_err(|_| ())?,
            proof: ticket.proof,
        })
    }

    async fn open(&self, host: &str) -> Result<TlsStream<TcpStream>, ()> {
        let name = ServerName::try_from(NAME).map_err(|_| ())?;
        let socket = TcpStream::connect(&self.endpoint).await.map_err(|_| ())?;
        let mut stream = self.tls.connect(name, socket).await.map_err(|_| ())?;
        stream
            .write_all(self.run.as_bytes())
            .await
            .map_err(|_| ())?;
        stream.write_all(&self.proof).await.map_err(|_| ())?;
        stream
            .write_u16(u16::try_from(host.len()).map_err(|_| ())?)
            .await
            .map_err(|_| ())?;
        stream.write_all(host.as_bytes()).await.map_err(|_| ())?;
        stream.flush().await.map_err(|_| ())?;
        Ok(stream)
    }

    pub(crate) async fn ca(&self) -> Result<Vec<u8>, ()> {
        timeout(HANDSHAKE, async {
            let mut stream = self.open("").await?;
            let len = stream.read_u32().await.map_err(|_| ())? as usize;
            if len > MAX_CA {
                return Err(());
            }
            let mut ca = vec![0; len];
            stream.read_exact(&mut ca).await.map_err(|_| ())?;
            reqwest::Certificate::from_pem(&ca).map_err(|_| ())?;
            Ok(ca)
        })
        .await
        .map_err(|_| ())?
    }

    pub(crate) async fn tunnel(
        &self,
        mut client: impl AsyncRead + AsyncWrite + Unpin,
        host: &str,
    ) -> Result<(), ()> {
        let mut stream = timeout(HANDSHAKE, self.open(host))
            .await
            .map_err(|_| ())??;
        tokio::io::copy_bidirectional(&mut client, &mut stream)
            .await
            .map_err(|_| ())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
