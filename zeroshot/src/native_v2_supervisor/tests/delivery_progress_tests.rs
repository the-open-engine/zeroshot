use super::*;
use std::sync::Arc;

use crate::native_v2_observability::NativeV2Observability;
use crate::native_v2_runner::test_support::{
    control_with_capacity, delivery_checkpoint, delivery_progress, node_started,
};
use crate::native_v2_supervisor::{bridge_durable_events, durable_history};
use crate::v2_run_ledger::{apply_event, RunEvent, RunLedger, RunLedgerError};
use openengine_cluster_protocol::{
    DeliveryChecks, DeliveryQueue, DeliveryStatus, RunStatusParams, RunWatchParams,
    UnixTimestampMillis,
};

async fn publish<const N: usize>(
    ledger: Arc<dyn RunLedger>,
    reference: &ExecutionRef,
    observations: [Box<DeliveryStatus>; N],
) -> Result<(), RunLedgerError> {
    let (_cancel, control, output) = control_with_capacity(observations.len());
    for status in observations {
        control
            .record_delivery_progress(*status)
            .await
            .assert_value();
    }
    drop(control);
    bridge_durable_events(
        ledger,
        reference.run_id.clone(),
        reference.execution,
        output,
    )
    .await
}

#[tokio::test]
async fn live_delivery_progress_is_deduplicated_replayed_and_retained_during_repair() {
    use crate::v2_run_ledger::sqlite::SqliteRunLedger;
    let root = tempfile::tempdir().assert_value();
    let path = root.path().join("ledger.sqlite3");
    let ledger = Arc::new(SqliteRunLedger::open(&path).assert_value());
    let reference = start_execution(ledger.as_ref(), "deliver", source()).await;
    let id = reference.run_id.clone();
    let service = NativeV2Observability::new(ledger.clone());
    let initial = service
        .status(RunStatusParams::new(id.clone()))
        .await
        .assert_value();
    assert!(initial.delivery_status.is_none());
    let mut params = RunWatchParams::new(id.clone());
    params.from_cursor = Some(initial.at_cursor);
    let (_, mut watch) = service.watch(params.clone()).await.assert_value();
    let queued = delivery_progress();
    let mut poll = queued.clone();
    poll.observed_at = UnixTimestampMillis::new(1234578).assert_value();
    let mut failed = poll.clone();
    failed.checks = Some(DeliveryChecks::Failed);
    failed.merge_queue = Some(DeliveryQueue::Inactive);
    publish(
        ledger.clone(),
        &reference,
        [queued.clone(), poll, failed.clone()],
    )
    .await
    .assert_value();
    let watched = watch.read_available().await.assert_value();
    assert_eq!(watched.len(), 2);
    assert_eq!(watched[0].delivery_status.as_ref(), Some(&queued));
    assert_eq!(watched[1].delivery_status.as_ref(), Some(&failed));
    let mut worker = reference.clone();
    worker.node = NodeName::new("worker").assert_value();
    worker.node_instance = NodeInstanceId::new(2).assert_value();
    worker.execution = ExecutionId::new(2).assert_value();
    let checkpoint = delivery_checkpoint(json!({"private":"never public"}), 1);
    ledger
        .append(
            &id,
            vec![
                RunEvent::DeliveryState {
                    execution: reference.execution,
                    state: checkpoint.clone(),
                },
                RunEvent::NodeCompleted {
                    completion: crate::native_v2_contract::NodeCompletion {
                        reference: reference.clone(),
                        outcome: delivery_outcome(json!({"outcome":"repair"})),
                    },
                },
                node_started(&worker, Value::Null),
            ],
        )
        .await
        .assert_value();
    drop((watch, service, ledger));
    let ledger = Arc::new(SqliteRunLedger::open(&path).assert_value());
    let restarted = NativeV2Observability::new(ledger.clone());
    let status = restarted
        .status(RunStatusParams::new(id.clone()))
        .await
        .assert_value();
    assert_eq!(status.delivery_status.as_ref(), Some(&failed));
    assert!(
        !serde_json::to_string(&status)
            .assert_value()
            .contains("never public")
    );
    params.from_cursor = Some(watched[0].cursor.clone());
    let (_, mut resumed) = restarted.watch(params).await.assert_value();
    let replay = resumed.read_available().await.assert_value();
    assert_eq!(replay.len(), 3);
    assert!(
        replay
            .iter()
            .all(|event| event.delivery_status.as_ref() == Some(&failed))
    );
    assert_eq!(replay.last().assert_value().cursor, status.at_cursor);
    let stored = ledger.get(&id).await.assert_value().assert_value();
    let history = durable_history(&stored.snapshot).assert_value();
    let mut restored = stored.snapshot.replay_seed();
    assert!(restored.delivery_status().is_none());
    let event = RunEvent::PriorExecution {
        execution: history[0].clone(),
    };
    let imported =
        serde_json::from_value(serde_json::to_value(event).assert_value()).assert_value();
    apply_event(&mut restored, &imported, 1).assert_value();
    assert_eq!(restored.delivery_status(), Some(failed));
    assert_eq!(
        restored.delivery_checkpoint().assert_value(),
        Some(checkpoint)
    );
    assert!(restored.delivery_receipt().is_none());
    assert!(
        ledger
            .append(
                &id,
                vec![RunEvent::DeliveryProgress {
                    execution: reference.execution,
                    status: queued
                }]
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn delivery_progress_rejects_worker_claims_and_unrelated_review_links() {
    for (node, url) in [
        ("worker", "https://github.com/acme/project/pull/42"),
        ("deliver", "https://wrong.example/acme/project/pull/42"),
        ("deliver", "https://github.com/acme/project/pull/43"),
        ("deliver", "https://github.com/acme/other/pull/42"),
        ("deliver", "https://github.com/acme/project/issues/42"),
    ] {
        let (ledger, reference) = active_execution(node, source()).await;
        let mut status = delivery_progress();
        status.url = Some(url.to_owned());
        assert!(publish(ledger.clone(), &reference, [status]).await.is_err());
        assert!(
            ledger
                .get(&reference.run_id)
                .await
                .assert_value()
                .assert_value()
                .snapshot
                .delivery_status()
                .is_none()
        );
    }
}

#[test]
fn delivery_progress_does_not_grant_checkpoint_or_receipt_authority() {
    let mut history =
        crate::native_v2_runner::test_support::delivery_history(json!({"confirmed":"existing"}));
    let legacy = serde_json::to_value(&history[0]).assert_value();
    assert_eq!(legacy["delivery_state"]["generation"], 2);
    let previous: crate::full_v1_reducer::DurableExecution =
        serde_json::from_value(legacy).assert_value();
    assert!(previous.delivery_progress().is_none());
    let status = delivery_progress();
    history[0].delivery_state = Some(crate::full_v1_reducer::DeliveryHistory::Observed {
        status: status.clone(),
        checkpoint: None,
    });
    let restored: crate::full_v1_reducer::DurableExecution =
        serde_json::from_value(serde_json::to_value(&history[0]).assert_value()).assert_value();
    assert_eq!(restored.delivery_progress(), Some(status.as_ref()));
    assert!(restored.delivery_checkpoint().is_none());
}

#[tokio::test]
async fn delivery_progress_binds_each_forge_to_its_admitted_repository_and_installation() {
    for (provider, base, path, review) in [
        (
            "source.github",
            "https://github.com",
            "acme/project",
            "pull/42",
        ),
        (
            "source.gitlab",
            "https://git.example/git",
            "acme/project",
            "-/merge_requests/42",
        ),
        (
            "source.azure-devops",
            "https://dev.azure.com/example",
            "acme/_git/project",
            "pullrequest/42",
        ),
        (
            "source.forgejo",
            "https://code.example/forge",
            "acme/project",
            "pulls/42",
        ),
    ] {
        let mut source = source();
        source.repository = SourceRepositoryId::new("different/transport").assert_value();
        source.remote = Some(
            serde_json::from_value(json!({
                "url": format!("{base}/{path}"),
                "forge": {"provider":provider, "repository":"acme/project", "baseUrl":base}
            }))
            .assert_value(),
        );
        let (ledger, reference) = active_execution("deliver", source).await;
        let mut observation = delivery_progress();
        observation.provider = Some(provider.to_owned());
        observation.url = Some(format!("{base}/{path}/{review}"));
        observation.merge_queue = None;
        publish(ledger.clone(), &reference, [observation.clone()])
            .await
            .assert_value_with(provider);
        let status = NativeV2Observability::new(ledger.clone())
            .status(RunStatusParams::new(reference.run_id.clone()))
            .await
            .assert_value();
        assert_eq!(status.delivery_status, Some(observation.clone()));
        observation.repository = "different/transport".to_owned();
        observation.url = None;
        assert!(publish(ledger, &reference, [observation]).await.is_err());
    }
}

#[tokio::test]
async fn delivery_progress_rewind_retains_only_observations_on_the_selected_prefix() {
    let admitted = admitted_with_delivery().await;
    let mut run = snapshot(
        &admitted,
        [
            ("deliver", delivery_outcome(Value::Null)),
            ("worker", worker_outcome()),
            ("deliver", delivery_outcome(Value::Null)),
        ],
    );
    let first = delivery_progress();
    let mut replacement = first.clone();
    replacement.head_revision = "c".repeat(40);
    replacement.observed_at = UnixTimestampMillis::new(1000).assert_value();
    replacement.merge_queue = None;
    replacement.checks = Some(DeliveryChecks::Pending);
    for (index, status) in [(1, first.clone()), (3, replacement.clone())] {
        run.executions
            .get_mut(&ExecutionId::new(index).assert_value())
            .assert_value()
            .delivery_progress = Some(status);
    }
    assert_eq!(run.delivery_status(), Some(replacement.clone()));
    let mut restored = run.replay_seed();
    let history = durable_history(&run).assert_value();
    for (i, execution) in history.into_iter().enumerate() {
        apply_event(
            &mut restored,
            &RunEvent::PriorExecution { execution },
            i as u64 + 1,
        )
        .assert_value();
        assert_eq!(
            restored.delivery_status().as_ref(),
            Some(if i < 2 { &first } else { &replacement })
        );
    }
    assert!(restored.delivery_checkpoint().assert_value().is_none());
}

fn push_observation() -> Box<DeliveryStatus> {
    let mut pushed = delivery_progress();
    pushed.state = openengine_cluster_protocol::DeliveryReviewState::Pushed;
    pushed.pull_request_id = None;
    pushed.url = None;
    pushed.checks = None;
    pushed.merge_queue = None;
    pushed
}

#[tokio::test]
async fn delivery_progress_cannot_erase_review_evidence_by_repeating_a_push() {
    let (ledger, reference) = active_execution("deliver", source()).await;
    let queued = delivery_progress();
    publish(ledger.clone(), &reference, [queued.clone()])
        .await
        .assert_value();
    let status = || async {
        ledger
            .get(&reference.run_id)
            .await
            .assert_value()
            .assert_value()
            .snapshot
            .delivery_status()
    };
    let mut open = queued.clone();
    open.checks = None;
    open.merge_queue = None;
    // Re-open the bridge to exercise the persisted observation, independent of producer memory.
    publish(ledger.clone(), &reference, [push_observation(), open])
        .await
        .assert_value();
    assert_eq!(status().await, Some(queued));
    let mut replacement = push_observation();
    replacement.head_revision = "d".repeat(40);
    publish(ledger.clone(), &reference, [replacement.clone()])
        .await
        .assert_value();
    assert_eq!(status().await, Some(replacement));
}

#[tokio::test]
async fn delivery_progress_for_plain_git_binds_to_an_opaque_repository_id() {
    let url = "https://git.example/infra/project.git";
    let mut source = source();
    source.repository = SourceRepositoryId::new(url).assert_value();
    source.remote = Some(serde_json::from_value(json!({"url":url})).assert_value());
    let (ledger, reference) = active_execution("deliver", source).await;
    let mut pushed = push_observation();
    pushed.provider = None;
    pushed.repository = crate::native_v2_delivery::progress_repository(url);
    assert!(pushed.repository.starts_with("git:"));
    assert!(!pushed.repository.contains("git.example"));
    publish(ledger.clone(), &reference, [pushed.clone()])
        .await
        .assert_value();
    let snapshot = ledger
        .get(&reference.run_id)
        .await
        .assert_value()
        .assert_value()
        .snapshot;
    assert_eq!(snapshot.delivery_status(), Some(pushed));
}

#[tokio::test]
async fn delivery_progress_rejects_malformed_in_process_events_before_persistence() {
    let (ledger, reference) = active_execution("deliver", source()).await;
    let mut invalid = delivery_progress();
    invalid.url = Some("https://secret@github.com/acme/project/pull/42".to_owned());
    let event = RunEvent::DeliveryProgress {
        execution: reference.execution,
        status: invalid.clone(),
    };
    assert!(ledger.append(&reference.run_id, vec![event]).await.is_err());
    let mut history = crate::native_v2_runner::test_support::delivery_history(Value::Null);
    history[0].delivery_state = Some(crate::full_v1_reducer::DeliveryHistory::Observed {
        checkpoint: None,
        status: invalid,
    });
    assert!(
        crate::v2_run_ledger::validate_event(&RunEvent::PriorExecution {
            execution: history.remove(0),
        })
        .is_err()
    );
}
