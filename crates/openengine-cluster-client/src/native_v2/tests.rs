use std::fmt::Debug;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use openengine_cluster_protocol::{JsonRpcRequest, RequestId, RunId, RunWatchParams, SubscriptionId};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use super::*;
use crate::{JsonRpcTransport, PumpedSubscription, TransportError};

fn checked_result<T, E: Debug>(result: Result<T, E>) -> T {
    let mut values = result.into_iter().collect::<Vec<_>>();
    assert_eq!(values.len(), 1, "expected a successful result");
    values.swap_remove(0)
}

fn checked_option<T>(value: Option<T>) -> T {
    let mut values = value.into_iter().collect::<Vec<_>>();
    assert_eq!(values.len(), 1, "expected a value");
    values.swap_remove(0)
}

fn checked_error<T, E>(result: Result<T, E>) -> E {
    assert!(result.is_err(), "expected an error");
    let mut errors = result.err().into_iter().collect::<Vec<_>>();
    errors.swap_remove(0)
}

struct ScriptedSubscriptionTransport {
    result: Value,
    notifications: Vec<String>,
    provide_stream: bool,
    overflowed: bool,
    expected_method: &'static str,
    next_id: AtomicI64,
}

impl ScriptedSubscriptionTransport {
    fn new(
        expected_method: &'static str,
        result: Value,
        notifications: Vec<Value>,
        provide_stream: bool,
    ) -> Self {
        Self {
            result,
            notifications: notifications
                .into_iter()
                .map(|value| value.to_string())
                .collect(),
            provide_stream,
            overflowed: false,
            expected_method,
            next_id: AtomicI64::new(1),
        }
    }

    fn with_overflow(mut self) -> Self {
        self.overflowed = true;
        self
    }
}

#[async_trait]
impl JsonRpcTransport for ScriptedSubscriptionTransport {
    async fn request(&self, frame: String) -> Result<String, TransportError> {
        let request: Value = checked_result(serde_json::from_str(&frame));
        assert_eq!(request["method"], "initialize");
        assert!(request.get("includeDeliveryStatus").is_none());
        Ok(json!({"jsonrpc":"2.0", "id":request["id"], "result":
            openengine_cluster_protocol::InitializeResult::new(
                openengine_cluster_protocol::ServerCapabilities::default(),
                openengine_cluster_protocol::ClusterStatus::empty())})
        .to_string())
    }
}

#[async_trait]
impl SubscriptionTransport for ScriptedSubscriptionTransport {
    async fn open_subscription(
        &self,
        request: String,
        id: RequestId,
    ) -> Result<(String, Option<PumpedSubscription>), TransportError> {
        let envelope: Value = checked_result(serde_json::from_str(&request));
        assert_eq!(
            envelope.get("includeDeliveryStatus"),
            (self.expected_method == RUN_WATCH_METHOD).then_some(&Value::Bool(true))
        );
        let request: JsonRpcRequest<Value> = checked_result(serde_json::from_value(envelope));
        assert_eq!(request.id, id);
        assert_eq!(request.method, self.expected_method);
        let response = json!({"jsonrpc":"2.0","id":id,"result":self.result}).to_string();
        if !self.provide_stream {
            return Ok((response, None));
        }
        let (sender, receiver) = mpsc::channel(self.notifications.len().max(1));
        for notification in &self.notifications {
            checked_result(sender.try_send(notification.clone()));
        }
        drop(sender);
        Ok((
            response,
            Some(PumpedSubscription {
                receiver,
                overflowed: Arc::new(std::sync::atomic::AtomicBool::new(self.overflowed)),
            }),
        ))
    }

    async fn cancel_subscription(&self, _id: SubscriptionId) -> Result<(), TransportError> {
        Ok(())
    }

    async fn cancel_request(&self, _id: RequestId) -> Result<(), TransportError> {
        Ok(())
    }

    fn next_watch_request_id(&self) -> RequestId {
        RequestId::Integer(self.next_id.fetch_add(1, Ordering::Relaxed))
    }
}

fn watch_result() -> Value {
    json!({"subscriptionId":"watch-1","runId":"run-1","atCursor":"v2:7"})
}

fn watch_event(subscription_id: &str, cursor: &str) -> Value {
    json!({
        "jsonrpc":"2.0","method":"event","params":{
            "subscriptionId":subscription_id,"runId":"run-1","cursor":cursor,
            "title":"Protocol client test",
            "source":{
                "repository":"open-engine/zeroshot",
                "branch":"main",
                "revision":"0123456789abcdef0123456789abcdef01234567"
            },
            "size":"small",
            "status":{"phase":"running","activeExecutions":[]}
        }
    })
}

#[tokio::test]
async fn successful_subscription_without_a_stream_is_an_invalid_response() {
    let transport =
        ScriptedSubscriptionTransport::new(RUN_WATCH_METHOD, watch_result(), vec![], false);
    let error = checked_error(
        RunSubscriptionClient::new(&transport)
            .run_watch(RunWatchParams {
                part_id: None,
                run_id: RunId::new("run-1"),
                from_cursor: None,
            })
            .await,
    );
    assert!(matches!(error, ClientError::InvalidResponse(_)));
}

#[tokio::test]
async fn close_retains_the_local_cursor_and_is_terminal() {
    for (wire, reason) in [
        ("done", SubscriptionCloseReason::Done),
        ("HISTORY_RESET", SubscriptionCloseReason::HistoryReset),
    ] {
        let transport = ScriptedSubscriptionTransport::new(
            RUN_WATCH_METHOD,
            watch_result(),
            vec![
                watch_event("watch-1", "v2:8"),
                json!({
                    "jsonrpc":"2.0","method":"subscription/closed","params":{
                        "subscriptionId":"watch-1","reason":wire
                    }
                }),
                watch_event("watch-1", "v2:9"),
            ],
            true,
        );
        let (_, mut stream) = checked_result(
            RunSubscriptionClient::new(&transport)
                .run_watch(RunWatchParams {
                    part_id: None,
                    run_id: RunId::new("run-1"),
                    from_cursor: None,
                })
                .await,
        );

        assert!(matches!(
            checked_result(checked_option(stream.next().await)),
            RunSubscriptionEvent::Event(_)
        ));
        assert_eq!(
            checked_result(checked_option(stream.next().await)),
            RunSubscriptionEvent::Closed {
                reason,
                last_delivered_cursor: Some(Cursor::new("v2:8")),
            }
        );
        assert!(stream.next().await.is_none());
        assert_eq!(stream.last_delivered_cursor(), Some(&Cursor::new("v2:8")));
    }
}

#[tokio::test]
async fn stream_reports_overflow_and_rejects_cross_subscription_events() {
    let overflow =
        ScriptedSubscriptionTransport::new(RUN_WATCH_METHOD, watch_result(), vec![], true)
            .with_overflow();
    let (_, mut overflow_stream) = checked_result(
        RunSubscriptionClient::new(&overflow)
            .run_watch(RunWatchParams {
                part_id: None,
                run_id: RunId::new("run-1"),
                from_cursor: None,
            })
            .await,
    );
    assert_eq!(
        checked_result(checked_option(overflow_stream.next().await)),
        RunSubscriptionEvent::Closed {
            reason: SubscriptionCloseReason::SlowConsumer,
            last_delivered_cursor: None,
        }
    );
    assert!(overflow_stream.next().await.is_none());

    let mismatch = ScriptedSubscriptionTransport::new(
        RUN_WATCH_METHOD,
        watch_result(),
        vec![watch_event("another-subscription", "v2:8")],
        true,
    );
    let (_, mut mismatch_stream) = checked_result(
        RunSubscriptionClient::new(&mismatch)
            .run_watch(RunWatchParams {
                part_id: None,
                run_id: RunId::new("run-1"),
                from_cursor: None,
            })
            .await,
    );
    let error = checked_error(checked_option(mismatch_stream.next().await));
    assert!(matches!(error, ClientError::InvalidResponse(message) if message.contains("mismatch")));
}

#[tokio::test]
async fn logs_and_attach_use_their_run_scoped_method_names() {
    let logs = ScriptedSubscriptionTransport::new(
        RUN_LOGS_METHOD,
        json!({"subscriptionId":"logs-1","runId":"run-1","atCursor":"v2:1"}),
        vec![],
        true,
    );
    checked_result(
        RunSubscriptionClient::new(&logs)
            .run_logs(RunLogsParams {
                no_follow: false,
                tail: None,
                through_cursor: None,
                part_id: None,
                run_id: RunId::new("run-1"),
                from_cursor: None,
                execution: None,
            })
            .await,
    );

    let attach = ScriptedSubscriptionTransport::new(
        RUN_ATTACH_METHOD,
        json!({
            "subscriptionId":"attach-1","runId":"run-1","execution":"execution-1"
        }),
        vec![],
        true,
    );
    checked_result(
        RunSubscriptionClient::new(&attach)
            .run_attach(RunAttachParams {
                part_id: None,
                run_id: RunId::new("run-1"),
                execution: checked_result(openengine_cluster_protocol::ExecutionRef::new(
                    "execution-1",
                )),
            })
            .await,
    );
}

#[tokio::test]
async fn filtered_logs_validate_run_receipts_and_execution_events() {
    for receipt_run in ["run-1", "another-run"] {
        for execution in [Some("execution-1"), Some("another-execution"), None] {
            let transport = ScriptedSubscriptionTransport::new(
                RUN_LOGS_METHOD,
                json!({"subscriptionId":"logs-1","runId":receipt_run,"atCursor":"v2:1"}),
                vec![json!({"jsonrpc":"2.0","method":"event","params":{
                    "subscriptionId":"logs-1","runId":"run-1","cursor":"v2:2",
                    "timestamp":1000,"execution":execution,
                    "record":{"level":"info","target":"test","message":"output"}
                }})],
                true,
            );
            let client = RunSubscriptionClient::new(&transport);
            let opened = client
                .run_logs(RunLogsParams {
                    no_follow: false,
                    tail: None,
                    through_cursor: None,
                    part_id: None,
                    run_id: RunId::new("run-1"),
                    from_cursor: None,
                    execution: Some(checked_result(
                        openengine_cluster_protocol::ExecutionRef::new("execution-1"),
                    )),
                })
                .await;
            if receipt_run != "run-1" {
                assert!(matches!(
                    checked_error(opened),
                    ClientError::InvalidResponse(_)
                ));
                continue;
            }
            let (_, mut stream) = checked_result(opened);
            let event = checked_option(stream.next().await);
            if execution == Some("execution-1") {
                assert!(matches!(
                    checked_result(event),
                    RunSubscriptionEvent::Event(_)
                ));
            } else {
                assert!(matches!(
                    checked_error(event),
                    ClientError::InvalidResponse(_)
                ));
            }
        }
    }
}
