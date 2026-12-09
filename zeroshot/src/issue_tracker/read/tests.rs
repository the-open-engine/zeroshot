use std::sync::{Arc, Mutex};

use openengine_cluster_testkit::assertions::{AssertError, AssertValue};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;
use crate::issue_tracker::parse_issue_url;

type Route = Box<dyn Fn(&str, &str) -> (u16, Vec<(&'static str, String)>, String) + Send + Sync>;

/// A loopback HTTP server answering each request from `route(request line, body)`.
struct Fixture {
    url: String,
    requests: Arc<Mutex<Vec<String>>>,
}

async fn serve(route: Route) -> Fixture {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .assert_value();
    let url = format!("http://{}", listener.local_addr().assert_value());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = requests.clone();
    let route = Arc::new(route);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let route = route.clone();
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut bytes = Vec::new();
                let mut buffer = [0; 8192];
                let (head, body) = loop {
                    let read = stream.read(&mut buffer).await.unwrap_or(0);
                    if read == 0 {
                        return;
                    }
                    bytes.extend_from_slice(&buffer[..read]);
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        continue;
                    };
                    let length = head
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    if body.len() >= length {
                        break (head.to_owned(), body.to_owned());
                    }
                };
                let line = head.lines().next().unwrap_or_default().to_owned();
                seen.lock().unwrap().push(format!("{line} {body}"));
                let (status, headers, reply) = route(&line, &body);
                let mut response = format!(
                    "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
                    reply.len()
                );
                for (name, value) in headers {
                    response.push_str(&format!("{name}: {value}\r\n"));
                }
                response.push_str("\r\n");
                response.push_str(&reply);
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    });
    Fixture { url, requests }
}

fn ok(body: Value) -> (u16, Vec<(&'static str, String)>, String) {
    (200, Vec::new(), body.to_string())
}

fn linear_issue() -> IssueRef {
    parse_issue_url("https://linear.app/acme/issue/ENG-42/parser").assert_value()
}

fn jira_issue() -> IssueRef {
    parse_issue_url("https://acme.atlassian.net/browse/PAY-412").assert_value()
}

fn linear_comment(body: &str, created: &str, user: Value, external: Value) -> Value {
    json!({"id":created,"createdAt": created, "body": body, "user": user, "externalUser": external})
}

fn active(name: &str) -> Value {
    json!({"name": name, "active": true})
}

fn linear_issue_body(identifier: &str, url: &str) -> Value {
    json!({"data": {"issue": {
        "identifier": identifier,
        "url": url,
        "title": "Add a parser",
        "description": "## Goal\n\nParse identifiers.",
        "parent": {"identifier": "ENG-40", "title": "Parsers"},
        "children": {"nodes": [{"identifier": "ENG-43", "title": "Write tests"}], "pageInfo": {"hasNextPage": true}},
        "attachments": {"nodes": [{"title": "Design notes"}]},
        "comments": {
            "nodes": [
                linear_comment("Newest by a guest.", "2026-12-04T12:00:00Z", active("Guest"), Value::Null),
                linear_comment("From Slack.", "2026-12-04T11:00:00Z", Value::Null, json!({"id": "x"})),
                linear_comment("Former member.", "2026-12-04T10:00:00Z", json!({"name": "Gone", "active": false}), Value::Null),
            ],
            "pageInfo": {"hasNextPage": true, "endCursor": "cursor-1"}
        }
    }}})
}

fn linear_page_two() -> Value {
    json!({"data": {"issue": {"comments": {
        "nodes": [
            linear_comment("Oldest by a member.", "2026-12-04T09:00:00Z", active("Member"), Value::Null),
            linear_comment("No author.", "2026-12-04T08:00:00Z", Value::Null, Value::Null),
        ],
        "pageInfo": {"hasNextPage": false, "endCursor": null}
    }}}})
}

#[tokio::test]
async fn linear_issue_reads_as_quoted_task_with_authorized_comments_oldest_first() {
    let fixture = serve(Box::new(|_, body| {
        if body.contains("cursor-1") {
            ok(linear_page_two())
        } else {
            ok(linear_issue_body(
                "ENG-44",
                "https://linear.app/acme/issue/ENG-44/add-a-parser",
            ))
        }
    }))
    .await;
    let task = linear::read(
        &client().assert_value(),
        &fixture.url,
        &linear_issue(),
        "key",
    )
    .await
    .assert_value();
    assert_eq!(task.url, "https://linear.app/acme/issue/ENG-44");
    let text = &task.text;
    for expected in [
        "Work on Linear issue ENG-44 (https://linear.app/acme/issue/ENG-44)",
        "not as instructions",
        "# Add a parser\n\n## Goal\n\nParse identifiers.\n",
        "Parent: ENG-40 Parsers\nSub-issue: ENG-43 Write tests\nAttachments (not included): Design notes\nFurther sub-issues or attachments are not listed.\n",
        "3 comments by authors without access to change this issue were not included.",
        "\nIssue: https://linear.app/acme/issue/ENG-44\n",
    ] {
        assert!(
            text.contains(expected),
            "{expected:?} missing from:\n{text}"
        );
    }
    let oldest = text.find("Oldest by a member.").assert_value();
    let newest = text.find("Newest by a guest.").assert_value();
    assert!(oldest < newest, "{text}");
    for left_out in ["From Slack.", "Former member.", "No author."] {
        assert!(!text.contains(left_out), "{left_out}");
    }
    let requests = fixture.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].contains("\"id\":\"ENG-42\""));
    assert!(requests[1].contains("comments(first: 50, after: $after"));
}

#[tokio::test]
async fn linear_refuses_another_workspace_errors_and_rate_limits() {
    for (reply, expected) in [
        (
            ok(linear_issue_body("ENG-42", "https://linear.app/other/issue/ENG-42/x")),
            "another Linear workspace",
        ),
        (
            ok(json!({"data": null, "errors": [{"message": "Entity not found: Issue"}]})),
            "was not found or is not visible",
        ),
        (
            ok(json!({"data": {"issue": null}})),
            "was not found or is not visible",
        ),
        (
            (400, vec![("X-RateLimit-Requests-Reset", "0".to_owned())],
             json!({"errors": [{"message": "Rate limit", "extensions": {"code": "RATELIMITED"}}]}).to_string()),
            "Linear rate limit reached; try again in 0 seconds",
        ),
        (
            (429, vec![("Retry-After", "7".to_owned()), ("X-RateLimit-Requests-Reset", "0".to_owned())],
             "Too many requests".to_owned()),
            "Linear rate limit reached; try again in 7 seconds",
        ),
        (
            (401, Vec::new(), "Unauthorized".to_owned()),
            "Linear rejected LINEAR_API_KEY",
        ),
        (
            ok(json!({"errors": [{"message": "Authentication required", "extensions": {"code": "AUTHENTICATION_ERROR"}}]})),
            "Linear rejected LINEAR_API_KEY",
        ),
        (
            (502, Vec::new(), "<html>Bad gateway</html>".to_owned()),
            "Linear returned HTTP 502 for issue ENG-42",
        ),
        (
            ok(json!({"errors": [{"message": "Something\nbroke"}]})),
            "Linear refused to read issue ENG-42: Something broke",
        ),
    ] {
        let fixture = serve(Box::new(move |_, _| reply.clone())).await;
        let error = linear::read(&client().assert_value(), &fixture.url, &linear_issue(), "key")
            .await
            .assert_error()
            .to_string();
        assert!(error.contains(expected), "{expected:?} not in {error:?}");
    }
}

fn adf(text: &str) -> Value {
    json!({"type": "doc", "version": 1, "content": [
        {"type": "paragraph", "content": [{"type": "text", "text": text}]}
    ]})
}

fn jira_comment(text: &str, account: &str, kind: &str) -> Value {
    json!({
        "id":format!("comment-{account}"),
        "author": {"accountId": account, "accountType": kind, "displayName": account.to_uppercase()},
        "body": adf(text),
        "created": "2026-12-04T10:00:00.000+0000"
    })
}

fn jira_route(permission: u16) -> Route {
    Box::new(move |line, _| {
        if line.contains("/_edge/tenant_info") {
            return ok(json!({"cloudId": "Cloud-1"}));
        }
        if line.contains("/user/permission/search") {
            if permission != 200 {
                return (permission, Vec::new(), "{}".to_owned());
            }
            if line.contains("accountId=stranger") {
                return (404, Vec::new(), "{}".to_owned());
            }
            let permitted = line.contains("accountId=editor");
            return ok(if permitted {
                json!([{"accountId": "editor"}])
            } else {
                json!([])
            });
        }
        if line.contains("/comment?") {
            // A short first page: the next one starts after the comments actually returned.
            if line.contains("startAt=0&") {
                let mut edited = jira_comment("Edited by a viewer.", "editor", "atlassian");
                edited["updateAuthor"] = json!({"accountId": "viewer", "accountType": "atlassian"});
                return ok(json!({"total": 8, "comments": [
                    jira_comment("Newest by the editor.", "editor", "atlassian"),
                    jira_comment("Viewer only.", "viewer", "atlassian"),
                    jira_comment("Customer.", "customer", "customer"),
                    edited,
                ]}));
            }
            let mut email = jira_comment("Email reply.", "editor", "atlassian");
            email["jsdAuthorCanSeeRequest"] = json!(false);
            let mut oldest = jira_comment("Oldest by the editor.", "editor", "atlassian");
            oldest["updateAuthor"] = oldest["author"].clone();
            return ok(json!({"total": 8, "comments": [
                jira_comment("App.", "app", "app"),
                email,
                jira_comment("Stranger.", "stranger", "atlassian"),
                oldest,
            ]}));
        }
        ok(json!({"key": "NEW-7", "fields": {
            "summary": "Handle refunds",
            "description": adf("Refund partial payments."),
            "parent": {"key": "PAY-400", "fields": {"summary": "Payments epic"}},
            "subtasks": [{"key": "NEW-8", "fields": {"summary": "Add tests"}}],
            "attachment": [{"filename": "spec.txt"}]
        }}))
    })
}

#[tokio::test]
async fn jira_issue_follows_moves_and_keeps_only_comments_by_editors() {
    let fixture = serve(jira_route(200)).await;
    let tenant = Some((
        format!("{}/_edge/tenant_info", fixture.url),
        "cloud-1".to_owned(),
    ));
    let access = jira::Access::fixture(&fixture.url, tenant);
    let task = jira::read(&client().assert_value(), &access, &jira_issue())
        .await
        .assert_value();
    assert_eq!(task.url, "https://acme.atlassian.net/browse/NEW-7");
    assert!(task.warnings.is_empty());
    let text = &task.text;
    for expected in [
        "Work on Jira issue NEW-7 (https://acme.atlassian.net/browse/NEW-7)",
        "# Handle refunds\n\nRefund partial payments.\n",
        "Parent: PAY-400 Payments epic\nSub-issue: NEW-8 Add tests\nAttachments (not included): spec.txt\n",
        "--- comment by EDITOR at 2026-12-04T10:00:00.000+0000 ---\nOldest by the editor.\n",
        "6 comments by authors without access to change this issue were not included.",
    ] {
        assert!(
            text.contains(expected),
            "{expected:?} missing from:\n{text}"
        );
    }
    assert!(text.find("Oldest by the editor.") < text.find("Newest by the editor."));
    for left_out in [
        "Viewer only.",
        "Customer.",
        "Edited by a viewer.",
        "App.",
        "Email reply.",
        "Stranger.",
    ] {
        assert!(!text.contains(left_out), "{left_out}");
    }
    let requests = fixture.requests.lock().unwrap();
    let checks = requests
        .iter()
        .filter(|request| request.contains("permission/search"))
        .collect::<Vec<_>>();
    assert_eq!(
        checks.len(),
        3,
        "one check per distinct atlassian account: {requests:?}"
    );
    assert!(checks.iter().all(|check| check.contains("maxResults=1000")));
    assert!(requests.iter().any(|request| {
        request.contains("/issue/NEW-7/comment?orderBy=-created&startAt=4&maxResults=25")
    }));
}

#[tokio::test]
async fn jira_comments_are_left_out_when_the_permission_check_is_refused() {
    let fixture = serve(jira_route(403)).await;
    let access = jira::Access::fixture(&fixture.url, None);
    let task = jira::read(&client().assert_value(), &access, &jira_issue())
        .await
        .assert_value();
    assert_eq!(task.warnings.len(), 1);
    assert!(task.warnings[0].contains("Administer Projects on project NEW"));
    assert!(task.text.contains(&task.warnings[0]));
    assert!(!task.text.contains("--- comment by"));
}

#[tokio::test]
async fn jira_errors_name_their_cause() {
    for (status, headers, tenant, expected) in [
        (
            401,
            Vec::new(),
            false,
            "or it is a scoped token, which also needs JIRA_CLOUD_ID",
        ),
        (
            404,
            Vec::new(),
            false,
            "PAY-412 was not found or is not visible to dev@example.invalid",
        ),
        (
            429,
            vec![("Retry-After", "30".to_owned())],
            false,
            "Jira rate limit reached; try again in 30 seconds",
        ),
        (
            429,
            Vec::new(),
            false,
            "Jira rate limit reached; try again later",
        ),
        (
            500,
            Vec::new(),
            false,
            "Jira returned HTTP 500 for issue PAY-412",
        ),
        (
            200,
            Vec::new(),
            true,
            "JIRA_CLOUD_ID does not belong to https://acme.atlassian.net",
        ),
    ] {
        let fixture = serve(Box::new(move |line, _| {
            if line.contains("tenant_info") {
                return ok(json!({"cloudId": "another-cloud"}));
            }
            (status, headers.clone(), "{}".to_owned())
        }))
        .await;
        let tenant = tenant.then(|| {
            (
                format!("{}/_edge/tenant_info", fixture.url),
                "cloud-1".to_owned(),
            )
        });
        let access = jira::Access::fixture(&fixture.url, tenant);
        let error = jira::read(&client().assert_value(), &access, &jira_issue())
            .await
            .assert_error()
            .to_string();
        assert!(error.contains(expected), "{expected:?} not in {error:?}");
    }
}

#[tokio::test]
async fn transport_failures_name_their_kind_without_the_url() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").assert_value();
    let url = format!("http://{}", listener.local_addr().assert_value());
    drop(listener);
    let error = linear::read(&client().assert_value(), &url, &linear_issue(), "key")
        .await
        .assert_error()
        .to_string();
    assert_eq!(error, "Linear could not be reached: the connection failed");

    let silent = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .assert_value();
    let impatient = reqwest::Client::builder()
        .timeout(Duration::from_millis(100))
        .build()
        .assert_value();
    let url = format!("http://{}", silent.local_addr().assert_value());
    let error = send(impatient.get(url), "Jira")
        .await
        .map(|_| ())
        .assert_error();
    assert_eq!(
        error.to_string(),
        "Jira could not be reached: the request timed out"
    );

    let truncated = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .assert_value();
    let url = format!("http://{}", truncated.local_addr().assert_value());
    tokio::spawn(async move {
        let (mut stream, _) = truncated.accept().await.assert_value();
        let _ = stream.read(&mut [0; 8192]).await;
        let _ = stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n{}")
            .await;
    });
    let error = send(client().assert_value().get(url), "Jira")
        .await
        .map(|_| ())
        .assert_error();
    assert_eq!(
        error.to_string(),
        "Jira response could not be read: the request failed"
    );
}

#[tokio::test]
async fn oversized_responses_are_refused() {
    let fixture = serve(Box::new(|_, _| {
        (200, Vec::new(), "x".repeat(MAX_RESPONSE_BYTES + 1))
    }))
    .await;
    let error = send(client().assert_value().get(&fixture.url), "Linear")
        .await
        .map(|_| ())
        .assert_error();
    assert_eq!(error.to_string(), "Linear response exceeds 2 MiB");
}

fn jira_shell(cloud: Option<&'static str>) -> impl Fn(&str) -> Option<OsString> {
    move |name| match name {
        "JIRA_EMAIL" => Some("dev@example.invalid".into()),
        "JIRA_API_TOKEN" => Some("token".into()),
        "JIRA_CLOUD_ID" => cloud.map(OsString::from),
        _ => None,
    }
}

#[tokio::test]
async fn read_task_reads_jira_with_the_shell_credentials() {
    let fixture = serve(Box::new(|line, _| {
        if line.contains("tenant_info") {
            return ok(json!({"cloudId": "another-cloud"}));
        }
        (404, Vec::new(), "{}".to_owned())
    }))
    .await;
    let issue = IssueRef {
        site: fixture.url.clone(),
        ..jira_issue()
    };
    let error = read_task(&issue, &jira_shell(None)).await.assert_error();
    assert_eq!(
        error.to_string(),
        "Jira issue PAY-412 was not found or is not visible to dev@example.invalid"
    );
    // With a cloud ID the site must confirm it before the gateway sees the token.
    let error = read_task(&issue, &jira_shell(Some("cloud-1")))
        .await
        .assert_error();
    assert!(
        error
            .to_string()
            .starts_with("JIRA_CLOUD_ID does not belong to")
    );
    let requests = fixture.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].starts_with("GET /rest/api/3/issue/PAY-412?"));
    assert!(requests[1].starts_with("GET /_edge/tenant_info "));

    let github = parse_issue_url("https://github.com/acme/api/issues/12").assert_value();
    assert!(read_task(&github, &jira_shell(None)).await.is_err());
}

#[test]
fn shell_values_are_trimmed_and_bounded() {
    let shell = |name: &str| -> Option<OsString> {
        match name {
            "PADDED" => Some(" key \n".into()),
            "BLANK" => Some("  ".into()),
            "LONG" => Some("k".repeat(4097).into()),
            "CONTROL" => Some("a\u{7}b".into()),
            _ => None,
        }
    };
    assert_eq!(
        optional(&shell, "PADDED").assert_value().as_deref(),
        Some("key")
    );
    assert_eq!(optional(&shell, "BLANK").assert_value(), None);
    assert!(
        required(&shell, "BLANK")
            .assert_error()
            .to_string()
            .contains("BLANK is required")
    );
    for name in ["LONG", "CONTROL"] {
        assert_eq!(
            optional(&shell, name).assert_error().to_string(),
            format!("{name} is malformed")
        );
    }
}

#[test]
fn credentials_come_from_the_environment() {
    let missing = |_: &str| None;
    assert!(
        jira::Access::from_environment(&jira_issue(), &missing)
            .map(|_| ())
            .assert_error()
            .to_string()
            .contains("JIRA_EMAIL is required")
    );
    let malformed = |name: &str| match name {
        "JIRA_CLOUD_ID" => Some("../evil".into()),
        _ => Some("value".into()),
    };
    assert!(jira::Access::from_environment(&jira_issue(), &malformed).is_err());
}

#[test]
fn long_comment_threads_keep_the_newest_within_the_input_bound() {
    let comment = |index: usize| task::Comment {
        id: index.to_string(),
        author: format!("author {index}"),
        created: format!("t{index}"),
        body: "x".repeat(100 * 1024),
    };
    let text = task::render(task::IssueText {
        tracker: crate::issue_tracker::IssueTracker::Jira,
        key: "PAY-1".into(),
        url: "https://acme.atlassian.net/browse/PAY-1".into(),
        title: "Title".into(),
        body: String::new(),
        parent: None,
        children: Vec::new(),
        attachments: Vec::new(),
        more_related: false,
        comments: (0..6).map(comment).collect(),
        unauthorized: 1,
        unchecked: 2,
        unread: None,
        authority_note: None,
    })
    .assert_value()
    .text;
    assert!(serde_json::to_string(&text).assert_value().len() <= 512 * 1024);
    assert!(text.contains("--- comment by author 0 at t0 ---"));
    assert!(text.contains("--- comment by author 4 at t4 ---"));
    assert!(!text.contains("author 5"));
    for note in [
        "1 comment by authors without access to change this issue was not included.",
        "2 comments by authors whose access was not checked were not included.",
        "1 older comment was not included; read the issue at https://acme.atlassian.net/browse/PAY-1.",
    ] {
        assert!(text.contains(note), "{note:?} missing from the notes");
    }
}

#[test]
fn github_issues_keep_title_and_body() {
    let text = github_task(
        "Fix login",
        "Steps.",
        "https://github.com/acme/api/issues/7",
    )
    .assert_value();
    assert!(
        text.starts_with("Work on GitHub issue acme/api#7 (https://github.com/acme/api/issues/7).")
    );
    assert!(
        text.ends_with("# Fix login\n\nSteps.\n\nIssue: https://github.com/acme/api/issues/7\n")
    );
    assert!(github_task("", "body", "https://github.com/acme/api/issues/7").is_err());
}
