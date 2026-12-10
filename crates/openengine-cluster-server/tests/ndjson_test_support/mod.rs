//! Shared raw NDJSON line I/O primitives for driving `serve_ndjson` directly over
//! `tokio::io::duplex` pipes without a typed protocol client. Used by `tests/subscription_ndjson.rs`,
//! `tests/logs.rs`, and `tests/agent_attach.rs`.

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};

pub async fn write_line(writer: &mut DuplexStream, line: &str) {
    writer.write_all(line.as_bytes()).await.assert_value();
    writer.write_all(b"\n").await.assert_value();
    writer.flush().await.assert_value();
}

pub async fn read_line(reader: &mut BufReader<DuplexStream>) -> String {
    let mut line = String::new();
    let read = reader.read_line(&mut line).await.assert_value();
    assert!(
        read > 0,
        "connection closed unexpectedly while awaiting a line"
    );
    while line.ends_with(['\n', '\r']) {
        line.pop();
    }
    line
}

pub async fn read_value(reader: &mut BufReader<DuplexStream>) -> Value {
    serde_json::from_str(&read_line(reader).await).assert_value()
}

pub fn request_line(id: i64, method: &str, params: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
}

#[allow(dead_code)] // Shared with raw-transport targets that initialize outside their fixture.
pub async fn initialize(write: &mut DuplexStream, read: &mut BufReader<DuplexStream>) {
    write_line(
        write,
        &request_line(
            -1,
            "initialize",
            json!({"protocolVersion":openengine_cluster_protocol::PROTOCOL_VERSION}),
        ),
    )
    .await;
    let reply = read_value(read).await;
    assert!(reply.get("result").is_some(), "{reply}");
}
use crate::assert_value::AssertValue;
