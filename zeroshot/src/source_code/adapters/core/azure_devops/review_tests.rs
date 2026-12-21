use super::*;

fn wire_pull() -> Value {
    json!({
        "pullRequestId": 5,
        "title": "Review",
        "status": "active",
        "mergeStatus": "succeeded",
        "isDraft": false,
        "sourceRefName": "refs/heads/source",
        "targetRefName": "refs/heads/main",
        "lastMergeSourceCommit": {"commitId": "a".repeat(40)},
        "lastMergeCommit": {"commitId": "b".repeat(40)},
        "repository": {
            "id": "b0000000-0000-0000-0000-000000000001",
            "name": "repo",
            "webUrl": "https://dev.azure.com/example/project/_git/repo",
            "project": {"id": "a0000000-0000-0000-0000-000000000001", "name": "project"}
        }
    })
}
fn pull() -> (PullRequest, SourceReviewReceipt, AzureDevOpsAuthority) {
    let org = SourceForgeBaseUrl::new("https://dev.azure.com/example").unwrap();
    let authority = AzureDevOpsAuthority::new(org, None, Default::default()).unwrap();
    let pr = serde_json::from_value(wire_pull()).unwrap();
    (
        pr,
        SourceReviewReceipt {
            review_id: "5".into(),
            repository: "project/repo".into(),
            head_revision: "a".repeat(40),
            head_branch: "source".into(),
            target_branch: "main".into(),
        },
        authority,
    )
}

#[test]
fn active_test_merge_is_never_a_completed_delivery() {
    let (mut pr, receipt, authority) = pull();
    pr.require(&authority, &receipt).unwrap();
    assert_eq!(pr.terminal().unwrap(), None);
    pr.status = "abandoned".into();
    assert_eq!(pr.terminal().unwrap(), Some(SourceReviewState::Closed));
    pr.status = "completed".into();
    assert_eq!(
        pr.terminal().unwrap(),
        Some(SourceReviewState::Merged {
            merge_revision: "b".repeat(40)
        })
    );
    pr.last_merge_commit = None;
    assert!(pr.terminal().is_err());
}

#[test]
fn retargeted_fork_and_wrong_head_never_match_a_bound_review() {
    let (mut pr, receipt, authority) = pull();
    pr.target_ref_name = "refs/heads/other".into();
    assert!(pr.require(&authority, &receipt).is_err());
    pr.target_ref_name = "refs/heads/main".into();
    pr.fork_source = Some(json!({}));
    assert!(pr.require(&authority, &receipt).is_err());
    pr.fork_source = None;
    pr.repository.web_url = "https://dev.azure.com/another/project/_git/repo".into();
    assert!(pr.require(&authority, &receipt).is_err());
    pr.last_merge_source_commit = Some(Commit {
        commit_id: "b".repeat(40),
    });
    assert!(pr.require_head(&receipt).is_err());
}

#[test]
fn public_access_cannot_identify_the_comment_actor() {
    let mut user = json!({"id":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa","descriptor":"System:PublicAccess;aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa","isActive":true});
    assert_eq!(active_actor(&user), None);
    user["descriptor"] = json!("Microsoft.TeamFoundation.Identity;S-1-5-21");
    assert!(active_actor(&user).is_some());
    user["isActive"] = json!(false);
    assert_eq!(active_actor(&user), None);
}

#[test]
fn canonical_repository_origin_accepts_names_or_guids() {
    let (pr, _, authority) = pull();
    let r = &pr.repository;
    for identity in &[
        "PROJECT/REPO".to_owned(),
        format!("{}/{}", r.project.id, r.id),
    ] {
        r.require(&authority.base_url, identity).unwrap();
    }
    assert!(r.require(&authority.base_url, "another/repo").is_err());
}

#[test]
fn abandoned_before_first_merge_attempt_has_no_merge_status() {
    let mut data = wire_pull();
    data["status"] = json!("abandoned");
    data.as_object_mut().unwrap().remove("mergeStatus");
    let abandoned: PullRequest = serde_json::from_value(data).unwrap();
    assert_eq!(
        abandoned.terminal().unwrap(),
        Some(SourceReviewState::Closed)
    );
}
