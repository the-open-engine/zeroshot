use super::*;

#[test]
fn azure_report_markers_round_trip_without_decoding_literal_entities_twice() {
    let digest = "f".repeat(64);
    let body = format!("# Check\n\n`Vec<T>` &lt; \"🖖\"\n\n{MARKER}{digest} -->");
    let stored =
        format!("# Check\n\n`Vec&lt;T&gt;` &amp;lt; &quot;&#128406;&quot;\n\n{LINK}{digest}");
    assert_eq!(board_text(&stored), body);
    assert!(board_marker(&body, true).ends_with(&format!("{LINK}{digest}")));
}

#[test]
fn azure_comment_links_require_exact_resource_and_one_positive_id() {
    let based = "https://dev.azure.com/org/project";
    for (path, anchor) in [
        ("_git/repo/pullrequest/12", "?discussionId="),
        ("_workitems/edit/25", "#"),
    ] {
        let url = format!("{based}/{path}");
        let dest = urls::discussion(&url).unwrap();
        assert!(valid_comment_permalink(
            &dest,
            "2",
            &format!("{url}{anchor}2")
        ));
        assert!(!valid_comment_permalink(
            &dest,
            "2",
            &format!("{url}{anchor}2&other=1")
        ));
        assert!(!valid_comment_permalink(
            &dest,
            "0",
            &format!("{url}{anchor}0")
        ));
        assert!(!valid_comment_permalink(
            &dest,
            "2",
            &format!("{url}{anchor}3")
        ));
    }
}

/// Uses a disposable PR and work item supplied by the operator. Both receive real comments.
#[tokio::test]
#[ignore = "writes comments and resolves a thread in a real Azure project"]
async fn azure_live_comments_and_thread_recovery() {
    let env = |k| std::env::var(k).unwrap();
    let pr = urls::discussion(&env("AZURE_TEST_PR")).unwrap();
    let work_item = urls::discussion(&env("AZURE_TEST_WORK_ITEM")).unwrap();
    let org = SourceForgeBaseUrl::new(pr.base_url.clone().unwrap()).unwrap();
    let authority =
        || AzureDevOpsAuthority::new(org.clone(), None, ForgeNetwork::default()).unwrap();
    let a = authority();
    let token = env("AZURE_DEVOPS_TOKEN");
    let cred = SourceDeliveryCredential::token(&token);
    standalone_reports(&a, [&pr, &work_item], cred).await;
    let current = a.bound_pull(&pr, cred).await.unwrap();
    let receipt = verify_scopes(&a, (&pr, &work_item), current, cred).await;
    let mut path = threads_path(&pr.repository, &pr.discussion_id).unwrap();
    let payload = json!({"status": "active", "comments": [{
        "parentCommentId": 0, "commentType": "text", "content": "Please verify this test report."
    }]});
    let thread: Thread = a
        .api
        .json(ApiRequest::write(&path, Method::POST, payload), cred)
        .await
        .unwrap();
    let checkpoint = RecordingReviewCheckpoint::default();
    let view = a
        .inspect_review_feedback(&receipt, cred, &checkpoint)
        .await
        .unwrap();
    let c = view
        .conversations
        .iter()
        .find(|t| t.id == thread.id.to_string())
        .unwrap();
    assert!(c.authorized);
    let response = SourceReviewResponse {
        thread_id: c.id.clone(),
        version: c.version.clone(),
        disposition: SourceReviewDisposition::Addressed,
        response: "Verified against the Azure API.".into(),
    };
    let request = || SourceReviewResolutionRequest {
        review: &receipt,
        response: &response,
        checkpoint: &checkpoint,
    };
    assert_eq!(
        a.resolve_review_conversation(request(), cred)
            .await
            .unwrap(),
        SourceReviewResolution::Resolved
    );
    // Restore the durable pre-POST intent in a new authority; reconstruct the one existing reply.
    let restored = authority();
    let saved_intent = checkpoint.states.lock().unwrap()[0].clone();
    restored
        .restore_review_conversation_state(saved_intent)
        .await
        .unwrap();
    assert_eq!(
        restored
            .resolve_review_conversation(request(), cred)
            .await
            .unwrap(),
        SourceReviewResolution::Resolved
    );
    let thread_id = thread.id.to_string();
    path.push(&thread_id);
    let saved: Thread = a.api.json(ApiRequest::get(&path), cred).await.unwrap();
    assert_eq!(saved.status.as_deref(), Some("fixed"));
    assert_eq!(saved.comments.len(), 2);
    let mut replies = path.clone();
    replies.push("comments");
    let reply = json!({
        "parentCommentId": 1,
        "content": "New feedback after the reviewed version",
        "commentType": "text"
    });
    let _: Note = a
        .api
        .json(ApiRequest::write(&replies, Method::POST, reply), cred)
        .await
        .unwrap();
    let updated = restored
        .inspect_review_feedback(&receipt, cred, &checkpoint)
        .await
        .unwrap();
    let changed = updated
        .conversations
        .iter()
        .find(|c| c.id == thread_id)
        .unwrap();
    assert_ne!(changed.version, response.version);
    println!(
        "Verified reply recovery and changed-thread reopening at {}?discussionId={}",
        pr.url, thread_id
    );
}
#[tokio::test]
#[ignore = "verifies an existing Azure fork pull request and posts a scoped report"]
async fn azure_live_fork_comment_scope() {
    let pr = urls::discussion(&std::env::var("AZURE_TEST_FORK_PR").unwrap()).unwrap();
    let token = std::env::var("AZURE_DEVOPS_TOKEN").unwrap();
    let cred = SourceDeliveryCredential::token(&token);
    let a = AzureDevOpsAuthority::new(
        SourceForgeBaseUrl::new(pr.base_url.clone().unwrap()).unwrap(),
        None,
        ForgeNetwork::default(),
    )
    .unwrap();
    let observed = a.bound_pull(&pr, cred).await.unwrap();
    let fork = observed.fork_source.unwrap();
    let source = format!(
        "{}/{}",
        fork["repository"]["project"]["name"].as_str().unwrap(),
        fork["repository"]["name"].as_str().unwrap()
    );
    let target = observed
        .target_ref_name
        .strip_prefix("refs/heads/")
        .unwrap();
    let scope = json!({
        "baseRepository": pr.repository,
        "baseBranch": target,
        "baseRevision": a.branch_revision(&pr.repository, target, cred).await.unwrap().unwrap(),
        "headRepository": source,
        "headBranch": fork["name"].as_str().unwrap().strip_prefix("refs/heads/").unwrap(),
        "headRevision": observed.last_merge_source_commit.unwrap().commit_id
    });
    a.verify_review_scope(&pr, &scope, cred).await.unwrap();
    println!(
        "Verified fork comment {}",
        a.create_comment(&pr, "Verified fork comparison scope", cred)
            .await
            .unwrap()
            .url
    );
    let mut wrong = scope;
    wrong["headRepository"] = json!(pr.repository);
    assert!(a.verify_review_scope(&pr, &wrong, cred).await.is_err());
}

async fn standalone_reports(
    a: &AzureDevOpsAuthority,
    destinations: [&SourceCommentDestination; 2],
    cred: SourceDeliveryCredential<'_>,
) {
    let actor = a.actor(cred).await.unwrap();
    let body = format!(
        "## Report\n\n`Vec<T>` &lt; \"🖖\"\n\n{MARKER}{} -->",
        super::super::super::review_responses::hash(&uuid::Uuid::now_v7().to_string())
    );
    for dest in destinations {
        let posted = a.create_comment(dest, &body, cred).await.unwrap();
        a.validate_comment(dest, &posted).unwrap();
        assert_eq!(posted.author, actor);
        assert_eq!(posted.body, body);
        assert_eq!(posted, a.get_comment(dest, &posted.id, cred).await.unwrap());
        let page = a.list_comments(dest, 1, cred).await.unwrap();
        assert!(!page.has_more);
        assert_eq!(
            page.comments
                .iter()
                .filter(|c| c.body == body && c.author == actor)
                .count(),
            1
        );
        println!("Verified {}", posted.url);
    }
}
async fn verify_scopes(
    a: &AzureDevOpsAuthority,
    destinations: (&SourceCommentDestination, &SourceCommentDestination),
    current: review::PullRequest,
    cred: SourceDeliveryCredential<'_>,
) -> SourceReviewReceipt {
    let (pr, work_item) = destinations;
    let receipt = SourceReviewReceipt {
        review_id: pr.discussion_id.clone(),
        repository: pr.repository.clone(),
        head_branch: current
            .source_ref_name
            .strip_prefix("refs/heads/")
            .unwrap()
            .into(),
        target_branch: current
            .target_ref_name
            .strip_prefix("refs/heads/")
            .unwrap()
            .into(),
        head_revision: current.last_merge_source_commit.unwrap().commit_id,
    };
    let base = a
        .branch_revision(&pr.repository, &receipt.target_branch, cred)
        .await
        .unwrap()
        .unwrap();
    let mut scope = json!({
        "baseRepository": pr.repository,
        "headRepository": pr.repository,
        "baseBranch": receipt.target_branch,
        "headBranch": receipt.head_branch,
        "baseRevision": base,
        "headRevision": receipt.head_revision
    });
    a.verify_review_scope(pr, &scope, cred).await.unwrap();
    scope["baseRevision"] = json!("0".repeat(40));
    assert!(a.verify_review_scope(pr, &scope, cred).await.is_err());
    a.verify_review_scope(work_item, &json!({}), cred)
        .await
        .unwrap();
    receipt
}
