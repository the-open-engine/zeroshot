#[path = "support/mod.rs"]
pub mod support;

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use async_trait::async_trait;
use openengine_cluster_client::{ClusterClient, ClientError, InProcessTransport};
use openengine_cluster_protocol::{
    ApplyParams, ClusterStatus, GetParams, GetResult, InitializeParams, InitializeResult,
    PlanParams, ServerCapabilities, INTERNAL_ERROR_CODE, UNSUPPORTED_PROTOCOL_VERSION,
};
use openengine_cluster_server::{BackendError, ClusterBackend, ConnectionContext, Dispatcher};
use serde_json::json;
use serde_json::Value;
use support::{AssertAt, AssertValue, RecordingTransport};
use tokio::sync::Notify;

struct ReinitializingBackend {
    calls: AtomicUsize,
    started: Notify,
    release: Notify,
    fail: AtomicBool,
}

#[async_trait]
impl ClusterBackend for ReinitializingBackend {
    async fn initialize(
        &self,
        _: &ConnectionContext,
        _: InitializeParams,
    ) -> Result<InitializeResult, BackendError> {
        if self.calls.fetch_add(1, Ordering::SeqCst) > 0 {
            self.started.notify_one();
            self.release.notified().await;
        }
        if self.fail.load(Ordering::SeqCst) {
            return Err(BackendError::new(
                INTERNAL_ERROR_CODE,
                "fixture initialization failure",
            ));
        }
        Ok(InitializeResult::new(
            ServerCapabilities::default(),
            ClusterStatus::empty(),
        ))
    }

    async fn get(&self, _: &ConnectionContext, _: GetParams) -> Result<GetResult, BackendError> {
        Ok(GetResult::empty())
    }
}

#[tokio::test]
async fn compatible_reinitialization_keeps_shared_clients_admitted_until_a_failure() {
    for fail in [false, true] {
        let backend = Arc::new(ReinitializingBackend {
            calls: AtomicUsize::new(0),
            started: Notify::new(),
            release: Notify::new(),
            fail: AtomicBool::new(false),
        });
        let transport = InProcessTransport::new(Dispatcher::from_shared(
            backend.clone(),
            ConnectionContext::default(),
        ));
        let first = ClusterClient::new(&transport);
        let second = ClusterClient::new(&transport);
        first.get(GetParams::default()).await.assert_value();
        backend.fail.store(fail, Ordering::SeqCst);
        let during = async {
            backend.started.notified().await;
            let result = first.get(GetParams::default()).await;
            backend.release.notify_one();
            result.assert_value();
        };
        let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            tokio::join!(second.initialize(), during)
        })
        .await
        .assert_value();
        assert_eq!(result.is_err(), fail);
        let after = first.get(GetParams::default()).await;
        if fail {
            let error = after.unwrap_err();
            assert!(matches!(
                error,
                ClientError::Rpc(error)
                    if error.data.as_ref().is_some_and(|data|
                        data.code == UNSUPPORTED_PROTOCOL_VERSION)
            ));
        } else {
            after.assert_value();
        }
        assert_eq!(backend.calls.load(Ordering::SeqCst), 2);
    }
}

fn response(method: &str) -> Value {
    [
        ("plan", json!({"ok":false,"diagnostics":[]})),
        ("apply", json!({
            "generation":null,"runId":null,"phase":"empty","deduped":false,
            "diff":{"added":["worker"],"removed":[],"changed":[]}
        })),
        ("get", json!({
            "spec":null,
            "status":{"phase":"empty","observedGeneration":null,"currentRunId":null,"atCursor":null},
            "atCursor":null
        })),
    ]
    .into_iter()
    .find_map(|(candidate, value)| (candidate == method).then_some(value))
    .assert_value_with("expected a known client method")
}

fn graph() -> openengine_cluster_protocol::GraphSpec {
    serde_json::from_str(include_str!(
        "../../../protocol/openengine-cluster/v1/fixtures/graph/positive/single-worker.json"
    ))
    .assert_value()
}

#[tokio::test]
async fn typed_admission_calls_use_named_plan_apply_and_get_methods() {
    let transport = RecordingTransport::new(response);
    let client = ClusterClient::new(transport.clone());
    assert!(
        !client
            .plan(PlanParams { graph: graph() })
            .await
            .assert_value()
            .ok
    );
    assert_eq!(
        client
            .apply(ApplyParams {
                graph: graph(),
                input: None,
                dry_run: true,
                if_generation: None,
                idempotency_key: None,
            })
            .await
            .assert_value()
            .diff
            .assert_value()
            .added
            .assert_at(0)
            .as_str(),
        "worker"
    );
    assert!(
        client
            .get(GetParams::default())
            .await
            .assert_value()
            .spec
            .is_none()
    );
    assert_eq!(transport.methods().await, ["plan", "apply", "get"]);
}
