//! Main before requests retained selected structured values.
use std::sync::Arc;

use prior_server::watch::fixtures as base;
use openengine_cluster_client::{ClusterClient, ClientError, NdjsonTransport, WebSocketTransport};
use openengine_cluster_protocol as current;
use openengine_cluster_server::watch::fixtures as now;
use serde_json::{json, Value};

fn current_backend() -> now::FixtureBackend {
    now::FixtureBackend::new(Arc::new(now::FixtureStore::new(
        current::RunId::new("must-not-observe"),
        Vec::new(),
        8,
    )))
}

fn base_backend() -> base::FixtureBackend {
    base::FixtureBackend::new(Arc::new(base::FixtureStore::new(
        prior_protocol::RunId::new("must-not-observe"),
        Vec::new(),
        8,
    )))
}

fn rejection_details(requested: &str, supported: &str) -> Value {
    json!({"requestedProtocolVersion": requested, "supportedProtocolVersion": supported})
}

fn base_rejected(error: prior_client::ClientError) {
    let prior_client::ClientError::Rpc(error) = error else {
        panic!("base client must stop at initialization: {error}");
    };
    let data = error.data.expect("version error");
    assert_eq!(data.code, "UNSUPPORTED_PROTOCOL_VERSION");
    assert_eq!(
        data.details,
        Some(rejection_details(
            prior_protocol::PROTOCOL_VERSION,
            current::PROTOCOL_VERSION
        ))
    );
}

fn current_rejected(error: ClientError) {
    let ClientError::Rpc(error) = error else {
        panic!("current client must stop at initialization: {error}");
    };
    let data = error.data.expect("version error");
    assert_eq!(data.code, "UNSUPPORTED_PROTOCOL_VERSION");
    assert_eq!(
        data.details,
        Some(rejection_details(
            current::PROTOCOL_VERSION,
            prior_protocol::PROTOCOL_VERSION
        ))
    );
}

#[tokio::test]
async fn actual_main_client_is_refused_at_both_direct_initialization_transports() {
    let (write, read, server) = now::spawn_ndjson(current_backend());
    let transport = prior_client::NdjsonTransport::new(read, write);
    base_rejected(
        prior_client::ClusterClient::new(&transport)
            .initialize()
            .await
            .expect_err("base peer"),
    );
    drop(transport);
    now::await_ndjson_shutdown(server).await;

    let (socket, server) = now::spawn_websocket(current_backend()).await;
    let transport = prior_client::WebSocketTransport::new(socket);
    base_rejected(
        prior_client::ClusterClient::new(&transport)
            .initialize()
            .await
            .expect_err("base peer"),
    );
    drop(transport);
    now::await_websocket_shutdown(server).await;
}

#[tokio::test]
async fn current_client_is_refused_at_both_actual_main_initialization_transports() {
    let (write, read, server) = base::spawn_ndjson(base_backend());
    let transport = NdjsonTransport::new(read, write);
    current_rejected(
        ClusterClient::new(&transport)
            .initialize()
            .await
            .expect_err("base target"),
    );
    drop(transport);
    base::await_ndjson_shutdown(server).await;

    let (socket, server) = base::spawn_websocket(base_backend()).await;
    let transport = WebSocketTransport::new(socket);
    current_rejected(
        ClusterClient::new(&transport)
            .initialize()
            .await
            .expect_err("base target"),
    );
    drop(transport);
    base::await_websocket_shutdown(server).await;
}

#[test]
fn actual_main_discovery_identifiers_require_bidirectional_direct_and_hosted_upgrade() {
    assert_eq!(prior_protocol::PROTOCOL_VERSION, "openengine.cluster/v5");
    assert_eq!(
        prior_protocol::TARGET_DISCOVERY_KIND,
        "zeroshot.native-v2-target/v6"
    );
    assert_eq!(prior_protocol::HOSTED_RUNS_KIND, "zeroshot.hosted-runs/v5");
    assert_ne!(prior_protocol::PROTOCOL_VERSION, current::PROTOCOL_VERSION);
    let old =
        prior_protocol::TargetDiscoveryDocument::direct(prior_protocol::TargetAuthentication::None);
    let new = current::TargetDiscoveryDocument::direct(current::TargetAuthentication::None)
        .with_run_workspaces();
    // Decode using the opposite peer's real discovery reader. Its existing exact-kind gate must
    // refuse before obtaining credentials or requesting any status/list/watch payload.
    let read_by_base: prior_protocol::TargetDiscoveryDocument =
        serde_json::from_value(serde_json::to_value(&new).unwrap()).unwrap();
    let read_by_current: current::TargetDiscoveryDocument =
        serde_json::from_value(serde_json::to_value(old).unwrap()).unwrap();
    assert_ne!(read_by_base.kind, prior_protocol::TARGET_DISCOVERY_KIND);
    assert_ne!(read_by_current.kind, current::TARGET_DISCOVERY_KIND);
    let routes = json!({"list":"/runs", "status":"/runs/{runId}", "watch":"/runs/{runId}/watch", "logs":"/runs/{runId}/logs", "force":"/runs/{runId}/force"});
    let old_hosted: prior_protocol::TargetHostedRunsDiscovery = serde_json::from_value(json!({
        "kind":current::HOSTED_RUNS_KIND, "base_url":"https://target.example", "route_templates":routes,
    })).unwrap();
    let new_hosted: current::TargetHostedRunsDiscovery = serde_json::from_value(json!({
        "kind":prior_protocol::HOSTED_RUNS_KIND, "base_url":"https://target.example", "route_templates":routes,
    })).unwrap();
    assert_ne!(old_hosted.kind, prior_protocol::HOSTED_RUNS_KIND);
    assert_ne!(new_hosted.kind, current::HOSTED_RUNS_KIND);
}

#[test]
fn populated_request_producers_require_the_new_wire_contract() {
    let values: Value = serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/request-values.json"
    ))
    .unwrap();
    let request: current::RunRequest = serde_json::from_value(json!({
        "id":"question", "text":"Approve these exact issues?", "values": values,
        "signals":{"decision":["approved","rejected"]},
        "output":{"kind":"record","fields":{}}, "expiresAt":2000,
    }))
    .unwrap();
    let status: current::RunStatusResult = serde_json::from_value(json!({
        "runId":"root", "title":"Approval", "size":"host", "atCursor":"v2:1",
        "status":{"phase":"suspended", "reason":"request", "node":"approval",
            "createdAt":1000,"request":request,"metadata":{}},
    }))
    .unwrap();
    let direct = serde_json::to_value(&status).unwrap();
    let hosted = serde_json::to_value(current::HostedRunStatusResult::from(status)).unwrap();
    let watch = json!({
        "subscriptionId":"watch", "runId":"root", "title":"Approval", "size":"host",
        "cursor":"v2:1", "status":direct["status"], "recordedAt":1000,
    });
    macro_rules! check {
        ($ty:ident, $value:expr, $pointer:expr) => {{
            let value = $value;
            let same: current::$ty = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(serde_json::to_value(same).unwrap(), value);
            assert!(serde_json::from_value::<prior_protocol::$ty>(value.clone()).is_err());
            let mut legacy = value;
            assert_eq!(legacy.pointer($pointer).unwrap()["values"], values);
            legacy
                .pointer_mut($pointer)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove("values");
            // Removing only the selected values makes the real preceding reader accept it.
            assert!(serde_json::from_value::<prior_protocol::$ty>(legacy).is_ok());
        }};
    }
    check!(RunStatusResult, direct.clone(), "/status/request");
    check!(HostedRunStatusResult, hosted.clone(), "/status/request");
    check!(
        RunListResult,
        json!({"runs":[direct]}),
        "/runs/0/status/request"
    );
    check!(
        HostedRunListResult,
        json!({"runs":[hosted]}),
        "/runs/0/status/request"
    );
    check!(RunWatchEventNotification, watch.clone(), "/status/request");
    check!(HostedRunWatchEventNotification, watch, "/status/request");
    check!(
        InboxShowResult,
        json!({
            "runId":"root", "node":"approval", "createdAt":1000, "request":request,
            "state":"pending",
        }),
        "/request"
    );
    let mut content = serde_json::to_value(request).unwrap();
    content.as_object_mut().unwrap().remove("id");
    content["kind"] = json!("request");
    content["node"] = json!("approval");
    check!(RunVectorContent, content, "");
}
