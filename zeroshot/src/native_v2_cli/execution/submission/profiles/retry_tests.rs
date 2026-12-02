use super::*;
use openengine_cluster_testkit::assertions::{AssertError, AssertValue};

#[test]
fn cancelled_profile_lock_wait_does_not_delay_runtime_shutdown() {
    use std::sync::mpsc;

    let root = tempfile::tempdir().assert_value();
    let directory = root.path().join("snapshots");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .assert_value();
    let owner = runtime
        .block_on(ProfileRetry::open_at(
            directory.clone(),
            "key".into(),
            (None, None),
        ))
        .assert_value();
    drop(runtime);
    let (cancelled, cancellation) = mpsc::channel();
    let (exited, shutdown) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .assert_value();
        runtime.block_on(async {
            let wait = ProfileRetry::open_at(directory, "key".into(), (None, None));
            tokio::pin!(wait);
            assert!(futures_util::poll!(&mut wait).is_pending());
            // Let any blocking task start before cancellation drops the preparation future.
            tokio::time::sleep(Duration::from_millis(50)).await;
        });
        cancelled.send(()).assert_value();
        drop(runtime);
        exited.send(()).assert_value();
    });
    let cancelled = cancellation.recv_timeout(Duration::from_secs(5));
    let exited = shutdown.recv_timeout(Duration::from_secs(3));
    // Release and join even on failure, so a regressed blocking waiter cannot hang the suite.
    drop(owner);
    worker.join().assert_value();
    assert!(cancelled.is_ok(), "profile preparation did not cancel");
    assert!(
        exited.is_ok(),
        "cancelled profile preparation kept runtime shutdown waiting for the lock owner"
    );
}

#[tokio::test]
async fn profile_lock_serializes_handoff_and_preserves_open_errors() {
    let root = tempfile::tempdir().assert_value();
    let directory = root.path().join("snapshots");
    let owner = ProfileRetry::open_at(directory.clone(), "key".into(), (None, None))
        .await
        .assert_value();
    let wait = ProfileRetry::open_at(directory.clone(), "key".into(), (None, None));
    tokio::pin!(wait);
    assert!(futures_util::poll!(&mut wait).is_pending());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(futures_util::poll!(&mut wait).is_pending());
    drop(owner);
    let next = tokio::time::timeout(Duration::from_secs(1), &mut wait)
        .await
        .assert_value()
        .assert_value();
    assert!(next.read().assert_value().is_none());
    std::fs::create_dir(directory.join("refused.lock")).assert_value();
    assert!(
        tokio::time::timeout(
            Duration::from_secs(1),
            ProfileRetry::open_at(directory, "refused".into(), (None, None)),
        )
        .await
        .assert_value()
        .is_err()
    );
}

#[tokio::test]
async fn profile_snapshot_survives_reopen_and_rejects_selection_changes_and_corruption() {
    let root = tempfile::tempdir().assert_value();
    let directory = root.path().join("snapshots");
    let selection = (
        Some(RunProfileName::new("original").assert_value()),
        Some(RunProfileScope::Org),
    );
    let retry = ProfileRetry::open_at(directory.clone(), "key".into(), selection.clone())
        .await
        .assert_value();
    assert!(retry.read().assert_value().is_none());
    let selector = openengine_cluster_protocol::RunProfileSelector {
        name: selection.0.clone().assert_value(),
        scope: RunProfileScope::Org,
    };
    let profile = crate::native_v2_cli::tests::support::FakeBackend::default()
        .profile_show(Some("standalone"), selector.clone())
        .await
        .assert_value();
    let resolved = super::super::from_profile(profile, Some(selector));
    retry.save(&resolved).assert_value();
    let path = retry.destination.clone();
    drop(retry);
    let reopened = ProfileRetry::open_at(directory.clone(), "key".into(), selection)
        .await
        .assert_value();
    let saved = reopened.read().assert_value().assert_value();
    assert_eq!(saved.graph, resolved.graph);
    assert_eq!(saved.runtime, resolved.runtime);
    assert_eq!(saved.remote_selector, resolved.remote_selector);
    drop(reopened);
    let changed = ProfileRetry::open_at(directory, "key".into(), (None, None))
        .await
        .assert_value();
    assert!(
        changed
            .read()
            .assert_error()
            .to_string()
            .contains("different profile selection")
    );
    std::fs::write(&path, b"invalid").assert_value();
    assert!(changed.read().is_err());
    std::fs::write(&path, vec![b' '; MAX_BYTES + 1]).assert_value();
    assert!(changed.read().is_err());
}
