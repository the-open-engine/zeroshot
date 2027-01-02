use super::*;
use futures_util::{SinkExt as _, StreamExt as _};
use openengine_cluster_testkit::assertions::AssertValue;
use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio_tungstenite::tungstenite::{
    Message,
    handshake::server::{Request, Response},
};

fn run() -> RunId {
    RunId::new(uuid::Uuid::now_v7().to_string())
}

async fn relay() -> (Relay, String) {
    let socket = TcpListener::bind("127.0.0.1:0").await.assert_value();
    let endpoint = socket.local_addr().assert_value().to_string();
    (Relay::serve(socket).assert_value(), endpoint)
}

async fn serve_ca(platform: &TcpListener, run: &RunId, token: &str) {
    let (socket, _) = platform.accept().await.assert_value();
    let mut socket = BufReader::new(socket);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert!(socket.read_line(&mut headers).await.assert_value() > 0);
    }
    let headers = headers.to_ascii_lowercase();
    assert!(headers.starts_with(&format!(
        "get /api/v1/registered-targets/proxy/{}/ca ",
        run.as_str()
    )));
    assert!(headers.contains("\r\nauthorization: bearer coordinator-only\r\n"));
    assert!(headers.contains(&format!("\r\nx-zeroshot-proxy: {token}\r\n")));
    let ca = rcgen::generate_simple_self_signed(vec!["cloud.invalid".into()])
        .assert_value()
        .cert
        .pem();
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ca}",
        ca.len()
    );
    socket.write_all(response.as_bytes()).await.assert_value();
}

async fn bind(relay: &Relay, listener: &TcpListener, run: &RunId, grant: &str) -> Lease {
    let scope = UpstreamProxy {
        cli: None,
        hosts: vec!["git.example".into()],
        grant: grant.to_owned(),
        mcp: None,
    };
    let origin = format!("http://{}", listener.local_addr().assert_value());
    let gateway = Gateway::fixture(run, scope, origin).assert_value();
    let (lease, ()) = tokio::join!(relay.install(run, gateway), serve_ca(listener, run, grant));
    let lease = lease.assert_value();
    assert!(!lease.worker().grant.contains(grant));
    lease
}

#[allow(clippy::result_large_err)]
async fn gateway_tunnel(listener: &TcpListener, run: &RunId, grant: &str) {
    let (stream, _) = listener.accept().await.assert_value();
    let mut upstream =
        tokio_tungstenite::accept_hdr_async(stream, |request: &Request, response: Response| {
            assert_eq!(
                request.uri().path(),
                format!("/api/v1/registered-targets/proxy/{}", run.as_str())
            );
            assert_eq!(
                request.headers()["authorization"],
                "Bearer coordinator-only"
            );
            assert_eq!(request.headers()["x-zeroshot-proxy"], grant);
            Ok(response)
        })
        .await
        .assert_value();
    let connect = upstream.next().await.assert_value().assert_value();
    assert_eq!(
        connect.into_data().as_ref(),
        b"CONNECT git.example:443 HTTP/1.1\r\nHost: git.example:443\r\n\r\n"
    );
    upstream
        .send(Message::binary(b"ok".to_vec()))
        .await
        .assert_value();
    // Wait for local revocation while the tunnel is otherwise completely idle.
    assert!(upstream.next().await.is_none_or(|reply| reply.is_err()));
}

#[tokio::test]
async fn tls_binds_each_grant_to_one_attempt_and_revokes_blocked_tunnels() {
    timeout(Duration::from_secs(8), async {
        let (relay, address) = relay().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.assert_value();
        let (first, second) = (run(), run());
        let a = bind(&relay, &listener, &first, "grant-alpha").await;
        let b = bind(&relay, &listener, &second, "grant-beta").await;
        let worker_a = Worker::new(&first, a.worker(), address.clone()).assert_value();
        let worker_b = Worker::new(&second, b.worker(), address.clone()).assert_value();
        let swapped = Worker::new(&second, a.worker(), address.clone()).assert_value();
        assert!(swapped.ca().await.is_err());
        let (ca_a, ca_b) = tokio::join!(worker_a.ca(), worker_b.ca());
        assert_ne!(ca_a.assert_value(), ca_b.assert_value());
        let mut denied = worker_b.open("not-granted.example").await.assert_value();
        let mut reply = [0; 2];
        assert!(denied.read_exact(&mut reply).await.is_err());
        let (client, mut tunnel) = tokio::io::duplex(256);
        let exercise = async {
            tunnel.read_exact(&mut reply).await.assert_value();
            assert_eq!(reply, *b"ok");
            drop(a);
            assert!(tunnel.read_exact(&mut reply).await.is_err());
        };
        let _ = tokio::join!(
            gateway_tunnel(&listener, &first, "grant-alpha"),
            worker_a.tunnel(client, "git.example"),
            exercise
        );
        assert!(worker_a.ca().await.is_err());
        assert!(worker_b.ca().await.is_ok());
        let _renewed = bind(&relay, &listener, &first, "grant-gamma").await;
        assert!(worker_a.ca().await.is_err());
        let (replacement, other) = self::relay().await;
        let stale = Worker::new(&second, b.worker(), other).assert_value();
        assert!(stale.ca().await.is_err());
        drop(replacement);
        drop(relay);
        assert!(worker_b.ca().await.is_err());
    })
    .await
    .assert_value();
}
