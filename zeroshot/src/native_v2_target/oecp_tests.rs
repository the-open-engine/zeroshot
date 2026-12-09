use super::*;
use futures_util::{SinkExt, StreamExt};
use openengine_cluster_testkit::assertions::AssertValue;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::{
    Message,
    handshake::server::{Request, Response},
};

#[test]
fn upgrade_requires_a_matching_key_and_only_negotiated_protocols() {
    let mut headers = header::HeaderMap::new();
    headers.insert(
        header::CONNECTION,
        HeaderValue::from_static("keep-alive, Upgrade"),
    );
    headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    headers.insert(
        header::SEC_WEBSOCKET_ACCEPT,
        HeaderValue::from_static("fixture"),
    );
    let version = reqwest::Version::HTTP_11;
    let switching = reqwest::StatusCode::SWITCHING_PROTOCOLS;
    assert!(validate_upgrade(version, switching, &headers, "fixture").is_ok());
    assert!(
        validate_upgrade(
            version,
            reqwest::StatusCode::TEMPORARY_REDIRECT,
            &headers,
            "fixture"
        )
        .is_err()
    );
    assert!(validate_upgrade(version, switching, &headers, "other").is_err());
    assert!(validate_upgrade(reqwest::Version::HTTP_10, switching, &headers, "fixture").is_err());
    for name in [header::UPGRADE, header::SEC_WEBSOCKET_ACCEPT] {
        let mut duplicate = headers.clone();
        duplicate.append(name, HeaderValue::from_static("unexpected"));
        assert!(validate_upgrade(version, switching, &duplicate, "fixture").is_err());
    }
    for extra in [
        header::SEC_WEBSOCKET_EXTENSIONS,
        header::SEC_WEBSOCKET_PROTOCOL,
    ] {
        let mut unexpected = headers.clone();
        unexpected.insert(extra, HeaderValue::from_static("unrequested"));
        assert!(validate_upgrade(version, switching, &unexpected, "fixture").is_err());
    }
}

#[tokio::test]
#[allow(clippy::result_large_err)]
async fn websocket_upgrade_uses_the_configured_proxy_and_preserves_the_endpoint() {
    use openengine_cluster_testkit::assertions::AssertValue;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

    let proxy = TcpListener::bind("127.0.0.1:0").await.assert_value();
    let proxy_url = format!("http://{}", proxy.local_addr().assert_value());
    let server = tokio::spawn(async move {
        let (socket, _) = proxy.accept().await.assert_value();
        let mut websocket =
            tokio_tungstenite::accept_hdr_async(socket, |request: &Request, response: Response| {
                assert_eq!(
                    request.uri().to_string(),
                    "http://target.invalid/tenant/oecp"
                );
                assert_eq!(request.headers()[AUTHORIZATION], "Bearer fixture");
                Ok(response)
            })
            .await
            .assert_value();
        websocket
            .get_mut()
            .write_all(b"upgraded")
            .await
            .assert_value();
    });
    let client = reqwest::Client::builder()
        .proxy(reqwest::Proxy::all(proxy_url).assert_value())
        .build()
        .assert_value();
    let request = "ws://target.invalid/tenant/%2e%2e/oecp"
        .into_client_request()
        .assert_value();
    assert!(matches!(
        upgrade(&client, "http://target.invalid", request).await,
        Err(TargetConnectorError::InvalidOecpEndpoint)
    ));
    let mut request = "ws://target.invalid/tenant/oecp"
        .into_client_request()
        .assert_value();
    request
        .headers_mut()
        .insert(AUTHORIZATION, HeaderValue::from_static("Bearer fixture"));
    let mut socket = upgrade(&client, "http://target.invalid", request)
        .await
        .assert_value();
    let mut data = [0; 8];
    socket.read_exact(&mut data).await.assert_value();
    assert_eq!(&data, b"upgraded");
    server.await.assert_value();
}

#[tokio::test]
async fn secure_websocket_exchanges_frames_through_http_and_https_connect_proxies() {
    for scheme in ["http", "https"] {
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            tunneled_websocket(scheme),
        )
        .await
        .assert_value();
    }
}

async fn tunneled_websocket(scheme: &str) {
    let (tls, root) = test_tls();
    let target = TcpListener::bind("127.0.0.1:0").await.assert_value();
    let destination = target.local_addr().assert_value();
    let proxy = TcpListener::bind("127.0.0.1:0").await.assert_value();
    let proxy_url = format!("{scheme}://{}", proxy.local_addr().assert_value());
    let secure_proxy = (scheme == "https").then(|| tls.clone());
    let (frames_verified, finished) = tokio::sync::oneshot::channel();
    let relay = tokio::spawn(async move {
        let (stream, _) = proxy.accept().await.assert_value();
        if let Some(tls) = secure_proxy {
            connect_tunnel(
                tls.accept(stream).await.assert_value(),
                destination,
                finished,
            )
            .await;
        } else {
            connect_tunnel(stream, destination, finished).await;
        }
    });
    let target = tokio::spawn(async move {
        let (stream, _) = target.accept().await.assert_value();
        let tls = tls.accept(stream).await.assert_value();
        let mut socket = tokio_tungstenite::accept_hdr_async(tls, check_target_request)
            .await
            .assert_value();
        let frame = socket.next().await.assert_value().assert_value();
        assert_eq!(frame, Message::text("client frame"));
        socket
            .send(Message::text("server frame"))
            .await
            .assert_value();
        socket
    });
    let client = reqwest::Client::builder()
        .http1_only()
        .add_root_certificate(root)
        .proxy(reqwest::Proxy::all(proxy_url).assert_value())
        .build()
        .assert_value();
    let mut request = format!("wss://{destination}/tenant/oecp")
        .into_client_request()
        .assert_value();
    request
        .headers_mut()
        .insert(AUTHORIZATION, HeaderValue::from_static("Bearer fixture"));
    let stream = upgrade(&client, &format!("https://{destination}"), request)
        .await
        .assert_value();
    let mut socket = WebSocketStream::from_raw_socket(stream, Role::Client, None).await;
    socket
        .send(Message::text("client frame"))
        .await
        .assert_value();
    assert_eq!(
        socket.next().await.assert_value().assert_value(),
        Message::text("server frame")
    );
    // Keep both WebSocket peers open until the verified exchange ends the relay.
    let _target_socket = target.await.assert_value();
    frames_verified.send(()).assert_value();
    relay.await.assert_value();
}

fn test_tls() -> (tokio_rustls::TlsAcceptor, reqwest::Certificate) {
    let rcgen::CertifiedKey { cert, key_pair } =
        rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).assert_value();
    let root = reqwest::Certificate::from_der(cert.der()).assert_value();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .assert_value()
    .with_no_client_auth()
    .with_single_cert(
        vec![cert.der().clone()],
        key_pair.serialize_der().try_into().assert_value(),
    )
    .assert_value();
    (tokio_rustls::TlsAcceptor::from(Arc::new(config)), root)
}

#[allow(clippy::result_large_err)]
fn check_target_request(
    request: &Request,
    response: Response,
) -> Result<Response, tokio_tungstenite::tungstenite::handshake::server::ErrorResponse> {
    assert_eq!(request.uri(), "/tenant/oecp");
    assert_eq!(request.headers()[AUTHORIZATION], "Bearer fixture");
    Ok(response)
}

async fn connect_tunnel(
    stream: impl AsyncRead + AsyncWrite + Unpin,
    destination: std::net::SocketAddr,
    finished: tokio::sync::oneshot::Receiver<()>,
) {
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).await.assert_value();
    assert_eq!(line, format!("CONNECT {destination} HTTP/1.1\r\n"));
    while line != "\r\n" {
        assert!(!line.to_ascii_lowercase().starts_with("authorization:"));
        line.clear();
        assert!(stream.read_line(&mut line).await.assert_value() > 0);
    }
    let mut target = TcpStream::connect(destination).await.assert_value();
    stream
        .write_all(b"HTTP/1.1 200 OK\r\n\r\n")
        .await
        .assert_value();
    tokio::select! {
        result = tokio::io::copy_bidirectional(&mut stream, &mut target) => { result.assert_value(); }
        result = finished => result.assert_value(),
    }
}
