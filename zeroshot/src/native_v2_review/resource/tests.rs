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
#[test]
fn installation_origins_match_the_authenticated_api_and_anonymous_tenant_check() {
    for (provider, base, field, origins) in [
        (
            "source.github",
            "https://github.com",
            "GH_TOKEN",
            &["https://api.github.com"][..],
        ),
        (
            "source.github",
            "https://org.ghe.com",
            "GH_TOKEN",
            &["https://api.org.ghe.com"],
        ),
        (
            "source.github",
            "https://git.example:8443/prefix",
            "GH_TOKEN",
            &["https://git.example:8443"],
        ),
        (
            "source.gitlab",
            "https://git.example/root",
            "GITLAB_TOKEN",
            &["https://git.example"],
        ),
        (
            "source.forgejo",
            "https://forge.example/root",
            "FORGEJO_TOKEN",
            &["https://forge.example"],
        ),
        (
            "source.azure-devops",
            "https://dev.azure.com/org",
            "AZURE_DEVOPS_TOKEN",
            &[
                "https://dev.azure.com",
                "https://vssps.dev.azure.com",
                "https://vsaex.dev.azure.com",
            ],
        ),
        (
            "source.azure-devops",
            "https://server.example/tfs/Collection",
            "AZURE_DEVOPS_TOKEN",
            &["https://server.example"],
        ),
        (
            "tracker.linear",
            "https://linear.app/org",
            "LINEAR_API_KEY",
            &["https://api.linear.app"],
        ),
        (
            "tracker.jira",
            "https://org.atlassian.net",
            "JIRA_API_TOKEN",
            &["https://api.atlassian.com"],
        ),
    ] {
        let routes = super::resource_origins(|name| match name {
            "RESOURCE_PROVIDER" => Some(provider),
            "RESOURCE_BASE_URL" => Some(base),
            "RESOURCE_WEB_URL" => Some("https://alias.example"),
            "JIRA_CLOUD_ID" => Some("abc-123"),
            _ => None,
        })
        .unwrap();
        assert_eq!(routes.credential_field, field);
        assert_eq!(routes.authenticated, origins);
        assert_eq!(
            routes.anonymous.as_deref(),
            (provider == "tracker.jira").then_some(base)
        );
    }
}

#[test]
fn resource_origins_require_a_supported_installation_and_scope_jira_site_tokens() {
    let routes = |provider, base| {
        super::resource_origins(|name| match name {
            "RESOURCE_PROVIDER" => provider,
            "RESOURCE_BASE_URL" => base,
            _ => None,
        })
    };
    let site = "https://org.atlassian.net";
    let jira = routes(Some("tracker.jira"), Some(site)).unwrap();
    assert_eq!(jira.authenticated, [site]);
    assert!(jira.anonymous.is_none());
    assert!(routes(None, Some(site)).is_err());
    assert!(routes(Some("source.forgejo"), None).is_err());
    assert!(routes(Some("source.unknown"), Some(site)).is_err());
}

#[test]
fn linked_form_collects_only_fields_not_provided_by_the_resource() {
    let schema = record(&[
        ("task", PayloadType::String, true),
        ("url", PayloadType::String, true),
        ("issueNumber", PayloadType::String, false),
        (
            "context",
            record(&[("title", PayloadType::String, true)]),
            true,
        ),
        ("count", PayloadType::Integer, true),
    ]);
    let resolve = |kind, authored: Value| {
        let mut resource = snapshot();
        resource.kind = kind;
        if kind == ResourceKind::Issue {
            resource.url = "https://github.com/acme/project/issues/17".into();
        }
        resource
            .project_with(
                &schema,
                ResourceOptions {
                    authored: Some(&authored),
                    ..Default::default()
                },
            )
            .map(|prepared| prepared.initial_input)
    };
    let pr = ResourceKind::PullRequest;
    let issue = ResourceKind::Issue;
    let input = resolve(pr, json!({"task":"Fix retries","count":2})).unwrap();
    assert_eq!(input["context"], json!({"title":"Fix"}));
    assert_eq!(input["count"], 2);
    assert!(input.get("issueNumber").is_none());
    assert!(input["task"].as_str().unwrap().starts_with("Fix retries"));
    for invalid in [
        json!({"count":2}),
        json!({"task":"  ","count":2}),
        json!({"task":"Fix","count":"2"}),
        json!({"task":"Fix","count":2,"issueNumber":"1"}),
        json!({"task":"Fix","count":2,"url":"other"}),
    ] {
        assert!(resolve(pr, invalid).is_err());
    }
    let input = resolve(issue, json!({"count":2})).unwrap();
    assert_eq!(input["issueNumber"], input["url"]);
    assert!(input["task"].as_str().unwrap().contains("Review me"));
    assert!(resolve(issue, json!({"count":2,"task":"Override"})).is_err());
}

#[test]
fn optional_pr_task_is_omitted_only_for_forms() {
    let schema = record(&[("task", PayloadType::String, false)]);
    for authored in [json!({}), json!({"task":""}), json!({"task":"  "})] {
        let input = snapshot()
            .project_with(
                &schema,
                ResourceOptions {
                    authored: Some(&authored),
                    ..Default::default()
                },
            )
            .unwrap()
            .initial_input;
        assert_eq!(input, json!({}));
    }
    let legacy = snapshot().project(&schema).unwrap();
    assert!(
        legacy.initial_input["task"]
            .as_str()
            .unwrap()
            .starts_with("Review pull request")
    );
}

#[test]
fn forms_reject_required_facts_unavailable_for_the_link_kind() {
    let issue = record(&[("issueNumber", PayloadType::String, true)]);
    assert!(remaining_input(&issue, ResourceKind::PullRequest).is_err());
    let context = record(&[(
        "reviewScope",
        record(&[("headBranch", PayloadType::String, true)]),
        true,
    )]);
    let review = record(&[("context", context, true)]);
    assert!(remaining_input(&review, ResourceKind::Issue).is_err());
    assert!(remaining_input(&review, ResourceKind::PullRequest).is_ok());
}

#[test]
fn form_validation_preserves_file_selections_and_typed_scalars() {
    let schema = record(&[
        ("url", PayloadType::String, true),
        ("attachment", PayloadType::Filepath, true),
        (
            "priority",
            serde_json::from_value(json!({"kind":"enum","values":["high","low"]})).unwrap(),
            true,
        ),
        ("marker", PayloadType::Null, true),
        ("enabled", PayloadType::Boolean, true),
        ("amount", PayloadType::Number, true),
    ]);
    let mut authored = json!({
        "attachment":{"kind":"target","selection":{
            "address":{"scope":{"kind":"user"},"path":"input file"},"member":""
        }},
        "priority":"high","marker":null,"enabled":false,"amount":1.25
    });
    let submit = |value: &Value| {
        snapshot().project_with(
            &schema,
            ResourceOptions {
                authored: Some(value),
                ..Default::default()
            },
        )
    };
    let mut result = submit(&authored).unwrap().initial_input;
    assert_eq!(
        result.as_object_mut().unwrap().remove("url").unwrap(),
        snapshot().url
    );
    assert_eq!(result, authored);
    authored["priority"] = json!("unknown");
    assert!(submit(&authored).is_err());
    authored["priority"] = json!("low");
    authored["attachment"] = json!({"kind":"target"});
    assert!(submit(&authored).is_err());
}
