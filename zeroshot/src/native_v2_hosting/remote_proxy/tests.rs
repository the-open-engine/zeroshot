use super::*;
use openengine_cluster_testkit::assertions::AssertValue;

#[test]
fn requires_attempt_password_and_https() {
    let auth = crate::native_v2_delivery::git_auth::encode_user_password("run", "test");
    let headers =
        format!("CONNECT Api.Example:443 HTTP/1.1\r\nProxy-Authorization: Basic {auth}\r\n\r\n");
    assert_eq!(
        destination(&headers, "test"),
        Some(("api.example".into(), 443))
    );
    assert_eq!(destination(&headers, "other"), None);
    assert_eq!(
        destination(&headers.replace("Api.Example:443", "[::1]:8443"), "test"),
        Some(("[::1]".into(), 8443))
    );
    for bad in [
        "localhost:0",
        "localhost:65536",
        "localhost:+80",
        "user@host:443",
        "[bad]:443",
        "localhost",
    ] {
        assert_eq!(
            destination(&headers.replace("Api.Example:443", bad), "test"),
            None
        );
    }
    assert_eq!(
        destination(&headers.replace("CONNECT", "GET"), "test"),
        None
    );
}

#[test]
fn bundle_includes_runner_cas_once_and_never_copies_private_keys() {
    let cert = rcgen::generate_simple_self_signed(vec!["internal.invalid".into()]).assert_value();
    let mut configured = tempfile::NamedTempFile::new().assert_value();
    write!(
        configured,
        "{}{}",
        cert.cert.pem(),
        cert.key_pair.serialize_pem()
    )
    .assert_value();
    let path = configured.path().to_owned();
    assert!(public_certificates(&std::fs::read(&path).assert_value()).is_err());
    let with_comment = format!("not public\n{}", cert.cert.pem());
    let ca = public_certificates(with_comment.as_bytes()).assert_value();
    assert!(!String::from_utf8_lossy(&ca).contains("not public"));
    let bundle = trust_bundle(b"managed-ca", [path.clone(), path]).assert_value();
    let bytes = std::fs::read(bundle.path()).assert_value();
    assert!(bytes.ends_with(b"managed-ca"));
    assert!(!String::from_utf8_lossy(&bytes).contains("PRIVATE KEY"));
    assert_eq!(
        pem::parse_many(bytes)
            .assert_value()
            .iter()
            .filter(|pem| pem.contents() == cert.cert.der().as_ref())
            .count(),
        1
    );
}

#[tokio::test]
#[allow(clippy::result_large_err)]
async fn managed_connect_authenticates_the_upgrade_and_strips_local_headers() {
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

    let platform = TcpListener::bind("127.0.0.1:0").await.assert_value();
    // No DNS resolution or direct connection to this origin is possible. The
    // control client's forward proxy must receive the CA request and the upgrade.
    let proxy_origin = format!("http://{}", platform.local_addr().assert_value());
    let upstream = Upstream {
        origin: "http://runner.invalid".into(),
        token: "runner-only".into(),
        network: Matcher::builder().build(),
        client: reqwest::Client::builder()
            .http1_only()
            .redirect(reqwest::redirect::Policy::none())
            .proxy(reqwest::Proxy::all(proxy_origin).assert_value())
            .build()
            .assert_value(),
    };
    let (bridge, mut client, stream) = test_bridge(upstream).await;
    let proxy = async {
        serve_ca(&platform).await;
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
        let serve = async {
            let _bundle = bridge.trust_bundle().await?;
            bridge.serve(stream).await
        };
        tokio::join!(serve, proxy, workload)
    })
    .await
    .assert_value();
    result.assert_value();
}

async fn serve_ca(listener: &TcpListener) {
    let (socket, _) = listener.accept().await.assert_value();
    let mut socket = BufReader::new(socket);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert!(socket.read_line(&mut headers).await.assert_value() > 0);
    }
    let headers = headers.to_ascii_lowercase();
    assert!(headers.starts_with("get http://runner.invalid/proxy/run/ca http/1.1\r\n"));
    assert!(headers.contains("\r\nauthorization: bearer runner-only\r\n"));
    assert!(headers.contains("\r\nx-zeroshot-proxy: grant\r\n"));
    let pem = rcgen::generate_simple_self_signed(vec!["runner.invalid".into()])
        .assert_value()
        .cert
        .pem();
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{pem}",
        pem.len()
    );
    socket.write_all(response.as_bytes()).await.assert_value();
}

#[tokio::test]
async fn unrelated_https_uses_the_runners_proxy_without_forwarding_grants() {
    let forward = TcpListener::bind("127.0.0.1:0").await.assert_value();
    let proxy_url = format!("http://corp:pass@{}", forward.local_addr().assert_value());
    let upstream = Upstream {
        origin: "https://runner.invalid".into(),
        token: "runner-only".into(),
        client: reqwest::Client::new(),
        network: Matcher::builder().https(proxy_url).build(),
    };
    let (bridge, mut client, stream) = test_bridge(upstream).await;
    let proxy = async {
        let (socket, _) = forward.accept().await.assert_value();
        let mut socket = BufReader::new(socket);
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            assert!(socket.read_line(&mut head).await.assert_value() > 0);
        }
        assert!(head.starts_with("CONNECT login.invalid:8443 HTTP/1.1\r\n"));
        let corporate = crate::native_v2_delivery::git_auth::encode_user_password("corp", "pass");
        let auth = format!("proxy-authorization: Basic {corporate}");
        assert!(head.lines().skip(1).all(|line| line.is_empty()
            || line.to_ascii_lowercase().starts_with("host:")
            || line.eq_ignore_ascii_case(&auth)));
        assert!(head.lines().any(|line| line.eq_ignore_ascii_case(&auth)));
        socket
            .write_all(b"HTTP/1.1 200 OK\r\n\r\n")
            .await
            .assert_value();
        let mut data = [0; 3];
        socket.read_exact(&mut data).await.assert_value();
        assert_eq!(&data, b"TLS");
    };
    let workload = async move {
        let auth = crate::native_v2_delivery::git_auth::encode_user_password("run", "local");
        let head = format!(
            "CONNECT login.invalid:8443 HTTP/1.1\r\nProxy-Authorization: Basic {auth}\r\nX-Other: private\r\n\r\n"
        );
        client.write_all(head.as_bytes()).await.assert_value();
        let mut reply = [0; 12];
        client.read_exact(&mut reply).await.assert_value();
        assert_eq!(&reply, b"HTTP/1.1 200");
        client.write_all(b"TLS").await.assert_value();
        client.shutdown().await.assert_value();
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        let _ = tokio::join!(bridge.serve(stream), proxy, workload);
    })
    .await
    .assert_value();
}

#[tokio::test]
async fn only_explicit_bypass_allows_direct_access_when_forward_proxy_is_down() {
    let destination = TcpListener::bind("127.0.0.1:0").await.assert_value();
    let uri = format!("https://{}/", destination.local_addr().assert_value())
        .parse::<tokio_tungstenite::tungstenite::http::Uri>()
        .assert_value();
    let proxy = Matcher::builder().https("http://127.0.0.1:0");
    assert!(network::connect(&proxy.build(), uri.clone()).await.is_err());
    let bypass = Matcher::builder()
        .https("http://127.0.0.1:0")
        .no("127.0.0.1")
        .build();
    assert!(network::connect(&bypass, uri).await.is_ok());
}

async fn test_bridge(upstream: Upstream) -> (Bridge, TcpStream, TcpStream) {
    let local = TcpListener::bind("127.0.0.1:0").await.assert_value();
    let bridge = Bridge {
        route: Route::Gateway(Gateway {
            endpoint: format!("{}/proxy/run", upstream.origin),
            upstream: Arc::new(upstream),
            scope: UpstreamProxy {
                cli: None,
                mcp: None,
                grant: "grant".into(),
                hosts: vec!["git.example".into()],
            },
        }),
        password: "local".into(),
    };
    let client = TcpStream::connect(local.local_addr().assert_value())
        .await
        .assert_value();
    let (stream, _) = local.accept().await.assert_value();
    (bridge, client, stream)
}
