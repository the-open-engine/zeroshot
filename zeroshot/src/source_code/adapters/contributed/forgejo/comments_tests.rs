use super::*;
use openengine_cluster_protocol::SourceForgeBaseUrl;
use serde_json::json;

#[tokio::test]
async fn a_large_conversation_is_one_complete_bounded_response() {
    use super::super::{
        api::Api,
        http_fixture::{Fixture, Response},
    };
    let fixture = Fixture::new().await;
    let base = SourceForgeBaseUrl::new("https://forge.example").unwrap();
    let url = format!("{base}/owner/repo/pulls/2");
    let authority =
        ForgejoDeliveryAuthority::for_test(base, Api::loopback(&fixture.endpoint()).unwrap());
    let dest = authority.resolve_destination(&url).unwrap().unwrap();
    let comments = (1..=51).map(|id| json!({"id":id,"user":{"id":7},"body":"report","issue_url":"","pull_request_url":url,"html_url":format!("{url}#issuecomment-{id}")})).collect::<Vec<_>>();
    fixture.queue(Response::json(&comments).header("X-Total-Count", "51"));
    fixture.queue(Response::json(&comments).header("X-Total-Count", "52"));
    let cred = Cred::token("fixture");
    let page = authority.list_comments(&dest, 1, cred).await.unwrap();
    assert_eq!(page.comments.len(), 51);
    assert!(!page.has_more);
    assert!(authority.list_comments(&dest, 1, cred).await.is_err());
    assert!(authority.list_comments(&dest, 2, cred).await.is_err());
    let requests = fixture.requests();
    assert_eq!(requests.len(), 2);
    assert!(
        requests
            .iter()
            .all(|r| r.uri == "/api/v1/repos/owner/repo/issues/2/comments")
    );
}

#[test]
fn returned_comment_must_belong_to_the_exact_forgejo_discussion() {
    let base = SourceForgeBaseUrl::new("https://forge.example/installation").unwrap();
    let url = format!("{base}/owner/repo/pulls/2");
    let target = core::discussion_at(&url, FORGEJO_PROVIDER_ID, &base).unwrap();
    let raw = json!({"id":4,"user":{"id":12},"body":"Report","issue_url":"", "pull_request_url":url,"html_url":format!("{url}#issuecomment-4"),"created_at":"2026-12-01T01:23:45Z"});
    assert_eq!(
        decode(serde_json::from_value(raw.clone()).unwrap(), &target)
            .unwrap()
            .author,
        "12"
    );
    for (k, v) in [
        (
            "pull_request_url",
            json!(format!("{base}/owner/repo/pulls/3")),
        ),
        ("id", json!(5)),
        ("user", json!({"id":0})),
        ("html_url", json!("https://other.example/#issuecomment-4")),
    ] {
        let mut changed = raw.clone();
        changed[k] = v;
        assert!(decode(serde_json::from_value(changed).unwrap(), &target).is_err());
    }
}
