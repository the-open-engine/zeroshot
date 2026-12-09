use std::collections::BTreeMap;
use super::*;
use serde_json::json;

fn attempt(operation: &str) -> IssueAttempt<'_> {
    IssueAttempt {
        operation,
        reserve: Box::pin(async { Ok(()) }),
    }
}

#[test]
fn receipts_bind_an_exact_issue_and_comment() {
    for (url, id, suffix) in [
        (
            "https://example.atlassian.net/browse/PROJ-3",
            "45",
            "?focusedCommentId=45",
        ),
        (
            "https://linear.app/sample/issue/TEAM-3",
            "ad037a17-25ab-4993-9823-c674c00c21f4",
            "#comment-ad037a17",
        ),
    ] {
        let dest = comment_destination(&parse_issue_url(url).unwrap()).unwrap();
        assert!(valid_permalink(&dest, id, &format!("{url}{suffix}")));
        assert!(!valid_permalink(&dest, id, &format!("{url}{suffix}0")));
        assert!(!valid_permalink(&dest, "01", &format!("{url}{suffix}")));
        let mut other = dest;
        other.repository = "OTHER".into();
        assert!(!valid_permalink(&other, id, &format!("{url}{suffix}")));
    }
}
#[test]
fn rejects_mismatched_or_noncanonical_tracker_site() {
    for (provider, site) in [
        (LINEAR, "https://example.atlassian.net"),
        (JIRA, "https://linear.app/sample"),
        (LINEAR, "https://linear.app"),
        (JIRA, "https://jira.example.com"),
    ] {
        assert!(
            TrackerApi::with_fields(provider, site, &|_| None, ForgeNetwork::default()).is_err()
        );
    }
}

#[tokio::test]
#[ignore = "creates and closes a disposable issue on each explicitly configured tracker"]
async fn live_tracker_writes_and_comment_recovery() {
    let env: BTreeMap<_, _> = std::env::vars().collect();
    let field = |k: &str| env.get(k).map(String::as_str);
    for (provider, site, project, label) in [
        (
            JIRA,
            "TEST_JIRA_SITE",
            "TEST_JIRA_PROJECT",
            "TEST_JIRA_LABEL",
        ),
        (
            LINEAR,
            "TEST_LINEAR_SITE",
            "TEST_LINEAR_TEAM",
            "TEST_LINEAR_LABEL",
        ),
    ] {
        let site = field(site).expect("tracker test site");
        let project = field(project).expect("tracker test project");
        let label = field(label).expect("tracker test label");
        let api =
            TrackerApi::with_fields(provider, site, &field, ForgeNetwork::from_snapshot(&env))
                .unwrap();
        let cred = Credential::token(field(api.comment_credential_field()).unwrap());
        let actor = api.actor(cred).await.unwrap();
        let title = format!(
            "Zeroshot disposable tracker write test {}",
            uuid::Uuid::now_v7()
        );
        let entry: IssueEntry = serde_json::from_value(json!({
            "url":site, "title":title, "body":"Synthetic tracker adapter fixture.", "labels":[label]
        }))
        .unwrap();
        let operation = crate::native_v2_issue_delivery::publication_id().unwrap();
        let collection = format!(
            "{site}/{}/{project}",
            if provider == JIRA { "projects" } else { "team" }
        );
        let collection = crate::native_v2_issue_delivery::destination::classify_at(
            &collection,
            provider,
            &openengine_cluster_protocol::SourceForgeBaseUrl::new(site).unwrap(),
        )
        .unwrap();
        let n = api
            .create(&collection, (&entry, attempt(&operation)), cred)
            .await
            .unwrap();
        let key = format!("{project}-{n}");
        let url = collection.issue_url(n);
        eprintln!("{provider} created {url}");
        let mut destination = collection.clone();
        destination.issue = Some(n);
        // Jira project search is eventually consistent. Recovery remains read-only during indexing.
        let mut recovered = None;
        for _ in 0..15 {
            recovered = api
                .recover_create(&collection, (&entry, &operation, &actor), cred)
                .await
                .ok();
            if recovered.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        assert_eq!(recovered, Some(n), "create identity at {url}");
        assert!(
            api.recover_create(
                &collection,
                (&entry, &operation, "a different publisher"),
                cred
            )
            .await
            .is_err()
        );
        let comment_operation = crate::native_v2_issue_delivery::publication_id().unwrap();
        let managed = (
            "A managed issue comment <T> & metadata",
            comment_operation.as_str(),
        );
        api.managed_comment(&destination, (managed.0, attempt(managed.1)), cred)
            .await
            .unwrap();
        api.recover_comment(&destination, (managed.0, managed.1, &actor), cred)
            .await
            .unwrap();
        assert!(
            api.recover_comment(
                &destination,
                ("changed body", &comment_operation, &actor),
                cred
            )
            .await
            .is_err()
        );
        let update: IssueEntry = serde_json::from_value(json!({
            "url":url, "title":format!("{title} (verified)"), "body":"Edited <T> & body.", "removeLabels":[label]
        })).unwrap();
        match provider {
            JIRA => api.jira_update(&key, (&update, true), cred).await,
            _ => api.linear_update(&key, (&update, true), cred).await,
        }
        .unwrap();
        let dest = api.resolve_destination(&url).unwrap().unwrap();
        let body = format!(
            "Literal <T>, & Unicode Ω.\n\n<!-- zeroshot-comment:v1:{} -->",
            "ab".repeat(32)
        );
        let note = api.create_comment(&dest, &body, cred).await.unwrap();
        assert_eq!(note.author, actor);
        assert_eq!(note.body, body);
        api.validate_comment(&dest, &note).unwrap();
        assert_eq!(api.get_comment(&dest, &note.id, cred).await.unwrap(), note);
        let posted = api.list_comments(&dest, 1, cred).await.unwrap().comments;
        assert_eq!(posted.len(), 2);
        assert!(posted.contains(&note));
        assert_eq!(
            posted
                .iter()
                .filter(|n| n.body == managed.0 && n.author == actor)
                .count(),
            1
        );
        for _ in 0..2 {
            match provider {
                JIRA => api.jira_close(&key, cred).await,
                _ => api.linear_close(&key, cred).await,
            }
            .unwrap();
        }
        eprintln!(
            "{provider} closed {url}, recovered {} {}",
            note.id, note.url
        );
    }
}
