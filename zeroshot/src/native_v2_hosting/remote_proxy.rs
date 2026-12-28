//! Attempt-scoped CONNECT bridge for an outbound runner. The local password only opens
//! this listener. Neither the runner bearer nor the remote grant enters child processes.
pub(crate) mod mcp;

use std::{
    collections::BTreeMap,
    io::{self, Write as _},
    path::Path,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use futures_util::{SinkExt as _, StreamExt as _};
use openengine_cluster_protocol::{RunId, UpstreamProxy};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader},
    net::{TcpListener, TcpStream},
    task::{JoinHandle, JoinSet},
};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest as _};

struct Upstream {
    origin: String,
    token: String,
}
struct Attempt {
    mcp: Option<mcp::Bindings>,
    run: RunId,
    values: BTreeMap<String, String>,
    listener: JoinHandle<()>,
}
impl Drop for Attempt {
    fn drop(&mut self) {
        self.listener.abort();
    }
}
static SERVER: OnceLock<Upstream> = OnceLock::new();
// Outbound mode has exactly one slot. A different run id can never inherit this context.
static ACTIVE: Mutex<Option<Attempt>> = Mutex::new(None);

pub(crate) fn is_runner() -> bool {
    SERVER.get().is_some()
}

pub(crate) fn init_remote_proxy(
    origin: &str,
    runner_token: &str,
    _storage: &Path,
) -> Result<(), String> {
    SERVER
        .set(Upstream {
            origin: origin.trim_end_matches('/').into(),
            token: runner_token.into(),
        })
        .map_err(|_| "runner transport already configured".to_owned())
}

pub(crate) fn environment(run: &RunId) -> BTreeMap<String, String> {
    let guard = ACTIVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard
        .as_ref()
        .filter(|a| &a.run == run)
        .map(|a| a.values.clone())
        .unwrap_or_default()
}

pub(crate) fn finish(run: &RunId) {
    let mut guard = ACTIVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if guard.as_ref().is_some_and(|a| &a.run == run) {
        *guard = None;
    }
}

struct Bridge<'a> {
    endpoint: String,
    upstream: &'a Upstream,
    scope: UpstreamProxy,
    password: String,
}

pub(crate) async fn prepare(
    run: &RunId,
    scope: UpstreamProxy,
    mcp: Option<mcp::Bindings>,
) -> Result<(), ()> {
    let upstream = SERVER.get().ok_or(())?;
    if scope.hosts.is_empty()
        || scope.grant.is_empty()
        || uuid::Uuid::parse_str(run.as_str()).is_err()
    {
        return Err(());
    }
    if matches!(&*ACTIVE.lock().map_err(|_| ())?,Some(active) if active.run == *run) {
        return Ok(());
    }
    let endpoint = format!(
        "{}/api/v1/registered-targets/proxy/{}",
        upstream.origin,
        run.as_str()
    );
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| ())?;
    let ca = client
        .get(format!("{endpoint}/ca"))
        .bearer_auth(&upstream.token)
        .header("X-Zeroshot-Proxy", &scope.grant)
        .send()
        .await
        .map_err(|_| ())?
        .error_for_status()
        .map_err(|_| ())?
        .bytes()
        .await
        .map_err(|_| ())?;
    reqwest::Certificate::from_pem(&ca).map_err(|_| ())?;
    let bundle = trust_bundle(&ca).map_err(|_| ())?;
    let file = bundle.path().to_str().ok_or(())?.to_owned();
    let socket = TcpListener::bind(("127.0.0.1", 0)).await.map_err(|_| ())?;
    let local = socket.local_addr().map_err(|_| ())?;
    let password = uuid::Uuid::now_v7().simple().to_string();
    let proxy = format!("http://run:{password}@{local}");
    let mut values = BTreeMap::new();
    values.insert("NODE_USE_ENV_PROXY".into(), "1".into());
    for key in ["https_proxy", "HTTPS_PROXY"] {
        values.insert(key.into(), proxy.clone());
    }
    for key in [
        "SSL_CERT_FILE",
        "GIT_SSL_CAINFO",
        "NODE_EXTRA_CA_CERTS",
        "REQUESTS_CA_BUNDLE",
        "CURL_CA_BUNDLE",
    ] {
        values.insert(key.into(), file.clone());
    }
    for key in ["NO_PROXY", "no_proxy"] {
        values.insert(key.into(), "localhost,127.0.0.1,::1".into());
    }
    let bridge = Arc::new(Bridge {
        endpoint,
        upstream,
        scope,
        password,
    });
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
    let mut guard = ACTIVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = Some(Attempt {
        mcp,
        run: run.clone(),
        values,
        listener,
    });
    Ok(())
}

fn trust_bundle(ca: &[u8]) -> io::Result<tempfile::NamedTempFile> {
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
    file.write_all(ca)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        file.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o644))?;
    }
    Ok(file)
}

fn destination(headers: &str, password: &str) -> Option<String> {
    let mut lines = headers.split("\r\n");
    let mut method = lines.next()?.split_ascii_whitespace();
    if method.next()? != "CONNECT" {
        return None;
    }
    let host = method
        .next()?
        .strip_suffix(":443")?
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
    {
        return None;
    }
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
        .then_some(host)
}

impl Bridge<'_> {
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
        let Some(host) = destination(&headers, &self.password) else {
            client.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"run\"\r\nConnection: close\r\n\r\n").await.map_err(|_|())?;
            return Ok(());
        };
        if !self
            .scope
            .hosts
            .iter()
            .any(|s| s.eq_ignore_ascii_case(&host))
        {
            // Native logins and other unrelated HTTPS flows stay on this machine.
            let mut direct = TcpStream::connect((host.as_str(), 443))
                .await
                .map_err(|_| ())?;
            client
                .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                .await
                .map_err(|_| ())?;
            tokio::io::copy_bidirectional(&mut client, &mut direct)
                .await
                .map_err(|_| ())?;
            return Ok(());
        }
        let mut request = self
            .endpoint
            .replacen("http", "ws", 1)
            .into_client_request()
            .map_err(|_| ())?;
        request.headers_mut().insert(
            "Authorization",
            format!("Bearer {}", self.upstream.token)
                .parse()
                .map_err(|_| ())?,
        );
        request.headers_mut().insert(
            "X-Zeroshot-Proxy",
            self.scope.grant.parse().map_err(|_| ())?,
        );
        let (mut ws, _) = tokio_tungstenite::connect_async(request)
            .await
            .map_err(|_| ())?;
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
mod tests {
    use super::*;
    #[test]
    fn requires_attempt_password_and_https() {
        let auth = crate::native_v2_delivery::git_auth::encode_user_password("run", "test");
        let headers = format!(
            "CONNECT Api.Example:443 HTTP/1.1\r\nProxy-Authorization: Basic {auth}\r\n\r\n"
        );
        assert_eq!(
            destination(&headers, "test").as_deref(),
            Some("api.example")
        );
        assert_eq!(destination(&headers, "other"), None);
        assert_eq!(destination(&headers.replace(":443", ":80"), "test"), None);
        assert_eq!(
            destination(&headers.replace("CONNECT", "GET"), "test"),
            None
        );
    }

    #[tokio::test]
    #[allow(clippy::result_large_err)]
    async fn managed_connect_authenticates_the_upgrade_and_strips_local_headers() {
        use openengine_cluster_testkit::assertions::AssertValue;
        use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

        let platform = TcpListener::bind("127.0.0.1:0").await.assert_value();
        let local = TcpListener::bind("127.0.0.1:0").await.assert_value();
        let upstream = Upstream {
            origin: format!("http://{}", platform.local_addr().assert_value()),
            token: "runner-only".into(),
        };
        let bridge = Bridge {
            endpoint: format!("{}/proxy/run", upstream.origin),
            upstream: &upstream,
            scope: UpstreamProxy {
                mcp: None,
                grant: "grant".into(),
                hosts: vec!["git.example".into()],
            },
            password: "local".into(),
        };
        let mut client = TcpStream::connect(local.local_addr().assert_value())
            .await
            .assert_value();
        let (stream, _) = local.accept().await.assert_value();
        let proxy = async {
            let (socket, _) = platform.accept().await.assert_value();
            let mut ws =
                tokio_tungstenite::accept_hdr_async(socket, |req: &Request, response: Response| {
                    assert_eq!(req.uri().path(), "/proxy/run");
                    assert_eq!(
                        req.headers()
                            .get("authorization")
                            .and_then(|v| v.to_str().ok()),
                        Some("Bearer runner-only")
                    );
                    assert_eq!(
                        req.headers()
                            .get("x-zeroshot-proxy")
                            .and_then(|v| v.to_str().ok()),
                        Some("grant")
                    );
                    Ok(response)
                })
                .await
                .assert_value();
            let frame = ws.next().await.assert_value().assert_value();
            assert_eq!(
                frame.into_data().as_ref(),
                b"CONNECT git.example:443 HTTP/1.1\r\nHost: git.example:443\r\n\r\n"
            );
            ws.send(Message::binary(b"OK".to_vec()))
                .await
                .assert_value();
            assert_eq!(
                ws.next()
                    .await
                    .assert_value()
                    .assert_value()
                    .into_data()
                    .as_ref(),
                b"TLS"
            );
        };
        let workload = async {
            let auth = crate::native_v2_delivery::git_auth::encode_user_password("run", "local");
            let connect = format!(
                "CONNECT git.example:443 HTTP/1.1\r\nProxy-Authorization: Basic {auth}\r\n\r\n"
            );
            client.write_all(connect.as_bytes()).await.assert_value();
            let mut response = [0; 2];
            client.read_exact(&mut response).await.assert_value();
            assert_eq!(&response, b"OK");
            client.write_all(b"TLS").await.assert_value();
        };
        let (result, (), ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(bridge.serve(stream), proxy, workload)
        })
        .await
        .assert_value();
        result.assert_value();
    }
}
