use std::collections::BTreeMap;
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::path::Path;
#[cfg(target_os = "linux")]
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use openengine_cluster_protocol::{NodeName, RunId, TokenCount, WorkerOutcome, WorkerRef};
use serde_json::{Value, json};
use tokio::sync::Notify;

use super::*;
use crate::execution::{SessionScope, process::HostedProcessPool};
use crate::native_v2_contract::{
    self, DeclaredConnections, NodeInvocation, NodeRuntimeBinding, TokenUsageDelta,
};
use crate::native_v2_runner::{ResolvedEnvironment, remote_node_handle};
use crate::worker_catalog::{self, ReasoningEffort};

pub(super) fn request(run: &str, execution: u64) -> NodeRunRequest {
    let binding = NodeRuntimeBinding::Agent {
        lane: None,
        model: worker_catalog::ModelId::new("gpt-5.6").assert_value(),
        effort: Some(ReasoningEffort::Max),
        harness_config: None,
        context_window: None,
        max_tokens: None,
        session_scope: SessionScope::Execution,
        connections: DeclaredConnections::empty(),
    };
    let environment = ResolvedEnvironment::exact(&binding, BTreeMap::new()).assert_value();
    NodeRunRequest {
        delivery_state: None,
        dispatch: Default::default(),
        invocation: NodeInvocation {
            reference: ExecutionRef {
                origin_run_id: None,
                public_run_id: None,
                run_id: RunId::new(run),
                node: NodeName::new("worker").assert_value(),
                node_instance: native_v2_contract::NodeInstanceId::new(execution).assert_value(),
                execution: native_v2_contract::ExecutionId::new(execution).assert_value(),
            },
            worker: WorkerRef::new("agent.worker@1").assert_value(),
            instructions: Some(
                openengine_cluster_protocol::NodeInstructions::new("Exercise the capsule node.")
                    .assert_value(),
            ),
            input: Value::Null,
            binding: binding.clone(),
        },
        environment,
    }
}

#[derive(Default)]
struct TestRunner {
    requests: StdMutex<Vec<NodeRunRequest>>,
    proceed: Arc<Notify>,
    started: Arc<Notify>,
    cleaned: Arc<AtomicBool>,
}

#[async_trait]
impl NodeRunner for TestRunner {
    async fn start(&self, request: NodeRunRequest) -> Result<NodeHandle, NodeRunnerError> {
        self.requests.lock().assert_value().push(request.clone());
        let delivery_state = request.delivery_state;
        let reference = request.invocation.reference;
        let (handle, mut bridge) = remote_node_handle(reference.clone());
        let proceed = self.proceed.clone();
        let started = self.started.clone();
        let cleaned = self.cleaned.clone();
        tokio::spawn(async move {
            started.notify_one();
            enum Result {
                Complete,
                Cancel,
            }
            let result = tokio::select! {
                () = proceed.notified() => Result::Complete,
                () = bridge.cancelled() => Result::Cancel,
            };
            match result {
                Result::Complete => {
                    bridge
                        .emit_at(
                            LiveOutput::new(LiveOutputStream::Output, "working").assert_value(),
                            UnixTimestampMillis::new(1_234_567).assert_value(),
                        )
                        .await
                        .assert_value();
                    bridge
                        .record_token_usage(Some(TokenUsageDelta {
                            input_tokens: TokenCount::new(31).assert_value(),
                            output_tokens: TokenCount::new(7).assert_value(),
                            cache_read_input_tokens: Some(TokenCount::new(20).assert_value()),
                            cache_creation_input_tokens: None,
                        }))
                        .await
                        .assert_value();
                    if let Some(state) = delivery_state {
                        bridge
                            .record_delivery_progress(
                                crate::native_v2_runner::test_support::delivery_progress(),
                            )
                            .await
                            .assert_value();
                        bridge.checkpoint_delivery_state(state).await.assert_value();
                    }
                    bridge.finish(Ok(NodeCompletion {
                        reference,
                        outcome: WorkerOutcome::Verified {
                            output: json!({"answer": 42}),
                            artifacts: Vec::new(),
                        },
                    }));
                }
                Result::Cancel => {
                    cleaned.store(true, Ordering::SeqCst);
                    bridge.finish(Err(NodeRunnerError::Cancelled));
                }
            }
        });
        Ok(handle)
    }

    async fn close_run(&self, _run_id: &RunId) {}
}

#[tokio::test]
async fn proxy_preserves_durable_live_and_normalized_completion() {
    let local = Arc::new(TestRunner::default());
    let endpoint = Arc::new(NativeCapsuleNodeEndpoint::new(local.clone()));
    let proxy = RemoteCapsuleNodeRunner::new(endpoint);
    let mut visit = request("roundtrip", 1);
    visit.dispatch = crate::native_v2_runner::NodeDispatchMetadata {
        attempt: 2,
        iteration: 3,
    };
    let mut handle = proxy.start(visit.clone()).await.assert_value();
    let mut durable = handle.take_initial_output().assert_value();
    let mut live = handle.attach();
    local.proceed.notify_one();

    let (durable_output, timestamp) = match durable.recv().await.assert_value() {
        DurableNodeEvent::Output { output, timestamp } => (output, timestamp),
        DurableNodeEvent::DeliveryState(_) | DurableNodeEvent::DeliveryProgress(_) => {
            panic!("unexpected delivery facts")
        }
        DurableNodeEvent::TokenUsage(_) => None.assert_value(),
    };
    let live_output = live.recv().await.assert_value();
    assert_eq!(durable_output.text, "working");
    assert_eq!(live_output, durable_output);
    assert_eq!(timestamp.get(), 1_234_567);
    let usage = durable.recv_usage().await.assert_value().assert_value();
    assert_eq!(usage.input_tokens.get(), 31);
    assert_eq!(usage.output_tokens.get(), 7);
    assert_eq!(usage.cache_read_input_tokens.assert_value().get(), 20);
    assert!(usage.cache_creation_input_tokens.is_none());
    let completion = handle.completion().await.assert_value();
    let received = local.requests.lock().assert_value();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].dispatch, visit.dispatch);
    assert_eq!(received[0].invocation, visit.invocation);
    assert_eq!(
        completion.reference.execution,
        native_v2_contract::ExecutionId::new(1).assert_value()
    );
    assert!(matches!(
        completion.outcome,
        WorkerOutcome::Verified { output, .. } if output == json!({"answer": 42})
    ));
}

#[tokio::test]
async fn close_run_waits_for_remote_cleanup_acknowledgement() {
    let local = Arc::new(TestRunner::default());
    let endpoint = Arc::new(NativeCapsuleNodeEndpoint::new(local.clone()));
    let proxy = RemoteCapsuleNodeRunner::new(endpoint);
    let mut handle = proxy.start(request("close", 1)).await.assert_value();
    local.started.notified().await;

    proxy.close_run(&RunId::new("close")).await;

    assert!(local.cleaned.load(Ordering::SeqCst));
    assert_eq!(
        handle.completion().await.assert_error(),
        NodeRunnerError::Cancelled
    );
}

#[tokio::test]
async fn connection_loss_is_terminal_and_cleans_capsule_execution() {
    let local = Arc::new(TestRunner::default());
    let endpoint = Arc::new(NativeCapsuleNodeEndpoint::new(local.clone()));
    let proxy = RemoteCapsuleNodeRunner::new(endpoint.clone());
    let mut loss = proxy.connection_loss();
    let mut handle = proxy.start(request("lost", 1)).await.assert_value();
    local.started.notified().await;

    endpoint.disconnect().await;

    loss.changed().await.assert_value();
    assert!(*loss.borrow());
    assert!(local.cleaned.load(Ordering::SeqCst));
    assert_eq!(
        handle.completion().await.assert_error(),
        NodeRunnerError::ConnectionLost
    );
    assert!(matches!(
        proxy.start(request("lost", 2)).await,
        Err(NodeRunnerError::ConnectionLost)
    ));
}

#[derive(Clone)]
struct BrokenChannel {
    loss: watch::Sender<bool>,
}

impl BrokenChannel {
    fn new() -> Self {
        let (loss, _) = watch::channel(false);
        Self { loss }
    }
}

#[async_trait]
impl CapsuleNodeChannel for BrokenChannel {
    async fn start(
        &self,
        _request: NodeRunRequest,
    ) -> Result<CapsuleExecutionStream, CapsuleConnectionError> {
        let (events, receiver) = mpsc::channel(1);
        drop(events);
        Ok(CapsuleExecutionStream::from_receiver(receiver))
    }

    async fn cancel(&self, _reference: &ExecutionRef) -> Result<(), CapsuleConnectionError> {
        Ok(())
    }

    async fn close_run(&self, _run_id: &RunId) -> Result<(), CapsuleConnectionError> {
        Ok(())
    }

    fn connection_loss(&self) -> watch::Receiver<bool> {
        self.loss.subscribe()
    }
}

#[tokio::test]
async fn premature_execution_stream_close_is_connection_loss_without_retry() {
    let proxy = RemoteCapsuleNodeRunner::new(Arc::new(BrokenChannel::new()));
    let mut loss = proxy.connection_loss();
    let mut handle = proxy.start(request("stream-close", 1)).await.assert_value();
    assert_eq!(
        handle.completion().await.assert_error(),
        NodeRunnerError::ConnectionLost
    );
    loss.changed().await.assert_value();
    assert!(*loss.borrow_and_update());
    assert!(!loss.has_changed().assert_value());
}

#[derive(Clone)]
struct StartLostChannel {
    loss: watch::Sender<bool>,
}

impl StartLostChannel {
    fn new() -> Self {
        let (loss, _) = watch::channel(false);
        Self { loss }
    }
}

#[async_trait]
impl CapsuleNodeChannel for StartLostChannel {
    async fn start(
        &self,
        _request: NodeRunRequest,
    ) -> Result<CapsuleExecutionStream, CapsuleConnectionError> {
        Err(CapsuleConnectionError::Lost)
    }

    async fn cancel(&self, _reference: &ExecutionRef) -> Result<(), CapsuleConnectionError> {
        Ok(())
    }

    async fn close_run(&self, _run_id: &RunId) -> Result<(), CapsuleConnectionError> {
        Ok(())
    }

    fn connection_loss(&self) -> watch::Receiver<bool> {
        self.loss.subscribe()
    }
}

#[tokio::test]
async fn start_loss_promotes_the_runner_loss_signal() {
    let proxy = RemoteCapsuleNodeRunner::new(Arc::new(StartLostChannel::new()));
    let loss = proxy.connection_loss();

    let mut handle = proxy.start(request("start-lost", 1)).await.assert_value();
    assert_eq!(
        handle.completion().await,
        Err(NodeRunnerError::ConnectionLost)
    );
    assert!(*loss.borrow());
}

#[derive(Clone)]
struct HangingControlChannel {
    loss: watch::Sender<bool>,
    streams: Arc<StdMutex<Vec<mpsc::Sender<CapsuleNodeEvent>>>>,
    ready: Arc<Notify>,
}

impl HangingControlChannel {
    fn new() -> Self {
        let (loss, _) = watch::channel(false);
        Self {
            loss,
            streams: Arc::new(StdMutex::new(Vec::new())),
            ready: Arc::default(),
        }
    }
}

#[async_trait]
impl CapsuleNodeChannel for HangingControlChannel {
    async fn start(
        &self,
        _request: NodeRunRequest,
    ) -> Result<CapsuleExecutionStream, CapsuleConnectionError> {
        let (events, receiver) = mpsc::channel(1);
        self.streams.lock().assert_value().push(events);
        self.ready.notify_one();
        Ok(CapsuleExecutionStream::from_receiver(receiver))
    }

    async fn cancel(&self, _reference: &ExecutionRef) -> Result<(), CapsuleConnectionError> {
        std::future::pending().await
    }

    async fn close_run(&self, _run_id: &RunId) -> Result<(), CapsuleConnectionError> {
        std::future::pending().await
    }

    fn connection_loss(&self) -> watch::Receiver<bool> {
        self.loss.subscribe()
    }
}

fn hanging_proxy() -> (RemoteCapsuleNodeRunner, Arc<Notify>) {
    let channel = Arc::new(HangingControlChannel::new());
    let ready = channel.ready.clone();
    let proxy = RemoteCapsuleNodeRunner::new(channel)
        .with_control_timeout(Duration::from_millis(20))
        .with_close_timeout(Duration::from_millis(20));
    (proxy, ready)
}

#[tokio::test]
async fn hanging_cancel_is_bounded_and_promotes_loss() {
    let (proxy, ready) = hanging_proxy();
    let loss = proxy.connection_loss();
    let mut handle = proxy.start(request("cancel-hangs", 1)).await.assert_value();

    ready.notified().await;
    handle.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), handle.completion())
        .await
        .assert_value_with("hanging cancel must be bounded");

    assert_eq!(result, Err(NodeRunnerError::ConnectionLost));
    assert!(*loss.borrow());
}

#[tokio::test]
async fn hanging_close_is_bounded_and_promotes_loss() {
    let (proxy, ready) = hanging_proxy();
    let loss = proxy.connection_loss();
    let mut handle = proxy.start(request("close-hangs", 1)).await.assert_value();
    ready.notified().await;

    tokio::time::timeout(
        Duration::from_secs(1),
        proxy.close_run(&RunId::new("close-hangs")),
    )
    .await
    .assert_value_with("hanging close must be bounded");

    assert!(*loss.borrow());
    assert_eq!(
        handle.completion().await,
        Err(NodeRunnerError::ConnectionLost)
    );
}

#[test]
fn boundary_contract_capsule_wire_mappings_preserve_streams_and_failure_classification() {
    for (wire, live) in [
        (CapsuleOutputStream::Output, LiveOutputStream::Output),
        (CapsuleOutputStream::Error, LiveOutputStream::Error),
        (CapsuleOutputStream::System, LiveOutputStream::System),
    ] {
        let output = CapsuleOutput {
            stream: wire,
            text: "detail".to_owned(),
            diagnostic: None,
        };
        let mapped = output.clone().into_live().assert_value();
        assert_eq!(mapped.stream, live);
        assert_eq!(CapsuleOutput::from(mapped), output);
    }

    for (failure, error) in [
        (
            CapsuleNodeFailure::CleanupUnconfirmed,
            NodeRunnerError::CleanupUnconfirmed,
        ),
        (CapsuleNodeFailure::Cancelled, NodeRunnerError::Cancelled),
        (
            CapsuleNodeFailure::SessionLost,
            NodeRunnerError::SessionLost,
        ),
        (CapsuleNodeFailure::RunClosed, NodeRunnerError::RunClosed),
        (
            CapsuleNodeFailure::ExecutionActive,
            NodeRunnerError::ExecutionActive,
        ),
        (CapsuleNodeFailure::ExecutionFailed, NodeRunnerError::Driver),
    ] {
        assert_eq!(CapsuleNodeFailure::from_runner(&error), failure);
        assert_eq!(failure.into_runner(), error);
    }
    assert_eq!(
        CapsuleNodeFailure::from_runner(&NodeRunnerError::DriverDetail("safe".to_owned())),
        CapsuleNodeFailure::ExecutionFailed
    );
    assert_eq!(
        CapsuleNodeFailure::from_runner(&NodeRunnerError::InvalidRole),
        CapsuleNodeFailure::ExecutionFailed
    );
}

#[tokio::test]
async fn coverage_contract_signal_wait_handles_initial_delivery_change_and_sender_loss() {
    let (_sender, mut already_set) = watch::channel(true);
    wait_for_signal(&mut already_set).await;

    let (sender, mut changed) = watch::channel(false);
    sender.send_replace(true);
    wait_for_signal(&mut changed).await;

    let (sender, mut closed) = watch::channel(false);
    drop(sender);
    wait_for_signal(&mut closed).await;
}

#[test]
#[cfg(target_os = "linux")]
fn coverage_contract_filesystem_boundary_rejects_nul_paths_before_mutating_them() {
    let error = set_directory_boundary(Path::new("invalid\0path"), 0o700, 1, 1).assert_error();
    assert!(matches!(error, CapsuleFilesystemError::InvalidLayout));
}

#[test]
#[cfg(target_os = "linux")]
fn coverage_contract_capsule_layout_rejects_aliases_and_applies_an_owned_directory_boundary() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().assert_value();
    let invalid = prepare_capsule_filesystem(CapsuleFilesystemSpec {
        workspace: root.path(),
        runtime_home: root.path(),
        process_pool: HostedProcessPool::new(10_002, 10_002, 20_000).assert_value(),
    });
    assert!(matches!(
        invalid,
        Err(CapsuleFilesystemError::InvalidLayout)
    ));

    let owned = root.path().join("owned");
    fs::create_dir(&owned).assert_value();
    // SAFETY: these calls only inspect this process's effective identity.
    let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
    set_directory_boundary(&owned, 0o711, uid, gid).assert_value();
    assert_eq!(
        fs::metadata(&owned).assert_value().permissions().mode() & 0o777,
        0o711
    );
}

#[tokio::test]
async fn boundary_contract_bounded_execution_stream_drains_live_then_terminal_events_exactly_once()
{
    let (events, receiver) = mpsc::channel(1);
    let (terminal, terminal_receiver) = oneshot::channel();
    let mut stream = CapsuleExecutionStream::from_bounded_receiver(receiver, terminal_receiver);
    events
        .send(CapsuleNodeEvent::TokenUsage { usage: None })
        .await
        .assert_value();
    drop(events);
    terminal
        .send(vec![CapsuleNodeEvent::Failed {
            failure: CapsuleNodeFailure::SessionLost,
        }])
        .assert_value();

    assert!(matches!(
        stream.recv().await,
        Some(CapsuleNodeEvent::TokenUsage { usage: None })
    ));
    assert!(matches!(
        stream.recv().await,
        Some(CapsuleNodeEvent::Failed {
            failure: CapsuleNodeFailure::SessionLost
        })
    ));
    assert!(stream.recv().await.is_none());

    let (events, receiver) = mpsc::channel(1);
    drop(events);
    let (terminal, terminal_receiver) = oneshot::channel();
    drop(terminal);
    let mut stream = CapsuleExecutionStream::from_bounded_receiver(receiver, terminal_receiver);
    assert!(stream.recv().await.is_none());
}

#[test]
fn boundary_contract_filesystem_layout_helpers_reject_overlap_and_unsafe_entry_types() {
    let root = tempfile::tempdir().assert_value();
    let child = root.path().join("child");
    assert!(paths_overlap(root.path(), &child));
    assert!(paths_overlap(&child, root.path()));
    assert!(!paths_overlap(
        &root.path().join("left"),
        &root.path().join("right")
    ));

    prepare_directory(&child).assert_value();
    prepare_directory(&child).assert_value();

    let file = root.path().join("file");
    fs::write(&file, b"not a directory").assert_value();
    assert!(matches!(
        prepare_directory(&file),
        Err(CapsuleFilesystemError::InvalidLayout)
    ));
    assert!(matches!(
        prepare_directory(&root.path().join("missing/child")),
        Err(CapsuleFilesystemError::Prepare(_))
    ));

    #[cfg(unix)]
    {
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&child, &link).assert_value();
        assert!(matches!(
            prepare_directory(&link),
            Err(CapsuleFilesystemError::InvalidLayout)
        ));
    }
}

static TEMP_ID: AtomicU64 = AtomicU64::new(1);

#[path = "tests/backpressure.rs"]
mod backpressure;
#[path = "tests/filesystem.rs"]
mod filesystem;
#[path = "tests/start_close.rs"]
mod start_close;

use openengine_cluster_testkit::assertions::{AssertValue, AssertError};

#[tokio::test]
async fn private_capsule_roundtrip_preserves_delivery_progress_and_checkpoint_without_live_output()
{
    let local = Arc::new(TestRunner::default());
    let endpoint = Arc::new(NativeCapsuleNodeEndpoint::new(local.clone()));
    let proxy = RemoteCapsuleNodeRunner::new(endpoint);
    let state = crate::native_v2_runner::test_support::delivery_checkpoint(
        json!({"github":[], "replies":[]}),
        1,
    );
    let mut visit = request("delivery-receipts", 1);
    visit.delivery_state = Some(state.clone());
    let mut handle = proxy.start(visit).await.assert_value();
    let mut durable = handle.take_initial_output().assert_value();
    let mut live = handle.attach();
    local.proceed.notify_one();
    assert!(matches!(
        durable.recv().await.assert_value(),
        DurableNodeEvent::Output { .. }
    ));
    assert!(matches!(
        durable.recv().await.assert_value(),
        DurableNodeEvent::TokenUsage(_)
    ));
    assert_eq!(
        durable.recv().await.assert_value(),
        DurableNodeEvent::DeliveryProgress(
            crate::native_v2_runner::test_support::delivery_progress()
        )
    );
    assert_eq!(
        durable.recv().await.assert_value(),
        DurableNodeEvent::DeliveryState(state.clone())
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(20), handle.completion())
            .await
            .is_err(),
        "capsule delivery must wait for durable host acknowledgement"
    );
    durable
        .acknowledge_delivery_state(state.generation.get())
        .unwrap();
    handle.completion().await.assert_value();
    assert_eq!(
        local.requests.lock().assert_value()[0].delivery_state,
        Some(state)
    );
    assert_eq!(live.recv().await.assert_value().text, "working");
    assert!(live.recv().await.is_err());
}

#[path = "tests/provider_rejections.rs"]
mod provider_rejections;
