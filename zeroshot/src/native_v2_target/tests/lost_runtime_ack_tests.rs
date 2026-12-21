use super::*;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;
use tokio::net::TcpStream;
use tokio_tungstenite::{accept_async, tungstenite::Message};

#[derive(Clone, Copy, Debug)]
enum FirstReply {
    Acknowledged,
    Lost,
    Refused,
}

struct State {
    first: FirstReply,
    requirements: RunConnectionRequirements,
    replacement: RunConnectionRequirements,
    resumes: usize,
}

async fn serve(stream: TcpStream, state: Arc<Mutex<State>>, authorization: PathBuf) {
    let mut socket = accept_async(stream).await.assert_value();
    while let Some(Ok(Message::Text(text))) = socket.next().await {
        let request: Value = serde_json::from_str(&text).assert_value();
        let mut response = json!({"jsonrpc":"2.0","id":request["id"]});
        let result = match request["method"].as_str().unwrap() {
            "initialize" => json!(openengine_cluster_protocol::InitializeResult::new(
                Default::default(),
                openengine_cluster_protocol::ClusterStatus::empty(),
            )),
            "run/status" => json!({
                "runId":run_request().run_id,"title":"Fixture", "size":"host",
                "atCursor":format!("r5.1.{}", "a".repeat(64)),
                "status":{"phase":"suspended","reason":"wait","node":"pause",
                    "createdAt":1,"wait":{"dueAt":2},"metadata":{}},
                "workspaceRecovery":{"recoverable":true,
                    "connectionRequirements":state.lock().unwrap().requirements}
            }),
            openengine_cluster_protocol::RUN_RESUME_REQUIREMENTS_METHOD => {
                json!({"connections":state.lock().unwrap().replacement})
            }
            "run/resume" => {
                let mut state = state.lock().unwrap();
                state.resumes += 1;
                if request["params"].get("runtime").is_some() {
                    // This must already be durable when the server can accept the write.
                    let stored: Value =
                        serde_json::from_slice(&std::fs::read(&authorization).unwrap()).unwrap();
                    assert!(
                        stored["connectionRequirements"] == json!(state.replacement)
                            || stored["pendingConnections"]
                                .as_array()
                                .unwrap()
                                .contains(&json!(state.replacement))
                    );
                }
                if state.resumes == 1 && matches!(state.first, FirstReply::Refused) {
                    response["error"] =
                        json!({"code":-32602,"message":"fixture refused before admission"});
                    Value::Null
                } else {
                    if request["params"].get("runtime").is_some() {
                        state.requirements = state.replacement.clone();
                    }
                    if state.resumes == 1 && matches!(state.first, FirstReply::Lost) {
                        return; // Accepted, but the connection closes before its receipt.
                    }
                    json!({"runId":run_request().run_id})
                }
            }
            method => panic!("unexpected fixture operation {method}"),
        };
        if response.get("error").is_none() {
            response["result"] = result;
        }
        socket
            .send(Message::text(response.to_string()))
            .await
            .assert_value();
    }
}

async fn recovery_after_restart(first: FirstReply) {
    let root = temp_root();
    let path = root.path("targets.json");
    let registry = FileTargetRegistry::new(path.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.assert_value();
    let address = listener.local_addr().assert_value();
    let target = direct_target(format!("http://{address}"));
    let run = run_request().run_id;
    registry.insert(target.clone()).assert_value();
    registry
        .record_recovery_authorization(&target.id, &run, &Default::default())
        .assert_value();
    let authorization = root
        .path("targets.recovery")
        .join(&target.id)
        .join(format!("{}.json", run.as_str()));
    let replacement: RunConnectionRequirements =
        serde_json::from_value(json!({"new-provider":["ANTHROPIC_API_KEY"]})).unwrap();
    let state = Arc::new(Mutex::new(State {
        first,
        requirements: Default::default(),
        replacement: replacement.clone(),
        resumes: 0,
    }));
    let copy = state.clone();
    let authorization_copy = authorization.clone();
    let server = tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let (stream, _) = accepted.unwrap();
                    connections.spawn(serve(stream, copy.clone(), authorization_copy.clone()));
                }
                completed = connections.join_next(), if !connections.is_empty() => {
                    completed.unwrap().unwrap();
                }
            }
        }
    });
    for attempt in 0..3 {
        // Reopen the file registry and transport, as a new CLI process does after a lost reply.
        let backend = NamedTargetCliBackend::new(NativeV2TargetConnector::new(
            FileTargetRegistry::new(path.clone()),
            FakeAuthority::new(format!("ws://{address}/native-v2/oecp"))
                .with_workspace_recovery()
                .with_resume_runtime(),
            TargetOecpWebSocketDialer,
        ));
        let status = backend
            .run_status(Some("vm"), RunStatusParams::new(run.clone()))
            .await
            .assert_value();
        let trusted = backend
            .authorize_resume_connection_requirements(
                Some("vm"),
                &run,
                status.workspace_recovery.connection_requirements,
            )
            .await
            .assert_value();
        let mut params = json!({"runId":run,"from":{"kind":"restart"},"connections":{}});
        let required = if attempt == 1 {
            trusted
        } else {
            replacement.clone()
        };
        if attempt != 1 {
            params["runtime"] = json!({"kind":"uniform","runtime":{
                "harness":"claude","provider":"anthropic","model":"fixture",
                "connections":replacement,
            }});
        }
        for (key, fields) in required {
            for field in fields {
                params["connections"][key.as_str()][field.as_str()] = json!("fixture-only");
            }
        }
        let result = backend
            .run_resume(Some("vm"), serde_json::from_value(params).unwrap(), false)
            .await;
        assert_eq!(
            result.is_ok(),
            attempt != 0 || matches!(first, FirstReply::Acknowledged),
            "{first:?} attempt {attempt}, resumes {}: {result:?}",
            state.lock().unwrap().resumes,
        );
        assert_eq!(state.lock().unwrap().resumes, attempt + 1);
        let stored = std::fs::read_to_string(&authorization).unwrap();
        assert!(!stored.contains("fixture-only"));
        let expected = if (attempt == 0 && !matches!(first, FirstReply::Acknowledged))
            || (attempt == 1 && matches!(first, FirstReply::Refused))
        {
            Default::default()
        } else {
            replacement.clone()
        };
        assert_eq!(
            registry.recovery_authorization(&target.id, &run).unwrap(),
            expected
        );
    }
    assert_eq!(state.lock().unwrap().resumes, 3);
    server.abort();
}

#[tokio::test]
async fn direct_resume_runtime_lost_ack_reconciles_after_restart_with_ack_and_refusal_controls() {
    for first in [
        FirstReply::Lost,
        FirstReply::Acknowledged,
        FirstReply::Refused,
    ] {
        tokio::time::timeout(
            std::time::Duration::from_secs(15),
            recovery_after_restart(first),
        )
        .await
        .assert_value();
    }
}
