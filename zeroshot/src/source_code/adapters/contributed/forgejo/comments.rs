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
#[path = "comments_tests.rs"]
mod tests;
