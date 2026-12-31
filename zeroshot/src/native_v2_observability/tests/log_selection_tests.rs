use super::*;
use std::sync::atomic::Ordering;

fn line(execution: Option<ExecutionId>, message: impl Into<String>) -> RunEvent {
    RunEvent::SafeLog {
        diagnostic: None,
        execution,
        timestamp: UnixTimestampMillis::new(1_700_000_000_123).assert_value(),
        stream: SafeLogStream::Output,
        line: SafeLogLine::new(message.into()).assert_value(),
    }
}

async fn drain(stream: &mut RunLogsSubscription) -> Vec<RunLogEventNotification> {
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut records = Vec::new();
        while let Some(record) = stream.recv().await.assert_value() {
            records.push(record);
        }
        records
    })
    .await
    .expect("finite logs must finish on an active run")
}

#[tokio::test]
async fn snapshot_and_tail_filter_before_counting_and_exclude_later_appends() {
    let (ledger, run) = ledger_run("selected-logs").await;
    let worker = reference(&run, "worker", 1);
    let verifier = reference(&run, "verifier", 2);
    ledger
        .append(
            &run,
            vec![RunEvent::RunStarted, started(&worker), started(&verifier)],
        )
        .await
        .assert_value();
    let count = MAX_REPLAY_EVENTS * 2 + 7;
    for start in (0..count).step_by(100) {
        let mut events = Vec::new();
        for i in start..(start + 100).min(count) {
            events.push(line(Some(worker.execution), format!("worker-{i}")));
            events.push(line(Some(verifier.execution), format!("verifier-{i}")));
        }
        ledger.append(&run, events).await.assert_value();
    }
    ledger
        .append(&run, vec![RunEvent::RunTokenUsageObserved { usage: None }])
        .await
        .assert_value();
    let service = NativeV2Observability::new(ledger.clone());
    let mut params = RunLogsParams::new(run.clone());
    params.no_follow = true;
    params.tail = Some(20);
    params.execution = Some(public_reference(&worker));
    // Only the last three worker messages survive the exclusive cursor filter.
    params.from_cursor = Some(cursor_for(3 + (count as u64 - 3) * 2));
    let (receipt, mut logs) = service
        .logs(params.clone())
        .await
        .unwrap_or_else(|error| panic!("selected logs failed: {error:?}"));
    ledger
        .append(&run, vec![line(Some(worker.execution), "later")])
        .await
        .assert_value();
    let events = drain(&mut logs).await;
    assert_eq!(
        events
            .iter()
            .map(|e| e.record.message.as_str())
            .collect::<Vec<_>>(),
        (count - 3..count)
            .map(|i| format!("worker-{i}"))
            .collect::<Vec<_>>()
    );
    assert!(
        events
            .iter()
            .all(|e| e.timestamp.get() == 1_700_000_000_123)
    );
    // Reconnect before any output uses the captured start and fixed upper boundary.
    params.tail = None;
    params.from_cursor = Some(receipt.at_cursor);
    params.through_cursor = receipt.through_cursor;
    let (_, mut replay) = service.logs(params).await.assert_value();
    assert_eq!(
        drain(&mut replay)
            .await
            .iter()
            .map(|e| &e.cursor)
            .collect::<Vec<_>>(),
        events.iter().map(|e| &e.cursor).collect::<Vec<_>>()
    );
    let mut all = RunLogsParams::new(run.clone());
    all.no_follow = true;
    let (_, mut snapshot) = service.logs(all).await.assert_value();
    ledger
        .append(&run, vec![line(None, "excluded")])
        .await
        .assert_value();
    let snapshot = drain(&mut snapshot).await;
    assert_eq!(snapshot.len(), count * 2 + 1);
    assert!(
        snapshot
            .iter()
            .all(|event| event.record.message.as_str() != "excluded")
    );
    let mut empty = RunLogsParams::new(run.clone());
    empty.no_follow = true;
    empty.execution = Some(public_reference(&verifier));
    empty.from_cursor = Some(
        ledger
            .get(&run)
            .await
            .assert_value()
            .unwrap()
            .snapshot
            .cursor,
    );
    let (_, mut logs) = service.logs(empty).await.assert_value();
    assert!(drain(&mut logs).await.is_empty());
}

#[tokio::test]
async fn tail_transitions_to_live_without_gaps_and_reconnect_keeps_retained_position() {
    let (ledger, run) = ledger_run("tail-live").await;
    let worker = reference(&run, "worker", 1);
    ledger
        .append(
            &run,
            vec![
                RunEvent::RunStarted,
                started(&worker),
                line(Some(worker.execution), "a"),
                line(Some(worker.execution), "b"),
            ],
        )
        .await
        .assert_value();
    let service = NativeV2Observability::new(ledger.clone());
    let mut params = RunLogsParams::new(run.clone());
    params.tail = Some(1);
    let (_, mut logs) = service.logs(params).await.assert_value();
    ledger
        .append(&run, vec![line(Some(worker.execution), "c")])
        .await
        .assert_value();
    assert_eq!(
        logs.recv()
            .await
            .assert_value()
            .unwrap()
            .record
            .message
            .as_str(),
        "b"
    );
    let cursor = logs.recv().await.assert_value().unwrap().cursor;
    let mut params = RunLogsParams::new(run.clone());
    params.from_cursor = Some(cursor);
    let (_, mut resumed) = service.logs(params).await.assert_value();
    ledger
        .append(&run, vec![line(Some(worker.execution), "d")])
        .await
        .assert_value();
    assert_eq!(
        resumed
            .recv()
            .await
            .assert_value()
            .unwrap()
            .record
            .message
            .as_str(),
        "d"
    );
}

#[tokio::test]
async fn finite_tail_uses_only_surviving_history_after_resume() {
    let (service, links, _) = surviving_replay(true, MAX_REPLAY_EVENTS + 3).await;
    for tail in [None, Some(1), Some(3)] {
        let mut params = RunLogsParams::new(links.root.clone());
        params.no_follow = true;
        params.tail = tail;
        let (_, mut logs) = service.logs(params).await.assert_value();
        let events = drain(&mut logs).await;
        assert_eq!(events.last().unwrap().record.message.as_str(), "replay");
        assert!(
            events
                .iter()
                .all(|e| matches!(e.record.message.as_str(), "kept" | "replay"))
        );
        if let Some(n) = tail {
            assert_eq!(events.len(), n as usize);
        }
    }
}

struct AppendDuringRead {
    inner: Arc<dyn RunLedger>,
    later: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl RunLedger for AppendDuringRead {
    async fn create_or_get(
        &self,
        request: CreateRun,
    ) -> Result<crate::v2_run_ledger::CreateRunOutcome, RunLedgerError> {
        self.inner.create_or_get(request).await
    }
    async fn get(
        &self,
        run: &RunId,
    ) -> Result<Option<crate::v2_run_ledger::StoredRun>, RunLedgerError> {
        self.inner.get(run).await
    }
    async fn get_by_submission_key(
        &self,
        key: &IdempotencyKey,
    ) -> Result<Option<crate::v2_run_ledger::StoredRun>, RunLedgerError> {
        self.inner.get_by_submission_key(key).await
    }
    async fn list(&self) -> Result<Vec<crate::v2_run_ledger::RunSummary>, RunLedgerError> {
        self.inner.list().await
    }
    async fn append(
        &self,
        run: &RunId,
        events: Vec<RunEvent>,
    ) -> Result<crate::v2_run_ledger::AppendResult, RunLedgerError> {
        self.inner.append(run, events).await
    }
    async fn request_force_stop(
        &self,
        run: &RunId,
    ) -> Result<crate::v2_run_ledger::AppendResult, RunLedgerError> {
        self.inner.request_force_stop(run).await
    }
    async fn request_suspend(
        &self,
        run: &RunId,
    ) -> Result<crate::v2_run_ledger::AppendResult, RunLedgerError> {
        self.inner.request_suspend(run).await
    }
    async fn vector_cursor(
        &self,
        run: &RunId,
        id: &openengine_cluster_protocol::VectorId,
    ) -> Result<Cursor, RunLedgerError> {
        self.inner.vector_cursor(run, id).await
    }
    async fn snapshot_and_tail(
        &self,
        run: &RunId,
        after: Option<&Cursor>,
    ) -> Result<crate::v2_run_ledger::SnapshotAndTail, RunLedgerError> {
        if self.later.swap(false, Ordering::SeqCst) {
            self.inner
                .append(run, vec![line(None, "during-read")])
                .await?;
        }
        self.inner.snapshot_and_tail(run, after).await
    }
}

#[tokio::test]
async fn tail_counts_only_the_captured_snapshot_when_source_appends_during_selection() {
    let (ledger, run) = ledger_run("append-during-selection").await;
    ledger
        .append(
            &run,
            vec![
                RunEvent::RunStarted,
                line(None, "before"),
                line(None, "selected"),
            ],
        )
        .await
        .assert_value();
    let source = Arc::new(AppendDuringRead {
        inner: ledger.clone(),
        later: true.into(),
    });
    let service = NativeV2Observability::new(source);
    let mut params = RunLogsParams::new(run.clone());
    params.no_follow = true;
    params.tail = Some(1);
    let (_, mut logs) = service.logs(params).await.assert_value();
    let events = drain(&mut logs).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].record.message.as_str(), "selected");
    assert_eq!(
        ledger
            .get(&run)
            .await
            .assert_value()
            .unwrap()
            .snapshot
            .cursor,
        cursor_for(4)
    );
}
