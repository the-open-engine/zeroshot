use super::*;

fn parsed(value: &str) -> IssueRef {
    parse_issue_url(value).unwrap_or_else(|error| panic!("{value}: {error}"))
}

#[test]
fn accepted_forms_canonicalize() {
    for (input, tracker, site, key, url) in [
        (
            "https://github.com/acme/api/issues/12",
            IssueTracker::GitHub,
            "https://github.com",
            "acme/api#12",
            "https://github.com/acme/api/issues/12",
        ),
        (
            "https://github.com/acme/api.js/issues/12?q=1#issuecomment-3",
            IssueTracker::GitHub,
            "https://github.com",
            "acme/api.js#12",
            "https://github.com/acme/api.js/issues/12",
        ),
        (
            "https://github.com/alice_acme/repo/issues/1",
            IssueTracker::GitHub,
            "https://github.com",
            "alice_acme/repo#1",
            "https://github.com/alice_acme/repo/issues/1",
        ),
        (
            "https://acme.atlassian.net/browse/PAY-412?selectedIssue=PAY-7",
            IssueTracker::Jira,
            "https://acme.atlassian.net",
            "PAY-412",
            "https://acme.atlassian.net/browse/PAY-412",
        ),
        (
            "https://acme.atlassian.net/browse/pay-412",
            IssueTracker::Jira,
            "https://acme.atlassian.net",
            "PAY-412",
            "https://acme.atlassian.net/browse/PAY-412",
        ),
        (
            "https://ACME.atlassian.net/jira/software/c/projects/PAY/issues/PAY-412?filter=x",
            IssueTracker::Jira,
            "https://acme.atlassian.net",
            "PAY-412",
            "https://acme.atlassian.net/browse/PAY-412",
        ),
        (
            "https://acme.atlassian.net/jira/software/c/projects/PAY/boards/1?selectedIssue=PAY-7",
            IssueTracker::Jira,
            "https://acme.atlassian.net",
            "PAY-7",
            "https://acme.atlassian.net/browse/PAY-7",
        ),
        (
            "https://acme.atlassian.net/jira/servicedesk/projects/SD/queues/custom/1/SD-9",
            IssueTracker::Jira,
            "https://acme.atlassian.net",
            "SD-9",
            "https://acme.atlassian.net/browse/SD-9",
        ),
        (
            "https://linear.app/Acme/issue/eng-42/add-a-parser?x=1#comment",
            IssueTracker::Linear,
            "https://linear.app/acme",
            "ENG-42",
            "https://linear.app/acme/issue/ENG-42",
        ),
        (
            "https://linear.app/acme/issue/ENG-42",
            IssueTracker::Linear,
            "https://linear.app/acme",
            "ENG-42",
            "https://linear.app/acme/issue/ENG-42",
        ),
    ] {
        let issue = parsed(input);
        assert_eq!(
            (
                issue.tracker,
                issue.site.as_str(),
                issue.key.as_str(),
                issue.url.as_str()
            ),
            (tracker, site, key, url),
            "{input}"
        );
        assert_eq!(
            parsed(&issue.url),
            issue,
            "canonical form is stable: {input}"
        );
    }
}

#[test]
fn rejected_forms() {
    for input in [
        "",
        "http://github.com/acme/api/issues/1",
        "https://github.com/acme/api/pull/1",
        "https://github.com/acme/api/issues/01",
        "https://github.com/acme/api/issues/0",
        "https://github.com/acme/api/issues",
        "https://github.com/acme/../issues/1",
        "https://github.com:444/acme/api/issues/1",
        "https://user@github.com/acme/api/issues/1",
        "https://acme.atlassian.net.evil.com/projects/PAY/issues/PAY-1",
        "https://acme.atlassian.net/browse/PAY",
        "https://acme.atlassian.net/browse/1PAY-1",
        "https://acme.atlassian.net/jira/software/c/projects/PAY/boards/1",
        "https://acme.atlassian.net/wiki/spaces/PAY-1?selectedIssue=PAY-1",
        "https://linear.app/acme/project/ENG-42",
        "https://linear.app/acme/issue/ENG-42/slug/extra",
        "https://linear.app/acme/issue/ENG",
        "https://linear.app.evil.com/acme/issue/ENG-1",
    ] {
        assert_eq!(
            parse_issue_url(input),
            Err(IssueUrlError::Unsupported),
            "{input}"
        );
    }
    let long = format!("https://linear.app/acme/issue/ENG-1/{}", "a".repeat(2_048));
    assert_eq!(parse_issue_url(&long), Err(IssueUrlError::Unsupported));
}

#[test]
fn custom_jira_domains_get_a_hint() {
    for input in [
        "https://jira.acme.com/browse/PAY-412",
        "https://atlassian.net/browse/PAY-412",
        "https://acme.atlassian.net.evil.com/browse/PAY-412",
    ] {
        assert_eq!(
            parse_issue_url(input),
            Err(IssueUrlError::JiraCustomDomain),
            "{input}"
        );
    }
}

#[test]
fn issue_field_accepts_empty_numbers_and_urls() {
    assert_eq!(parse_issue_field(""), Ok(None));
    assert_eq!(parse_issue_field("42"), Ok(Some(IssueField::Number(42))));
    for invalid in ["0", "042", "-1", "+1", " 1", "abc", "#12"] {
        assert_eq!(
            parse_issue_field(invalid),
            Err(IssueUrlError::Unsupported),
            "{invalid}"
        );
    }
    let Ok(Some(IssueField::Url(issue))) = parse_issue_field("https://linear.app/a/issue/X-1")
    else {
        panic!("Linear URL is an issue field");
    };
    assert_eq!(issue.key, "X-1");
}

#[test]
fn github_issue_splits_its_key() {
    assert_eq!(
        parsed("https://github.com/acme/api/issues/12").github_issue(),
        Some(("acme/api", 12))
    );
    assert_eq!(
        parsed("https://linear.app/a/issue/X-1").github_issue(),
        None
    );
}

#[test]
fn forge_issue_links_are_canonical_and_do_not_claim_github_com_identity() {
    for url in [
        "https://tenant.ghe.com/acme/api/issues/12",
        "https://tenant.ghe.com/acme/-/issues/12",
        "https://ghe.example/acme/-/issues/12",
        "https://ghe.example:8443/install/acme/api/issues/12",
        "https://ghe.example/-/install/acme/api/issues/12",
        "https://ghe.example/install/-/acme/api/issues/12",
        "https://gitlab.com/acme/subgroup/issues/-/issues/12",
        "https://gitlab.example/install/group/subgroup/api/-/issues/12",
        "https://gitlab.com/group/subgroup/api/-/work_items/12",
        "https://gitlab.example/install/group/subgroup/api/-/work_items/12",
        "https://gitlab.example/-/install/group/subgroup/api/-/issues/12",
        "https://gitlab.example/install/-/group/subgroup/api/-/work_items/12",
        "https://forge.example/install/acme/api/issues/12",
        "https://forge.example/-/install/acme/api/issues/12",
        "https://forge.example/install/-/acme/api/issues/12",
    ] {
        let issue = parsed(&format!("{url}/?view=1#comment"));
        assert_eq!(issue.url, url);
        assert_eq!(issue.tracker, IssueTracker::Forge);
        assert_eq!(issue.github_issue(), None);
        assert_eq!(parsed(&issue.url), issue);
        assert!(matches!(
            parse_issue_field(url),
            Ok(Some(IssueField::Url(_)))
        ));
    }
    for url in [
        "http://ghe.example/acme/api/issues/12",
        "https://user:password@ghe.example/acme/api/issues/12",
        "https://ghe.example/acme/api/pull/12",
        "https://ghe.example/-/install/acme/api/pull/12",
        "https://forge.example/acme/api/pulls/12",
        "https://gitlab.example/acme/api/-/merge_requests/12",
        "https://gitlab.example/acme/api/-/issues/12/notes",
        "https://gitlab.example/-/install/acme/api/-/issues/12/notes",
        "https://gitlab.example/acme/api/-/issues/012",
        "https://gitlab.example/acme/api/-/work_items/012",
        "https://gitlab.example/acme/api/-/work_items/12/notes",
        "https://ghe.example/install/../acme/api/issues/12",
        "https://forge.example/acme%2Fapi/issues/12",
        "https://forge.example/acme/api/issues/0",
        "https://forge.example/acme/api/issues/12/extra",
        "https://forge.example/-/install/acme/api/issues/12/extra",
    ] {
        assert!(parse_issue_url(url).is_err(), "{url}");
    }
}
