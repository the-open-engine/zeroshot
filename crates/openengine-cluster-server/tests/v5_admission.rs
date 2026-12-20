use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use async_trait::async_trait;
use openengine_cluster_protocol::{
    ClusterStatus, InitializeParams, InitializeResult, RequestId, RunSubmitParams, RunSubmitResult,
    ServerCapabilities, PROTOCOL_VERSION, UNSUPPORTED_PROTOCOL_VERSION,
};
use openengine_cluster_server::{BackendError, ClusterBackend, ConnectionContext, Dispatcher};
use serde_json::{json, Value};
use tokio::sync::Notify;

struct Backend {
    started: Arc<Notify>,
    release: Arc<Notify>,
    writes: Arc<AtomicUsize>,
}
#[async_trait]
impl ClusterBackend for Backend {
    async fn get(
        &self,
        _: &ConnectionContext,
        _: openengine_cluster_protocol::GetParams,
    ) -> Result<openengine_cluster_protocol::GetResult, BackendError> {
        unreachable!("admission test does not issue get")
    }
    async fn initialize(
        &self,
        _: &ConnectionContext,
        _: InitializeParams,
    ) -> Result<InitializeResult, BackendError> {
        self.started.notify_one();
        self.release.notified().await;
        Ok(InitializeResult::new(
            ServerCapabilities::default(),
            ClusterStatus::empty(),
        ))
    }
    async fn run_submit(
        &self,
        _: &ConnectionContext,
        params: RunSubmitParams,
    ) -> Result<RunSubmitResult, BackendError> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        Ok(RunSubmitResult {
            run_id: params.run_id.clone(),
            current_part_id: params.run_id,
        })
    }
}

#[tokio::test]
async fn first_failed_and_concurrent_writes_cannot_overtake_initialization() {
    for version in [
        "openengine.cluster/v4",
        "openengine.cluster/v5",
        "openengine.cluster/v999",
    ] {
        assert_initialization_admission(version).await;
    }
}

async fn assert_initialization_admission(unsupported_version: &str) {
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let writes = Arc::new(AtomicUsize::new(0));
    let dispatcher = Dispatcher::new(
        Backend {
            started: started.clone(),
            release: release.clone(),
            writes: writes.clone(),
        },
        ConnectionContext::default(),
    );
    let refuse = |response: String| {
        let value: Value = serde_json::from_str(&response).unwrap();
        assert_eq!(value["error"]["data"]["code"], UNSUPPORTED_PROTOCOL_VERSION);
        assert!(
            value["error"]["message"]
                .as_str()
                .unwrap()
                .contains(PROTOCOL_VERSION)
        );
    };
    refuse(
        dispatcher
            .dispatch_decoded(RequestId::Integer(1), "run/submit", json!({}))
            .await,
    );
    let old: Value = serde_json::from_str(
        &dispatcher
            .dispatch_decoded(
                RequestId::Integer(2),
                "initialize",
                json!({"protocolVersion":unsupported_version}),
            )
            .await,
    )
    .unwrap();
    assert_eq!(old["error"]["data"]["code"], UNSUPPORTED_PROTOCOL_VERSION);
    refuse(
        dispatcher
            .dispatch_decoded(RequestId::Integer(3), "run/resume", json!({}))
            .await,
    );
    let initializing = tokio::spawn({
        let dispatcher = dispatcher.clone();
        async move {
            dispatcher
                .dispatch_decoded(
                    RequestId::Integer(4),
                    "initialize",
                    json!({"protocolVersion":PROTOCOL_VERSION}),
                )
                .await
        }
    });
    started.notified().await;
    refuse(
        dispatcher
            .dispatch_decoded(RequestId::Integer(5), "run/submit", json!({}))
            .await,
    );
    assert_eq!(writes.load(Ordering::SeqCst), 0);
    release.notify_one();
    let initialized: Value = serde_json::from_str(&initializing.await.unwrap()).unwrap();
    assert_eq!(initialized["result"]["protocolVersion"], PROTOCOL_VERSION);
    let invalid: Value = serde_json::from_str(
        &dispatcher
            .dispatch_decoded(RequestId::Integer(6), "run/submit", json!({}))
            .await,
    )
    .unwrap();
    assert_eq!(invalid["error"]["code"], -32602);
    for from in [
        json!({"kind":"answer","signals":{},"output":false}),
        json!({"kind":"expiry"}),
    ] {
        let invalid: Value = serde_json::from_str(
            &dispatcher
                .dispatch_decoded(
                    RequestId::Integer(7),
                    "run/resume",
                    json!({"runId":"original-run","from":from}),
                )
                .await,
        )
        .unwrap();
        assert_eq!(invalid["error"]["code"], -32602);
    }
    // A failed renegotiation revokes the previously admitted session as well.
    dispatcher
        .dispatch_decoded(
            RequestId::Integer(8),
            "initialize",
            json!({"protocolVersion":unsupported_version}),
        )
        .await;
    refuse(
        dispatcher
            .dispatch_decoded(RequestId::Integer(9), "run/submit", json!({}))
            .await,
    );
    assert_eq!(writes.load(Ordering::SeqCst), 0);
}
