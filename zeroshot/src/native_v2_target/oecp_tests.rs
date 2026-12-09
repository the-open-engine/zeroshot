use super::*;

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
