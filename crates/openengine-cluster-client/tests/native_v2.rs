#[path = "support/mod.rs"]
pub mod support;

use openengine_cluster_client::ClusterClient;
use openengine_cluster_protocol::{
    RunForceParams, RunId, RunListParams, RunStatusParams, RunSubmitParams,
};
use serde_json::{json, Value};
use support::{AssertValue, RecordingTransport};

fn response(method: &str) -> Value {
    [
        ("run/submit", json!({"runId":"run-1"})),
        ("run/list", json!({"runs":[]})),
        (
            "run/status",
            json!({
                "runId":"run-1","title":"Protocol client test",
                "source":{
                    "repository":"open-engine/zeroshot","branch":"main",
                    "revision":"0123456789abcdef0123456789abcdef01234567"
                },
                "size":"small","atCursor":"v2:1","status":{"phase":"admitted"}
            }),
        ),
        (
            "run/force",
            json!({
                "runId":"run-1","title":"Protocol client test",
                "source":{
                    "repository":"open-engine/zeroshot","branch":"main",
                    "revision":"0123456789abcdef0123456789abcdef01234567"
                },
                "size":"small","atCursor":"v2:2",
                "status":{"phase":"stopping","activeExecutions":[]}
            }),
        ),
    ]
    .into_iter()
    .find_map(|(candidate, value)| (candidate == method).then_some(value))
    .assert_value_with("expected a known native v2 client method")
}

fn submit() -> RunSubmitParams {
    serde_json::from_value(json!({
        "runId":"run-1",
        "submission":{
            "title":"Protocol client test",
            "graph": {
                "profile":"openengine.graph.full/v1",
                "initialInput":{"kind":"null"},
                "policy":{"policy":"policy.native-v2@1","default":"deny"},
                "root":{
                    "kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]
                }
            },
            "initialInput":null,
            "runtime":{
                "harness":"codex","provider":"openai","size":"small","nodes":{}
            },
            "source":{
                "repository":"open-engine/zeroshot","branch":"main",
                "revision":"0123456789abcdef0123456789abcdef01234567"
            },
            "submissionKey":"submission-1"
        }
    }))
    .assert_value()
}

#[tokio::test]
async fn typed_run_calls_use_the_public_native_v2_method_names() {
    let transport = RecordingTransport::new(response);
    let client = ClusterClient::new(transport.clone());
    assert_eq!(
        client.run_submit(submit()).await.assert_value().run_id,
        RunId::new("run-1")
    );
    assert!(
        client
            .run_list(RunListParams::default())
            .await
            .assert_value()
            .runs
            .is_empty()
    );
    client
        .run_status(RunStatusParams::new(RunId::new("run-1")))
        .await
        .assert_value();
    client
        .run_force(RunForceParams::new(RunId::new("run-1")))
        .await
        .assert_value();
    assert_eq!(
        transport.methods().await,
        ["run/submit", "run/list", "run/status", "run/force"]
    );
}

#[tokio::test]
async fn typed_reads_accept_legacy_results_and_opt_in_outside_strict_params() {
    use openengine_cluster_client::{JsonRpcTransport, TransportError};
    use openengine_cluster_protocol::{JsonRpcRequest, RunObservationRequest};
    use openengine_cluster_testkit::delivery_status_fixture;

    struct Peer {
        upgraded: bool,
    }
    #[async_trait::async_trait]
    impl JsonRpcTransport for Peer {
        async fn request(&self, frame: String) -> Result<String, TransportError> {
            let wire: Value = serde_json::from_str(&frame).assert_value();
            if let Some(reply) = support::initialize_reply(&wire) {
                assert!(wire.get("includeDeliveryStatus").is_none());
                return Ok(reply);
            }
            // The original request envelope and deny_unknown_fields params still decode.
            let old: JsonRpcRequest<RunStatusParams> = serde_json::from_str(&frame).assert_value();
            let new: RunObservationRequest<RunStatusParams> =
                serde_json::from_str(&frame).assert_value();
            assert_eq!(old, new.request);
            assert!(new.include_delivery_status);
            assert!(new.include_provider_retries);
            let mut result = response("run/status");
            if self.upgraded {
                result["deliveryStatus"] = json!(delivery_status_fixture());
            }
            Ok(json!({"jsonrpc":"2.0","id":old.id,"result":result}).to_string())
        }
    }

    for upgraded in [false, true] {
        let status = ClusterClient::new(Peer { upgraded })
            .run_status(RunStatusParams::new(RunId::new("run-1")))
            .await
            .assert_value();
        assert_eq!(
            status.delivery_status,
            upgraded.then(delivery_status_fixture)
        );
    }
}

#[tokio::test]
async fn inbox_list_never_downgrades_or_retries_missing_request_ids() {
    use openengine_cluster_client::{ClientError, JsonRpcTransport, TransportError};
    use openengine_cluster_protocol::InboxListParams;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    struct Refusal(Arc<AtomicUsize>);
    #[async_trait::async_trait]
    impl JsonRpcTransport for Refusal {
        async fn request(&self, frame: String) -> Result<String, TransportError> {
            let request: Value = serde_json::from_str(&frame).assert_value();
            if let Some(reply) = support::initialize_reply(&request) {
                return Ok(reply);
            }
            self.0.fetch_add(1, Ordering::SeqCst);
            assert_eq!(request["method"], "inbox/list");
            assert_eq!(request["params"], json!({"after":"older","limit":2}));
            Ok(json!({"jsonrpc":"2.0", "id":request["id"], "error":{
                "code":-32602,"message":"invalid params"
            }})
            .to_string())
        }
    }
    let attempts = Arc::new(AtomicUsize::new(0));
    let client = ClusterClient::new(Refusal(attempts.clone()));
    assert!(matches!(
        client
            .inbox_list(InboxListParams {
                after: Some(RunId::new("older")),
                limit: Some(2),
            })
            .await,
        Err(ClientError::Rpc(_))
    ));
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn ndjson_inbox_show_reads_maximum_declaration_answer_and_unicode_actor() {
    use openengine_cluster_client::NdjsonTransport;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let (client_stream, server_stream) = tokio::io::duplex(4096);
    let (read, write) = tokio::io::split(client_stream);
    let client = ClusterClient::new(NdjsonTransport::new(read, write));
    let labels: Vec<_> = (0..4096)
        .map(|index| format!("a{index:04}{}", "x".repeat(123)))
        .collect();
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server_stream);
        let mut line = String::new();
        server.read_line(&mut line).await.assert_value();
        let request: Value = serde_json::from_str(&line).assert_value();
        assert_eq!(request["method"], "initialize");
        server
            .get_mut()
            .write_all((support::initialize_reply(&request).assert_value() + "\n").as_bytes())
            .await
            .assert_value();
        line.clear();
        server.read_line(&mut line).await.assert_value();
        let request: Value = serde_json::from_str(&line).assert_value();
        assert_eq!(request["method"], "inbox/show");
        let mut detail = json!({"jsonrpc":"2.0","id":request["id"],"result":{
            "runId":"run-1","node":"approval","createdAt":1000,"state":"answered",
            "answer":{"signals":{"decision":"approved"},"output":{"feedback":"答".repeat(340_000)}},
            "answeredBy":{"kind":"person","displayName":format!("{}ab", "人".repeat(42))},"answeredAt":1500,
            "request":{"id":"question","text":"",
                "signals":{"decision":["approved","rejected"]},"expiresAt":2000,
                "output":{"kind":"record","fields":{"selection":{"required":false,"type":{"kind":"enum","values":labels}},"feedback":{"required":true,"type":{"kind":"string"}}}}}
        }});
        let declaration_bytes = serde_json::to_vec(&detail["result"]["request"])
            .assert_value()
            .len();
        detail["result"]["request"]["text"] = json!("x".repeat(
            openengine_cluster_protocol::MAX_REQUEST_DECLARATION_BYTES - 4096 - declaration_bytes
        ));
        let response = detail.to_string() + "\n";
        assert!(response.len() > 3 * 1024 * 1024);
        assert!(response.len() < openengine_cluster_protocol::MAX_REQUEST_RESPONSE_BYTES);
        server
            .get_mut()
            .write_all(response.as_bytes())
            .await
            .assert_value();
    });
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        client.inbox_show(RunStatusParams::new(RunId::new("run-1"))),
    )
    .await
    .assert_value();
    assert!(result.is_ok(), "{result:?}");
    let result = result.assert_value();
    assert!(result.request.text.len() > 2 * 1024 * 1024);
    assert_eq!(
        result.answer.unwrap().output["feedback"],
        "答".repeat(340_000)
    );
    assert_eq!(
        result.answered_by.unwrap().display_name.as_str(),
        format!("{}ab", "人".repeat(42))
    );
    peer.await.assert_value();
}

#[tokio::test]
async fn ndjson_run_inventory_above_one_frame_preserves_other_pending_calls() {
    use openengine_cluster_client::NdjsonTransport;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let (client_stream, server_stream) = tokio::io::duplex(4096);
    let (read, write) = tokio::io::split(client_stream);
    let client = ClusterClient::new(NdjsonTransport::new(read, write));
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server_stream);
        let mut line = String::new();
        server.read_line(&mut line).await.assert_value();
        let initialize: Value = serde_json::from_str(&line).assert_value();
        let reply = support::initialize_reply(&initialize).assert_value() + "\n";
        server
            .get_mut()
            .write_all(reply.as_bytes())
            .await
            .assert_value();
        let mut requests = Vec::new();
        for _ in 0..2 {
            let mut line = String::new();
            server.read_line(&mut line).await.assert_value();
            requests.push(serde_json::from_str::<Value>(&line).assert_value());
        }
        let mut status = response("run/status");
        status["status"] = json!({"phase":"suspended","reason":"request","node":"approval",
            "createdAt":1000,"metadata":{},"request":{"id":"question","text":"x".repeat(900_000),
            "signals":{"decision":["approved","rejected"]},"output":{"kind":"record","fields":{}},"expiresAt":2000}});
        requests.sort_by_key(|request| request["method"].as_str().assert_value().to_owned());
        for request in requests {
            let result = if request["method"] == "run/list" {
                let runs: Vec<_> = (0..5)
                    .map(|index| {
                        let mut row = status.clone();
                        row["runId"] = json!(format!("run-{index}"));
                        row
                    })
                    .collect();
                json!({"runs":runs})
            } else {
                response("run/status")
            };
            let frame =
                json!({"jsonrpc":"2.0","id":request["id"],"result":result}).to_string() + "\n";
            if request["method"] == "run/list" {
                assert!(
                    frame.len() > openengine_cluster_protocol::MAX_REQUEST_RESPONSE_BYTES + 1024
                );
            }
            server
                .get_mut()
                .write_all(frame.as_bytes())
                .await
                .assert_value();
        }
    });
    let (listed, status) = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        tokio::join!(
            client.run_list(RunListParams::default()),
            client.run_status(RunStatusParams::new(RunId::new("run-1")))
        )
    })
    .await
    .assert_value();
    assert_eq!(listed.assert_value().runs.len(), 5);
    assert_eq!(status.assert_value().run_id, RunId::new("run-1"));
    peer.await.assert_value();
}

#[tokio::test]
async fn websocket_run_inventory_above_default_wire_limits_preserves_other_pending_calls() {
    use futures_util::{SinkExt, StreamExt};
    use openengine_cluster_client::{WebSocketDialOptions, dial_websocket};
    use tokio::net::TcpListener;
    use tokio_tungstenite::{accept_async, tungstenite::Message};

    let listener = TcpListener::bind("127.0.0.1:0").await.assert_value();
    let endpoint = format!("ws://{}", listener.local_addr().assert_value());
    let peer = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.assert_value();
        let mut server = accept_async(stream).await.assert_value();
        let initialize: Value = serde_json::from_str(
            server
                .next()
                .await
                .assert_value()
                .assert_value()
                .to_text()
                .assert_value(),
        )
        .assert_value();
        server
            .send(Message::text(
                support::initialize_reply(&initialize).assert_value(),
            ))
            .await
            .assert_value();
        let mut requests = Vec::new();
        for _ in 0..2 {
            let message = server.next().await.assert_value().assert_value();
            requests.push(
                serde_json::from_str::<Value>(message.to_text().assert_value()).assert_value(),
            );
        }
        requests.sort_by_key(|request| request["method"].as_str().assert_value().to_owned());
        for request in requests {
            let result = if request["method"] == "run/list" {
                let runs: Vec<_> = (0..96)
                    .map(|index| {
                        let mut status = response("run/status");
                        status["runId"] = json!(format!("run-{index}"));
                        status["status"] = json!({"phase":"suspended","reason":"request",
                            "node":"approval","createdAt":1000,"metadata":{},
                            "request":{"id":format!("question-{index}"),"text":"x".repeat(900_000),
                                "signals":{"decision":["approved","rejected"]},
                                "output":{"kind":"record","fields":{}},"expiresAt":2000}});
                        status
                    })
                    .collect();
                json!({"runs":runs})
            } else {
                response("run/status")
            };
            let frame = json!({"jsonrpc":"2.0","id":request["id"],"result":result}).to_string();
            if request["method"] == "run/list" {
                // One frame exceeds both Tungstenite defaults: 16 MiB/frame and 64 MiB/message.
                assert!(frame.len() > 64 * 1024 * 1024);
            }
            server.send(Message::text(frame)).await.assert_value();
        }
    });
    let transport = dial_websocket(
        &endpoint,
        WebSocketDialOptions::default().allow_plaintext(true),
    )
    .await
    .assert_value();
    let client = ClusterClient::new(transport);
    let (listed, status) = tokio::time::timeout(std::time::Duration::from_secs(60), async {
        tokio::join!(
            client.run_list(RunListParams::default()),
            client.run_status(RunStatusParams::new(RunId::new("run-1")))
        )
    })
    .await
    .assert_value();
    assert_eq!(listed.assert_value().runs.len(), 96);
    assert_eq!(status.assert_value().run_id, RunId::new("run-1"));
    peer.await.assert_value();
}

#[tokio::test]
async fn websocket_dialer_rejects_oversized_frame_headers_without_payload() {
    use futures_util::StreamExt;
    use openengine_cluster_client::websocket::MAX_WIRE_RESPONSE_BYTES;
    use openengine_cluster_client::{WebSocketDialOptions, dial_websocket};
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;
    use tokio::sync::oneshot;

    // Check the finite boundary first so removing the limit fails without attempting a TiB allocation.
    for declared_bytes in [
        u64::try_from(MAX_WIRE_RESPONSE_BYTES).assert_value() + 1,
        1 << 40,
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.assert_value();
        let endpoint = format!("ws://{}", listener.local_addr().assert_value());
        let (release, held) = oneshot::channel::<()>();
        let peer = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.assert_value();
            let mut server = tokio_tungstenite::accept_async(stream).await.assert_value();
            server.next().await.assert_value().assert_value();
            let mut header = vec![0x81, 127];
            header.extend_from_slice(&declared_bytes.to_be_bytes());
            server.get_mut().write_all(&header).await.assert_value();
            // Keep the connection open without sending payload: rejection must use the header.
            let _ = held.await;
        });
        let transport = dial_websocket(
            &endpoint,
            WebSocketDialOptions::default().allow_plaintext(true),
        )
        .await
        .assert_value();
        let client = ClusterClient::new(transport);
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            client.run_list(RunListParams::default()),
        )
        .await
        .assert_value();
        assert!(result.is_err(), "oversized header was accepted: {result:?}");
        release.send(()).assert_value();
        peer.await.assert_value();
    }
}

#[tokio::test]
async fn named_answer_details_refuse_missing_receipts_and_preserve_explicit_legacy_unknowns() {
    use openengine_cluster_client::{JsonRpcTransport, TransportError};
    struct Reply(Value);
    #[async_trait::async_trait]
    impl JsonRpcTransport for Reply {
        async fn request(&self, request: String) -> Result<String, TransportError> {
            let request: Value = serde_json::from_str(&request).unwrap();
            if let Some(reply) = support::initialize_reply(&request) {
                return Ok(reply);
            }
            Ok(json!({"jsonrpc":"2.0","id":request["id"],"result":self.0}).to_string())
        }
    }
    let original = json!({"runId":"run-1","node":"approval","createdAt":1,"state":"answered",
        "request":{"id":"question","text":"Approve?","signals":{},"output":{"kind":"null"},"expiresAt":2000},
        "answer":{"signals":{},"output":false},"answeredBy":{"kind":"person","displayName":"Alex Rivera"},"answeredAt":10});
    for field in ["answer", "answeredBy", "answeredAt"] {
        let mut missing = original.clone();
        missing.as_object_mut().unwrap().remove(field);
        let client = ClusterClient::new(Reply(missing));
        assert!(
            client
                .inbox_show(RunStatusParams::new(RunId::new("run-1")))
                .await
                .is_err()
        );
    }
    let mut legacy = original.clone();
    legacy["answeredBy"] = json!({"kind":"unknown","displayName":"Answerer unknown"});
    legacy.as_object_mut().unwrap().remove("answeredAt");
    let detail = ClusterClient::new(Reply(legacy))
        .inbox_show(RunStatusParams::new(RunId::new("run-1")))
        .await
        .unwrap();
    assert_eq!(detail.answer.unwrap().output, json!(false));
    assert_eq!(
        detail.answered_by.unwrap().display_name.as_str(),
        "Answerer unknown"
    );
    assert!(detail.answered_at.is_none());
    let vector = json!({"runId":"run-1","id":"answer","createdAt":10,"kind":"answer",
        "requestId":"question","answer":{"signals":{},"output":false},
        "answeredBy":{"kind":"person","displayName":"Alex Rivera"},"answeredAt":10});
    let params = || openengine_cluster_protocol::RunVectorParams {
        run_id: RunId::new("run-1"),
        part_id: None,
        id: openengine_cluster_protocol::VectorId::new("answer").unwrap(),
    };
    for field in ["answer", "answeredBy", "answeredAt"] {
        let mut missing = vector.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(
            ClusterClient::new(Reply(missing))
                .run_vector(params())
                .await
                .is_err()
        );
    }
    let mut legacy = vector;
    legacy["answeredBy"] = json!({"kind":"unknown","displayName":"Answerer unknown"});
    legacy.as_object_mut().unwrap().remove("answeredAt");
    assert!(
        ClusterClient::new(Reply(legacy))
            .run_vector(params())
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn inbox_details_are_bound_to_the_requested_run_and_question() {
    use openengine_cluster_client::{JsonRpcTransport, TransportError, ClientError};
    use openengine_cluster_protocol::{InboxShowParams, VectorId};
    struct Reply(Value);
    #[async_trait::async_trait]
    impl JsonRpcTransport for Reply {
        async fn request(&self, request: String) -> Result<String, TransportError> {
            let request: Value = serde_json::from_str(&request).unwrap();
            if let Some(reply) = support::initialize_reply(&request) {
                return Ok(reply);
            }
            assert_eq!(request["method"], "inbox/show");
            Ok(json!({"jsonrpc":"2.0","id":request["id"],"result":self.0}).to_string())
        }
    }
    for selected in [None, Some("question")] {
        for (run, question) in [
            ("run-1", "question"),
            ("foreign", "question"),
            ("run-1", "sibling"),
        ] {
            let detail = json!({"runId":run,"node":"approval","createdAt":1,"state":"pending",
                "request":{"id":question,"text":"Approve?","signals":{},"output":{"kind":"record","fields":{}},"expiresAt":2000}});
            let mut params = InboxShowParams::new(RunId::new("run-1"));
            params.request_id = selected.map(|id| VectorId::new(id).unwrap());
            let result = ClusterClient::new(Reply(detail)).inbox_show(params).await;
            if run == "run-1" && selected.is_none_or(|id| id == question) {
                assert_eq!(result.unwrap().request.id.as_str(), question);
            } else {
                let expected = if run == "run-1" {
                    "request identity mismatch"
                } else {
                    "run identity mismatch"
                };
                assert!(
                    matches!(result, Err(ClientError::InvalidResponse(message)) if message == expected)
                );
            }
        }
    }
}
