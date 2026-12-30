use std::collections::VecDeque;

use async_trait::async_trait;
use openengine_cluster_protocol::{
    AgentAttachEvent, BoundedAssistantOutput, BoundedLogMessage, BoundedLogTarget, ClusterStatus,
    Cursor, ExecutionRef, GetParams, GetResult, InitializeParams, InitializeResult, LogLevel,
    LogRecord, RunAttachEventNotification, RunAttachParams, RunAttachResult, RunForceParams,
    RunForceResult, RunId, RunListParams, RunListResult, RunLogEventNotification, RunLogsParams,
    RunLogsResult, RunStatus, RunStatusParams, RunStatusResult, RunSubmitParams, RunSubmitResult,
    RunSize, RunTitle, RunWatchEventNotification, RunWatchParams, RunWatchResult,
    ServerCapabilities, SubscriptionCloseReason, SubscriptionId, UnixTimestampMillis,
};
use openengine_cluster_server::native_v2::{
    RunAttachEventStream, RunLogEventStream, RunSubscriptionItem, RunSubscriptionSource,
    RunSubscriptionStream, RunWatchEventStream,
};
use openengine_cluster_server::watch::fixtures::{await_ndjson_shutdown, spawn_ndjson};
use openengine_cluster_server::{BackendError, ClusterBackend, ConnectionContext, Dispatcher};
use openengine_cluster_testkit::{delivery_status_fixture, native_v2_source_fixture};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};

struct VecSource<E> {
    items: VecDeque<RunSubscriptionItem<E>>,
}

#[async_trait]
impl<E: Send> RunSubscriptionSource<E> for VecSource<E> {
    async fn next(&mut self) -> Option<RunSubscriptionItem<E>> {
        self.items.pop_front()
    }
}

fn stream<E: Send + 'static>(items: Vec<RunSubscriptionItem<E>>) -> RunSubscriptionStream<E> {
    RunSubscriptionStream::new(VecSource {
        items: items.into(),
    })
}

#[derive(Clone, Copy)]
struct FakeBackend;

fn run_id() -> RunId {
    RunId::new("run-1")
}

fn cursor(value: u64) -> Cursor {
    Cursor::new(format!("v2:{value}"))
}

fn title() -> RunTitle {
    RunTitle::new("Protocol server test").assert_value()
}

fn status(phase: RunStatus, at: u64) -> RunStatusResult {
    RunStatusResult {
        delivery_status: Some(delivery_status_fixture()),
        workspace: None,

        steering: Default::default(),
        context_sources: Vec::new(),
        part_id: run_id(),
        current_part_id: run_id(),
        run_id: run_id(),
        title: title(),
        source: Some(native_v2_source_fixture()),
        size: RunSize::new("small").assert_value(),
        at_cursor: cursor(at),
        status: phase,
        controller: None,
        workspace_recovery: Default::default(),
    }
}

fn waiting_execution() -> openengine_cluster_protocol::ActiveExecution {
    openengine_cluster_protocol::ActiveExecution {
        provider_retry_at: Some(UnixTimestampMillis::new(25000).assert_value()),
        started_at: None,
        node: openengine_cluster_protocol::NodeName::new("worker").assert_value(),
        execution: execution(),
        map_indices: vec![],
    }
}

fn execution() -> ExecutionRef {
    ExecutionRef::new("execution-1").assert_value()
}

#[async_trait]
impl ClusterBackend for FakeBackend {
    async fn initialize(
        &self,
        _context: &ConnectionContext,
        _params: InitializeParams,
    ) -> Result<InitializeResult, BackendError> {
        Ok(InitializeResult::new(
            ServerCapabilities::default(),
            ClusterStatus::empty(),
        ))
    }

    async fn get(
        &self,
        _context: &ConnectionContext,
        _params: GetParams,
    ) -> Result<GetResult, BackendError> {
        Ok(GetResult::empty())
    }

    async fn run_submit(
        &self,
        _context: &ConnectionContext,
        params: RunSubmitParams,
    ) -> Result<RunSubmitResult, BackendError> {
        assert_eq!(params.run_id, run_id());
        assert_eq!(params.submission.initial_input, Value::Null);
        Ok(RunSubmitResult {
            current_part_id: run_id(),
            run_id: run_id(),
        })
    }

    async fn run_list(
        &self,
        _context: &ConnectionContext,
        _params: RunListParams,
    ) -> Result<RunListResult, BackendError> {
        Ok(RunListResult {
            runs: vec![status(RunStatus::Admitted {}, 1)],
        })
    }

    async fn run_status(
        &self,
        _context: &ConnectionContext,
        _params: RunStatusParams,
    ) -> Result<RunStatusResult, BackendError> {
        Ok(status(
            RunStatus::Running {
                suspend_requested: false,
                graph_result: None,
                active_executions: vec![waiting_execution()],
            },
            2,
        ))
    }

    async fn run_suspend(
        &self,
        context: &ConnectionContext,
        params: RunStatusParams,
    ) -> Result<RunStatusResult, BackendError> {
        self.run_status(context, params).await
    }

    async fn run_watch(
        &self,
        _context: &ConnectionContext,
        _params: RunWatchParams,
    ) -> Result<(RunWatchResult, RunWatchEventStream), BackendError> {
        let subscription_id = SubscriptionId::new("watch-1");
        Ok((
            RunWatchResult {
                subscription_id: subscription_id.clone(),
                run_id: run_id(),
                at_cursor: cursor(2),
            },
            stream(vec![
                RunSubscriptionItem::Event(RunWatchEventNotification {
                    delivery_status: Some(delivery_status_fixture()),
                    workspace: None,

                    part_id: run_id(),
                    recorded_at: None,
                    context_sources: Vec::new(),
                    subscription_id,
                    run_id: run_id(),
                    title: title(),
                    source: Some(native_v2_source_fixture()),
                    size: RunSize::new("small").assert_value(),
                    cursor: cursor(3),
                    status: RunStatus::Running {
                        suspend_requested: false,
                        graph_result: None,
                        active_executions: vec![waiting_execution()],
                    },
                }),
                RunSubscriptionItem::Closed {
                    reason: SubscriptionCloseReason::Done,
                },
                RunSubscriptionItem::Event(RunWatchEventNotification {
                    delivery_status: None,
                    workspace: None,

                    part_id: run_id(),
                    recorded_at: None,
                    context_sources: Vec::new(),
                    subscription_id: SubscriptionId::new("watch-1"),
                    run_id: run_id(),
                    title: title(),
                    source: Some(native_v2_source_fixture()),
                    size: RunSize::new("small").assert_value(),
                    cursor: cursor(99),
                    status: RunStatus::Running {
                        suspend_requested: false,
                        graph_result: None,
                        active_executions: vec![],
                    },
                }),
            ]),
        ))
    }

    async fn run_logs(
        &self,
        _context: &ConnectionContext,
        _params: RunLogsParams,
    ) -> Result<(RunLogsResult, RunLogEventStream), BackendError> {
        let subscription_id = SubscriptionId::new("logs-1");
        Ok((
            RunLogsResult {
                through_cursor: None,
                subscription_id: subscription_id.clone(),
                run_id: run_id(),
                at_cursor: cursor(3),
            },
            stream(vec![RunSubscriptionItem::Event(RunLogEventNotification {
                part_id: run_id(),
                subscription_id,
                run_id: run_id(),
                cursor: cursor(4),
                timestamp: UnixTimestampMillis::new(1_725_000_000_123).assert_value(),
                execution: Some(execution()),
                map_indices: Vec::new(),
                record: LogRecord {
                    level: LogLevel::Info,
                    target: BoundedLogTarget::new("agent").assert_value(),
                    message: BoundedLogMessage::new("safe output").assert_value(),
                },
            })]),
        ))
    }

    async fn run_attach(
        &self,
        _context: &ConnectionContext,
        _params: RunAttachParams,
    ) -> Result<(RunAttachResult, RunAttachEventStream), BackendError> {
        let subscription_id = SubscriptionId::new("attach-1");
        Ok((
            RunAttachResult {
                subscription_id: subscription_id.clone(),
                part_id: run_id(),
                run_id: run_id(),
                execution: execution(),
            },
            stream(vec![
                RunSubscriptionItem::Event(RunAttachEventNotification {
                    part_id: run_id(),
                    subscription_id,
                    run_id: run_id(),
                    execution: execution(),
                    event: AgentAttachEvent::Output {
                        text: BoundedAssistantOutput::new("live").assert_value(),
                    },
                }),
                RunSubscriptionItem::Closed {
                    reason: SubscriptionCloseReason::Done,
                },
            ]),
        ))
    }

    async fn run_force(
        &self,
        _context: &ConnectionContext,
        _params: RunForceParams,
    ) -> Result<RunForceResult, BackendError> {
        let result = status(
            RunStatus::Stopping {
                graph_result: None,
                active_executions: vec![],
            },
            5,
        );
        Ok(RunForceResult {
            delivery_status: result.delivery_status,
            workspace: None,

            steering: Default::default(),
            context_sources: Vec::new(),
            part_id: result.run_id.clone(),
            current_part_id: result.run_id.clone(),
            run_id: result.run_id,
            title: result.title,
            source: result.source,
            size: result.size,
            at_cursor: result.at_cursor,
            status: result.status,
            controller: None,
            workspace_recovery: result.workspace_recovery,
        })
    }
}

fn graph() -> Value {
    json!({
        "profile": "openengine.graph.full/v1",
        "initialInput": { "kind": "null" },
        "policy": { "policy": "policy.native-v2@1", "default": "deny" },
        "root": {
            "kind": "succeed", "name": "done", "output": { "kind": "null" }, "bindings": []
        }
    })
}

fn submission() -> Value {
    json!({
        "title": "Protocol server test",
        "graph": graph(),
        "initialInput": null,
        "runtime": {
            "harness": "codex",
            "provider": "openai",
            "size": "small",
            "nodes": {}
        },
        "source": {
            "repository": "open-engine/zeroshot",
            "branch": "main",
            "revision": "0123456789abcdef0123456789abcdef01234567"
        },
        "submissionKey": "submission-1"
    })
}

#[tokio::test]
async fn unary_run_methods_route_through_the_typed_backend() {
    let dispatcher = Dispatcher::new(FakeBackend, ConnectionContext::default());
    let initialized = dispatcher.dispatch(&json!({"jsonrpc":"2.0", "id":-1, "method":"initialize", "params":{"protocolVersion":openengine_cluster_protocol::PROTOCOL_VERSION}}).to_string()).await;
    assert!(
        serde_json::from_str::<Value>(&initialized)
            .assert_value()
            .get("result")
            .is_some()
    );
    let cases = [
        (
            "run/submit",
            json!({
                "runId": "run-1",
                "submission": submission()
            }),
        ),
        ("run/list", json!({})),
        ("run/status", json!({ "runId": "run-1" })),
        ("run/force", json!({ "runId": "run-1" })),
    ];
    for (index, (method, params)) in cases.into_iter().enumerate() {
        let response = dispatcher
            .dispatch(
                &json!({"jsonrpc":"2.0","id":index as i64,"method":method,"params":params})
                    .to_string(),
            )
            .await;
        let response: Value = serde_json::from_str(&response).assert_value();
        assert!(response.get("result").is_some(), "{method}: {response}");
    }
}

#[tokio::test]
async fn typed_direct_subscription_surface_reuses_run_observation_values() {
    let dispatcher = Dispatcher::new(FakeBackend, ConnectionContext::default());
    let initialized = dispatcher.dispatch(&json!({"jsonrpc":"2.0", "id":-1, "method":"initialize", "params":{"protocolVersion":openengine_cluster_protocol::PROTOCOL_VERSION}}).to_string()).await;
    assert!(
        serde_json::from_str::<Value>(&initialized)
            .assert_value()
            .get("result")
            .is_some()
    );
    let (_, mut watch) = dispatcher
        .run_watch(RunWatchParams {
            part_id: None,
            run_id: run_id(),
            from_cursor: None,
        })
        .await
        .assert_value();
    assert!(matches!(
        watch.next().await,
        Some(RunSubscriptionItem::Event(RunWatchEventNotification { .. }))
    ));
    assert!(matches!(
        watch.next().await,
        Some(RunSubscriptionItem::Closed { .. })
    ));
    assert!(watch.next().await.is_none(), "close must be terminal");

    let (_, mut logs) = dispatcher
        .run_logs(RunLogsParams {
            no_follow: false,
            tail: None,
            through_cursor: None,
            part_id: None,
            run_id: run_id(),
            from_cursor: None,
            execution: None,
        })
        .await
        .assert_value();
    assert!(matches!(
        logs.next().await,
        Some(RunSubscriptionItem::Event(RunLogEventNotification { .. }))
    ));

    let (_, mut attach) = dispatcher
        .run_attach(RunAttachParams {
            part_id: None,
            run_id: run_id(),
            execution: execution(),
        })
        .await
        .assert_value();
    assert!(matches!(
        attach.next().await,
        Some(RunSubscriptionItem::Event(
            RunAttachEventNotification { .. }
        ))
    ));
    assert!(matches!(
        attach.next().await,
        Some(RunSubscriptionItem::Closed {
            reason: SubscriptionCloseReason::Done
        })
    ));
    assert!(
        attach.next().await.is_none(),
        "attach close must be terminal"
    );
}

async fn write_request(writer: &mut DuplexStream, method: &str, params: Value) {
    let request = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
    write_frame(writer, request).await;
}

async fn write_frame(writer: &mut DuplexStream, request: Value) {
    writer
        .write_all(request.to_string().as_bytes())
        .await
        .assert_value();
    writer.write_all(b"\n").await.assert_value();
    writer.flush().await.assert_value();
}

async fn initialized_server() -> (
    DuplexStream,
    BufReader<DuplexStream>,
    tokio::task::JoinHandle<std::io::Result<()>>,
) {
    let (mut writer, reader, server) = spawn_ndjson(FakeBackend);
    let mut reader = BufReader::new(reader);
    write_request(
        &mut writer,
        "initialize",
        json!({"protocolVersion": openengine_cluster_protocol::PROTOCOL_VERSION}),
    )
    .await;
    assert!(read_value(&mut reader).await.get("result").is_some());
    (writer, reader, server)
}

async fn read_value(reader: &mut BufReader<DuplexStream>) -> Value {
    let mut line = String::new();
    assert!(reader.read_line(&mut line).await.assert_value() > 0);
    serde_json::from_str(&line).assert_value()
}

#[tokio::test]
async fn ndjson_routes_run_watch_and_emits_resume_cursor_on_close() {
    let (mut writer, mut reader, server) = initialized_server().await;
    write_request(&mut writer, "run/watch", json!({ "runId": "run-1" })).await;

    let response = read_value(&mut reader).await;
    assert_eq!(
        response.assert_at("result").assert_at("subscriptionId"),
        "watch-1"
    );
    let event = read_value(&mut reader).await;
    assert_eq!(event.assert_at("method"), "event");
    assert_eq!(event.assert_at("params").assert_at("cursor"), "v2:3");
    let closed = read_value(&mut reader).await;
    assert_eq!(closed.assert_at("method"), "subscription/closed");
    assert_eq!(
        closed.assert_at("params").assert_at("lastDeliveredCursor"),
        "v2:3"
    );

    drop(writer);
    await_ndjson_shutdown(server).await;
}

#[tokio::test]
async fn delivery_opt_in_is_scoped_to_one_request_or_watch_on_a_shared_connection() {
    let (mut writer, mut reader, server) = initialized_server().await;
    let delivery = json!(delivery_status_fixture());
    for method in [
        "run/status",
        "run/list",
        "run/force",
        "run/suspend",
        "run/watch",
    ] {
        let params = if method == "run/list" {
            json!({})
        } else {
            json!({"runId":"run-1"})
        };
        for flag in [
            Some(json!(true)),
            None,
            Some(json!(false)),
            Some(json!("true")),
        ] {
            let mut frame = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
            let expected = (flag == Some(json!(true))).then_some(&delivery);
            if let Some(flag) = flag {
                frame["includeDeliveryStatus"] = flag;
            }
            write_frame(&mut writer, frame).await;
            let response = read_value(&mut reader).await;
            let result = response.assert_at("result");
            if method == "run/watch" {
                let event = read_value(&mut reader).await;
                let projection = event.assert_at("params");
                assert_eq!(projection.get("deliveryStatus"), expected);
                assert_eq!(projection.assert_at("cursor"), "v2:3");
                assert_eq!(
                    read_value(&mut reader).await.assert_at("method"),
                    "subscription/closed"
                );
            } else {
                let projection = if method == "run/list" {
                    &result["runs"][0]
                } else {
                    result
                };
                assert_eq!(projection.get("deliveryStatus"), expected, "{method}");
            }
        }
    }
    drop(writer);
    await_ndjson_shutdown(server).await;
}

#[tokio::test]
async fn ndjson_run_attach_close_has_no_resume_cursor() {
    let (mut writer, mut reader, server) = initialized_server().await;
    write_request(
        &mut writer,
        "run/attach",
        json!({"runId":"run-1", "execution":"execution-1"}),
    )
    .await;

    let response = read_value(&mut reader).await;
    assert_eq!(
        response.assert_at("result").assert_at("subscriptionId"),
        "attach-1"
    );
    let event = read_value(&mut reader).await;
    assert_eq!(event.assert_at("method"), "event");
    assert_eq!(
        event.assert_at("params").assert_at("subscriptionId"),
        "attach-1"
    );
    let closed = read_value(&mut reader).await;
    assert_eq!(closed.assert_at("method"), "subscription/closed");
    assert_eq!(closed.assert_at("params").assert_at("reason"), "done");
    assert!(
        closed
            .assert_at("params")
            .get("lastDeliveredCursor")
            .is_none(),
        "attach close must not invent a resume cursor"
    );

    drop(writer);
    await_ndjson_shutdown(server).await;
}
#[path = "support/assert_value.rs"]
mod assert_value;
use assert_value::AssertValue;
#[path = "support/assert_at.rs"]
mod assert_at;
use assert_at::AssertAt;

#[tokio::test]
async fn retry_times_require_independent_opt_in_on_each_request_and_watch() {
    let (mut writer, mut reader, server) = initialized_server().await;
    for method in ["run/status", "run/watch"] {
        for enabled in [true, false] {
            let mut frame =
                json!({"jsonrpc":"2.0","id":1,"method":method,"params":{"runId":"run-1"}});
            if enabled {
                frame["includeProviderRetries"] = json!(true);
            } else {
                frame["includeDeliveryStatus"] = json!(true);
            }
            write_frame(&mut writer, frame).await;
            let response = read_value(&mut reader).await;
            let result = if method == "run/watch" {
                let event = read_value(&mut reader).await;
                assert_eq!(
                    read_value(&mut reader).await["method"],
                    "subscription/closed"
                );
                event["params"].clone()
            } else {
                response["result"].clone()
            };
            let execution = &result["status"]["activeExecutions"][0];
            assert_eq!(
                execution.get("providerRetryAt"),
                enabled.then_some(&json!(25000))
            );
            assert_eq!(result.get("deliveryStatus").is_some(), !enabled);
        }
    }
    drop(writer);
    await_ndjson_shutdown(server).await;
}
