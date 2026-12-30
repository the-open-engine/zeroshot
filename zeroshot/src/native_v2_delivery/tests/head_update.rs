use super::*;

#[tokio::test]
async fn strict_freshness_requires_graph_review_for_the_changed_tree() {
    let (repo, authority) = delivery_harness(Script::StrictBehind);
    let adapter = retained_adapter(
        &repo,
        authority.clone(),
        DeliveryPollPolicy::new(4, Duration::ZERO).assert_value(),
        DeliveryLineage::original("strict-freshness"),
    );
    let request = || DeliveryRunRequest {
        repo: &repo,
        attempts: 4,
        mode: DeliveryMode::MergeV3,
        run_id: "strict-freshness",
        refresh: None,
    };

    let update = run_with_adapter(request(), adapter.clone()).await;

    assert_delivery_signal(&update.outcome, DELIVERY_REPAIR_REQUIRED_LABEL);
    assert!(outcome_diagnostic(&update.outcome).contains("changed the candidate tree"));
    assert_eq!(authority.head_updates.load(Ordering::SeqCst), 1);
    assert_eq!(authority.merge_requests.load(Ordering::SeqCst), 1);
    let reviewed_head = git_output(&repo.workspace, &["rev-parse", "HEAD"]);

    let delivered = run_with_adapter(request(), adapter).await;

    let receipt = assert_delivery_signal(&delivered.outcome, DELIVERY_MERGED_LABEL);
    assert_eq!(receipt["headRevision"], reviewed_head);
    assert_eq!(authority.merge_requests.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn repeated_base_advances_form_an_authorized_head_chain() {
    assert_head_updates(Script::RepeatedBehind, 2, 3, 5).await;
}

#[tokio::test]
async fn provider_receipt_survives_a_transient_local_adoption_failure() {
    let (repo, authority) = delivery_harness(Script::HeadAdoptionRace);

    let outcome = run_delivery(&repo, authority.clone(), 3, DeliveryMode::Merge).await;

    assert_retried_head_adoption(&authority, &outcome);
}

#[tokio::test]
async fn failed_head_adoption_stops_without_repeating_the_remote_mutation() {
    for (script, expected_attempts) in [
        (Script::HeadAdoptionRejected, 1),
        (Script::HeadAdoptionUnavailable, 3),
    ] {
        let (repo, authority) = delivery_harness(script);
        let outcome = run_delivery(&repo, authority.clone(), 3, DeliveryMode::Merge).await;
        let expected = if matches!(script, Script::HeadAdoptionUnavailable) {
            WorkerErrorCode::Timeout
        } else {
            WorkerErrorCode::Crash
        };
        assert_eq!(outcome, WorkerOutcome::declared_failure(expected));
        assert_eq!(authority.head_updates.load(Ordering::SeqCst), 1);
        assert_eq!(
            authority.head_sync_attempts.load(Ordering::SeqCst),
            expected_attempts
        );
    }
}

#[tokio::test]
async fn lost_head_update_response_is_observed_without_repeating_the_mutation() {
    let (repo, authority) = delivery_harness(Script::HeadUpdateResponseLost);

    let outcome = run_delivery(&repo, authority.clone(), 3, DeliveryMode::Merge).await;

    assert_delivery_signal(&outcome, DELIVERY_REPAIR_REQUIRED_LABEL);
    let diagnostic = outcome_diagnostic(&outcome);
    assert!(diagnostic.contains("head update completed but its response was lost"));
    assert!(diagnostic.contains("reconciled an observed remote update"));
    assert_eq!(authority.head_updates.load(Ordering::SeqCst), 1);
    assert_eq!(authority.head_sync_attempts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn uncertain_head_updates_fail_closed_by_observed_remote_state() {
    for (script, expected) in [
        (
            Script::HeadUpdatePending,
            WorkerOutcome::declared_failure(WorkerErrorCode::Timeout),
        ),
        (
            Script::HeadUpdateIdentityMismatch,
            WorkerOutcome::malformed(),
        ),
        (
            Script::HeadUpdateUnavailable,
            WorkerOutcome::declared_failure(WorkerErrorCode::Timeout),
        ),
        (
            Script::HeadRecoveryReviewMissing,
            WorkerOutcome::declared_failure(WorkerErrorCode::Refusal),
        ),
        (
            Script::HeadRecoveryClosed,
            WorkerOutcome::declared_failure(WorkerErrorCode::Refusal),
        ),
        (
            Script::HeadRecoveryMerged,
            WorkerOutcome::declared_failure(WorkerErrorCode::Timeout),
        ),
    ] {
        let (repo, authority) = delivery_harness(script);
        let outcome = run_delivery(&repo, authority.clone(), 2, DeliveryMode::Merge).await;

        assert_eq!(outcome, expected, "unexpected outcome for {script:?}");
        assert!(
            authority.head_updates.load(Ordering::SeqCst) <= 1,
            "repeated remote mutation for {script:?}"
        );
    }
}

#[tokio::test]
async fn authoritative_head_update_conflict_uses_the_typed_conflict_route() {
    let (repo, authority) = delivery_harness(Script::HeadUpdateConflict);

    let outcome = run_delivery(&repo, authority.clone(), 2, DeliveryMode::Merge).await;

    assert_delivery_signal(&outcome, DELIVERY_CONFLICT_LABEL);
    assert_eq!(authority.head_updates.load(Ordering::SeqCst), 0);
    assert_eq!(
        authority.conflict_materializations.load(Ordering::SeqCst),
        1
    );
}

async fn assert_head_updates(
    script: Script,
    expected_updates: usize,
    expected_merge_requests: usize,
    attempts: usize,
) {
    let (repo, authority) = delivery_harness(script);

    let outcome = run_delivery(&repo, authority.clone(), attempts, DeliveryMode::Merge).await;

    let output = assert_delivery_signal(&outcome, DELIVERY_MERGED_LABEL);
    assert_receipt_match(output, DeliveryMode::Merge, &repo, true);
    assert_eq!(
        authority.head_updates.load(Ordering::SeqCst),
        expected_updates
    );
    assert_eq!(
        authority.merge_requests.load(Ordering::SeqCst),
        expected_merge_requests
    );
    let local_head = std::process::Command::new("/usr/bin/git")
        .arg("-C")
        .arg(&repo.workspace)
        .args(["rev-parse", "HEAD"])
        .output()
        .assert_value();
    assert_eq!(
        output
            .pointer("/headRevision")
            .and_then(Value::as_str)
            .assert_value(),
        String::from_utf8(local_head.stdout).assert_value().trim()
    );
}

pub(super) fn assert_retried_head_adoption(authority: &FakeGitHub, outcome: &WorkerOutcome) {
    assert_delivery_signal(outcome, DELIVERY_MERGED_LABEL);
    assert_eq!(authority.head_updates.load(Ordering::SeqCst), 1);
    assert_eq!(authority.head_sync_attempts.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_permanent_head_update_failure_keeps_redacted_details_in_run_logs() {
    let (repo, authority) = delivery_harness(Script::HeadUpdatePermanentFailure);
    let execution = run_delivery_execution(
        DeliveryRunRequest {
            repo: &repo,
            attempts: 2,
            mode: DeliveryMode::Merge,
            run_id: "delivery-run",
            refresh: None,
        },
        authority,
    )
    .await;
    assert_eq!(
        execution.outcome,
        WorkerOutcome::declared_failure(WorkerErrorCode::Crash)
    );
    let errors = execution
        .output
        .iter()
        .filter(|output| output.stream == LiveOutputStream::Error)
        .map(|output| output.text.as_str())
        .collect::<Vec<_>>();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("branch update rejected [REDACTED] [REDACTED]"));
    assert!(!errors[0].contains("test-token"));
    assert!(!errors[0].contains(&git_auth::encode_basic_credential("test-token")));
}

#[tokio::test]
async fn native_head_refusal_cause_survives_unchanged_remote_recovery() {
    use crate::source_code_provider::adapters::core::{
        github::test_policy_page,
        http_fixture::{self, IntoResponse, Json},
    };

    for reason in [
        "PR is missing",
        "repository differs",
        "head revision is unchanged",
        "request denied",
    ] {
        let (repo, _) = delivery_harness(Script::HeadUpdatePermanentFailure);
        crate::native_v2_candidate::test_support::commit_all(&repo.workspace, "reviewed work");
        let head = git_output(&repo.workspace, &["rev-parse", "HEAD"]);
        let branch = delivery_head_branch(&RunId::new("delivery-run"));
        let mut policy = test_policy_page("MERGEABLE", "BEHIND", None, (false, None));
        let pr = &mut policy["data"]["repository"]["pullRequest"];
        pr["headRefName"] = json!(branch);
        pr["headRefOid"] = json!(head);
        pr["baseRef"]["target"]["oid"] = json!(repo.base);
        pr["baseRef"]["branchProtectionRule"] = json!({
            "requiresStatusChecks":true,
            "requiresStrictStatusChecks":true,
        });
        pr["baseRef"]["compare"]["behindBy"] = json!(1);
        pr["baseRef"]["compare"]["baseTarget"]["oid"] = json!(repo.base);
        pr["baseRef"]["compare"]["headTarget"]["oid"] = json!(head);
        let (listener, address) = http_fixture::loopback().await;
        let mutations = Arc::new(AtomicUsize::new(0));
        let counted = mutations.clone();
        let response_branch = branch.clone();
        let server = tokio::spawn(http_fixture::serve(listener, move |request| {
            assert_eq!(request.headers["authorization"], "Bearer test-token");
            if request.method == reqwest::Method::GET {
                assert_eq!(
                    request.uri.path(),
                    "/repos/acme/project/rules/branches/main"
                );
                return Json(json!([])).into_response();
            }
            assert_eq!(request.method, reqwest::Method::POST);
            assert_eq!(request.uri.path(), "/graphql");
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            if body["query"]
                .as_str()
                .unwrap()
                .contains("updatePullRequestBranch")
            {
                counted.fetch_add(1, Ordering::SeqCst);
                if reason == "request denied" {
                    return (
                        reqwest::StatusCode::FORBIDDEN,
                        Json(json!({"message":"request denied test-token\u{1b}[31m"})),
                    )
                        .into_response();
                }
                let pr = json!({"id":"PR_node_17", "number":17,
                    "repository":{"nameWithOwner": if reason == "repository differs" { "other/test-token\u{1b}[31m" } else { "acme/project" }},
                    "baseRefName":"main", "headRefName":response_branch,
                    "headRefOid":body["variables"]["expectedHeadOid"]});
                let payload = match reason {
                    "PR is missing" => json!({"pullRequest":null}),
                    _ => json!({"pullRequest":pr}),
                };
                return Json(json!({"data":{"updatePullRequestBranch":payload}})).into_response();
            }
            Json(policy.clone()).into_response()
        }));
        let mut authority =
            FakeGitHub::new(repo.remote.clone(), Script::HeadUpdatePermanentFailure);
        let native = GhCliDeliveryAuthority::new(GhCliAuthorityConfig {
            api_deadline: Duration::from_secs(5),
            ..GhCliAuthorityConfig::hosted(repo.root.path().into())
        })
        .with_test_api(&address);
        if reason == "request denied" {
            let error = native
                .update_review_head(
                    &repo.workspace,
                    &SourceReviewReceipt {
                        review_id: "17".into(),
                        repository: "acme/project".into(),
                        target_branch: "main".into(),
                        head_branch: branch.clone(),
                        head_revision: head.clone(),
                    },
                    SourceDeliveryCredential::token("test-token"),
                )
                .await
                .unwrap_err();
            assert_eq!(error.api_status(), Some(403));
            assert!(!error.retryable_operation());
            assert!(!error.retryable_review_sync());
            assert!(!error.authentication_failed());
            assert!(!error.cleanup_unconfirmed());
            assert!(error.to_string().contains("GitHub update review head"));
            assert_eq!(mutations.swap(0, Ordering::SeqCst), 1);
        }
        authority.head_update_authority = Some(native);
        let authority = Arc::new(authority);
        let execution = run_delivery_execution(
            DeliveryRunRequest {
                repo: &repo,
                attempts: 2,
                mode: DeliveryMode::Merge,
                run_id: "delivery-run",
                refresh: None,
            },
            authority.clone(),
        )
        .await;
        assert_eq!(
            execution.outcome,
            WorkerOutcome::declared_failure(WorkerErrorCode::Crash)
        );
        let errors = execution
            .output
            .iter()
            .filter(|output| output.stream == LiveOutputStream::Error)
            .collect::<Vec<_>>();
        assert_eq!(errors.len(), 1);
        let text = &errors[0].text;
        assert!(text.contains("GitHub update review head"), "{text}");
        assert!(text.contains(reason), "{text}");
        assert!(!text.contains("test-token"));
        assert!(!text.contains('\u{1b}'));
        assert_eq!(mutations.load(Ordering::SeqCst), 1);
        assert_eq!(authority.head_sync_attempts.load(Ordering::SeqCst), 0);
        assert_eq!(authority.merge_requests.load(Ordering::SeqCst), 1);
        assert_eq!(git_output(&repo.workspace, &["rev-parse", "HEAD"]), head);
        assert_eq!(git_output(&repo.remote, &["rev-parse", &branch]), head);
        assert!(git_output(&repo.workspace, &["status", "--porcelain=v1"]).is_empty());
        server.abort();
    }
}

#[tokio::test]
async fn withdrawal_uses_the_authorized_head_when_local_adoption_has_not_settled() {
    let (repo, authority) = delivery_harness(Script::HeadAdoptionAfterRepair);
    let outcome = run_delivery(&repo, authority.clone(), 3, DeliveryMode::MergeV3).await;
    assert_eq!(
        outcome,
        WorkerOutcome::declared_failure(WorkerErrorCode::Crash)
    );
    let withdrawn = authority.withdrawn_reviews.lock().unwrap();
    assert_eq!(withdrawn.len(), 1);
    let remote = git_output(
        &repo.remote,
        &[
            "rev-parse",
            &format!("refs/heads/{}", withdrawn[0].head_branch),
        ],
    );
    assert_eq!(withdrawn[0].head_revision, remote);
    assert_ne!(
        withdrawn[0].head_revision,
        git_output(&repo.workspace, &["rev-parse", "HEAD"])
    );
}

#[tokio::test]
async fn recovered_binding_requires_review_when_the_updated_head_is_already_local() {
    let (repo, authority) = delivery_harness(Script::NoCi);
    let run = "recovered-tree";
    let branch = delivery_head_branch(&RunId::new(run));
    let poll = DeliveryPollPolicy::new(4, Duration::ZERO).assert_value();
    let request = || DeliveryRunRequest {
        repo: &repo,
        attempts: 4,
        mode: DeliveryMode::PullRequestV2,
        run_id: run,
        refresh: None,
    };
    let first = run_with_adapter(
        request(),
        retained_adapter(
            &repo,
            authority.clone(),
            poll,
            DeliveryLineage::original(run),
        ),
    )
    .await;
    let receipt = assert_delivery_signal(&first.outcome, DELIVERY_READY_LABEL);
    let previous = SourceReviewReceipt {
        review_id: receipt["pullRequestId"].as_str().assert_value().to_owned(),
        repository: "acme/project".to_owned(),
        target_branch: "main".to_owned(),
        head_branch: branch.clone(),
        head_revision: receipt["headRevision"].as_str().assert_value().to_owned(),
    };

    fs::write(
        repo.workspace.join("upstream.txt"),
        "updated before interruption\n",
    )
    .assert_value();
    crate::native_v2_candidate::test_support::commit_all(&repo.workspace, "updated tree");
    git(
        &repo.workspace,
        &["push", "origin", &format!("HEAD:refs/heads/{branch}")],
    );
    let updated_head = git_output(&repo.workspace, &["rev-parse", "HEAD"]);
    let resumed = Arc::new(
        Arc::unwrap_or_clone(retained_adapter(
            &repo,
            authority,
            poll,
            DeliveryLineage::resumed(run),
        ))
        .with_recovered_review(Some(contract::RecoveredReview {
            review: previous,
            published: true,
        })),
    );

    let repair = run_with_adapter(request(), resumed.clone()).await;

    let receipt = assert_delivery_signal(&repair.outcome, DELIVERY_REPAIR_REQUIRED_LABEL);
    assert_eq!(receipt["headRevision"], updated_head);
    let ready = run_with_adapter(request(), resumed).await;
    let receipt = assert_delivery_signal(&ready.outcome, DELIVERY_READY_LABEL);
    assert_eq!(receipt["headRevision"], updated_head);
}
