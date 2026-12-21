use openengine_cluster_testkit::assertions::{AssertError, AssertValue};
use serde_json::json;

use super::*;

fn request() -> SourceReviewRequest {
    super::super::test_review_request()
}

#[test]
fn stale_review_head_is_retryable_but_changed_identity_is_rejected() {
    let mut value = json!({
        "number": 17,
        "body": null,
        "base": {
            "ref": "main",
            "sha": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "repo": {"full_name": "acme/project"}
        },
        "head": {
            "ref": "zeroshot/v2-run",
            "sha": "cccccccccccccccccccccccccccccccccccccccc",
            "repo": {"full_name": "acme/project"}
        }
    });
    let stale = serde_json::from_value(value.clone()).assert_value();
    let error = review_receipt(stale, &request()).assert_error_with("stale head must defer");
    assert_eq!(error, SourceDeliveryError::review_head_not_visible());
    assert!(error.retryable_review_sync());

    *value.pointer_mut("/base/ref").assert_value() = json!("other");
    let changed = serde_json::from_value(value).assert_value();
    assert!(matches!(
        review_receipt(changed, &request()),
        Err(SourceDeliveryError::Identity(_))
    ));
}

#[test]
fn stale_reference_head_is_retryable_but_changed_reference_is_rejected() {
    let mut value = json!({
        "ref": "refs/heads/zeroshot/v2-run",
        "object": {
            "sha": "cccccccccccccccccccccccccccccccccccccccc",
            "type": "commit"
        }
    });
    let stale = serde_json::from_value(value.clone()).assert_value();
    let error = require_review_head(stale, &request()).assert_error_with("stale head must defer");
    assert_eq!(error, SourceDeliveryError::review_head_not_visible());
    assert!(error.retryable_review_sync());

    *value.get_mut("ref").assert_value() = json!("refs/heads/other");
    let changed = serde_json::from_value(value).assert_value();
    assert_eq!(
        require_review_head(changed, &request()),
        Err(SourceDeliveryError::Rejected
            .with_context("GitHub confirm review head: ref name differs from the run branch"))
    );
}

#[test]
fn target_reference_requires_the_exact_branch_and_commit_revision() {
    let valid = json!({
        "ref": "refs/heads/main",
        "object": {
            "sha": "cccccccccccccccccccccccccccccccccccccccc",
            "type": "commit"
        }
    });
    assert_eq!(
        reference_revision(serde_json::from_value(valid.clone()).assert_value(), "main")
            .assert_value(),
        "cccccccccccccccccccccccccccccccccccccccc"
    );

    for (pointer, reason) in [
        ("/ref", "ref name differs from the requested branch"),
        ("/object/sha", "ref revision is invalid"),
        ("/object/type", "ref object is not a commit"),
    ] {
        let mut changed = valid.clone();
        *changed.pointer_mut(pointer).assert_value() = json!("invalid");
        assert_eq!(
            reference_revision(serde_json::from_value(changed).assert_value(), "main"),
            Err(SourceDeliveryError::Rejected.with_context(format!("GitHub read ref: {reason}")))
        );
    }
}

#[test]
fn each_review_identity_mismatch_names_its_field_without_echoing_values() {
    let request = request();
    let review = SourceReviewReceipt::for_request(&request, "17");
    let valid = json!({
        "number":17,
        "base":{"ref":"main", "sha":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "repo":{"full_name":"acme/project"}},
        "head":{"ref":request.head_branch, "sha":request.head_revision, "repo":{"full_name":"acme/project"}}
    });
    for (pointer, value, reason) in [
        ("/number", json!(18), "PR number differs"),
        (
            "/base/repo/full_name",
            json!("private-secret"),
            "base repository differs",
        ),
        ("/base/ref", json!("private-secret"), "base branch differs"),
        (
            "/head/repo/full_name",
            json!("private-secret"),
            "head repository differs",
        ),
        ("/head/ref", json!("private-secret"), "head branch differs"),
        (
            "/head/sha",
            json!("private-secret"),
            "head revision differs",
        ),
    ] {
        let mut wire = valid.clone();
        *wire.pointer_mut(pointer).unwrap() = value;
        let wire = serde_json::from_value(wire).unwrap();
        let error = require_review_identity(&wire, &review).unwrap_err();
        let text = error.to_string();
        assert!(text.contains("GitHub verify PR identity"), "{text}");
        assert!(text.contains(reason), "{text}");
        assert!(!text.contains("private-secret"));
        assert!(!error.retryable_operation());
        assert!(!error.retryable_review_sync());
        assert!(!matches!(error, SourceDeliveryError::Identity(_)));
    }
}
