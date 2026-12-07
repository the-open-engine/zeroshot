use super::*;

fn policy_refusals() -> Vec<(Value, &'static str)> {
    let valid = policy_page("MERGEABLE", "CLEAN", None, (false, None));
    let mut cases = vec![(json!([]), "no policy pages")];
    for (pointer, value, reason) in [
        ("/data/repository", Value::Null, "repository is missing"),
        ("/data/repository/pullRequest", Value::Null, "PR is missing"),
        (
            "/data/repository/nameWithOwner",
            json!("other/project"),
            "repository differs",
        ),
        (
            "/data/repository/pullRequest/id",
            json!(" "),
            "PR node ID is empty",
        ),
        (
            "/data/repository/pullRequest/number",
            json!(18),
            "PR number differs",
        ),
        (
            "/data/repository/pullRequest/baseRefName",
            json!("other"),
            "base branch differs",
        ),
        (
            "/data/repository/pullRequest/baseRef/name",
            json!("other"),
            "base ref name differs",
        ),
        (
            "/data/repository/pullRequest/headRefName",
            json!("other"),
            "head branch differs",
        ),
        (
            "/data/repository/pullRequest/headRefOid",
            json!("c".repeat(40)),
            "head revision differs",
        ),
        (
            "/data/repository/pullRequest/baseRef/target/oid",
            json!("invalid"),
            "base revision is invalid",
        ),
        (
            "/data/repository/pullRequest/baseRef/compare/baseTarget/oid",
            json!("invalid"),
            "comparison base revision is invalid",
        ),
        (
            "/data/repository/pullRequest/baseRef/compare/baseTarget/oid",
            json!("c".repeat(40)),
            "comparison base differs",
        ),
        (
            "/data/repository/pullRequest/baseRef/compare/headTarget/oid",
            json!("c".repeat(40)),
            "comparison head differs",
        ),
        (
            "/data/repository/pullRequest/commits/nodes",
            json!([]),
            "expected exactly one head commit",
        ),
        (
            "/data/repository/pullRequest/state",
            json!("unknown"),
            "unrecognized PR state",
        ),
    ] {
        let mut page = valid.clone();
        *page.pointer_mut(pointer).unwrap() = value;
        cases.push((json!([page]), reason));
    }
    let mut two_commits = valid.clone();
    let commits = two_commits
        .pointer_mut("/data/repository/pullRequest/commits/nodes")
        .unwrap()
        .as_array_mut()
        .unwrap();
    commits.push(commits[0].clone());
    cases.push((json!([two_commits]), "expected exactly one head commit"));
    for (state, revision, reason) in [
        (
            "OPEN",
            json!({"oid":"c".repeat(40)}),
            "merged PR state is inconsistent",
        ),
        ("MERGED", Value::Null, "merge revision is missing"),
        (
            "MERGED",
            json!({"oid":"invalid"}),
            "merge revision is invalid",
        ),
    ] {
        let mut page = valid.clone();
        let pr = &mut page["data"]["repository"]["pullRequest"];
        pr["merged"] = json!(true);
        pr["state"] = json!(state);
        pr["mergeCommit"] = revision;
        cases.push((json!([page]), reason));
    }
    let mut second = valid.clone();
    second["data"]["repository"] = Value::Null;
    cases.push((json!([valid, second]), "repository is missing"));
    cases
}

fn assert_refusal(error: &SourceDeliveryError, operation: &str, reason: &str) {
    let text = error.to_string();
    assert!(text.contains(operation), "{text}");
    assert!(text.contains(reason), "{text}");
    assert!(!error.retryable_operation(), "{text}");
    assert!(!error.retryable_review_sync(), "{text}");
    assert!(!error.authentication_failed(), "{text}");
    assert!(!error.cleanup_unconfirmed(), "{text}");
    assert!(
        !matches!(
            error,
            SourceDeliveryError::Identity(_) | SourceDeliveryError::Repairable(_)
        ),
        "{text}"
    );
}

#[cfg(unix)]
fn assert_http_refusal(error: &SourceDeliveryError, operation: &str, status: reqwest::StatusCode) {
    let text = format!("{error}\n{error:?}");
    assert!(text.contains(operation), "{text}");
    assert!(text.contains("request denied"), "{text}");
    assert!(!text.contains("test-token"), "{text}");
    assert!(!text.contains('\u{1b}'), "{text}");
    assert_eq!(error.api_status(), Some(status.as_u16()));
    assert_eq!(error.authentication_failed(), status.as_u16() == 401);
    assert_eq!(error.retryable_operation(), status.as_u16() == 503);
    assert_eq!(
        error.retryable_review_sync(),
        matches!(status.as_u16(), 422 | 503)
    );
    assert!(!error.cleanup_unconfirmed());
    assert!(matches!(error, SourceDeliveryError::Api(_)), "{text}");
}

#[cfg(unix)]
#[tokio::test]
async fn native_pr_http_refusals_keep_the_operation_and_classification() {
    use crate::source_code_provider::adapters::core::http_fixture::{IntoResponse, Json};
    use reqwest::StatusCode;
    use std::sync::atomic::{AtomicUsize, Ordering};

    for (operation, method, bound) in [
        ("GitHub find PR", Method::GET, false),
        ("GitHub create PR", Method::POST, false),
        ("GitHub read PR", Method::GET, true),
        ("GitHub patch PR", Method::PATCH, false),
        ("GitHub patch PR", Method::PATCH, true),
    ] {
        for status in [
            StatusCode::OK,
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::UNPROCESSABLE_ENTITY,
            StatusCode::SERVICE_UNAVAILABLE,
        ] {
            let root = tempfile::tempdir().unwrap();
            let request = test_review_request();
            let body = pull_request_body(&request).unwrap();
            let wire = review_wire(&request, Some(&request.title), Some(&body));
            let expected_method = method.clone();
            let count = Arc::new(AtomicUsize::new(0));
            let counted = count.clone();
            let provider = super::merge_tests::http_authority(root.path(), move |request| {
                assert_eq!(request.method, expected_method);
                assert_eq!(
                    request.uri.path(),
                    if operation == "GitHub find PR" || operation == "GitHub create PR" {
                        "/repos/acme/project/pulls"
                    } else {
                        "/repos/acme/project/pulls/17"
                    }
                );
                counted.fetch_add(1, Ordering::SeqCst);
                if status != StatusCode::OK {
                    return (
                        status,
                        Json(json!({"message":"request denied test-token\u{1b}[31m"})),
                    )
                        .into_response();
                }
                Json(if operation == "GitHub find PR" {
                    json!([])
                } else {
                    wire.clone()
                })
                .into_response()
            });
            let credential = SourceDeliveryCredential::token("test-token");
            let result = match operation {
                "GitHub find PR" => provider
                    .find_review(&request, credential)
                    .await
                    .map(|value| assert!(value.is_none())),
                "GitHub create PR" => provider
                    .create_review(&request, credential)
                    .await
                    .map(|value| assert_eq!(value, review())),
                "GitHub read PR" => provider
                    .pull_request(&review(), credential)
                    .await
                    .map(|wire| require_review_identity(&wire, &review()).unwrap()),
                "GitHub patch PR" => provider
                    .patch_review(
                        &review(),
                        (&json!({"title":request.title,"body":body}), bound),
                        credential,
                    )
                    .await
                    .map(|wire| require_review_identity(&wire, &review()).unwrap()),
                _ => unreachable!(),
            };
            if status == StatusCode::OK {
                result.unwrap();
            } else {
                assert_http_refusal(&result.unwrap_err(), operation, status);
            }
            assert_eq!(count.load(Ordering::SeqCst), 1, "must not replay a request");
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn native_policy_http_refusals_keep_the_operation_and_classification() {
    use crate::source_code_provider::adapters::core::http_fixture::{IntoResponse, Json};
    use reqwest::StatusCode;
    use std::sync::atomic::{AtomicUsize, Ordering};

    for branch_rules in [false, true] {
        let operation = if branch_rules {
            "GitHub read branch rules"
        } else {
            "GitHub read merge policy"
        };
        for status in [
            StatusCode::OK,
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
        ] {
            let root = tempfile::tempdir().unwrap();
            let calls = Arc::new(AtomicUsize::new(0));
            let counted = calls.clone();
            let provider = super::merge_tests::http_authority(root.path(), move |request| {
                if branch_rules && request.method == Method::POST {
                    assert_eq!(request.uri.path(), "/graphql");
                    return Json(policy_page_with_merge_capabilities(true, true, true))
                        .into_response();
                }
                assert_eq!(
                    request.method,
                    if branch_rules {
                        Method::GET
                    } else {
                        Method::POST
                    }
                );
                assert_eq!(
                    request.uri.path(),
                    if branch_rules {
                        "/repos/acme/project/rules/branches/main"
                    } else {
                        "/graphql"
                    }
                );
                counted.fetch_add(1, Ordering::SeqCst);
                if status != StatusCode::OK {
                    return (
                        status,
                        Json(json!({"message":"request denied test-token\u{1b}[31m"})),
                    )
                        .into_response();
                }
                Json(if branch_rules {
                    json!([])
                } else {
                    policy_page_with_merge_capabilities(true, true, true)
                })
                .into_response()
            });
            let credential = SourceDeliveryCredential::token("test-token");
            let result = if branch_rules {
                provider
                    .inspect_review(&review(), credential)
                    .await
                    .map(|_| ())
            } else {
                provider
                    .merge_method(&review(), credential, false)
                    .await
                    .map(|method| assert_eq!(method, MergeMethod::Merge))
            };
            if status == StatusCode::OK {
                result.unwrap();
            } else {
                assert_http_refusal(&result.unwrap_err(), operation, status);
            }
            assert_eq!(calls.load(Ordering::SeqCst), 1);
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn native_source_issue_refusals_keep_specific_causes() {
    use crate::source_code_provider::adapters::core::http_fixture::{IntoResponse, Json};
    use crate::source_code_provider::SourceDeliveryIssue;
    use std::sync::atomic::{AtomicUsize, Ordering};

    for (case, operation, reason, expected_calls) in [
        (
            "body",
            "GitHub link source issue",
            "returned PR body differs",
            2,
        ),
        (
            "issue schema",
            "GitHub read source issue",
            "invalid issue response schema",
            2,
        ),
        (
            "comment schema",
            "GitHub read source issue comments",
            "invalid comment list response schema",
            3,
        ),
        (
            "issue denied",
            "GitHub read source issue",
            "request denied",
            2,
        ),
        (
            "comments denied",
            "GitHub read source issue comments",
            "request denied",
            3,
        ),
        (
            "comment denied",
            "GitHub comment on source issue",
            "request denied",
            4,
        ),
        (
            "legacy managed",
            "GitHub refresh PR",
            "unowned legacy issue reference",
            1,
        ),
        (
            "legacy unmanaged",
            "GitHub refresh PR",
            "unowned legacy issue reference",
            1,
        ),
        ("valid", "", "", 4),
    ] {
        let root = tempfile::tempdir().unwrap();
        let request = SourceReviewRequest {
            source_issue: Some(SourceDeliveryIssue { number: 209 }),
            issue_link: None,
            ..test_review_request()
        };
        let body = match case {
            "body" => "Human notes test-token".to_owned(),
            "legacy managed" => format!(
                "{}\n\nCloses #208",
                pull_request_body(&test_review_request()).unwrap()
            ),
            "legacy unmanaged" => "Created by Zeroshot v2.\n\nCloses #208".to_owned(),
            _ => pull_request_body(&request).unwrap(),
        };
        let wire = review_wire(&request, Some(&request.title), Some(&body));
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        let provider = super::merge_tests::http_authority(root.path(), move |request| {
            counted.fetch_add(1, Ordering::SeqCst);
            match request.uri.path() {
                "/repos/acme/project/pulls/17" => {
                    assert!(
                        request.method == Method::GET
                            || (case == "body" && request.method == Method::PATCH)
                    );
                    Json(wire.clone()).into_response()
                }
                "/repos/acme/project/issues/209" => {
                    assert_eq!(request.method, Method::GET);
                    match case {
                        "issue schema" => {
                            Json(json!({"comments":"test-token\u{1b}[31m"})).into_response()
                        }
                        "issue denied" => (
                            reqwest::StatusCode::FORBIDDEN,
                            Json(json!({"message":"request denied test-token"})),
                        )
                            .into_response(),
                        _ => Json(json!({"comments":0})).into_response(),
                    }
                }
                "/repos/acme/project/issues/209/comments" => match request.method {
                    Method::GET => match case {
                        "comment schema" => {
                            Json(json!({"body":"test-token\u{1b}[31m"})).into_response()
                        }
                        "comments denied" => (
                            reqwest::StatusCode::FORBIDDEN,
                            Json(json!({"message":"request denied test-token"})),
                        )
                            .into_response(),
                        _ => Json(json!([])).into_response(),
                    },
                    Method::POST => {
                        assert!(case == "valid" || case == "comment denied");
                        if case == "comment denied" {
                            (
                                reqwest::StatusCode::FORBIDDEN,
                                Json(json!({"message":"request denied test-token"})),
                            )
                                .into_response()
                        } else {
                            Json(json!({})).into_response()
                        }
                    }
                    _ => panic!("unexpected source issue mutation"),
                },
                _ => panic!("unexpected request"),
            }
        });
        let result = source_issue::connect_source_issue(
            &provider,
            &request,
            &review(),
            SourceDeliveryCredential::token("test-token"),
        )
        .await;
        if case == "valid" {
            result.unwrap();
        } else {
            let error = result.unwrap_err();
            assert_refusal(&error, operation, reason);
            assert_eq!(error.api_status(), case.ends_with("denied").then_some(403));
            let text = format!("{error}\n{error:?}");
            assert!(!text.contains("test-token"), "{text}");
            assert!(!text.contains('\u{1b}'));
            assert!(text.len() < 1024);
        }
        assert_eq!(calls.load(Ordering::SeqCst), expected_calls, "{case}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn native_malformed_discovery_and_bound_lookup_name_the_operation() {
    use crate::source_code_provider::adapters::core::http_fixture::{IntoResponse, Json};
    for bound in [false, true] {
        for malformed in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let mut request = test_review_request();
            request.known_review = bound.then(review);
            let (path, operation) = if bound {
                ("/repos/acme/project/pulls/17", "GitHub find bound PR")
            } else {
                ("/repos/acme/project/pulls", "GitHub discover PR")
            };
            let payload = if malformed {
                json!({})
            } else if bound {
                review_wire(&request, None, None)
            } else {
                json!([])
            };
            let reference = json!({"ref":format!("refs/heads/{}", request.head_branch), "object":{"type":"commit","sha":request.head_revision}});
            let provider = super::merge_tests::http_authority(root.path(), move |request| {
                assert_eq!(request.method, Method::GET);
                if request.uri.path() == "/repos/acme/project/git/ref/heads/zeroshot/v2-run" {
                    assert!(!bound);
                    return Json(reference.clone()).into_response();
                }
                assert_eq!(request.uri.path(), path);
                Json(payload.clone()).into_response()
            });
            let credential = SourceDeliveryCredential::token("test-token");
            let result = if bound {
                provider
                    .find_review(&request, credential)
                    .await
                    .map(|receipt| assert_eq!(receipt, Some(review())))
            } else {
                provider
                    .observe_delivery(
                        SourceDeliveryRead {
                            target: &request.target,
                            head_branch: &request.head_branch,
                            known_review: None,
                            include_review: true,
                            include_terminal_reviews: true,
                        },
                        credential,
                    )
                    .await
                    .map(|snapshot| {
                        assert!(snapshot.review.is_none());
                        assert_eq!(
                            snapshot.head_revision.as_deref(),
                            Some(request.head_revision.as_str())
                        );
                    })
            };
            if malformed {
                let error = result.unwrap_err();
                assert_refusal(&error, operation, "invalid response");
                assert_eq!(error.api_status(), None);
            } else {
                result.unwrap();
            }
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn native_marker_refusals_keep_the_condition_and_never_patch_the_body() {
    use crate::source_code_provider::adapters::core::http_fixture::{IntoResponse, Json};
    use crate::source_code_provider::{
        DELIVERY_GENERATED_BODY_START as START, DELIVERY_GENERATED_BODY_END as END,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut request = test_review_request();
    request.known_review = Some(review());
    for (section, reason) in [
        (START.to_owned(), Some("end marker is missing")),
        (
            format!("{START}\n{END}\n{END}"),
            Some("end marker is duplicated"),
        ),
        (
            format!("{END}\n{START}"),
            Some("end marker precedes the start marker"),
        ),
        (pull_request_body(&request).unwrap(), None),
    ] {
        let root = tempfile::tempdir().unwrap();
        let body = format!("Human notes test-token\u{1b}[31mλ🦀\n{section}\nRetain these notes.");
        let wire = review_wire(&request, Some(&request.title), Some(&body));
        let reads = Arc::new(AtomicUsize::new(0));
        let counted = reads.clone();
        let provider = super::merge_tests::http_authority(root.path(), move |request| {
            assert_eq!(
                request.method,
                Method::GET,
                "must preserve the existing body"
            );
            assert_eq!(request.uri.path(), "/repos/acme/project/pulls/17");
            counted.fetch_add(1, Ordering::SeqCst);
            Json(wire.clone()).into_response()
        });
        let result = provider
            .open_or_update_review(&request, SourceDeliveryCredential::token("test-token"))
            .await;
        if let Some(reason) = reason {
            let error = result.unwrap_err();
            assert_refusal(&error, "GitHub refresh PR", reason);
            let text = format!("{error}\n{error:?}");
            assert!(!text.contains("test-token"));
            assert!(!text.contains('\u{1b}'));
            assert!(text.len() < 1024);
        } else {
            assert_eq!(result.unwrap(), review());
        }
        assert_eq!(reads.load(Ordering::SeqCst), 2);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn native_target_queue_refusals_keep_specific_causes_before_git_mutations() {
    use crate::source_code_provider::adapters::core::http_fixture::{IntoResponse, Json};
    let target = test_review_request().target;
    for (repository, queue, reason) in [
        (
            "other/test-token\u{1b}[31m",
            json!({"id":"MQ_exact"}),
            Some("repository differs"),
        ),
        (
            "acme/project",
            json!({"id":" \t\n"}),
            Some("queue ID is empty"),
        ),
        ("acme/project", json!({"id":"MQ_exact"}), None),
    ] {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("no-git-workspace");
        let provider = super::merge_tests::http_authority(root.path(), move |request| {
            assert_eq!(request.method, Method::POST);
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            assert!(
                body["query"]
                    .as_str()
                    .unwrap()
                    .contains("mergeQueue(branch: $branch)")
            );
            assert_eq!(body["variables"]["branch"], "main");
            Json(json!({"data":{"repository":{"nameWithOwner":repository,"mergeQueue":queue}}}))
                .into_response()
        });
        let result = provider
            .reconcile_delivery_target(
                SourceTargetReconciliation {
                    workspace: &workspace,
                    target: &target,
                    commit_message: "candidate",
                },
                SourceDeliveryCredential::token("test-token"),
            )
            .await;
        if let Some(reason) = reason {
            let error = result.unwrap_err();
            assert_refusal(&error, "GitHub target queue policy", reason);
            assert_eq!(error.api_status(), None);
            let text = format!("{error}\n{error:?}");
            assert!(!text.contains("test-token"));
            assert!(!text.contains('\u{1b}'));
        } else {
            assert_eq!(result.unwrap(), SourceTargetIntegration::Deferred);
        }
        assert!(
            !workspace.exists(),
            "queue lookup must not reach Git transport"
        );
    }
}

#[test]
fn policy_refusals_identify_the_failed_condition_without_changing_routing() {
    for (value, reason) in policy_refusals() {
        let error = classify_policy(value, &review())
            .err()
            .expect("must refuse");
        assert_refusal(&error, "GitHub delivery policy", reason);
    }
    let mut merged = policy_page("MERGEABLE", "CLEAN", None, (false, None));
    let pr = &mut merged["data"]["repository"]["pullRequest"];
    pr["merged"] = json!(true);
    pr["state"] = json!("MERGED");
    pr["mergeCommit"] = json!({"oid":"c".repeat(40)});
    assert_eq!(
        classify(merged).state,
        SourceReviewState::Merged {
            merge_revision: "c".repeat(40)
        }
    );
}

#[cfg(unix)]
#[tokio::test]
async fn native_policy_refusals_keep_the_operation_and_make_no_mutations() {
    use crate::source_code_provider::TestReviewCheckpoint;
    use crate::source_code_provider::adapters::core::http_fixture::{IntoResponse, Json};
    for (pages, reason) in policy_refusals()
        .into_iter()
        .filter(|(pages, _)| pages.as_array().unwrap().len() == 1)
    {
        let root = tempfile::tempdir().unwrap();
        let page = pages[0].clone();
        let provider = super::merge_tests::http_authority(root.path(), move |request| {
            assert_eq!(request.method, Method::POST);
            assert_eq!(request.uri.path(), "/graphql");
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            assert!(body["query"].as_str().unwrap().starts_with("\nquery("));
            Json(page.clone()).into_response()
        });
        let credential = SourceDeliveryCredential::token("test-token");
        let error = provider
            .inspect_review(&review(), credential)
            .await
            .unwrap_err();
        assert_refusal(&error, "GitHub delivery policy", reason);
        let error = provider
            .request_merge(&review(), credential, &TestReviewCheckpoint)
            .await
            .unwrap_err();
        assert_refusal(&error, "GitHub delivery policy", reason);
    }
}

#[test]
fn malformed_policy_values_cannot_leak_credentials_across_diagnostic_bounds() {
    let secret = "credential-fragment-that-must-never-survive";
    let hostile = format!(
        "{}\u{1b}[31m{secret}\u{7}{}",
        "λ".repeat(16_320),
        "🦀".repeat(20_000)
    );
    for pointer in [
        "/data/repository/pullRequest/headRefName",
        "/data/repository/pullRequest/state",
        "/data/repository/pullRequest/commits/nodes/0/commit/statusCheckRollup/contexts/nodes/0/__typename",
    ] {
        let mut page = policy_page(
            "MERGEABLE",
            "CLEAN",
            Some(vec![check_run("ci", "COMPLETED", Some("SUCCESS"), true)]),
            (false, None),
        );
        *page.pointer_mut(pointer).unwrap() = json!(hostile);
        let error = classify_policy(json!([page]), &review()).err().unwrap();
        let text = format!("{error}\n{error:?}");
        assert!(text.contains("GitHub delivery policy"), "{text}");
        assert!(!text.contains("credential-fragment"));
        assert!(!text.contains('\u{1b}'));
        assert!(!text.contains('\0'));
        assert!(text.len() < crate::source_code_provider::MAX_SOURCE_API_DIAGNOSTIC_BYTES);
        assert!(!error.retryable_operation());
        assert!(!error.retryable_review_sync());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn native_observation_and_ref_refusals_keep_specific_causes() {
    use crate::source_code_provider::adapters::core::http_fixture::{IntoResponse, Json};
    let request = test_review_request();
    let mut valid = review_wire(&request, None, None);
    valid["state"] = json!("open");
    valid["merged"] = json!(false);
    let reference = json!({"ref":format!("refs/heads/{}", request.head_branch), "object":{"type":"commit", "sha":request.head_revision}});
    for (pointer, value, operation, reason) in [
        (
            "/state",
            json!("unknown"),
            "GitHub observe PR",
            "unrecognized PR state",
        ),
        (
            "/merged",
            json!(true),
            "GitHub observe PR",
            "merged PR state is inconsistent",
        ),
        (
            "/ref",
            json!("refs/heads/other"),
            "GitHub read ref",
            "ref name differs",
        ),
        (
            "/object/type",
            json!("tag"),
            "GitHub read ref",
            "ref object is not a commit",
        ),
        (
            "/object/sha",
            json!("not-a-revision"),
            "GitHub read ref",
            "ref revision is invalid",
        ),
    ] {
        let mut pr = valid.clone();
        let mut git_ref = reference.clone();
        if operation == "GitHub observe PR" {
            *pr.pointer_mut(pointer).unwrap() = value;
        } else {
            *git_ref.pointer_mut(pointer).unwrap() = value;
        }
        let root = tempfile::tempdir().unwrap();
        let provider = super::merge_tests::http_authority(root.path(), move |request| {
            assert_eq!(request.method, Method::GET);
            match request.uri.path() {
                "/repos/acme/project/pulls/17" => Json(pr.clone()).into_response(),
                "/repos/acme/project/git/ref/heads/zeroshot/v2-run" => {
                    Json(git_ref.clone()).into_response()
                }
                path => panic!("unexpected request {path}"),
            }
        });
        let saved = review();
        let error = provider
            .observe_delivery(
                SourceDeliveryRead {
                    target: &request.target,
                    head_branch: &request.head_branch,
                    known_review: Some(&saved),
                    include_review: true,
                    include_terminal_reviews: true,
                },
                SourceDeliveryCredential::token("test-token"),
            )
            .await
            .unwrap_err();
        assert_refusal(&error, operation, reason);
    }
}
