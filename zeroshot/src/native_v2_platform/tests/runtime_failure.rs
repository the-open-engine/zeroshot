use super::*;

use std::sync::atomic::AtomicBool;

use openengine_cluster_protocol::Cursor;
use openengine_cluster_testkit::assertions::AssertAt;
use crate::v2_run_ledger::{AppendResult, SnapshotAndTail};
use crate::native_v2_target_authority::{OperatorDiagnosticOutput, OperatorDiagnosticStore};

#[path = "runtime_failure/public_status.rs"]
mod public_status;

const RETAINED_OUTPUT: &str = "retained before storage failure";
const UNPERSISTED_OUTPUT: &str = "output rejected by storage";

#[derive(Clone, Copy)]
enum FailurePoint {
    Output,
    OutputWithoutSpaceMeasurement,
    Completion,
    CompletionPanic,
    PeerCompletionPanic,
}

struct FaultLedger {
    inner: Arc<FakeRunLedger>,
    point: FailurePoint,
    permanent: bool,
    lose_reads: bool,
    armed: AtomicBool,
    triggered: AtomicBool,
    peer: Option<Arc<PeerPanicGate>>,
    reads: LedgerGate,
    force_write: LedgerGate,
    terminal_write: LedgerGate,
}

impl FaultLedger {
    fn new(
        inner: Arc<FakeRunLedger>,
        point: FailurePoint,
        permanent: bool,
        lose_reads: bool,
    ) -> Self {
        Self {
            inner,
            point,
            permanent,
            lose_reads,
            armed: AtomicBool::new(false),
            triggered: AtomicBool::new(false),
            peer: None,
            reads: LedgerGate::default(),
            force_write: LedgerGate::default(),
            terminal_write: LedgerGate::default(),
        }
    }

    fn read_available(&self) -> Result<(), RunLedgerError> {
        if self.lose_reads && self.triggered.load(Ordering::SeqCst) {
            Err(sqlite_failure(self.point))
        } else {
            Ok(())
        }
    }

    fn matches(&self, events: &[RunEvent]) -> bool {
        events.iter().any(|event| match self.point {
            FailurePoint::Output | FailurePoint::OutputWithoutSpaceMeasurement => {
                matches!(event, RunEvent::SafeLog { .. })
            }
            FailurePoint::Completion | FailurePoint::CompletionPanic => {
                matches!(event, RunEvent::NodeCompleted { .. })
            }
            FailurePoint::PeerCompletionPanic => matches!(
                event, RunEvent::NodeCompleted { completion }
                    if completion.reference.node.as_str() == "left"
            ),
        })
    }
}

struct LedgerGate {
    held: watch::Sender<bool>,
    entered: tokio::sync::Notify,
    attempts: AtomicUsize,
}

impl Default for LedgerGate {
    fn default() -> Self {
        Self {
            held: watch::channel(false).0,
            entered: tokio::sync::Notify::new(),
            attempts: AtomicUsize::new(0),
        }
    }
}

impl LedgerGate {
    fn hold(&self, held: bool) {
        self.held.send_replace(held);
    }

    async fn wait(&self) {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        let mut held = self.held.subscribe();
        while *held.borrow_and_update() {
            self.entered.notify_one();
            if held.changed().await.is_err() {
                break;
            }
        }
    }
}

fn sqlite_failure(point: FailurePoint) -> RunLedgerError {
    RunLedgerError::SqliteStorage(crate::v2_run_ledger::SqliteStorageError {
        code: rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
        system_error: None,
        available_bytes: (!matches!(point, FailurePoint::OutputWithoutSpaceMeasurement))
            .then_some(0),
    })
}

#[async_trait]
impl RunLedger for FaultLedger {
    async fn create_or_get(&self, request: CreateRun) -> Result<CreateRunOutcome, RunLedgerError> {
        self.inner.create_or_get(request).await
    }

    async fn get(&self, run_id: &RunId) -> Result<Option<StoredRun>, RunLedgerError> {
        self.reads.wait().await;
        self.read_available()?;
        self.inner.get(run_id).await
    }

    async fn get_by_submission_key(
        &self,
        key: &IdempotencyKey,
    ) -> Result<Option<StoredRun>, RunLedgerError> {
        self.reads.wait().await;
        self.read_available()?;
        self.inner.get_by_submission_key(key).await
    }

    async fn list(&self) -> Result<Vec<RunSummary>, RunLedgerError> {
        self.reads.wait().await;
        self.read_available()?;
        self.inner.list().await
    }

    async fn append(
        &self,
        run_id: &RunId,
        events: Vec<RunEvent>,
    ) -> Result<AppendResult, RunLedgerError> {
        if events
            .iter()
            .any(|event| matches!(event, RunEvent::Terminal { .. }))
        {
            self.terminal_write.wait().await;
        }
        if let Some(peer) = &self.peer {
            if events.iter().any(|event| {
                matches!(
                    event, RunEvent::SafeLog { line, .. } if line.as_str() == HELD_PEER_OUTPUT
                )
            }) {
                peer.output_started.notify_one();
                peer.release_output.notified().await;
            }
        }
        if self.permanent && self.triggered.load(Ordering::SeqCst) {
            return Err(sqlite_failure(self.point));
        }
        if self.armed.load(Ordering::SeqCst)
            && self.matches(&events)
            && !self.triggered.swap(true, Ordering::SeqCst)
        {
            assert!(
                !matches!(
                    self.point,
                    FailurePoint::CompletionPanic | FailurePoint::PeerCompletionPanic
                ),
                "synthetic private panic payload"
            );
            return Err(sqlite_failure(self.point));
        }
        self.inner.append(run_id, events).await
    }

    async fn request_force_stop(&self, run_id: &RunId) -> Result<AppendResult, RunLedgerError> {
        self.force_write.wait().await;
        if self.permanent && self.triggered.load(Ordering::SeqCst) {
            return Err(sqlite_failure(self.point));
        }
        self.inner.request_force_stop(run_id).await
    }

    async fn request_suspend(&self, run_id: &RunId) -> Result<AppendResult, RunLedgerError> {
        self.inner.request_suspend(run_id).await
    }

    async fn vector_cursor(
        &self,
        run_id: &RunId,
        id: &openengine_cluster_protocol::VectorId,
    ) -> Result<Cursor, RunLedgerError> {
        self.reads.wait().await;
        self.read_available()?;
        self.inner.vector_cursor(run_id, id).await
    }

    async fn snapshot_and_tail(
        &self,
        run_id: &RunId,
        after: Option<&Cursor>,
    ) -> Result<SnapshotAndTail, RunLedgerError> {
        self.reads.wait().await;
        self.read_available()?;
        self.inner.snapshot_and_tail(run_id, after).await
    }
}

struct FaultDriver {
    point: FailurePoint,
    starts: AtomicUsize,
    release: watch::Sender<bool>,
    cancelled: AtomicBool,
    completed: AtomicBool,
}

impl FaultDriver {
    fn new(point: FailurePoint) -> Self {
        let (release, _) = watch::channel(false);
        Self {
            point,
            starts: AtomicUsize::new(0),
            release,
            cancelled: AtomicBool::new(false),
            completed: AtomicBool::new(false),
        }
    }
}

#[async_trait]
impl NodeDriver for FaultDriver {
    async fn run(
        &self,
        invocation: DriverInvocation,
        mut control: DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        control
            .emit(LiveOutput::new(LiveOutputStream::Output, RETAINED_OUTPUT)?)
            .await?;
        let mut release = self.release.subscribe();
        while !*release.borrow_and_update() {
            tokio::select! {
                changed = release.changed() => {
                    changed.map_err(|_| NodeRunnerError::Driver)?;
                }
                () = control.cancelled() => {
                    self.cancelled.store(true, Ordering::SeqCst);
                    return Err(NodeRunnerError::Cancelled);
                }
            }
        }
        if matches!(
            self.point,
            FailurePoint::Output | FailurePoint::OutputWithoutSpaceMeasurement
        ) {
            control
                .emit(LiveOutput::new(
                    LiveOutputStream::Output,
                    UNPERSISTED_OUTPUT,
                )?)
                .await?;
            // No additional output or natural completion can reveal the bridge error.
            control.cancelled().await;
            self.cancelled.store(true, Ordering::SeqCst);
            Err(NodeRunnerError::Cancelled)
        } else {
            self.completed.store(true, Ordering::SeqCst);
            Ok(fake_worker_outcome(&invocation))
        }
    }
}

struct FailureHarness {
    diagnostic_receiver: std::sync::Mutex<
        tokio::sync::broadcast::Receiver<openengine_cluster_protocol::TargetOperatorDiagnostic>,
    >,
    controller: NativeV2PlatformController,
    ledger: Arc<FaultLedger>,
    driver: Arc<FaultDriver>,
    cleanup: Arc<FakeCleanup>,
    before: RunStatusResult,
}

struct FailureSetup {
    point: FailurePoint,
    permanent: bool,
    lose_reads: bool,
    report: Option<Arc<crate::native_v2_portable_controller::process::LocalRuntimeFailureReport>>,
    public_root: Option<RunId>,
}

impl FailureHarness {
    async fn new(point: FailurePoint, permanent: bool, lose_reads: bool) -> Self {
        Self::with_report(point, permanent, lose_reads, None).await
    }

    async fn with_report(
        point: FailurePoint,
        permanent: bool,
        lose_reads: bool,
        report: Option<
            Arc<crate::native_v2_portable_controller::process::LocalRuntimeFailureReport>,
        >,
    ) -> Self {
        Self::with_setup(FailureSetup {
            point,
            permanent,
            lose_reads,
            report,
            public_root: None,
        })
        .await
    }

    async fn with_setup(setup: FailureSetup) -> Self {
        let FailureSetup {
            point,
            permanent,
            lose_reads,
            report,
            public_root,
        } = setup;
        let inner = Arc::new(FakeRunLedger::new());
        let ledger = Arc::new(FaultLedger::new(
            inner.clone(),
            point,
            permanent,
            lose_reads,
        ));
        let driver = Arc::new(FaultDriver::new(point));
        let cleanup = Arc::new(FakeCleanup::new(inner));
        let allocator = Arc::new(FakeAllocator::new(driver.clone(), cleanup.clone()));
        let (output, diagnostic_receiver) = OperatorDiagnosticOutput::channel();
        let controller = NativeV2PlatformController::new(ledger.clone(), allocator)
            .await
            .assert_value_with("fault-injection controller startup")
            .with_operator_diagnostics(Arc::new(OperatorDiagnosticStore::new(Some(output))));
        let controller = match report {
            Some(report) => controller.with_local_runtime_failure_report(report),
            None => controller,
        };
        let request = request(Value::Null);
        let environment = exact_test_environment(&request).assert_value();
        let origin = public_root.map(|run_id| RunAdmissionOrigin {
            run_id,
            original_input: None,
        });
        let receipt = controller
            .submit_with_exact_environment_until(
                (request, origin),
                environment,
                tokio::time::Instant::now() + Duration::from_secs(30),
            )
            .await
            .assert_value_with("run admitted before fault");
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let tail = ledger
                    .inner
                    .snapshot_and_tail(&receipt.run_id, None)
                    .await
                    .assert_value_with("retained tail");
                if tail.events.iter().any(|event| {
                    matches!(
                        &event.event,
                        RunEvent::SafeLog { line, .. } if line.as_str() == RETAINED_OUTPUT
                    )
                }) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .assert_value_with("initial output persisted");
        let before = controller
            .status(RunStatusParams::new(receipt.run_id))
            .await
            .assert_value_with("active status before fault");
        assert!(matches!(before.status, RunStatus::Running { .. }));
        Self {
            diagnostic_receiver: std::sync::Mutex::new(diagnostic_receiver),
            controller,
            ledger,
            driver,
            cleanup,
            before,
        }
    }

    fn release_fault(&self) {
        self.ledger.armed.store(true, Ordering::SeqCst);
        self.driver.release.send_replace(true);
    }

    async fn failed(&self) -> RunStatusResult {
        let explanation = match self.ledger.point {
            FailurePoint::CompletionPanic | FailurePoint::PeerCompletionPanic => {
                "supervisor task panicked".to_owned()
            }
            _ => sqlite_failure(self.ledger.point).to_string(),
        };
        assert_runtime_failure(
            &terminal(&self.controller, &self.before.run_id).await,
            &explanation,
        );
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if !self
                    .controller
                    .runtimes
                    .lock()
                    .await
                    .contains_key(&self.before.run_id)
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .assert_value_with("runtime removed after explicit failure");
        assert!(self.ledger.triggered.load(Ordering::SeqCst));
        self.controller
            .status(RunStatusParams::new(self.before.run_id.clone()))
            .await
            .assert_value_with("failed status survives engine removal")
    }

    async fn retained(&self) -> SnapshotAndTail {
        self.ledger
            .inner
            .snapshot_and_tail(&self.before.run_id, None)
            .await
            .assert_value_with("retained durable history")
    }

    fn assert_storage_diagnostic(&self) {
        let diagnostics = self
            .controller
            .operator_diagnostics
            .snapshot(&self.before.run_id);
        let diagnostic = diagnostics
            .diagnostics
            .first()
            .assert_value_with("operator diagnostic");
        assert_eq!(diagnostic.code, "runtime_failed");
        assert_eq!(diagnostic.operation, "supervisor.drive");
        assert!(
            diagnostic
                .stderr
                .contains(&sqlite_failure(self.ledger.point).to_string())
        );
        self.assert_exported_diagnostic(diagnostic);
    }

    fn assert_recovery_diagnostic(&self, expected_error: &str) {
        let diagnostics = self
            .controller
            .operator_diagnostics
            .snapshot(&self.before.run_id);
        assert_eq!(diagnostics.diagnostics.len(), 2);
        let diagnostic = diagnostics.diagnostics.assert_at(1);
        assert_eq!(diagnostic.code, "runtime_failed");
        assert_eq!(diagnostic.operation, "supervisor.fail_runtime");
        assert!(diagnostic.stderr.contains(expected_error));
        self.assert_exported_diagnostic(diagnostic);
    }

    fn assert_exported_diagnostic(
        &self,
        diagnostic: &openengine_cluster_protocol::TargetOperatorDiagnostic,
    ) {
        let exported = self
            .diagnostic_receiver
            .lock()
            .assert_value()
            .try_recv()
            .assert_value();
        assert_eq!(exported, *diagnostic);
    }

    async fn assert_history_unavailable(&self) {
        let context = ConnectionContext::default();
        let watch_error = ClusterBackend::run_watch(
            &self.controller,
            &context,
            RunWatchParams {
                part_id: None,
                run_id: self.before.run_id.clone(),
                from_cursor: None,
            },
        )
        .await
        .err()
        .assert_value_with("watch cannot establish with unreadable history");
        assert_eq!(watch_error.code, "SOURCE_UNAVAILABLE");
        let logs_error = ClusterBackend::run_logs(
            &self.controller,
            &context,
            RunLogsParams {
                no_follow: false,
                tail: None,
                through_cursor: None,
                part_id: None,
                run_id: self.before.run_id.clone(),
                from_cursor: None,
                execution: None,
            },
        )
        .await
        .err()
        .assert_value_with("logs cannot establish with unreadable history");
        assert_eq!(logs_error.code, "SOURCE_UNAVAILABLE");
    }

    async fn streams(&self) -> (RunWatchEventStream, RunLogEventStream) {
        let context = ConnectionContext::default();
        let (_, watch) = ClusterBackend::run_watch(
            &self.controller,
            &context,
            RunWatchParams {
                part_id: None,
                run_id: self.before.run_id.clone(),
                from_cursor: None,
            },
        )
        .await
        .assert_value_with("watch before fault");
        let (_, logs) = ClusterBackend::run_logs(
            &self.controller,
            &context,
            RunLogsParams {
                no_follow: false,
                tail: None,
                through_cursor: None,
                part_id: None,
                run_id: self.before.run_id.clone(),
                from_cursor: None,
                execution: None,
            },
        )
        .await
        .assert_value_with("logs before fault");
        (watch, logs)
    }
}

async fn drain<E>(
    mut stream: RunSubscriptionStream<E>,
    expected_close: SubscriptionCloseReason,
) -> Vec<E> {
    tokio::time::timeout(Duration::from_secs(2), async {
        let mut events = Vec::new();
        loop {
            match stream
                .next()
                .await
                .assert_value_with("explicit stream closure")
            {
                RunSubscriptionItem::Event(event) => events.push(event),
                RunSubscriptionItem::Closed { reason } => {
                    assert_eq!(reason, expected_close);
                    break;
                }
            }
        }
        assert!(stream.next().await.is_none());
        events
    })
    .await
    .assert_value_with("durable stream terminates")
}

#[tokio::test]
async fn output_append_failure_cancels_a_still_running_handle_and_persists_failure_after_cleanup() {
    for point in [
        FailurePoint::Output,
        FailurePoint::OutputWithoutSpaceMeasurement,
    ] {
        let harness = FailureHarness::new(point, false, false).await;
        harness.release_fault();
        harness.failed().await;
        assert!(harness.driver.cancelled.load(Ordering::SeqCst));
        assert!(!harness.driver.completed.load(Ordering::SeqCst));
        assert_eq!(harness.cleanup.exits(), vec![RunRuntimeExit::RuntimeLost]);
        assert_eq!(harness.cleanup.terminal_seen(), vec![false]);
        let tail = harness.retained().await;
        assert!(tail.snapshot.active_executions().next().is_none());
        assert!(matches!(
            tail.events.last().map(|event| &event.event),
            Some(RunEvent::Terminal { .. })
        ));
        assert!(!tail.events.iter().any(|event| matches!(
            &event.event, RunEvent::SafeLog { line, .. } if line.as_str() == UNPERSISTED_OUTPUT
        )));
        harness.assert_storage_diagnostic();
    }
}

#[tokio::test]
async fn completion_append_failure_after_normal_driver_exit_is_observable_and_durable() {
    let harness = FailureHarness::new(FailurePoint::Completion, false, false).await;
    harness.release_fault();
    let status = harness.failed().await;
    assert!(harness.driver.completed.load(Ordering::SeqCst));
    assert_eq!(harness.cleanup.terminal_seen(), vec![false]);
    let stored = harness.retained().await;
    assert_eq!(stored.snapshot.cursor, status.at_cursor);
    let RunStatus::Finished {
        terminal_result, ..
    } = status.status
    else {
        panic!("status must remain terminal");
    };
    assert_eq!(stored.snapshot.terminal, Some(terminal_result));
    let cause = sqlite_failure(FailurePoint::Completion).to_string();
    assert!(stored.events.iter().any(|event| matches!(
        &event.event,
        RunEvent::SafeLog { execution: None, line, .. }
            if line.as_str() == format!("Runtime failed: {cause}")
    )));
    harness.assert_storage_diagnostic();
}

#[tokio::test]
async fn permanent_storage_failure_preserves_status_and_reports_stream_completeness() {
    for hosted_policy in [None, Some(false), Some(true)] {
        for (lose_reads, close) in [
            (false, SubscriptionCloseReason::Done),
            (true, SubscriptionCloseReason::SourceUnavailable),
        ] {
            let mut harness = FailureHarness::new(FailurePoint::Output, true, lose_reads).await;
            harness.controller.hosted_workspace_checkpoint_opt_out = hosted_policy;
            let (watch, logs) = harness.streams().await;
            harness.release_fault();
            let status = harness.failed().await;
            assert!(harness.driver.cancelled.load(Ordering::SeqCst));
            assert_eq!(
                harness.ledger.get(&harness.before.run_id).await.is_err(),
                lose_reads
            );
            assert_eq!(
                status,
                RunStatusResult {
                    status: status.status.clone(),
                    ..harness.before.clone()
                }
            );
            let retained = harness.retained().await;
            assert_eq!(retained.snapshot.cursor, harness.before.at_cursor);
            assert!(retained.snapshot.terminal.is_none());
            let watch = drain(watch, close).await;
            assert!(!watch.is_empty());
            assert!(
                watch
                    .iter()
                    .all(|event| !matches!(event.status, RunStatus::Finished { .. }))
            );
            let logs = drain(logs, close).await;
            assert_eq!(logs.len(), 3);
            assert_eq!(
                logs.assert_at(0).record.message.as_str(),
                concat!("Zeroshot version: ", env!("CARGO_PKG_VERSION"))
            );
            assert_eq!(
                logs.assert_at(1).record.message.as_str(),
                "Preparing execution environment"
            );
            let cursor = crate::native_v2_observability::lineage::run_position(
                &harness.before.run_id,
                &harness.before.run_id,
                &harness.before.at_cursor,
            );
            assert_eq!(logs.assert_at(2).cursor, cursor);
            assert_eq!(logs.assert_at(2).record.message.as_str(), RETAINED_OUTPUT);
            harness.assert_storage_diagnostic();
            harness.assert_recovery_diagnostic(&sqlite_failure(harness.ledger.point).to_string());
            if lose_reads {
                harness.assert_history_unavailable().await;
            }
        }
    }
}

#[tokio::test]
async fn supervisor_panic_reports_failure_without_rendering_the_panic_payload() {
    let harness = FailureHarness::new(FailurePoint::CompletionPanic, false, false).await;
    harness.release_fault();
    harness.failed().await;
    assert!(harness.driver.completed.load(Ordering::SeqCst));
    assert_eq!(harness.cleanup.terminal_seen(), vec![false]);
    let diagnostics = harness
        .controller
        .operator_diagnostics
        .snapshot(&harness.before.run_id);
    let diagnostic = diagnostics
        .diagnostics
        .first()
        .assert_value_with("panic diagnostic");
    assert_eq!(diagnostic.code, "runtime_failed");
    assert!(diagnostic.stderr.contains("supervisor task panicked"));
    harness.assert_exported_diagnostic(diagnostic);
    assert!(
        !diagnostic
            .stderr
            .contains("synthetic private panic payload")
    );
}

#[tokio::test]
async fn failed_cleanup_keeps_failure_visible_without_claiming_a_durable_terminal() {
    let harness = FailureHarness::new(FailurePoint::Completion, false, false).await;
    harness.cleanup.fail_next();
    harness.release_fault();
    harness.failed().await;
    assert_eq!(harness.cleanup.exits(), vec![RunRuntimeExit::RuntimeLost]);
    assert_eq!(harness.cleanup.terminal_seen(), vec![false]);
    let stored = harness.retained().await;
    assert!(stored.snapshot.terminal.is_none());
    // Unconfigured direct admission stays unrestricted. A configured limit still
    // accounts for this attempt after a failed cleanup and engine removal.
    let mut controller = harness.controller.clone();
    controller.require_capacity().await.assert_value();
    controller.max_concurrent_runs = Some(1);
    assert!(matches!(
        controller.require_capacity().await,
        Err(NativeV2PlatformError::Busy)
    ));
    harness.assert_storage_diagnostic();
    harness.assert_recovery_diagnostic(
        &crate::native_v2_supervisor::RuntimeCleanupUnavailable.to_string(),
    );
}

#[tokio::test]
async fn local_failure_note_preserves_the_cause_through_cleanup_and_reporting_failures() {
    use crate::native_v2_portable_controller::{
        PortableControllerPaths,
        process::{LocalRuntimeFailureReport, read_runtime_failure},
    };

    for writable in [true, false] {
        let root = tempfile::tempdir().assert_value();
        let paths = PortableControllerPaths::new(root.path().join("report"));
        if writable {
            crate::execution::platform::create_private_directory(paths.storage()).assert_value();
        }
        let report = Arc::new(LocalRuntimeFailureReport::new(paths.clone(), Vec::new()));
        let harness =
            FailureHarness::with_report(FailurePoint::Completion, false, false, Some(report)).await;
        harness.cleanup.fail_next();
        harness.release_fault();
        harness.failed().await;
        assert_eq!(harness.cleanup.exits(), vec![RunRuntimeExit::RuntimeLost]);
        assert!(harness.retained().await.snapshot.terminal.is_none());
        harness.assert_storage_diagnostic();
        harness.assert_recovery_diagnostic(
            &crate::native_v2_supervisor::RuntimeCleanupUnavailable.to_string(),
        );
        harness
            .controller
            .report_local_runtime_failure("later process exit failure")
            .await;
        if writable {
            assert_eq!(
                read_runtime_failure(&paths).assert_value(),
                sqlite_failure(harness.ledger.point).to_string()
            );
        } else {
            assert!(
                !paths.storage().exists(),
                "reporting must not create alternate storage"
            );
        }
    }
}

const HELD_PEER_OUTPUT: &str = "peer output held during supervisor panic";

#[derive(Default)]
struct PeerPanicGate {
    output_started: tokio::sync::Notify,
    release_output: tokio::sync::Notify,
    cancelled: tokio::sync::Notify,
}

struct PeerPanicDriver {
    graph: GraphDriver,
    gate: Arc<PeerPanicGate>,
}

#[async_trait]
impl NodeDriver for PeerPanicDriver {
    async fn run(
        &self,
        invocation: DriverInvocation,
        mut control: DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        match invocation.node.reference.node.as_str() {
            "left" => self.gate.output_started.notified().await,
            "right" => {
                control
                    .emit(LiveOutput::new(LiveOutputStream::Output, HELD_PEER_OUTPUT)?)
                    .await?;
                control.cancelled().await;
                self.gate.cancelled.notify_one();
                return Err(NodeRunnerError::Cancelled);
            }
            _ => {}
        }
        self.graph.run(invocation, control).await
    }
}

#[tokio::test]
async fn supervisor_panic_waits_for_peer_output_before_cleanup_and_durable_failure() {
    let inner = Arc::new(FakeRunLedger::new());
    let gate = Arc::new(PeerPanicGate::default());
    let mut ledger = FaultLedger::new(
        inner.clone(),
        FailurePoint::PeerCompletionPanic,
        false,
        false,
    );
    ledger.peer = Some(gate.clone());
    ledger.armed.store(true, Ordering::SeqCst);
    let ledger = Arc::new(ledger);
    let cleanup = Arc::new(FakeCleanup::new(inner.clone()));
    let driver = Arc::new(PeerPanicDriver {
        graph: GraphDriver::default(),
        gate: gate.clone(),
    });
    let allocator = Arc::new(FakeAllocator::new(driver, cleanup.clone()));
    let controller = NativeV2PlatformController::new(ledger.clone(), allocator)
        .await
        .assert_value_with("peer panic controller startup");
    let receipt = submit_test_request(&controller, complex_request())
        .await
        .assert_value_with("parallel graph admitted");

    tokio::time::timeout(Duration::from_secs(2), gate.cancelled.notified())
        .await
        .assert_value_with("panic cancels the still-running peer");
    assert!(ledger.triggered.load(Ordering::SeqCst));
    // Provider cancellation is acknowledged, but its durable write remains deliberately held.
    // A detached bridge would allow cleanup to race ahead of this write.
    let premature_cleanup = tokio::time::timeout(Duration::from_millis(25), async {
        while cleanup.exits().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert!(
        premature_cleanup.is_err(),
        "cleanup must await owned output"
    );
    gate.release_output.notify_one();

    assert_runtime_failure(
        &terminal(&controller, &receipt.run_id).await,
        "supervisor task panicked",
    );
    assert_eq!(cleanup.exits(), vec![RunRuntimeExit::RuntimeLost]);
    assert_eq!(cleanup.terminal_seen(), vec![false]);
    let retained = inner
        .snapshot_and_tail(&receipt.run_id, None)
        .await
        .assert_value_with("peer output and failure persisted");
    let peer_output = retained
        .events
        .iter()
        .position(|event| {
            matches!(
                &event.event, RunEvent::SafeLog { line, .. } if line.as_str() == HELD_PEER_OUTPUT
            )
        })
        .assert_value_with("held peer output drained");
    let terminal_event = retained
        .events
        .iter()
        .position(|event| matches!(event.event, RunEvent::Terminal { .. }))
        .assert_value_with("durable terminal follows drained output");
    assert!(peer_output < terminal_event);
    assert_eq!(terminal_event + 1, retained.events.len());
    assert!(retained.snapshot.active_executions().next().is_none());
}

#[tokio::test]
async fn force_cancels_before_storage_recovers_and_survives_a_dropped_waiter() {
    for drop_waiter in [false, true] {
        let harness = FailureHarness::new(FailurePoint::Output, false, false).await;
        harness.ledger.reads.hold(true);
        harness.ledger.force_write.hold(true);
        let controller = harness.controller.clone();
        let run_id = harness.before.run_id.clone();
        let force =
            tokio::spawn(async move { controller.force(RunForceParams::new(run_id)).await });

        tokio::time::timeout(
            Duration::from_secs(2),
            harness.ledger.force_write.entered.notified(),
        )
        .await
        .assert_value_with("force reaches persistence after cancelling without a ledger read");
        assert!(harness.driver.cancelled.load(Ordering::SeqCst));
        assert!(!force.is_finished());
        let retained = harness.retained().await;
        assert!(!retained.snapshot.force_stop_requested);
        assert!(retained.snapshot.terminal.is_none());

        if drop_waiter {
            force.abort();
            assert!(force.await.is_err_and(|error| error.is_cancelled()));
        } else {
            harness.ledger.reads.hold(false);
            harness.ledger.force_write.hold(false);
            tokio::time::timeout(Duration::from_secs(2), force)
                .await
                .assert_value_with("force returns after storage recovers")
                .assert_value_with("force task completes")
                .assert_value_with("force result");
        }
        harness.ledger.reads.hold(false);
        harness.ledger.force_write.hold(false);
        assert_eq!(
            terminal(&harness.controller, &harness.before.run_id).await,
            TerminalResult::Failed {
                context: None,
                reason: EnumLabel::new("force_stopped").assert_value_with("force reason"),
            }
        );
        assert_eq!(harness.driver.starts.load(Ordering::SeqCst), 1);
        let retained = harness.retained().await;
        assert!(retained.snapshot.active_executions().next().is_none());
        assert_eq!(
            retained
                .events
                .iter()
                .filter(|event| matches!(event.event, RunEvent::Terminal { .. }))
                .count(),
            1,
        );
        assert_eq!(harness.cleanup.exits(), vec![RunRuntimeExit::ForceStopped]);
        assert_eq!(harness.cleanup.terminal_seen(), vec![false]);
    }
}

#[tokio::test]
async fn confirmed_failure_is_observable_while_terminal_persistence_is_blocked() {
    for hosted_policy in [None, Some(false), Some(true)] {
        let mut harness = FailureHarness::new(FailurePoint::Completion, false, false).await;
        harness.controller.hosted_workspace_checkpoint_opt_out = hosted_policy;
        harness.ledger.terminal_write.hold(true);
        harness.release_fault();
        tokio::time::timeout(
            Duration::from_secs(2),
            harness.ledger.terminal_write.entered.notified(),
        )
        .await
        .assert_value_with("recovery attempts terminal persistence");
        assert_eq!(harness.cleanup.exits(), vec![RunRuntimeExit::RuntimeLost]);
        assert_eq!(harness.cleanup.terminal_seen(), vec![false]);
        assert!(harness.retained().await.snapshot.terminal.is_none());

        harness.ledger.reads.hold(true);
        let status = tokio::time::timeout(
            Duration::from_secs(2),
            harness
                .controller
                .status(RunStatusParams::new(harness.before.run_id.clone())),
        )
        .await
        .assert_value_with("failure observation is independent of pending ledger operations")
        .assert_value_with("retained failure status");
        assert!(matches!(
            status.status,
            RunStatus::Finished {
                terminal_result: TerminalResult::Failed { ref reason, .. },
                ..
            } if reason.as_str() == "runtime_failed"
        ));
        assert_eq!(status.at_cursor, harness.before.at_cursor);
        harness.assert_storage_diagnostic();

        harness.ledger.reads.hold(false);
        harness.ledger.terminal_write.hold(false);
        let persisted = harness.failed().await;
        let retained = harness.retained().await;
        assert_ne!(persisted.at_cursor, status.at_cursor);
        assert_eq!(persisted.at_cursor, retained.snapshot.cursor);
        assert!(retained.snapshot.terminal.is_some());
    }
}
