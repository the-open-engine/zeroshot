use super::*;
use openengine_cluster_protocol::{RunWatchEventNotification, SubscriptionCloseReason};
use openengine_cluster_testkit::assertions::AssertValue;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

async fn assert_reset<E: DeserializeOwned + Send>() {
    let listener = TcpListener::bind("127.0.0.1:0").await.assert_value();
    let address = listener.local_addr().assert_value();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.assert_value();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            socket.read_exact(&mut byte).await.assert_value();
            request.push(byte[0]);
            assert!(request.len() < 8192);
        }
        // Chunk boundaries split the close reason; a final frame is terminal even if bytes follow.
        let body = b"{\"type\":\"closed\",\"reason\":\"HISTORY_RESET\"}\nignored\n";
        socket.write_all(format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        ).as_bytes()).await.unwrap();
        for chunk in body.chunks(7) {
            socket.write_all(chunk).await.unwrap();
            tokio::task::yield_now().await;
        }
    });
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("http://{address}/watch"))
        .send()
        .await
        .unwrap();
    let mut subscription = HostedRunSubscription::<E>::new(response, MAX_STREAM_FRAME_BYTES);
    assert!(matches!(
        subscription.next().await.unwrap(),
        Some(CliSubscriptionItem::Closed {
            reason: SubscriptionCloseReason::HistoryReset
        })
    ));
    assert!(subscription.next().await.unwrap().is_none());
    server.await.unwrap();
}

#[tokio::test]
async fn hosted_ndjson_watch_and_logs_preserve_terminal_history_reset() {
    assert_reset::<RunWatchEventNotification>().await;
    assert_reset::<RunLogEventNotification>().await;
}
