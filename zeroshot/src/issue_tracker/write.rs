//! Explicitly bound Jira Cloud and Linear resource connections. Credentials are supplied per call.
use async_trait::async_trait;
use reqwest::Client;
use serde_json::Value;
use super::{IssueRef, IssueTracker, parse_issue_url, read};
use crate::native_v2_issue_delivery::{IssueAttempt, contract::IssueEntry, destination::Destination};
use crate::native_v2_runner::ResolvedEnvironment;
use crate::source_code_provider::{
    SourceComment, SourceCommentAuthority, SourceCommentDestination, SourceCommentPage,
    SourceDeliveryCredential as Credential, SourceDeliveryError as Error, SourceDiscussionKind,
    SourceProviderId, SourceProviderRef,
};
use crate::source_code_provider::adapters::core::{
    instance::validate_comment_review_scope, network::ForgeNetwork,
};

mod jira;
mod linear;
pub(crate) const JIRA: &str = "tracker.jira";
pub(crate) const LINEAR: &str = "tracker.linear";

enum Backend {
    Jira(Box<jira::Jira>),
    Linear(Option<String>),
}
pub(crate) struct TrackerApi {
    http: Client,
    site: String,
    backend: Backend,
}
impl TrackerApi {
    pub(crate) fn new(
        provider: &str,
        base_url: &str,
        environment: &ResolvedEnvironment,
        network: ForgeNetwork,
    ) -> Result<Self, Error> {
        let field = |name: &str| {
            environment
                .iter()
                .find(|(k, _)| k.as_str() == name)
                .map(|(_, v)| v)
        };
        Self::with_fields(provider, base_url, &field, network)
    }
    fn with_fields<'a>(
        provider: &str,
        site: &str,
        field: &dyn Fn(&str) -> Option<&'a str>,
        network: ForgeNetwork,
    ) -> Result<Self, Error> {
        validate_site(provider, site)?;
        let backend = match provider {
            JIRA => Backend::Jira(Box::new(jira::Jira::new(site, field)?)),
            _ => Backend::Linear(field("LINEAR_DONE_STATE").map(str::to_owned)),
        };
        let http = network
            .client(read::http_builder())?
            .build()
            .map_err(|_| Error::Unavailable)?;
        Ok(Self {
            http,
            site: site.to_owned(),
            backend,
        })
    }
    fn require(&self, dest: &SourceCommentDestination) -> Result<IssueRef, Error> {
        let issue = parse_issue_url(&dest.url).map_err(|_| Error::Rejected)?;
        if issue.site != self.site
            || comment_destination(&issue).as_ref() != Some(dest)
            || self.provider() != provider_id(issue.tracker).ok_or(Error::Rejected)?
        {
            return Err(Error::Rejected);
        }
        Ok(issue)
    }
    fn provider(&self) -> &'static str {
        match self.backend {
            Backend::Jira(_) => JIRA,
            Backend::Linear(_) => LINEAR,
        }
    }
    pub(crate) async fn create(
        &self,
        dest: &Destination,
        request: (&IssueEntry, IssueAttempt<'_>),
        cred: Credential<'_>,
    ) -> Result<u64, Error> {
        match &self.backend {
            Backend::Jira(_) => self.jira_create(&dest.repository, request, cred).await,
            Backend::Linear(_) => self.linear_create(&dest.repository, request, cred).await,
        }
    }
    pub(crate) async fn recover_create(
        &self,
        dest: &Destination,
        request: (&IssueEntry, &str, &str),
        cred: Credential<'_>,
    ) -> Result<u64, Error> {
        match self.backend {
            Backend::Jira(_) => {
                self.jira_recover_create(&dest.repository, request, cred)
                    .await
            }
            Backend::Linear(_) => {
                self.linear_recover_create(&dest.repository, request, cred)
                    .await
            }
        }
    }
    fn discussion(&self, dest: &Destination) -> Result<SourceCommentDestination, Error> {
        self.resolve_destination(&dest.issue_url(dest.issue.ok_or(Error::Rejected)?))?
            .ok_or(Error::Rejected)
    }
    pub(crate) async fn managed_comment(
        &self,
        dest: &Destination,
        comment: (&str, IssueAttempt<'_>),
        cred: Credential<'_>,
    ) -> Result<(), Error> {
        self.notes(
            &self.discussion(dest)?,
            NoteOp::Create(comment.0, Some(comment.1)),
            cred,
        )
        .await?
        .comments
        .pop()
        .ok_or(Error::Rejected)?;
        Ok(())
    }
    pub(crate) async fn recover_comment(
        &self,
        dest: &Destination,
        comment: (&str, &str, &str),
        cred: Credential<'_>,
    ) -> Result<(), Error> {
        let discussion = self.discussion(dest)?;
        if self.actor(cred).await? != comment.2 {
            return Err(Error::Rejected);
        }
        let note = match self.backend {
            Backend::Jira(_) => self.jira_recover_note(&discussion, comment.1, cred).await?,
            Backend::Linear(_) => self.get_comment(&discussion, comment.1, cred).await?,
        };
        if note.author != comment.2 || note.body != comment.0 {
            return Err(Error::Rejected);
        }
        Ok(())
    }
    pub(crate) async fn update(
        &self,
        dest: &Destination,
        change: (&IssueEntry, bool),
        cred: Credential<'_>,
    ) -> Result<(), Error> {
        let key = issue_key(dest)?;
        match &self.backend {
            Backend::Jira(_) => self.jira_update(&key, change, cred).await,
            Backend::Linear(_) => self.linear_update(&key, change, cred).await,
        }
    }
    pub(crate) async fn close(
        &self,
        dest: &Destination,
        cred: Credential<'_>,
    ) -> Result<(), Error> {
        let key = issue_key(dest)?;
        match &self.backend {
            Backend::Jira(_) => self.jira_close(&key, cred).await,
            Backend::Linear(_) => self.linear_close(&key, cred).await,
        }
    }
}
pub(super) fn validate_site(provider: &str, site: &str) -> Result<(), Error> {
    let probe = match provider {
        JIRA => format!("{site}/browse/TEST-1"),
        LINEAR => format!("{site}/issue/TEST-1"),
        _ => return Err(Error::Rejected),
    };
    let issue = parse_issue_url(&probe).map_err(|_| Error::Rejected)?;
    (issue.site == site && provider_id(issue.tracker) == Some(provider))
        .then_some(())
        .ok_or(Error::Rejected)
}

fn provider_id(tracker: IssueTracker) -> Option<&'static str> {
    match tracker {
        IssueTracker::Jira => Some(JIRA),
        IssueTracker::Linear => Some(LINEAR),
        _ => None,
    }
}
/// A workflow's completed outcome can be ambiguous, including several transitions to the same status.
fn select<'a>(
    choices: impl Iterator<Item = &'a Value>,
    configured: Option<&str>,
    field: &str,
) -> Result<&'a Value, Error> {
    let mut choices =
        choices.filter(|item| configured.is_none_or(|c| item["id"] == c || item["name"] == c));
    let first = choices
        .next()
        .ok_or_else(|| Error::api(Some(422), format!("no available option for {field}")))?;
    if choices.next().is_some() {
        return Err(Error::api(
            Some(422),
            format!("multiple available options; configure {field} by ID"),
        ));
    }
    Ok(first)
}
fn issue_key(dest: &Destination) -> Result<String, Error> {
    Ok(format!(
        "{}-{}",
        dest.repository,
        dest.issue.ok_or(Error::Rejected)?
    ))
}
pub(crate) fn comment_destination(issue: &IssueRef) -> Option<SourceCommentDestination> {
    let (project, number) = issue.key.rsplit_once('-')?;
    Some(SourceCommentDestination {
        provider: SourceProviderRef::new(
            SourceProviderId::new(provider_id(issue.tracker)?).ok()?,
            1,
        )
        .ok()?,
        base_url: Some(issue.site.clone()),
        repository: project.to_owned(),
        discussion_id: number.to_owned(),
        kind: SourceDiscussionKind::Issue,
        url: issue.url.clone(),
    })
}
fn permalink(dest: &SourceCommentDestination, id: &str) -> Option<String> {
    let issue = parse_issue_url(&dest.url).ok()?;
    if comment_destination(&issue).as_ref() != Some(dest) {
        return None;
    }
    match issue.tracker {
        IssueTracker::Jira if super::canonical_number(id).is_some() => {
            Some(format!("{}?focusedCommentId={id}", dest.url))
        }
        IssueTracker::Linear if uuid::Uuid::parse_str(id).ok()?.to_string() == id => {
            Some(format!("{}#comment-{}", dest.url, &id[..8]))
        }
        _ => None,
    }
}
pub(crate) fn valid_permalink(dest: &SourceCommentDestination, id: &str, url: &str) -> bool {
    permalink(dest, id).as_deref() == Some(url)
}
fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, Error> {
    value[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Error::Rejected)
}
fn note(
    dest: &SourceCommentDestination,
    id: &str,
    actor: (&str, Option<&str>),
    body: String,
) -> Result<SourceComment, Error> {
    Ok(SourceComment {
        id: id.to_owned(),
        url: permalink(dest, id).ok_or(Error::Rejected)?,
        discussion_url: dest.url.clone(),
        author: actor.0.to_owned(),
        created_at: actor.1.map(str::to_owned),
        body,
    })
}
async fn request(req: reqwest::RequestBuilder, provider: &str) -> Result<Value, Error> {
    let response = read::send(req, provider)
        .await
        .map_err(|e| Error::api(None, e.to_string()))?;
    match response.status {
        204 => Ok(Value::Null),
        200..300 => response
            .json(provider)
            .map_err(|e| Error::api(None, e.to_string())),
        s => Err(Error::api(Some(s), format!("{provider} returned HTTP {s}"))),
    }
}
enum NoteOp<'a> {
    List(u32),
    Get(&'a str),
    Create(&'a str, Option<IssueAttempt<'a>>),
}
impl TrackerApi {
    async fn notes(
        &self,
        dest: &SourceCommentDestination,
        op: NoteOp<'_>,
        cred: Credential<'_>,
    ) -> Result<SourceCommentPage, Error> {
        self.require(dest)?;
        match op {
            NoteOp::Get(id) if permalink(dest, id).is_none() => return Err(Error::Rejected),
            NoteOp::List(p) if !(1..=100).contains(&p) => return Err(Error::Rejected),
            _ => {}
        }
        match self.backend {
            Backend::Jira(_) => self.jira_notes(dest, op, cred).await,
            Backend::Linear(_) => self.linear_notes(dest, op, cred).await,
        }
    }
}
#[async_trait]
impl SourceCommentAuthority for TrackerApi {
    fn resolve_destination(&self, url: &str) -> Result<Option<SourceCommentDestination>, Error> {
        let issue = parse_issue_url(url).map_err(|_| Error::Rejected)?;
        let dest = comment_destination(&issue).ok_or(Error::Rejected)?;
        self.require(&dest)?;
        Ok(Some(dest))
    }
    fn validate_comment(
        &self,
        dest: &SourceCommentDestination,
        c: &SourceComment,
    ) -> Result<(), Error> {
        self.require(dest)?;
        if !valid_permalink(dest, &c.id, &c.url)
            || c.discussion_url != dest.url
            || c.author.is_empty()
            || c.author.len() > 256
            || c.body.len() > 128 * 1024
        {
            return Err(Error::Rejected);
        }
        Ok(())
    }
    fn comment_credential_field(&self) -> &'static str {
        match self.backend {
            Backend::Jira(_) => read::jira::TOKEN_FIELD,
            Backend::Linear(_) => read::linear::TOKEN_FIELD,
        }
    }
    async fn actor(&self, cred: Credential<'_>) -> Result<String, Error> {
        match self.backend {
            Backend::Jira(_) => self.jira_actor(cred).await,
            Backend::Linear(_) => self.linear_actor(cred).await,
        }
    }
    async fn list_comments(
        &self,
        dest: &SourceCommentDestination,
        page: u32,
        cred: Credential<'_>,
    ) -> Result<SourceCommentPage, Error> {
        self.notes(dest, NoteOp::List(page), cred).await
    }
    async fn create_comment(
        &self,
        dest: &SourceCommentDestination,
        body: &str,
        cred: Credential<'_>,
    ) -> Result<SourceComment, Error> {
        self.notes(dest, NoteOp::Create(body, None), cred)
            .await?
            .comments
            .pop()
            .ok_or(Error::Rejected)
    }
    async fn get_comment(
        &self,
        dest: &SourceCommentDestination,
        id: &str,
        cred: Credential<'_>,
    ) -> Result<SourceComment, Error> {
        self.notes(dest, NoteOp::Get(id), cred)
            .await?
            .comments
            .pop()
            .filter(|n| n.id == id)
            .ok_or(Error::Rejected)
    }
    async fn verify_review_scope(
        &self,
        dest: &SourceCommentDestination,
        scope: &Value,
        _cred: Credential<'_>,
    ) -> Result<(), Error> {
        self.require(dest)?;
        validate_comment_review_scope(dest, scope)
    }
}

#[cfg(test)]
mod tests;
