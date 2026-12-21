use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::json;

use super::*;

#[test]
fn delivery_metadata_errors_identify_fields_and_rules_without_rejected_values() {
    use crate::native_v2_admission::tests::delivery_metadata::*;
    for (label, patch) in invalid_metadata() {
        let mut input = manifest();
        input
            .as_object_mut()
            .assert_value()
            .extend(patch.as_object().assert_value().clone());
        let Err(error) = delivery_input(&input) else {
            panic!("accepted {label}")
        };
        let diagnostic = error.to_string();
        for expected in expected_diagnostic(label) {
            assert!(diagnostic.contains(expected), "{label}: {diagnostic}");
        }
        assert_eq!(
            DeliveryStop::from(error).result().assert_value(),
            WorkerOutcome::malformed()
        );
    }
}

#[test]
fn runtime_delivery_metadata_rejects_the_same_invalid_values_as_admission() {
    use crate::native_v2_admission::tests::delivery_metadata::*;
    for (label, patch) in invalid_metadata() {
        let mut input = manifest();
        input
            .as_object_mut()
            .assert_value()
            .extend(patch.as_object().assert_value().clone());
        assert!(delivery_input(&input).is_err(), "{label}");
    }
    for (label, responses, valid) in response_bounds() {
        let mut input = manifest();
        input["reviewResponses"] = responses;
        assert_eq!(delivery_input(&input).is_ok(), valid, "{label}");
    }
    delivery_input(&manifest()).assert_value();
}

#[test]
fn accepts_manifest_with_optional_canonical_issue_number() {
    let without_issue = delivery_input(&json!({
        "title": "fix: repair checkout",
        "description": "Repair the checkout flow."
    }))
    .assert_value();
    assert_eq!(without_issue.title, "fix: repair checkout");
    assert_eq!(without_issue.description, "Repair the checkout flow.");
    assert_eq!(without_issue.issue, None);

    let with_issue = delivery_input(&json!({
        "title": "fix: repair checkout",
        "description": "Repair the checkout flow.",
        "issueNumber": "208"
    }))
    .assert_value();
    assert_eq!(with_issue.issue, Some(IssueField::Number(208)));
    assert_eq!(
        delivery_input(&json!({
            "title": "fix: repair checkout",
            "description": "Repair the checkout flow.",
            "issueNumber": ""
        }))
        .assert_value()
        .issue,
        None
    );
}

#[test]
fn accepts_legacy_null_and_issue_only_inputs() {
    let null = delivery_input(&Value::Null).assert_value();
    assert_eq!(null.title, LEGACY_TITLE);
    assert_eq!(null.description, LEGACY_DESCRIPTION);
    assert_eq!(null.issue, None);
    for (issue_number, expected) in [
        ("208", IssueField::Number(208)),
        (
            "https://linear.app/acme/issue/ENG-42",
            IssueField::Url(
                crate::issue_tracker::parse_issue_url("https://linear.app/acme/issue/ENG-42")
                    .assert_value(),
            ),
        ),
    ] {
        assert_eq!(
            delivery_input(&json!({ "issueNumber": issue_number }))
                .assert_value()
                .issue,
            Some(expected)
        );
    }
    let jira = delivery_input(&json!({"issueNumber": "https://acme.atlassian.net/browse/PAY-412"}))
        .assert_value();
    assert_eq!(jira.title, format!("PAY-412: {LEGACY_TITLE}"));
}

#[test]
fn rejects_partial_manifests_noncanonical_issues_and_unknown_fields() {
    for malformed in [
        json!({}),
        json!({"title":"fix: repair checkout"}),
        json!({"description":"Repair the checkout flow."}),
        json!({"issueNumber":208}),
        json!({"issueNumber":"0"}),
        json!({"issueNumber":""}),
        json!({"issueNumber":"0208"}),
        json!({"issueNumber":"208","extra":true}),
        json!({
            "title":"fix: repair checkout",
            "description":"Repair the checkout flow.",
            "extra":true
        }),
        json!({
            "title":"fix: repair checkout",
            "description":"<!-- zeroshot-delivery:generated:v1:start -->"
        }),
        json!({
            "title":"fix: repair checkout",
            "description":"<!-- zeroshot-delivery:generated:v1:end -->"
        }),
    ] {
        assert!(delivery_input(&malformed).is_err());
    }
}

#[test]
fn verified_conversation_responses_are_bounded_unique_and_revision_bound() {
    let response = json!({"threadId":"THREAD_1","version":"a".repeat(64),"disposition":"declined","response":"The requested behavior is already covered; verified the existing regression."});
    let manifest = |responses: Value| json!({"title":"fix: repair checkout","description":"Repair checkout.","reviewResponses":responses});
    assert_eq!(
        delivery_input(&manifest(json!([response.clone()])))
            .assert_value()
            .review_responses
            .len(),
        1
    );
    assert!(delivery_input(&manifest(json!([response.clone(), response.clone()]))).is_err());
    for (field, value) in [
        ("threadId", json!("")),
        ("version", json!("stale")),
        ("disposition", json!("resolve_all")),
        ("response", json!(" ")),
        ("response", json!("x".repeat(64 * 1024 + 1))),
    ] {
        let mut bad = response.clone();
        bad[field] = value;
        assert!(delivery_input(&manifest(json!([bad]))).is_err(), "{field}");
    }
}

fn linked(
    issue_number: &str,
    repository: &str,
    github_com: bool,
) -> (String, Option<u64>, Option<String>) {
    let input = delivery_input(&json!({
        "title": "fix: repair checkout",
        "description": "Repair the checkout flow.",
        "issueNumber": issue_number
    }))
    .assert_value();
    let (source_issue, link) = input.review_issue(repository, github_com);
    (input.title, source_issue.map(|issue| issue.number), link)
}

#[test]
fn issue_urls_link_by_tracker_and_receiving_forge() {
    let title = "fix: repair checkout".to_owned();
    for (issue_number, repository, github_com, expected) in [
        ("208", "acme/api", true, (title.clone(), Some(208), None)),
        (
            "208",
            "group/project",
            false,
            (title.clone(), Some(208), None),
        ),
        (
            "https://github.com/Acme/API/issues/12",
            "acme/api",
            true,
            (title.clone(), Some(12), None),
        ),
        (
            "https://github.com/acme/web/issues/12",
            "acme/api",
            true,
            (title.clone(), None, Some("Closes acme/web#12".to_owned())),
        ),
        (
            "https://github.com/acme/api/issues/12",
            "acme/api",
            false,
            (
                title.clone(),
                None,
                Some("Issue: https://github.com/acme/api/issues/12".to_owned()),
            ),
        ),
        (
            "https://acme.atlassian.net/browse/pay-412",
            "acme/api",
            true,
            (
                "PAY-412: fix: repair checkout".to_owned(),
                None,
                Some("Issue: https://acme.atlassian.net/browse/PAY-412".to_owned()),
            ),
        ),
        (
            "https://linear.app/acme/issue/ENG-42/slug",
            "group/project",
            false,
            (
                title.clone(),
                None,
                Some("Fixes ENG-42\n\nIssue: https://linear.app/acme/issue/ENG-42".to_owned()),
            ),
        ),
    ] {
        assert_eq!(
            linked(issue_number, repository, github_com),
            expected,
            "{issue_number} on {repository}"
        );
    }
}

#[test]
fn forge_issue_numbers_deliver_canonical_links_across_repositories_and_forges() {
    for url in [
        "https://tenant.ghe.com/acme/api/issues/12",
        "https://tenant.ghe.com/acme/-/issues/12",
        "https://ghe.example/acme/-/issues/12",
        "https://ghe.example:8443/install/acme/api/issues/12",
        "https://ghe.example/-/install/acme/api/issues/12",
        "https://gitlab.com/group/subgroup/api/-/issues/12",
        "https://gitlab.example/install/group/api/-/issues/12",
        "https://gitlab.com/group/subgroup/api/-/work_items/12",
        "https://gitlab.example/install/group/api/-/work_items/12",
        "https://gitlab.example/-/install/group/api/-/work_items/12",
        "https://forge.example/install/acme/api/issues/12",
        "https://forge.example/-/install/acme/api/issues/12",
    ] {
        for github_com in [false, true] {
            let (title, source_issue, link) =
                linked(&format!("{url}?view=1#comment"), "acme/api", github_com);
            assert_eq!(title, "fix: repair checkout");
            assert_eq!(
                source_issue, None,
                "never close/comment on an unrelated numeric issue"
            );
            assert_eq!(link, Some(format!("Issue: {url}")));
        }
    }
}

#[test]
fn jira_keys_lead_the_title_once_as_a_whole_token() {
    let title = |title: &str| {
        delivery_input(&json!({
            "title": title,
            "description": "d",
            "issueNumber": "https://acme.atlassian.net/browse/PAY-412"
        }))
        .assert_value()
        .title
    };
    assert_eq!(title("PAY-412: handle refunds"), "PAY-412: handle refunds");
    assert_eq!(title("fix(PAY-412): refunds"), "fix(PAY-412): refunds");
    assert_eq!(
        title("fix: PAY-4120 refunds"),
        "PAY-412: fix: PAY-4120 refunds"
    );
    assert_eq!(
        title("fix: XPAY-412 refunds"),
        "PAY-412: fix: XPAY-412 refunds"
    );
    assert_eq!(title("pay-412 refunds"), "pay-412 refunds");
    assert_eq!(title(" "), "PAY-412");
}
