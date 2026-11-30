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
