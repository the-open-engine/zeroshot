use openengine_cluster_protocol::{HOSTED_RUN_LIST_MAX_RESPONSE_BYTES, HostedRunListPageResult};
use openengine_cluster_testkit::assertions::AssertValue;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

use super::super::contract::read_json_with_limit;

#[tokio::test]
async fn page_reader_counts_chunked_bytes_at_and_above_the_cap_without_content_length() {
    for excess in [0, 1] {
        let listener = TcpListener::bind("127.0.0.1:0").await.assert_value();
        let url = format!(
            "http://{}/native-v2/run-list-page?limit=20",
            listener.local_addr().unwrap()
        );
        let mut body = br#"{"runs":[]}"#.to_vec();
        body.resize(HOSTED_RUN_LIST_MAX_RESPONSE_BYTES + excess, b' ');
        let (release, held) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            loop {
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                if line == "\r\n" {
                    break;
                }
            }
            let stream = stream.get_mut();
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n").await.unwrap();
            for chunk in body.chunks(4096) {
                stream
                    .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
                    .await
                    .unwrap();
                stream.write_all(chunk).await.unwrap();
                stream.write_all(b"\r\n").await.unwrap();
            }
            if excess == 0 {
                stream.write_all(b"0\r\n\r\n").await.unwrap();
            } else {
                // The cap, rather than EOF or the HTTP deadline, must end the oversized read.
                let _ = held.await;
            }
        });
        let response = reqwest::get(url).await.unwrap();
        assert!(response.content_length().is_none());
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            read_json_with_limit::<HostedRunListPageResult>(
                response,
                "hosted run list",
                HOSTED_RUN_LIST_MAX_RESPONSE_BYTES,
            ),
        )
        .await;
        let _ = release.send(());
        server.await.unwrap();
        let result = result.unwrap();
        if excess == 0 {
            assert!(result.unwrap().runs.is_empty());
        } else {
            assert!(result.unwrap_err().to_string().contains("too large"));
        }
    }
}
