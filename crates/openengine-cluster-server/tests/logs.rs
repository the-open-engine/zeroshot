//! Unit-level `LogStore`/`LogEventStream` contract tests against a minimal fixture store,
//! independent of the testkit's `InMemoryAdmissionStore`.

#[path = "support/initialize.rs"]
mod initialized;

use std::sync::Arc;
use std::time::Duration;

use openengine_cluster_protocol::{
    BoundedLogTarget, BoundedLogMessage, LogLevel, LogRecord, LogsParams, SubscriptionCloseReason,
    SubscriptionId, INVALID_PHASE, MAX_LOG_EVENT_ENCODED_BYTES,
};
use openengine_cluster_server::logs::fixtures::{LogsFixtureBackend, LogsFixtureStore};
use openengine_cluster_server::logs::{
    subscribe_and_stream_logs, LogEventStream, LogStore, LogStreamItem, LogsHandle,
};
use openengine_cluster_server::watch::fixtures::{await_ndjson_shutdown, spawn_ndjson};
use openengine_cluster_server::{ClusterBackend, ConnectionContext, Dispatcher};
use serde_json::json;
use tokio::io::BufReader;

#[path = "capability_default_support/mod.rs"]
mod capability_default_support;
#[path = "ndjson_test_support/mod.rs"]
mod ndjson_test_support;
use ndjson_test_support::{read_value, request_line, write_line};
#[path = "oversized_event_wire_support/mod.rs"]
mod oversized_event_wire_support;
#[path = "oversized_id_backend_support/mod.rs"]
mod oversized_id_backend_support;
use capability_default_support::bare_watch_dispatcher;
use oversized_event_wire_support::{
    assert_oversized_event_does_not_block_unary_responses, OversizedEventWire,
};
use oversized_id_backend_support::oversized_id_backend;

/// Every test below either doesn't care about the exact overflow point or drives it through this
/// fixed capacity directly against the backend; only
/// [`queue_overflow_closes_with_slow_consumer_and_carries_no_cursor`] needs a capacity of exactly
/// `1`, which it selects when calling `subscribe` directly.
const AMPLE_CAPACITY: usize = 8;

fn sample_log_record(message: &str) -> LogRecord {
    LogRecord {
        level: LogLevel::Info,
        target: BoundedLogTarget::new("worker-dispatch").assert_value(),
        message: BoundedLogMessage::new(message).assert_value(),
    }
}

async fn open_logs() -> (LogEventStream, LogsHandle) {
    let store = Arc::new(LogsFixtureStore::new());
    let dispatcher = Dispatcher::new(LogsFixtureBackend::new(store), ConnectionContext::default());
    initialized::initialize(&dispatcher).await;
    let (_result, stream, handle) = dispatcher.logs(LogsParams::default()).await.assert_value();
    (stream, handle)
}

#[tokio::test]
async fn default_logs_is_unsupported_unless_the_backend_overrides_it() {
    let dispatcher = bare_watch_dispatcher(AMPLE_CAPACITY).await;
    let error = dispatcher.logs(LogsParams::default()).await.assert_error();
    assert_eq!(error.code, INVALID_PHASE);
}

#[tokio::test]
async fn logs_streams_only_future_records_no_replay() {
    let store = Arc::new(LogsFixtureStore::new());
    let dispatcher = Dispatcher::new(
        LogsFixtureBackend::new(Arc::clone(&store)),
        ConnectionContext::default(),
    );
    initialized::initialize(&dispatcher).await;

    // Published before the subscription is established: `logs` has no retained history, so this
    // must never be observed.
    store.publish(sample_log_record("before subscribing")).await;

    let (_result, mut stream, _handle) =
        dispatcher.logs(LogsParams::default()).await.assert_value();

    store.publish(sample_log_record("after subscribing")).await;
    let item = stream.next().await.assert_value();
    let record = match item {
        LogStreamItem::Event(record) => Some(record),
        LogStreamItem::Closed { .. } => None,
    }
    .assert_value();
    assert_eq!(record.message.as_str(), "after subscribing");
}

#[tokio::test]
async fn dropping_the_handle_cancels_without_delivering_more_events() {
    let (mut stream, handle) = open_logs().await;
    drop(handle);
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn cancelling_wakes_an_already_pending_idle_next_call() {
    let (mut stream, handle) = open_logs().await;
    let pending = tokio::spawn(async move { stream.next().await });

    // Give the spawned task time to actually park inside `receiver.recv().await` before
    // cancelling, so this exercises the already-pending-idle path rather than the
    // not-yet-blocked `consume_cancellation()` check at the top of `next()`.
    tokio::time::sleep(Duration::from_millis(50)).await;
    handle.cancel();

    let result = tokio::time::timeout(Duration::from_secs(1), pending)
        .await
        .assert_value();
    assert_eq!(result.assert_value(), None);
}

#[tokio::test]
async fn queue_overflow_closes_with_slow_consumer_and_carries_no_cursor() {
    let store = Arc::new(LogsFixtureStore::new());
    let context = ConnectionContext::default();
    let backend = LogsFixtureBackend::new(Arc::clone(&store));
    let (_result, mut stream, _handle) = backend
        .logs(&context, LogsParams::default(), 1)
        .await
        .assert_value();

    store.publish(sample_log_record("first")).await;
    store.publish(sample_log_record("second")).await;

    let first = stream.next().await.assert_value();
    let record = match first {
        LogStreamItem::Event(record) => Some(record),
        LogStreamItem::Closed { .. } => None,
    }
    .assert_value();
    assert_eq!(record.message.as_str(), "first");

    let closed = stream.next().await.assert_value();
    assert_eq!(
        closed,
        LogStreamItem::Closed {
            reason: SubscriptionCloseReason::SlowConsumer,
        }
    );
}

// A `logs`-only backend whose subscription id is deliberately pathologically large -- large
// enough on its own to push `LogEventNotification`'s encoded size over
// `MAX_LOG_EVENT_ENCODED_BYTES`, even though every `LogRecord` field is already bounded well
// under that ceiling. Delegates `initialize`/`get` to a wrapped `LogsFixtureBackend` and
// overrides only `logs`.
oversized_id_backend! {
    name: OversizedIdLogsBackend,
    inner: LogsFixtureBackend,
    method: logs,
    params: LogsParams,
    result: openengine_cluster_protocol::LogsResult,
    stream: openengine_cluster_server::logs::LogEventStream,
    handle: openengine_cluster_server::logs::LogsHandle,
    body: |self, _params, queue_capacity| {
        let store: Arc<dyn LogStore> = Arc::clone(&self.inner.store) as Arc<dyn LogStore>;
        let subscription_id = SubscriptionId::new("s".repeat(MAX_LOG_EVENT_ENCODED_BYTES));
        Ok(subscribe_and_stream_logs(&store, subscription_id, queue_capacity).await)
    },
}

oversized_id_backend! {
    name: TightLogsBackend,
    inner: LogsFixtureBackend,
    method: logs,
    params: LogsParams,
    result: openengine_cluster_protocol::LogsResult,
    stream: openengine_cluster_server::logs::LogEventStream,
    handle: openengine_cluster_server::logs::LogsHandle,
    body: |self, _params, _queue_capacity| {
        let store: Arc<dyn LogStore> = Arc::clone(&self.inner.store) as Arc<dyn LogStore>;
        Ok(subscribe_and_stream_logs(&store, SubscriptionId::new("tight-logs"), 1).await)
    },
}

#[tokio::test]
async fn logs_wire_rejects_invalid_params_and_reports_slow_consumers() {
    let store = Arc::new(LogsFixtureStore::new());
    let (mut write, read, server) = spawn_ndjson(TightLogsBackend {
        inner: LogsFixtureBackend::new(Arc::clone(&store)),
    });
    let mut read = BufReader::new(read);
    ndjson_test_support::initialize(&mut write, &mut read).await;

    write_line(
        &mut write,
        &request_line(1, "logs", json!({"unexpected": true})),
    )
    .await;
    let invalid = read_value(&mut read).await;
    assert_eq!(invalid["error"]["code"], -32602);
    assert!(
        invalid.to_string().contains("SCHEMA_VIOLATION"),
        "{invalid}"
    );

    write_line(&mut write, &request_line(2, "logs", json!({}))).await;
    let opened = read_value(&mut read).await;
    assert_eq!(opened["result"]["subscriptionId"], "tight-logs");
    store.publish(sample_log_record("first")).await;
    store.publish(sample_log_record("overflow")).await;

    loop {
        let notification = read_value(&mut read).await;
        assert_eq!(notification["params"]["subscriptionId"], "tight-logs");
        if notification["method"] == "subscription/closed" {
            assert_eq!(notification["params"]["reason"], "SLOW_CONSUMER");
            break;
        }
        assert_eq!(notification["method"], "event");
        assert_eq!(notification["params"]["record"]["message"], "first");
    }

    drop(write);
    await_ndjson_shutdown(server).await;
}

#[tokio::test]
async fn oversized_event_encoding_ends_only_that_subscription_without_panicking() {
    let store = Arc::new(LogsFixtureStore::new());
    let (mut write, read, server) = spawn_ndjson(OversizedIdLogsBackend {
        inner: LogsFixtureBackend::new(Arc::clone(&store)),
    });
    let mut read = BufReader::new(read);

    // Encodes to well over `MAX_LOG_EVENT_ENCODED_BYTES` purely because of the backend's
    // pathologically large subscription id; the notification loop must drop it silently instead
    // of panicking the server task.
    assert_oversized_event_does_not_block_unary_responses(
        OversizedEventWire {
            write: &mut write,
            read: &mut read,
        },
        "logs",
        json!({}),
        || store.publish(sample_log_record("won't fit")),
    )
    .await;

    drop(write);
    await_ndjson_shutdown(server).await;
}
#[path = "support/assert_value.rs"]
mod assert_value;
use assert_value::AssertValue;
#[path = "support/assert_error.rs"]
mod assert_error;
use assert_error::AssertError;
#[path = "support/assert_at.rs"]
mod assert_at;
