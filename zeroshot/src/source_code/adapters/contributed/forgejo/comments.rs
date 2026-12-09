//! Forgejo issue and pull-request conversation comments use the same REST collection.
use async_trait::async_trait;
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use super::{
    FORGEJO_PROVIDER_ID, FORGEJO_TOKEN_FIELD, ForgejoDeliveryAuthority, api::ApiRequest,
    authority::split_repository,
};
use crate::source_code_provider::{
    SourceComment, SourceCommentAuthority, SourceCommentDestination, SourceCommentPage,
    SourceDeliveryCredential as Cred, SourceDeliveryError as Error, SourceDiscussionKind,
    adapters::core, validate_comment_identity,
};
#[derive(Deserialize)]
struct Author {
    id: u64,
}
#[derive(Deserialize)]
struct Comment {
    id: u64,
    html_url: String,
    issue_url: String,
    pull_request_url: String,
    created_at: Option<String>,
    user: Author,
    body: String,
}

pub(super) fn valid_permalink(d: &SourceCommentDestination, id: &str, url: &str) -> bool {
    core::positive_id(id).is_some() && url == format!("{}#issuecomment-{id}", d.url)
}
fn decode(raw: Comment, d: &SourceCommentDestination) -> Result<SourceComment, Error> {
    let discussion = match d.kind {
        SourceDiscussionKind::Issue => raw.issue_url,
        SourceDiscussionKind::PullRequest => raw.pull_request_url,
    };
    let id = raw.id.to_string();
    if raw.user.id == 0 || discussion != d.url || !valid_permalink(d, &id, &raw.html_url) {
        return Err(Error::Rejected);
    }
    let comment = SourceComment {
        id,
        url: raw.html_url,
        discussion_url: discussion,
        author: raw.user.id.to_string(),
        created_at: raw.created_at,
        body: raw.body,
    };
    validate_comment_identity(d, &comment)?;
    Ok(comment)
}
impl ForgejoDeliveryAuthority {
    fn discussion_path<'a>(&self, d: &'a SourceCommentDestination) -> Result<[&'a str; 5], Error> {
        if self.resolve_destination(&d.url)?.as_ref() != Some(d) {
            return Err(Error::Rejected);
        }
        let (owner, repo) = split_repository(&d.repository)?;
        Ok(["repos", owner, repo, "issues", &d.discussion_id])
    }
}
#[async_trait]
impl SourceCommentAuthority for ForgejoDeliveryAuthority {
    fn comment_credential_field(&self) -> &'static str {
        FORGEJO_TOKEN_FIELD
    }
    fn resolve_destination(&self, url: &str) -> Result<Option<SourceCommentDestination>, Error> {
        Ok(core::discussion_at(url, FORGEJO_PROVIDER_ID, &self.base_url).ok())
    }
    fn validate_comment(
        &self,
        d: &SourceCommentDestination,
        c: &SourceComment,
    ) -> Result<(), Error> {
        validate_comment_identity(d, c)?;
        self.discussion_path(d)?;
        if valid_permalink(d, &c.id, &c.url) && core::positive_id(&c.author).is_some() {
            Ok(())
        } else {
            Err(Error::Rejected)
        }
    }
    async fn actor(&self, cred: Cred<'_>) -> Result<String, Error> {
        self.api.require_supported(cred).await?;
        let user: Author = self.api.json(ApiRequest::get(&["user"]), cred).await?;
        (user.id > 0)
            .then(|| user.id.to_string())
            .ok_or(Error::Rejected)
    }
    async fn list_comments(
        &self,
        d: &SourceCommentDestination,
        page: u32,
        cred: Cred<'_>,
    ) -> Result<SourceCommentPage, Error> {
        if page != 1 {
            return Err(Error::Rejected);
        }
        let mut path = self.discussion_path(d)?.to_vec();
        path.push("comments");
        // Forgejo returns the entire conversation here, ignoring limit and page.
        let (raw, total) = self
            .api
            .counted_list::<Comment>(ApiRequest::get(&path), cred)
            .await?;
        if raw.len() != total || total > super::api::PAGE_SIZE * super::api::PAGE_LIMIT as usize {
            return Err(Error::api(
                None,
                "Forgejo discussion did not return its complete bounded comment list",
            ));
        }
        Ok(SourceCommentPage {
            has_more: false,
            comments: raw
                .into_iter()
                .map(|c| decode(c, d))
                .collect::<Result<_, _>>()?,
        })
    }
    async fn create_comment(
        &self,
        d: &SourceCommentDestination,
        body: &str,
        cred: Cred<'_>,
    ) -> Result<SourceComment, Error> {
        let mut path = self.discussion_path(d)?.to_vec();
        path.push("comments");
        let raw: Comment = self
            .api
            .json(
                ApiRequest::write(&path, Method::POST, json!({"body":body})),
                cred,
            )
            .await?;
        decode(raw, d)
    }
    async fn get_comment(
        &self,
        d: &SourceCommentDestination,
        id: &str,
        cred: Cred<'_>,
    ) -> Result<SourceComment, Error> {
        let [repos, owner, repo, issues, _] = self.discussion_path(d)?;
        let expected = core::positive_id(id).ok_or(Error::Rejected)?;
        let raw: Comment = self
            .api
            .json(
                ApiRequest::get(&[repos, owner, repo, issues, "comments", id]),
                cred,
            )
            .await?;
        if raw.id != expected {
            return Err(Error::Rejected);
        }
        decode(raw, d)
    }
    async fn verify_destination(
        &self,
        d: &SourceCommentDestination,
        cred: Cred<'_>,
    ) -> Result<(), Error> {
        let path = self.discussion_path(d)?;
        let issue = self.api.json(ApiRequest::get(&path), cred).await?;
        let number = core::positive_id(&d.discussion_id).ok_or(Error::Rejected)?;
        core::verify_numbered_discussion(&issue, number, d.kind)
    }

    async fn verify_review_scope(
        &self,
        d: &SourceCommentDestination,
        scope: &Value,
        cred: Cred<'_>,
    ) -> Result<(), Error> {
        core::validate_comment_review_scope(d, scope)?;
        if d.kind == SourceDiscussionKind::Issue {
            return self.verify_destination(d, cred).await;
        }
        let mut path = self.discussion_path(d)?;
        path[3] = "pulls";
        let value: Value = self.api.json(ApiRequest::get(&path), cred).await?;
        if value["html_url"] != d.url
            || value["number"].as_u64() != core::positive_id(&d.discussion_id)
        {
            return Err(Error::Rejected);
        }
        for (key, ptr) in [
            ("baseRepository", "/base/repo/full_name"),
            ("baseBranch", "/base/ref"),
            ("baseRevision", "/base/sha"),
            ("headRepository", "/head/repo/full_name"),
            ("headBranch", "/head/ref"),
            ("headRevision", "/head/sha"),
        ] {
            if value.pointer(ptr) != scope.get(key) {
                return Err(Error::identity("Forgejo pull request comparison changed"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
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
}
