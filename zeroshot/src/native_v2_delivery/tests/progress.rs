//! Assert durable observations separately from worker output and terminal receipts.
use super::*;
use openengine_cluster_protocol::{
    DeliveryChecks as Checks, DeliveryQueue as Queue, DeliveryReviewState as State, DeliveryStatus,
};

async fn progress(script: Script, mode: DeliveryMode) -> Vec<DeliveryStatus> {
    let repo = TempRepo::delivery();
    let (_, adapter) = scripted_adapter(
        &repo,
        script,
        3,
        DeliveryLineage::original("delivery-facts"),
    );
    let handle = start_with_adapter_token(
        DeliveryRunRequest {
            repo: &repo,
            attempts: 3,
            mode,
            run_id: "delivery-facts",
            refresh: None,
        },
        adapter,
        PullRequestFeedback::Consider,
        Some("test-token"),
    )
    .await;
    let (result, _, observations) = collect_delivery_output(handle).await;
    if matches!(script, Script::QueuedWithdrawalFails) {
        assert!(
            matches!(result, Err(NodeRunnerError::DriverDetail(ref reason)) if reason.contains("Cannot confirm safe merge withdrawal"))
        );
    } else {
        result.assert_value();
    }
    for status in &observations {
        assert!(status.is_valid());
        assert_eq!(status.repository, "acme/project");
        assert_eq!(
            status.head_branch,
            delivery_head_branch(&RunId::new("delivery-facts"))
        );
        assert_eq!(status.provider.as_deref(), Some("source.github"));
        assert!(valid_revision(&status.head_revision));
        if status.state != State::Pushed {
            assert_eq!(status.pull_request_id.as_deref(), Some("17"));
        }
        let wire = serde_json::to_string(status).assert_value();
        assert!(!wire.contains("test-token") && !wire.contains("hidden policy"));
    }
    observations
}

#[tokio::test]
async fn reports_only_confirmed_publications_and_bound_reviews() {
    let pushed = progress(Script::NoCi, DeliveryMode::Push).await;
    assert_eq!(pushed.len(), 1);
    assert_eq!(pushed[0].state, State::Pushed);
    assert!(
        progress(Script::PushRejected, DeliveryMode::Merge)
            .await
            .is_empty()
    );
    for script in [
        Script::ReviewIdentityMismatch,
        Script::InvalidReviewObservation,
    ] {
        let observations = progress(script, DeliveryMode::Merge).await;
        assert_eq!(observations.len(), 1, "{script:?} {observations:?}");
        assert_eq!(observations[0].state, State::Pushed);
    }
}

#[tokio::test]
async fn review_and_checks_are_independent_of_merge_outcome() {
    for (script, state, checks) in [
        (Script::PendingReadiness, State::Open, Some(Checks::Pending)),
        (
            Script::NeverConfirmsMerge,
            State::Open,
            Some(Checks::Passed),
        ),
        (Script::CiFailed, State::Open, Some(Checks::Failed)),
        (Script::TerminalClosed, State::Closed, None),
        (Script::Conflict, State::Conflict, None),
        (Script::ConflictAtMerge, State::Conflict, None),
        (Script::NoCi, State::Merged, None),
    ] {
        let observations = progress(script, DeliveryMode::Merge).await;
        let last = observations.last().assert_value();
        assert_eq!(
            (last.state, last.checks),
            (state, checks),
            "{script:?} {observations:?}"
        );
        assert!(
            observations
                .iter()
                .all(|seen| seen.merge_queue != Some(Queue::Queued))
        );
        if state == State::Merged {
            assert!(
                observations
                    .iter()
                    .any(|seen| seen.checks == Some(Checks::NotRequired))
            );
        }
    }
}

#[tokio::test]
async fn queue_handoff_tracks_confirmed_withdrawal_and_merge_races() {
    for (script, state, queue) in [
        (Script::Queued, State::Open, Some(Queue::Inactive)),
        (
            Script::QueuedWithdrawalFails,
            State::Open,
            Some(Queue::Queued),
        ),
        (Script::QueuedMergeRace, State::Merged, None),
    ] {
        let observations = progress(script, DeliveryMode::Merge).await;
        assert!(
            observations
                .iter()
                .any(|seen| seen.merge_queue == Some(Queue::Queued)),
            "{script:?} {observations:?}"
        );
        let last = observations.last().assert_value();
        assert_eq!(
            (last.state, last.merge_queue),
            (state, queue),
            "{script:?} {observations:?}"
        );
        if state == State::Open {
            assert_eq!(last.checks, Some(Checks::Pending));
        }
    }
}

#[tokio::test]
async fn recovered_and_authorized_head_changes_clear_old_checks_and_queue() {
    for script in [Script::StrictBehind, Script::HeadUpdateResponseLost] {
        let observations = progress(script, DeliveryMode::Merge).await;
        let changed = observations
            .windows(2)
            .find(|pair| pair[0].head_revision != pair[1].head_revision)
            .assert_value_with("updated pull request head");
        assert_eq!(changed[0].state, State::Open);
        assert!(changed[0].checks.is_some());
        assert_eq!(changed[1].state, State::Open);
        assert_eq!(changed[1].checks, None);
        assert_eq!(changed[1].merge_queue, None);
    }
}

#[tokio::test]
async fn production_authorities_supply_review_identity_and_only_verified_links() {
    use crate::native_v2_runner::{DurableNodeEvent, test_support::control};
    use crate::source_code_provider::adapters::{
        contributed::forgejo::ForgejoDeliveryAuthority,
        core::{azure_devops::AzureDevOpsAuthority, gitlab::GitLabDeliveryAuthority},
    };
    use openengine_cluster_protocol::SourceForgeBaseUrl;
    use super::super::adapter::progress::Progress;

    let repo = TempRepo::delivery();
    let base = |value| SourceForgeBaseUrl::new(value).assert_value();
    let authorities: [(&str, Arc<dyn SourceDeliveryAuthority>, Option<&str>); 4] = [
        (
            "source.github",
            Arc::new(GhCliDeliveryAuthority::new(GhCliAuthorityConfig::hosted(
                repo.root.path().into(),
            ))),
            Some("https://github.com/acme/project/pull/17"),
        ),
        // GitLab has no trusted project web URL until its project lookup succeeds.
        (
            "source.gitlab",
            Arc::new(
                GitLabDeliveryAuthority::new(base("https://gitlab.example"), None).assert_value(),
            ),
            None,
        ),
        (
            "source.azure-devops",
            Arc::new(
                AzureDevOpsAuthority::new(
                    base("https://dev.azure.com/org"),
                    None,
                    Default::default(),
                )
                .assert_value(),
            ),
            Some("https://dev.azure.com/org/acme/_git/project/pullrequest/17"),
        ),
        (
            "source.forgejo",
            Arc::new(
                ForgejoDeliveryAuthority::new(base("https://forge.example"), None).assert_value(),
            ),
            Some("https://forge.example/acme/project/pulls/17"),
        ),
    ];
    let review = SourceReviewReceipt {
        review_id: "17".into(),
        repository: "acme/project".into(),
        target_branch: "main".into(),
        head_branch: delivery_head_branch(&RunId::new("providers")),
        head_revision: "b".repeat(40),
    };
    for (provider, authority, link) in authorities {
        let adapter = retained_adapter(
            &repo,
            authority,
            DeliveryPollPolicy::default(),
            DeliveryLineage::original("providers"),
        );
        let (_cancel, driver, mut events) = control();
        let observed = SourceReviewState::Open {
            checks: SourceChecks::Failed {
                diagnostic: "private details".into(),
            },
        };
        adapter
            .report_progress(&driver, &review, Progress::observed(&observed, None))
            .await
            .assert_value();
        drop(driver);
        let DurableNodeEvent::DeliveryProgress(status) = events.recv().await.assert_value() else {
            panic!("missing delivery observation for {provider}");
        };
        assert_eq!(status.provider.as_deref(), Some(provider));
        assert_eq!(status.url.as_deref(), link);
        assert_eq!(status.checks, Some(Checks::Failed));
        assert_eq!(status.merge_queue, None);
    }
}

#[tokio::test]
async fn failed_sync_of_unchanged_review_does_not_erase_last_failed_checks() {
    let repo = TempRepo::delivery();
    let lineage = DeliveryLineage::original("same-review");
    let (authority, adapter) = scripted_adapter(&repo, Script::CiFailed, 2, lineage);
    let request = || DeliveryRunRequest {
        repo: &repo,
        attempts: 2,
        mode: DeliveryMode::Merge,
        run_id: lineage.run_id,
        refresh: None,
    };
    let first = run_with_adapter(request(), adapter.clone()).await;
    assert_eq!(
        first.progress.last().assert_value().checks,
        Some(Checks::Failed)
    );
    authority.reject_review_sync.store(true, Ordering::SeqCst);
    let retry = run_with_adapter(request(), adapter).await;
    assert!(authority.review_sync_attempts.load(Ordering::SeqCst) > 1);
    assert!(retry.progress.is_empty(), "{:?}", retry.progress);

    // A fresh adopter sees the open review in discovery before sync fails. The
    // discovery response does not carry authoritative checks or queue membership.
    let fresh = retained_adapter(
        &repo,
        authority,
        DeliveryPollPolicy::new(2, Duration::ZERO).assert_value(),
        DeliveryLineage::resumed(lineage.run_id),
    );
    let adopted = run_with_adapter(request(), fresh).await;
    let observation = adopted.progress.last().assert_value();
    assert_eq!(observation.state, State::Open);
    assert_eq!(observation.checks, None);
    assert_eq!(observation.merge_queue, None);
}

#[test]
fn plain_git_push_uses_a_stable_id_without_exposing_transport_locators() {
    for remote in [
        "https://git.example/team/repo",
        "ssh://git@git.example/team/repo",
        "git@git.example:team/repo",
    ] {
        let safe = progress_repository(remote);
        assert!(safe.starts_with("git:"));
        assert_eq!(safe.len(), 68);
        assert!(!safe.contains("git.example"));
        assert_eq!(progress_repository(&safe), safe);
    }
    assert_eq!(progress_repository("team/repo"), "team/repo");
}
