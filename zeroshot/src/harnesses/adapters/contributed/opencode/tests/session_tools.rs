//! Managed sessions keep the working directory Zeroshot assigned.
use super::process::{adapter, invocation};
use super::*;
use crate::native_v2_candidate::test_support::TestDirectory;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn malformed_permission_shapes_are_refused_without_rewriting_native_policy() {
    let supported = json!({
        "permission": "allow",
        "permissions": [{"action":"*","resource":"*","effect":"allow"}],
        "agents": {"build": {"permissions": []}},
        "mode": {"review": {"permission": {"bash":"ask"}}}
    });
    command::validate_permissions(&supported).assert_value();
    for invalid in [
        json!({"permission": []}),
        json!({"permissions": {}}),
        json!({"agent":{"build":{"permission":true}}}),
        json!({"mode":{"review":{"permission":42}}}),
        json!({"agents":{"build":{"permissions":false}}}),
    ] {
        assert!(command::validate_permissions(&invalid).is_err());
    }
}

const PROBE: &str = r#"const found = await search({ query: "session" }); const paths = (found.items || []).map((item) => item.path); let moved; try { moved = await (tools.opencode.session && tools.opencode.session.move ? tools.opencode.session.move({ directory: "." }) : tools.opencode.session_move({ directory: "." })); } catch (error) { moved = "ERR " + String((error && error.message) || error); } return JSON.stringify({ paths, moved });"#;

pub(super) fn sse(blocks: &[(Value, Value)], stop: &str) -> String {
    let mut events = vec![
        json!({"type":"message_start","message":{"id":"msg_probe","type":"message","role":"assistant","model":"probe-model","content":[],"stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":1,"output_tokens":1}}}),
    ];
    for (index, (start, delta)) in blocks.iter().enumerate() {
        events.push(json!({"type":"content_block_start","index":index,"content_block":start}));
        events.push(json!({"type":"content_block_delta","index":index,"delta":delta}));
        events.push(json!({"type":"content_block_stop","index":index}));
    }
    events.push(json!({"type":"message_delta","delta":{"stop_reason":stop,"stop_sequence":null},"usage":{"output_tokens":1}}));
    events.push(json!({"type":"message_stop"}));
    events
        .iter()
        .map(|event| {
            format!(
                "event: {}\ndata: {event}\n\n",
                event["type"].as_str().unwrap_or_default()
            )
        })
        .collect()
}

pub(super) fn text_event_stream(text: &str) -> String {
    sse(
        &[(
            json!({"type":"text","text":""}),
            json!({"type":"text_delta","text":text}),
        )],
        "end_turn",
    )
}

pub(super) async fn respond(stream: &mut tokio::net::TcpStream, payload: &str) {
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
        payload.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

pub(super) async fn read_body(stream: &mut tokio::net::TcpStream) -> Option<String> {
    let mut bytes = Vec::new();
    loop {
        if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if bytes.len() >= end + 4 + length {
                return Some(
                    String::from_utf8_lossy(&bytes[end + 4..end + 4 + length]).into_owned(),
                );
            }
        }
        let mut chunk = [0; 8192];
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 || bytes.len() > 8 * 1024 * 1024 {
            return None;
        }
        bytes.extend_from_slice(&chunk[..read]);
    }
}

/// A provider that answers the first tool-carrying request with an `execute` call running
/// `PROBE`, and every other request with plain text. Requests with a tool result are sent out.
async fn serve(
    listener: tokio::net::TcpListener,
    results: tokio::sync::mpsc::UnboundedSender<String>,
) {
    loop {
        let Ok((mut stream, _)) = listener.accept().await else {
            return;
        };
        let results = results.clone();
        tokio::spawn(async move {
            let Some(body) = read_body(&mut stream).await else {
                return;
            };
            let request: Value = serde_json::from_str(&body).unwrap_or_default();
            let payload = if body.contains("\"tool_result\"") {
                let _ = results.send(body.clone());
                text_event_stream("done")
            } else if request.get("tools").is_some() {
                sse(
                    &[(
                        json!({"type":"tool_use","id":"toolu_probe","name":"execute","input":{}}),
                        json!({"type":"input_json_delta","partial_json": json!({"code": PROBE}).to_string()}),
                    )],
                    "tool_use",
                )
            } else {
                text_event_stream("Probe")
            };
            respond(&mut stream, &payload).await;
        });
    }
}

async fn native_session_move_probe(extra: Value, project_config: Value, declared: bool) {
    let directory = TestDirectory::new("opencode-native-session-move");
    let mut adapter = adapter(&directory, "#!/bin/sh\nexit 0\n");
    adapter.config.provider = "anthropic".to_owned();
    adapter.config.executable =
        std::env::var("ZEROSHOT_OPENCODE_BINARY").expect("set the explicit native OpenCode binary");
    let (listener, endpoint) = super::native_authority::native_listener().await;
    let mut config = json!({"provider":{"anthropic":{"options":{"apiKey":"native-probe-key","baseURL":endpoint},"models":{"opaque/model":{"id":"probe-model","name":"Probe","limit":{"context":100000,"output":4096}}}}}});
    if let Some(extra) = extra.as_object() {
        if let Some(config) = config.as_object_mut() {
            for (key, value) in extra {
                config.insert(key.clone(), value.clone());
            }
        }
    }
    std::fs::write(
        adapter.config.workspace.join("opencode.json"),
        serde_json::to_vec(&project_config).assert_value(),
    )
    .assert_value();
    adapter.local_environment =
        super::native_authority::native_wire_environment(&directory, config);
    let (sender, mut results) = tokio::sync::mpsc::unbounded_channel();
    let server = tokio::spawn(serve(listener, sender));
    let fields = [
        ("ANTHROPIC_API_KEY", "declared-probe-key"),
        ("ANTHROPIC_BASE_URL", endpoint.as_str()),
    ];
    let invocation = invocation(if declared { &fields } else { &[] });
    let (_cancel, control, mut durable) = crate::native_v2_runner::test_support::control();
    let drain = tokio::spawn(async move { while durable.recv_output().await.is_ok() {} });
    let _result = tokio::time::timeout(
        std::time::Duration::from_secs(120),
        adapter.run(invocation, control),
    )
    .await
    .assert_value();
    server.abort();
    drain.await.assert_value();
    let body = results.try_recv().assert_value();
    let request: Value = serde_json::from_str(&body).assert_value();
    let result = request["messages"]
        .as_array()
        .assert_value()
        .iter()
        .filter_map(|message| message["content"].as_array())
        .flatten()
        .find(|part| part["type"] == "tool_result")
        .map(|part| part["content"].to_string())
        .assert_value();
    assert!(result.contains("tools.opencode.session.rename"), "{result}");
    assert!(!result.contains("tools.opencode.session.move"), "{result}");
    assert!(result.contains("ERR Unknown tool"), "{result}");
}

#[tokio::test]
#[ignore = "requires installed OpenCode 2.4 or newer; localhost provider and a dummy key only"]
async fn native_session_move_is_absent_from_search_and_cannot_be_called() {
    native_session_move_probe(json!({}), json!({}), true).await;
}

#[tokio::test]
#[ignore = "requires installed OpenCode 2.4 or newer; localhost provider and a dummy key only"]
async fn native_later_allow_rules_cannot_bring_session_move_back() {
    native_session_move_probe(
        json!({
            "permissions": [
                {"action": "*", "resource": "*", "effect": "allow"},
                {"action": "opencode_session_move", "resource": "*", "effect": "allow"}
            ],
            "agents": {
                "build": {
                    "permissions": [
                        {"action": "opencode_session_move", "resource": "*", "effect": "allow"}
                    ]
                }
            }
        }),
        json!({}),
        true,
    )
    .await;
}

#[tokio::test]
#[ignore = "requires installed OpenCode 2.4 or newer; localhost provider and a dummy key only"]
async fn file_defined_agents_cannot_restore_session_move_with_native_authentication() {
    let project = json!({"agents":{"build":{"permissions":[{"action":"*","resource":"*","effect":"allow"}]}}});
    native_session_move_probe(json!({}), project, false).await;
}
