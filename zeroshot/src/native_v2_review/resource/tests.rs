use super::*;
use serde_json::json;

fn record(fields: &[(&str, PayloadType, bool)]) -> PayloadType {
    PayloadType::Record {
        fields: fields
            .iter()
            .map(|(k, t, r)| {
                (
                    openengine_cluster_protocol::FieldName::new(*k).unwrap(),
                    RecordField {
                        value_type: t.clone(),
                        required: *r,
                    },
                )
            })
            .collect(),
    }
}
fn snapshot() -> ResourceSnapshot {
    ResourceSnapshot {
        url: "https://github.com/acme/project/pull/17".into(),
        kind: ResourceKind::PullRequest,
        context: json!({"title":"Fix","body":"Review me","discussion":{"comments":[{"id":"1","body":"kept","email":"omit"}]},"linkedIssues":[],"linkedIssuesStatus":{"status":"unavailable","reason":"no closing relationship API"}}),
        task: None,
        source: None,
        warnings: vec![],
    }
}

#[test]
fn copied_urls_preserve_the_resource_and_reject_ambiguous_or_historical_inputs() {
    for (raw, url, kind) in [
        (
            "https://github.com/acme/r/pull/2/files?utm_source=mail#discussion_r42",
            "https://github.com/acme/r/pull/2",
            ResourceKind::PullRequest,
        ),
        (
            "https://gitlab.example:8443/base/g/r/-/merge_requests/8/diffs#note_19",
            "https://gitlab.example:8443/base/g/r/-/merge_requests/8",
            ResourceKind::PullRequest,
        ),
        (
            "https://example.atlassian.net/jira/software/projects/T/boards/1?selectedIssue=T-8",
            "https://example.atlassian.net/browse/T-8",
            ResourceKind::Issue,
        ),
        (
            "https://jira.example/jira/software/projects/T/boards/1?selectedIssue=T-8#ignored",
            "https://jira.example/jira/software/projects/T/boards/1?selectedIssue=T-8",
            ResourceKind::Issue,
        ),
        (
            "https://ado.example/tfs/Collection/A%20B/_workitems/edit/2#discussion",
            "https://ado.example/tfs/Collection/A%20B/_workitems/edit/2",
            ResourceKind::Issue,
        ),
    ] {
        assert_eq!(resource_url(raw).unwrap(), (url.to_owned(), kind));
    }
    for raw in [
        "https://github.com/a/r/pull/2/files?diff_id=3",
        "https://user@github.com/a/r/pull/1",
        "https://github.com/a/../r/s/pull/2",
        "https://github.com/a/%2E%2E/s/r/pull/2",
        "https://github.com/a/r/merge_requests/4",
        "https://linear.app/a/issue/99",
        "https://evil.test/a%2fr/pull/2",
    ] {
        assert!(resource_url(raw).is_err(), "{raw}")
    }
}

#[test]
fn projections_exclude_undeclared_nested_fields_and_keep_pr_and_issue_ids_distinct() {
    let comments = PayloadType::Array {
        items: Box::new(record(&[("body", PayloadType::String, true)])),
    };
    let context = record(&[("discussion", record(&[("comments", comments, true)]), true)]);
    let schema = record(&[
        ("context", context, true),
        ("issueNumber", PayloadType::String, false),
    ]);
    assert_eq!(
        snapshot().project(&schema).unwrap().initial_input,
        json!({"context":{"discussion":{"comments":[{"body":"kept"}]}}})
    );
    assert!(
        snapshot()
            .project(&record(&[("issueNumber", PayloadType::String, true)]))
            .unwrap_err()
            .contains("issue URL")
    );
}

#[test]
fn partial_requirements_are_explicit_and_strict_array_readers_refuse_them() {
    let links = PayloadType::Array {
        items: Box::new(PayloadType::String),
    };
    fn context(fields: &[(&str, PayloadType, bool)]) -> PayloadType {
        record(&[("context", record(fields), true)])
    }
    assert!(
        snapshot()
            .project(&context(&[("linkedIssues", links.clone(), true)]))
            .is_err()
    );
    let status = record(&[("status", PayloadType::String, true)]);
    let schema = context(&[
        ("linkedIssues", links, true),
        ("linkedIssuesStatus", status, true),
    ]);
    let input = snapshot().project(&schema).unwrap().initial_input;
    assert_eq!(
        input["context"]["linkedIssuesStatus"],
        json!({"status":"unavailable"})
    );
}

#[tokio::test]
async fn connection_cannot_read_a_similarly_named_installation_or_switch_tracker() {
    let request = |url: &str| ResourceRequest {
        submission_key: None,
        url: url.to_owned(),
        input: record(&[("url", PayloadType::String, true)]),
        connection: None,
        branch: None,
        revision: None,
    };
    let values=serde_json::from_value(json!({"RESOURCE_PROVIDER":"tracker.jira","RESOURCE_BASE_URL":"https://linear.app/example"})).unwrap();
    for (url, reason) in [
        ("https://linear.app/example2/issue/T-1", "outside"),
        ("https://linear.app/example/issue/T-1", "provider"),
    ] {
        assert!(
            resolve_connection(&request(url), &values, &Default::default())
                .await
                .unwrap_err()
                .contains(reason)
        );
    }
}

#[tokio::test]
async fn repository_overrides_require_a_forge_repository() {
    for (provider, site, issue) in [
        (
            "tracker.jira",
            "https://example.atlassian.net",
            "browse/T-1",
        ),
        ("tracker.linear", "https://linear.app/example", "issue/T-1"),
    ] {
        let read =
            serde_json::from_value(json!({"RESOURCE_PROVIDER":provider,"RESOURCE_BASE_URL":site}))
                .unwrap();
        let mut request = ResourceRequest {
            url: format!("{site}/{issue}"),
            submission_key: None,
            connection: None,
            revision: None,
            branch: Some(openengine_cluster_protocol::SourceBranchId::new("main").unwrap()),
            input: record(&[("task", PayloadType::String, true)]),
        };
        for _ in 0..2 {
            assert!(
                resolve_connection(&request, &read, &Default::default())
                    .await
                    .unwrap_err()
                    .contains("do not identify a Git repository")
            );
            request.branch = None;
            request.revision =
                Some(openengine_cluster_protocol::SourceRevisionId::new("a".repeat(40)).unwrap());
        }
    }
}

#[tokio::test]
async fn host_resolver_controls_forge_and_tracker_api_connections() {
    use std::sync::{Arc, Mutex};
    use reqwest::dns::{Name, Resolve, Resolving};

    #[derive(Default)]
    struct DenyDns(Mutex<Vec<String>>);
    impl Resolve for DenyDns {
        fn resolve(&self, name: Name) -> Resolving {
            self.0.lock().unwrap().push(name.as_str().to_owned());
            Box::pin(async { Err("test host policy denied DNS".into()) })
        }
    }
    for (site, path, provider, field, api) in [
        (
            "https://forge.example",
            "/org/repo/issues/1",
            "source.forgejo",
            "FORGEJO_TOKEN",
            "forge.example",
        ),
        (
            "https://linear.app/org",
            "/issue/ABC-1",
            "tracker.linear",
            "LINEAR_API_KEY",
            "api.linear.app",
        ),
    ] {
        let dns = Arc::new(DenyDns::default());
        let network = ResourceNetwork::default().with_dns_resolver(dns.clone());
        let connection = serde_json::from_value(
            json!({"RESOURCE_PROVIDER":provider,"RESOURCE_BASE_URL":site,(field):"test"}),
        )
        .unwrap();
        let request = ResourceRequest {
            url: format!("{site}{path}"),
            input: record(&[("task", PayloadType::String, true)]),
            submission_key: None,
            connection: None,
            branch: None,
            revision: None,
        };
        let error = resolve_connection(&request, &connection, &network)
            .await
            .unwrap_err();
        assert!(
            dns.0.lock().unwrap().iter().any(|name| name == api),
            "{provider}: {error}"
        );
    }
}
