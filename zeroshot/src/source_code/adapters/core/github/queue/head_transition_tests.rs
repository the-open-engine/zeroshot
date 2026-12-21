use super::*;
use super::super::queue::merge;

#[tokio::test]
async fn withdrawal_preserves_prior_head_submission_uncertainty() {
    for method in [MergeMethod::Queue, MergeMethod::Merge] {
        let root = tempfile::tempdir().assert_value();
        let current = SourceReviewReceipt {
            head_revision: "c".repeat(40),
            ..review()
        };
        let mut policy = queued(false, false);
        let pull = &mut policy["data"]["repository"]["pullRequest"];
        pull["headRefOid"] = json!(current.head_revision);
        pull["baseRef"]["compare"]["headTarget"]["oid"] = json!(current.head_revision);
        let provider = queue_authority(
            root.path(),
            &[policy],
            &[
                (
                    "enqueuePullRequest",
                    "printf 'error connecting to api.github.com\\n' >&2; exit 1",
                ),
                (
                    "mergePullRequest",
                    "printf 'error connecting to api.github.com\\n' >&2; exit 1",
                ),
            ],
        );
        merge(
            &provider,
            &review(),
            (method, "PR_node_17"),
            SourceDeliveryCredential::token("test-token"),
        )
        .await
        .assert_error();
        let error = provider
            .withdraw_merge_request(&current, SourceDeliveryCredential::token("test-token"))
            .await
            .assert_error();
        assert!(
            error.to_string().contains("submission remains unconfirmed"),
            "{error}"
        );
        let args = std::fs::read_to_string(root.path().join("mutations")).assert_value();
        assert_eq!(args.matches("expectedHeadOid=").count(), 1);
        assert!(!args.contains("dequeuePullRequest"));
    }
}

#[tokio::test]
async fn withdrawal_drains_cancelled_prior_head_submissions_before_observing_the_new_head() {
    for method in [MergeMethod::Queue, MergeMethod::Merge] {
        let root = tempfile::tempdir().assert_value();
        let current = SourceReviewReceipt {
            head_revision: "c".repeat(40),
            ..review()
        };
        let mut policy = queued(false, false);
        let pull = &mut policy["data"]["repository"]["pullRequest"];
        pull["headRefOid"] = json!(current.head_revision);
        pull["baseRef"]["compare"]["headTarget"]["oid"] = json!(current.head_revision);
        let action = "printf started > \"$HOME/started\"; while [ ! -f \"$HOME/release\" ]; do /bin/sleep 0.005; done; printf 'error connecting to api.github.com\\n' >&2; exit 1";
        let provider = queue_authority(
            root.path(),
            &[policy],
            &[("enqueuePullRequest", action), ("mergePullRequest", action)],
        );
        let submitting = tokio::spawn({
            let provider = provider.clone();
            async move {
                merge(
                    &provider,
                    &review(),
                    (method, "PR_node_17"),
                    SourceDeliveryCredential::token("test-token"),
                )
                .await
            }
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            while !root.path().join("started").exists() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .assert_value();
        submitting.abort();
        assert!(submitting.await.assert_error().is_cancelled());
        let mut withdrawing = tokio::spawn({
            let provider = provider.clone();
            async move {
                provider
                    .withdraw_merge_request(&current, SourceDeliveryCredential::token("test-token"))
                    .await
            }
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(30), &mut withdrawing)
                .await
                .is_err()
        );
        assert!(
            !root.path().join("reads").exists(),
            "must settle the old-head submission before reading policy"
        );
        std::fs::write(root.path().join("release"), "finish").assert_value();
        let error = tokio::time::timeout(Duration::from_secs(5), withdrawing)
            .await
            .assert_value()
            .assert_value()
            .assert_error();
        assert!(
            error.to_string().contains("submission remains unconfirmed"),
            "{error}"
        );
    }
}
