use super::*;
use crate::source_code_provider::{DeliveryTarget, SourceDeliveryIssue};

fn request(source_issue: Option<u64>, issue_link: Option<&str>) -> SourceReviewRequest {
    SourceReviewRequest {
        known_review: None,
        include_terminal_reviews: false,
        target: DeliveryTarget::new("group/project", "main", "a".repeat(40)).unwrap(),
        head_branch: "zeroshot/run".to_owned(),
        head_revision: "b".repeat(40),
        title: "fix: refunds".to_owned(),
        description: "Refund partial payments.".to_owned(),
        source_issue: source_issue.map(|number| SourceDeliveryIssue { number }),
        issue_link: issue_link.map(str::to_owned),
    }
}

#[test]
fn generated_section_links_the_issue_after_the_description() {
    let section = |source_issue, issue_link| {
        generated_description(&request(source_issue, issue_link))
            .strip_prefix(&format!("{DELIVERY_GENERATED_BODY_START}\n"))
            .and_then(|body| body.strip_suffix(&format!("\n{DELIVERY_GENERATED_BODY_END}")))
            .unwrap()
            .to_owned()
    };
    assert_eq!(section(None, None), "Refund partial payments.");
    assert_eq!(
        section(Some(12), None),
        "Refund partial payments.\n\nCloses #12"
    );
    assert_eq!(
        section(
            None,
            Some("Issue: https://acme.atlassian.net/browse/PAY-412")
        ),
        "Refund partial payments.\n\nIssue: https://acme.atlassian.net/browse/PAY-412"
    );
}
