use super::*;
use crate::native_v2_delivery::SourceDeliveryIssue;

#[test]
fn reference_is_created_inside_generated_metadata() {
    let request = SourceReviewRequest {
        source_issue: Some(SourceDeliveryIssue { number: 208 }),
        ..test_review_request()
    };
    assert_eq!(
        pull_request_body(&request).unwrap(),
        concat!(
            "<!-- zeroshot-delivery:generated:v1:start -->\n",
            "Repair the checkout flow.\n\n",
            "Closes #208\n",
            "<!-- zeroshot-delivery:generated:v1:end -->"
        )
    );
    assert!(body_has_closing_reference(
        Some("Human context\n\ncloses #208"),
        "Closes #208"
    ));
}

#[test]
fn other_issues_are_linked_inside_generated_metadata() {
    let request = SourceReviewRequest {
        source_issue: None,
        issue_link: Some("Fixes ENG-42\n\nIssue: https://linear.app/acme/issue/ENG-42".to_owned()),
        ..test_review_request()
    };
    assert_eq!(
        pull_request_body(&request).unwrap(),
        concat!(
            "<!-- zeroshot-delivery:generated:v1:start -->\n",
            "Repair the checkout flow.\n\n",
            "Fixes ENG-42\n\n",
            "Issue: https://linear.app/acme/issue/ENG-42\n",
            "<!-- zeroshot-delivery:generated:v1:end -->"
        )
    );
}

#[test]
fn refresh_replaces_managed_issue_reference_and_preserves_human_text() {
    let original = SourceReviewRequest {
        description: "Old description.".to_owned(),
        source_issue: Some(SourceDeliveryIssue { number: 208 }),
        ..test_review_request()
    };
    let current = format!(
        "Human preface.\n\n{}\n\nHuman notes.\n\nCloses #999",
        pull_request_body(&original).unwrap()
    );
    let changed = SourceReviewRequest {
        source_issue: Some(SourceDeliveryIssue { number: 209 }),
        ..test_review_request()
    };
    assert_eq!(
        refresh_pull_request_body(Some(&current), &changed).unwrap(),
        concat!(
            "Human preface.\n\n",
            "<!-- zeroshot-delivery:generated:v1:start -->\n",
            "Repair the checkout flow.\n\n",
            "Closes #209\n",
            "<!-- zeroshot-delivery:generated:v1:end -->\n\n",
            "Human notes.\n\n",
            "Closes #999"
        )
    );

    let removed = SourceReviewRequest {
        source_issue: None,
        ..test_review_request()
    };
    let body = refresh_pull_request_body(Some(&current), &removed).unwrap();
    assert!(!body.contains("Closes #208"));
    assert!(body.contains("Human preface."));
    assert!(body.contains("Human notes."));
    assert!(body.contains("Closes #999"));
}

#[test]
fn refresh_rejects_unowned_legacy_reference_without_rewriting_body() {
    let marked = concat!(
        "<!-- zeroshot-delivery:generated:v1:start -->\n",
        "Old description.\n",
        "<!-- zeroshot-delivery:generated:v1:end -->\n\n",
        "Closes #208"
    );
    let unmanaged = "Created by Zeroshot v2.\n\nCloses #208";
    let request = SourceReviewRequest {
        source_issue: Some(SourceDeliveryIssue { number: 209 }),
        ..test_review_request()
    };

    for body in [marked, unmanaged] {
        let original = body.to_owned();
        let error = refresh_pull_request_body(Some(body), &request).unwrap_err();
        let text = error.to_string();
        assert!(text.contains("GitHub refresh PR"), "{text}");
        assert!(text.contains("unowned legacy issue reference"), "{text}");
        assert!(!error.retryable_operation());
        assert!(!error.retryable_review_sync());
        assert!(!error.authentication_failed());
        assert!(!error.cleanup_unconfirmed());
        assert_eq!(body, original);
    }
}

#[test]
fn delivery_marker_is_found_on_an_earlier_comment_page() {
    let marker = delivery_comment_marker("zeroshot/v2-run");
    let earlier_page = vec![IssueCommentWire {
        body: Some(format!("Run opened.\n\n{marker}")),
    }];
    let final_page = vec![IssueCommentWire {
        body: Some("A later human comment".to_owned()),
    }];

    assert!(comments_have_marker(&earlier_page, &marker));
    assert!(!comments_have_marker(&final_page, &marker));
}

#[test]
fn only_github_com_resolves_cross_repository_closing_references() {
    let authority = || GhCliDeliveryAuthority::new(GhCliAuthorityConfig::hosted("/tmp".into()));
    assert!(authority().links_github_com_issues());
    for enterprise in ["https://github.example.com", "https://acme.ghe.com"] {
        let authority = authority()
            .with_base_url(
                openengine_cluster_protocol::SourceForgeBaseUrl::new(enterprise).unwrap(),
            )
            .unwrap();
        assert!(!authority.links_github_com_issues(), "{enterprise}");
    }
}
