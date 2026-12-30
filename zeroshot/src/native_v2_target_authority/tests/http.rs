use std::net::SocketAddr;

use openengine_cluster_testkit::assertions::AssertValue;
use openengine_cluster_protocol::TargetHttpProblem;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

pub(super) struct TestHttpResponse {
    pub(super) status: u16,
    pub(super) body: Vec<u8>,
}

impl TestHttpResponse {
    pub(super) fn assert_problem(self, status: u16, code: &str, message: &str) {
        assert_eq!(self.status, status);
        let problem = serde_json::from_slice::<TargetHttpProblem>(&self.body).assert_value();
        assert_eq!(problem.code(), code);
        assert_eq!(problem.message(), message);
    }
}

pub(super) struct TestHttpRequest<'a> {
    method: &'a str,
    path: &'a str,
    bearer: Option<&'a str>,
    body: &'a [u8],
}

impl<'a> TestHttpRequest<'a> {
    pub(super) fn empty(method: &'a str, path: &'a str, bearer: Option<&'a str>) -> Self {
        Self {
            method,
            path,
            bearer,
            body: &[],
        }
    }

    pub(super) fn body(
        method: &'a str,
        path: &'a str,
        bearer: Option<&'a str>,
        body: &'a [u8],
    ) -> Self {
        Self {
            method,
            path,
            bearer,
            body,
        }
    }
}

pub(super) async fn http(address: SocketAddr, request: TestHttpRequest<'_>) -> TestHttpResponse {
    let mut stream = TcpStream::connect(address).await.assert_value();
    let authorization = request
        .bearer
        .map(|token| format!("Authorization: Bearer {token}\r\n"))
        .unwrap_or_default();
    let encoded = format!(
        "{} {} HTTP/1.1\r\nHost: {address}\r\n{authorization}Content-Length: {}\r\nConnection: close\r\n\r\n",
        request.method,
        request.path,
        request.body.len()
    );
    stream.write_all(encoded.as_bytes()).await.assert_value();
    stream.write_all(request.body).await.assert_value();
    let mut stream = BufReader::new(stream);
    let mut head = String::new();
    loop {
        let mut line = String::new();
        assert_ne!(
            stream.read_line(&mut line).await.assert_value(),
            0,
            "truncated HTTP response headers"
        );
        head.push_str(&line);
        if line == "\r\n" {
            break;
        }
    }
    let status = head
        .split_ascii_whitespace()
        .nth(1)
        .assert_value()
        .parse()
        .assert_value();
    let length = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().assert_value())
        })
        .assert_value();
    let mut body = vec![0; length];
    // An early rejection can leave unread request bytes and reset the connection after its reply.
    stream.read_exact(&mut body).await.assert_value();
    TestHttpResponse { status, body }
}

#[tokio::test]
async fn http_fixture_reads_complete_responses_without_waiting_for_eof() {
    for (status, body, chunk_size, reset) in [
        (401, b"reset body".as_slice(), usize::MAX, true),
        (204, b"", 1, false),
        (400, b"fixture\0body", 3, false),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .assert_value();
        let address = listener.local_addr().assert_value();
        let (release, held) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut peer, _) = listener.accept().await.assert_value();
            let expected = format!(
                "POST /fixture?query=kept HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer fixture-token\r\nContent-Length: 7\r\nConnection: close\r\n\r\npayload"
            );
            let mut request = vec![0; expected.len()];
            peer.read_exact(&mut request).await.assert_value();
            assert_eq!(request, expected.as_bytes());
            let mut response = format!(
                "HTTP/1.1 {status} Fixture\r\ncOnTeNt-LeNgTh: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .into_bytes();
            response.extend_from_slice(body);
            for chunk in response.chunks(chunk_size) {
                peer.write_all(chunk).await.assert_value();
                tokio::task::yield_now().await;
            }
            if reset {
                peer.set_zero_linger().assert_value();
            } else {
                held.await.assert_value();
            }
        });
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            http(
                address,
                TestHttpRequest::body(
                    "POST",
                    "/fixture?query=kept",
                    Some("fixture-token"),
                    b"payload",
                ),
            ),
        )
        .await
        .assert_value();
        assert_eq!(response.status, status);
        assert_eq!(response.body, body);
        if !reset {
            release.send(()).assert_value();
        }
        server.await.assert_value();
    }
}

#[tokio::test]
async fn http_fixture_rejects_truncated_responses() {
    for (response, reset) in [
        (
            b"HTTP/1.1 400 Bad Request\r\nContent-Length: 2\r\n".as_slice(),
            false,
        ),
        (
            b"HTTP/1.1 400 Bad Request\r\nContent-Length: 3\r\n\r\nok",
            false,
        ),
        (
            b"HTTP/1.1 400 Bad Request\r\nContent-Length: 3\r\n\r\nok",
            true,
        ),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .assert_value();
        let address = listener.local_addr().assert_value();
        let server = tokio::spawn(async move {
            let (mut peer, _) = listener.accept().await.assert_value();
            let expected = format!(
                "GET /fixture HTTP/1.1\r\nHost: {address}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let mut request = vec![0; expected.len()];
            peer.read_exact(&mut request).await.assert_value();
            peer.write_all(response).await.assert_value();
            if reset {
                peer.set_zero_linger().assert_value();
            }
        });
        let client = tokio::spawn(http(
            address,
            TestHttpRequest::empty("GET", "/fixture", None),
        ));
        let result = tokio::time::timeout(std::time::Duration::from_secs(2), client)
            .await
            .assert_value();
        assert!(
            result.is_err_and(|error| error.is_panic()),
            "truncated response accepted"
        );
        server.await.assert_value();
    }
}
