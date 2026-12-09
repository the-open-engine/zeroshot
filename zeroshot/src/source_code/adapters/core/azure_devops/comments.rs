//! Destination-bound Azure Repos threads and Azure Boards work-item comments.
use async_trait::async_trait;
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use super::super::instance::CapturedScope;
use super::*;
use crate::source_code_provider::adapters::issues::azure::{append_comment, decode_text, work_item};

type Error = SourceDeliveryError;
const WIT_VERSION: &str = "7.1-preview.4";
const MARKER: &str = "<!-- zeroshot-comment:v1:";
const LINK: &str = "[zeroshot-comment]: #v1-";

use super::review::id as number;
fn permalink(dest: &SourceCommentDestination, id: &str) -> String {
    match dest.kind {
        SourceDiscussionKind::PullRequest => format!("{}?discussionId={id}", dest.url),
        SourceDiscussionKind::Issue => format!("{}#{id}", dest.url),
    }
}
pub(crate) fn valid_comment_permalink(
    dest: &SourceCommentDestination,
    id: &str,
    url: &str,
) -> bool {
    number(id).is_ok()
        && urls::discussion(&dest.url).as_ref() == Some(dest)
        && url == permalink(dest, id)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BoardComment {
    #[serde(alias = "commentId")]
    id: u64,
    work_item_id: u64,
    text: String,
    created_by: Actor,
    created_date: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BoardPage {
    comments: Vec<BoardComment>,
    continuation_token: Option<String>,
}
#[derive(Clone, Deserialize, serde::Serialize)]
pub(super) struct Actor {
    pub(super) id: String,
}
#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Note {
    pub(super) id: u64,
    pub(super) parent_comment_id: u64,
    pub(super) published_date: Option<String>,
    pub(super) author: Actor,
    pub(super) content: Option<String>,
    pub(super) comment_type: String,
    #[serde(default)]
    pub(super) is_deleted: bool,
}
impl Note {
    pub(super) fn text(&self) -> Option<&str> {
        (!self.is_deleted && self.comment_type == "text")
            .then_some(self.content.as_deref())
            .flatten()
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Thread {
    pub(super) id: u64,
    #[serde(default)]
    pub(super) is_deleted: bool,
    pub(super) comments: Vec<Note>,
    pub(super) status: Option<String>,
    pub(super) thread_context: Option<Value>,
}
impl Thread {
    fn report(&self, dest: &SourceCommentDestination) -> Result<Option<SourceComment>, Error> {
        if self.is_deleted {
            return Ok(None);
        }
        let root = self.comments.iter().find(|c| c.parent_comment_id == 0);
        root.and_then(|n| n.text().map(|body| (n, body)))
            .map(|(n, body)| {
                comment(
                    dest,
                    self.id,
                    (&n.author.id, n.published_date.clone()),
                    body.into(),
                )
            })
            .transpose()
    }
}

fn comment(
    dest: &SourceCommentDestination,
    id: u64,
    (author, created_at): (&str, Option<String>),
    body: String,
) -> Result<SourceComment, Error> {
    if id == 0 || !valid_actor(author) || body.len() > 128 * 1024 {
        return Err(Error::Rejected);
    }
    Ok(SourceComment {
        id: id.to_string(),
        url: permalink(dest, &id.to_string()),
        discussion_url: dest.url.clone(),
        author: author.to_string(),
        created_at,
        body,
    })
}

// Boards sanitizes Markdown as HTML on write. Preserve the hidden delivery marker as an unused
// Markdown link definition, and undo precisely one layer of the service's HTML text escaping.
fn board_marker(body: &str, sending: bool) -> String {
    let Some((text, line)) = body.rsplit_once('\n') else {
        return body.into();
    };
    let digest = if sending {
        line.strip_prefix(MARKER)
            .and_then(|v| v.strip_suffix(" -->"))
    } else {
        line.strip_prefix(LINK)
    };
    match digest.filter(|v| v.len() == 64 && v.bytes().all(|c| c.is_ascii_hexdigit())) {
        Some(hash) if sending => format!("{text}\n{LINK}{hash}"),
        Some(hash) => format!("{text}\n{MARKER}{hash} -->"),
        None => body.into(),
    }
}
fn board_text(raw: &str) -> String {
    board_marker(&decode_text(raw), false)
}
impl BoardComment {
    fn report(self, dest: &SourceCommentDestination) -> Result<SourceComment, Error> {
        if self.work_item_id != number(&dest.discussion_id)? {
            return Err(Error::identity("Azure changed the work item of a comment"));
        }
        comment(
            dest,
            self.id,
            (&self.created_by.id, self.created_date),
            board_text(&self.text),
        )
    }
}

pub(super) fn valid_actor(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|v| !v.is_nil() && v.to_string() == id)
}

pub(super) fn threads_path<'a>(repository: &'a str, id: &'a str) -> Result<Vec<&'a str>, Error> {
    let (project, repo) = review::split(repository)?;
    number(id)?;
    Ok(vec![
        project,
        "_apis",
        "git",
        "repositories",
        repo,
        "pullrequests",
        id,
        "threads",
    ])
}
impl AzureDevOpsAuthority {
    fn bound(&self, dest: &SourceCommentDestination) -> Result<(), Error> {
        if urls::discussion(&dest.url).as_ref() == Some(dest)
            && dest.base_url.as_deref() == Some(self.base_url.as_str())
        {
            Ok(())
        } else {
            Err(Error::identity(
                "Azure comment destination changed organization or resource",
            ))
        }
    }
    async fn bound_item(
        &self,
        dest: &SourceCommentDestination,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<Value, Error> {
        work_item(
            &self.api,
            &dest.repository,
            number(&dest.discussion_id)?,
            cred,
        )
        .await
    }
    async fn check_resource(
        &self,
        dest: &SourceCommentDestination,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<(), Error> {
        self.bound(dest)?;
        match dest.kind {
            SourceDiscussionKind::Issue => self.bound_item(dest, cred).await.map(drop),
            SourceDiscussionKind::PullRequest => self.bound_pull(dest, cred).await.map(drop),
        }
    }
    async fn create_pr_comment(
        &self,
        dest: &SourceCommentDestination,
        body: &str,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<SourceComment, Error> {
        self.bound_pull(dest, cred).await?;
        let path = threads_path(&dest.repository, &dest.discussion_id)?;
        let payload = json!({"comments":[{"parentCommentId":0,"content":body,"commentType":"text"}],"status":"closed"});
        let thread: Thread = self
            .api
            .json(ApiRequest::write(&path, Method::POST, payload), cred)
            .await?;
        thread.report(dest)?.ok_or(Error::Rejected)
    }
    async fn bound_pull(
        &self,
        dest: &SourceCommentDestination,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<review::PullRequest, Error> {
        // A PR ID is organization-wide. Validate Azure's target repository before using thread APIs.
        let mut path = threads_path(&dest.repository, &dest.discussion_id)?;
        path.pop();
        let pr: review::PullRequest = self.api.json(ApiRequest::get(&path), cred).await?;
        pr.repository.require(&self.base_url, &dest.repository)?;
        if pr.pull_request_id != number(&dest.discussion_id)? {
            return Err(Error::identity("Azure changed pull request identity"));
        }
        Ok(pr)
    }
    pub(super) async fn thread(
        &self,
        ids: (&str, &str, &str),
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<Thread, Error> {
        let (repo, pr, id) = ids;
        number(id)?;
        let mut path = threads_path(repo, pr)?;
        path.push(id);
        let data: Thread = self.api.json(ApiRequest::get(&path), cred).await?;
        if data.id.to_string() != id {
            return Err(Error::identity("Azure changed thread identity"));
        }
        Ok(data)
    }
    pub(super) async fn threads(
        &self,
        repo: &str,
        id: &str,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<Vec<Thread>, Error> {
        let path = threads_path(repo, id)?;
        let (reply, next): (List<Thread>, _) = self.api.page(ApiRequest::get(&path), cred).await?;
        if next.is_some() {
            return Err(Error::api(
                None,
                "Azure returned an unexpected continuation for pull request threads",
            ));
        }
        Ok(reply.value)
    }
    async fn read_board_comment(
        &self,
        dest: &SourceCommentDestination,
        id: &str,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<SourceComment, Error> {
        let reply: BoardComment = self
            .api
            .json(
                ApiRequest::get(&[
                    &dest.repository,
                    "_apis",
                    "wit",
                    "workitems",
                    &dest.discussion_id,
                    "comments",
                    id,
                ])
                .version(WIT_VERSION),
                cred,
            )
            .await?;
        reply.report(dest)
    }
    async fn board_comments(
        &self,
        dest: &SourceCommentDestination,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<Vec<SourceComment>, Error> {
        let mut comments = Vec::new();
        let mut bytes = 0usize;
        let mut token = None;
        let mut tokens = std::collections::BTreeSet::new();
        let path = [
            &*dest.repository,
            "_apis",
            "wit",
            "workitems",
            &dest.discussion_id,
            "comments",
        ];
        for _ in 0..100 {
            let mut req = ApiRequest::get(&path)
                .version(WIT_VERSION)
                .query("$top", "100");
            if let Some(token) = token.take() {
                req = req.query("continuationToken", token);
            }
            let result: BoardPage = self.api.json(req, cred).await?;
            for note in result.comments {
                bytes += note.text.len();
                if bytes > 8 * 1024 * 1024 {
                    return Err(Error::api(
                        None,
                        "Azure Boards comment inventory exceeded 8 MiB",
                    ));
                }
                comments.push(note.report(dest)?);
            }
            let Some(next) = result.continuation_token.filter(|v| !v.is_empty()) else {
                return Ok(comments);
            };
            if next.len() > 4096 || !tokens.insert(next.clone()) {
                return Err(Error::Rejected);
            }
            token = Some(next);
        }
        Err(Error::api(
            None,
            "Azure Boards comment inventory exceeded its page limit",
        ))
    }
}
#[async_trait]
impl SourceCommentAuthority for AzureDevOpsAuthority {
    fn comment_credential_field(&self) -> &'static str {
        "AZURE_DEVOPS_TOKEN"
    }
    fn resolve_destination(&self, url: &str) -> Result<Option<SourceCommentDestination>, Error> {
        let dest = urls::discussion(url).ok_or(Error::Rejected)?;
        self.bound(&dest)?;
        Ok(Some(dest))
    }
    fn validate_comment(
        &self,
        dest: &SourceCommentDestination,
        note: &SourceComment,
    ) -> Result<(), Error> {
        self.bound(dest)?;
        if !valid_actor(&note.author)
            || note.body.len() > 128 * 1024
            || note.discussion_url != dest.url
            || !valid_comment_permalink(dest, &note.id, &note.url)
        {
            return Err(Error::Rejected);
        }
        Ok(())
    }
    async fn actor(&self, cred: SourceDeliveryCredential<'_>) -> Result<String, Error> {
        self.authenticated_user(cred).await
    }
    async fn list_comments(
        &self,
        dest: &SourceCommentDestination,
        page: u32,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<SourceCommentPage, Error> {
        if page != 1 {
            return Err(Error::Rejected);
        }
        self.check_resource(dest, cred).await?;
        let comments = match dest.kind {
            SourceDiscussionKind::Issue => self.board_comments(dest, cred).await?,
            SourceDiscussionKind::PullRequest => self
                .threads(&dest.repository, &dest.discussion_id, cred)
                .await?
                .iter()
                .filter_map(|t| t.report(dest).transpose())
                .collect::<Result<_, _>>()?,
        };
        Ok(SourceCommentPage {
            comments,
            has_more: false,
        })
    }
    async fn get_comment(
        &self,
        dest: &SourceCommentDestination,
        id: &str,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<SourceComment, Error> {
        self.check_resource(dest, cred).await?;
        number(id)?;
        let note = match dest.kind {
            SourceDiscussionKind::Issue => self.read_board_comment(dest, id, cred).await?,
            SourceDiscussionKind::PullRequest => {
                let t = self
                    .thread((&dest.repository, &dest.discussion_id, id), cred)
                    .await?;
                t.report(dest)?.ok_or(Error::Rejected)?
            }
        };
        if note.id != id {
            return Err(Error::identity("Azure returned a different comment"));
        }
        Ok(note)
    }
    async fn create_comment(
        &self,
        dest: &SourceCommentDestination,
        body: &str,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<SourceComment, Error> {
        self.bound(dest)?;
        let note = match dest.kind {
            SourceDiscussionKind::Issue => {
                let item = self.bound_item(dest, cred).await?;
                let id = append_comment(&self.api, &item, (&board_marker(body, true), None), cred)
                    .await?;
                self.read_board_comment(dest, &id.to_string(), cred).await?
            }
            SourceDiscussionKind::PullRequest => self.create_pr_comment(dest, body, cred).await?,
        };
        if note.body != body {
            return Err(Error::identity("Azure changed the published comment body"));
        }
        Ok(note)
    }
    async fn verify_review_scope(
        &self,
        dest: &SourceCommentDestination,
        scope: &Value,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<(), Error> {
        self.bound(dest)?;
        super::super::instance::validate_comment_review_scope(dest, scope)?;
        if dest.kind == SourceDiscussionKind::Issue {
            return Ok(());
        }
        let scope: CapturedScope =
            serde_json::from_value(scope.clone()).map_err(|_| Error::Rejected)?;
        scope.verify(self, dest, cred).await
    }
}
impl CapturedScope {
    async fn verify(
        &self,
        a: &AzureDevOpsAuthority,
        dest: &SourceCommentDestination,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<(), Error> {
        self.check(&a.bound_pull(dest, cred).await?, a, cred)
            .await?;
        let (base, head) = tokio::try_join!(
            a.branch_revision(&self.base_repository, &self.base_branch, cred),
            a.branch_revision(&self.head_repository, &self.head_branch, cred)
        )?;
        if base.as_deref() != Some(&self.base_revision)
            || head.as_deref() != Some(&self.head_revision)
        {
            return Err(Error::identity(
                "Azure pull request comparison refs changed",
            ));
        }
        self.check(&a.bound_pull(dest, cred).await?, a, cred).await
    }

    async fn check(
        &self,
        pr: &review::PullRequest,
        authority: &AzureDevOpsAuthority,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<(), Error> {
        let head = format!("refs/heads/{}", self.head_branch);
        let matches_source = match &pr.fork_source {
            Some(fork) => {
                let repo = authority.repository(&self.head_repository, cred).await?;
                fork["repository"]["id"] == repo.id
                    && fork["repository"]["project"]["id"] == repo.project.id
                    && fork["name"] == head
            }
            None => self.head_repository == self.base_repository && pr.source_ref_name == head,
        };
        if !matches_source
            || pr.target_ref_name != format!("refs/heads/{}", self.base_branch)
            || pr
                .last_merge_source_commit
                .as_ref()
                .map(|r| r.commit_id.as_str())
                != Some(&self.head_revision)
        {
            return Err(Error::identity("Azure pull request comparison changed"));
        }
        Ok(())
    }
}
#[cfg(test)]
#[path = "comment_tests.rs"]
mod tests;
