use super::*;
use serde_json::json;

#[test]
fn required_evidence_tracks_both_git_refs_and_the_newest_iteration() {
    let mut pr: PullRequest = serde_json::from_value(json!({
        "repository": {"id":"repo", "name":"repo", "webUrl":"https://dev.azure.com/o/p/_git/r", "project":{"id":"p","name":"p"}},
        "pullRequestId": 7, "title": "change", "status": "active", "isDraft": false,
        "sourceRefName":"refs/heads/topic", "targetRefName":"refs/heads/main",
        "lastMergeSourceCommit":{"commitId":"source"}, "lastMergeTargetCommit":{"commitId":"base"}, "lastMergeCommit":{"commitId":"merge"}
    })).unwrap();
    let mut context = json!({"buildId":42,"isExpired":false,"buildIsNotCurrent":false,
        "lastMergeSourceCommitId":"source","lastMergeTargetCommitId":"base","lastMergeCommitId":"merge"});
    let iterations = [
        json!({"id":3,"sourceRefCommit":{"commitId":"source"},"targetRefCommit":{"commitId":"base"}}),
        json!({"id":2}),
    ];
    let status = json!({"iterationId":3});
    assert_eq!(current_build_id(&context, &pr), Some(42));
    assert!(current_iteration(&status, &iterations, &pr));
    assert!(!current_iteration(&json!({}), &iterations, &pr));
    assert!(!current_iteration(
        &json!({"iterationId":2}),
        &iterations,
        &pr
    ));
    context["isExpired"] = json!(true);
    assert_eq!(current_build_id(&context, &pr), None);
    context["isExpired"] = json!(false);
    pr.last_merge_target_commit.as_mut().unwrap().commit_id = "new-base".into();
    assert_eq!(current_build_id(&context, &pr), None);
    assert!(!current_iteration(&status, &iterations, &pr));
}
