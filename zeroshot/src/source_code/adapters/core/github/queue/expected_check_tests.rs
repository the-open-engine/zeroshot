use super::*;

fn expected_check_rejection() -> Value {
    let mut rejection = queued_check_rejection("semantic");
    rejection["errors"][0]["message"] =
        json!("Pull request Required status check \"semantic\" is expected.");
    rejection
}

#[tokio::test]
async fn already_passing_check_allows_one_retry_and_requires_observed_merge() {
    let directory = tempfile::tempdir().assert_value();
    let root = directory.path().canonicalize().assert_value();
    let green = queue_check_state("semantic", "COMPLETED");
    let action = format!(
        "if [ ! -f \"$HOME/attempted\" ]; then printf seen > \"$HOME/attempted\"; {}; exit 0; fi; {}",
        response(&expected_check_rejection()),
        response(&enqueue_response())
    );
    let provider = queue_authority(root.as_path(), &[green], &[("enqueuePullRequest", &action)]);
    let credential = SourceDeliveryCredential::token("test-token");
    assert_eq!(
        provider
            .request_merge(&review(), credential, &TestReviewCheckpoint)
            .await
            .assert_value(),
        SourceMergeRequestOutcome::Pending
    );
    enqueue_accepted(&provider).await;
    // An admission receipt does not prove a merge, and cannot be replayed on stale reads.
    assert_eq!(
        provider
            .request_merge(&review(), credential, &TestReviewCheckpoint)
            .await
            .assert_value(),
        SourceMergeRequestOutcome::Pending
    );
    assert_eq!(enqueue_count(root.as_path()), 2);
    assert!(matches!(
        provider
            .inspect_review(&review(), credential)
            .await
            .assert_value()
            .state,
        SourceReviewState::Open { .. }
    ));
    let mut merged = queued(false, false);
    set_review_state(&mut merged, "MERGED", true);
    merged["data"]["repository"]["pullRequest"]["mergeCommit"] = json!({"oid":"c".repeat(40)});
    std::fs::write(
        root.as_path().join("policy-0.json"),
        json!([merged]).to_string(),
    )
    .assert_value();
    assert_eq!(
        provider
            .inspect_review(&review(), credential)
            .await
            .assert_value()
            .state,
        SourceReviewState::Merged {
            merge_revision: "c".repeat(40)
        }
    );
}

#[tokio::test]
async fn repeated_refusal_exhausts_retry_across_polls_and_retains_first_diagnostic() {
    let mut mixed = expected_check_rejection();
    mixed["errors"]
        .as_array_mut()
        .assert_value()
        .push(queued_check_rejection("another-check")["errors"][0].clone());
    let mut reversed = mixed.clone();
    reversed["errors"].as_array_mut().assert_value().reverse();
    for (first, second) in [
        (expected_check_rejection(), expected_check_rejection()),
        (
            expected_check_rejection(),
            queued_check_rejection("different-check"),
        ),
        (mixed, queued_check_rejection("different-check")),
        (reversed, expected_check_rejection()),
    ] {
        let directory = tempfile::tempdir().assert_value();
        let root = directory.path().canonicalize().assert_value();
        let action = format!(
            "if [ ! -f \"$HOME/attempted\" ]; then printf seen > \"$HOME/attempted\"; {}; exit 0; fi; {}",
            response(&first),
            response(&second)
        );
        let provider = queue_authority(
            root.as_path(),
            &[queue_check_state("semantic", "COMPLETED")],
            &[("enqueuePullRequest", &action)],
        );
        let credential = SourceDeliveryCredential::token("test-token");
        assert_eq!(
            provider
                .request_merge(&review(), credential, &TestReviewCheckpoint)
                .await
                .assert_value(),
            SourceMergeRequestOutcome::Pending
        );
        for _ in 0..3 {
            let error = provider
                .request_merge(&review(), credential, &TestReviewCheckpoint)
                .await
                .assert_error();
            assert!(!error.retryable_operation(), "{error}");
            assert!(error.to_string().contains("single retry"), "{error}");
            assert!(
                error
                    .to_string()
                    .contains(&expected_check_rejection()["errors"][0]["message"].to_string()),
                "{error}"
            );
            assert_eq!(enqueue_count(root.as_path()), 2);
        }
        assert_withdrawn(&provider).await;
    }
}

#[tokio::test]
async fn queued_only_rejections_keep_the_existing_retry_behavior() {
    let directory = tempfile::tempdir().assert_value();
    let root = directory.path().canonicalize().assert_value();
    let action = response(&queued_check_rejection("semantic"));
    let provider = admission(root.as_path(), &action);
    for count in 1..=4 {
        assert_eq!(
            provider
                .request_merge(
                    &review(),
                    SourceDeliveryCredential::token("test-token"),
                    &TestReviewCheckpoint
                )
                .await
                .assert_value(),
            SourceMergeRequestOutcome::Pending
        );
        assert_eq!(enqueue_count(root.as_path()), count);
    }
}

#[tokio::test]
async fn ambiguous_retry_keeps_withdrawal_uncertain_and_cannot_enqueue_again() {
    for second in [
        "printf '{}'",
        "printf 'HTTP 503: Unavailable\\n' >&2; exit 1",
    ] {
        let directory = tempfile::tempdir().assert_value();
        let root = directory.path().canonicalize().assert_value();
        let action = format!(
            "if [ ! -f \"$HOME/attempted\" ]; then printf seen > \"$HOME/attempted\"; {}; exit 0; fi; {second}",
            response(&expected_check_rejection())
        );
        let provider = admission(root.as_path(), &action);
        let credential = SourceDeliveryCredential::token("test-token");
        assert_eq!(
            provider
                .request_merge(&review(), credential, &TestReviewCheckpoint)
                .await
                .assert_value(),
            SourceMergeRequestOutcome::Pending
        );
        for _ in 0..3 {
            provider
                .request_merge(&review(), credential, &TestReviewCheckpoint)
                .await
                .assert_error();
            assert_eq!(enqueue_count(root.as_path()), 2);
            let error = provider
                .withdraw_merge_request(&review(), credential)
                .await
                .assert_error();
            assert!(
                error.to_string().contains("submission remains unconfirmed"),
                "{error}"
            );
        }
    }
}

#[tokio::test]
async fn ambiguous_expected_check_response_never_authorizes_retry_or_withdrawal() {
    let mut nested = expected_check_rejection();
    nested["errors"][0]["path"] = json!(["enqueuePullRequest", "mergeQueueEntry"]);
    let mut partial = expected_check_rejection();
    partial["data"] = enqueue_response()["data"].clone();
    let mut unknown = expected_check_rejection();
    unknown["errors"][0]["type"] = json!("INTERNAL");
    let mut missing = expected_check_rejection();
    missing.as_object_mut().assert_value().remove("data");
    for rejection in [nested, partial, unknown, missing] {
        let directory = tempfile::tempdir().assert_value();
        let root = directory.path().canonicalize().assert_value();
        let action = response(&rejection);
        let green = queue_check_state("semantic", "COMPLETED");
        let pending = queue_check_state("semantic", "QUEUED");
        let provider = queue_authority(
            root.as_path(),
            &[green.clone(), pending, green],
            &[("enqueuePullRequest", &action)],
        );
        let credential = SourceDeliveryCredential::token("test-token");
        for _ in 0..3 {
            provider
                .request_merge(&review(), credential, &TestReviewCheckpoint)
                .await
                .assert_error();
            assert_eq!(enqueue_count(root.as_path()), 1);
        }
        let error = provider
            .withdraw_merge_request(&review(), credential)
            .await
            .assert_error();
        assert!(
            error.to_string().contains("submission remains unconfirmed"),
            "{error}"
        );
    }
}

#[tokio::test]
async fn expected_check_retry_preserves_earlier_submission_uncertainty() {
    let directory = tempfile::tempdir().assert_value();
    let root = directory.path().canonicalize().assert_value();
    let action = format!(
        "if [ ! -f \"$HOME/attempted\" ]; then printf seen > \"$HOME/attempted\"; printf 'HTTP 503: Unavailable\\n' >&2; exit 1; fi; {}",
        response(&expected_check_rejection())
    );
    let provider = admission(root.as_path(), &action);
    let credential = SourceDeliveryCredential::token("test-token");
    assert!(
        provider
            .request_merge(&review(), credential, &TestReviewCheckpoint)
            .await
            .assert_error()
            .retryable_operation()
    );
    assert_eq!(
        provider
            .request_merge(&review(), credential, &TestReviewCheckpoint)
            .await
            .assert_value(),
        SourceMergeRequestOutcome::Pending
    );
    for _ in 0..3 {
        provider
            .request_merge(&review(), credential, &TestReviewCheckpoint)
            .await
            .assert_error();
        assert_eq!(enqueue_count(root.as_path()), 3);
        let error = provider
            .withdraw_merge_request(&review(), credential)
            .await
            .assert_error();
        assert!(
            error.to_string().contains("submission remains unconfirmed"),
            "{error}"
        );
    }
}
