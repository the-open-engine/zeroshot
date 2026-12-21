//! Jira Cloud issues through REST API v3, authorized with an Atlassian email and API token.
use std::collections::BTreeMap;
use std::ffi::OsString;

use serde::Deserialize;
use serde_json::Value;

use super::task::{Comment, IssueText, Linked, render};
use super::{IssueReadError, IssueTask, MAX_COMMENT_PAGES, Reply, adf, optional, required, send};
use crate::issue_tracker::{IssueRef, IssueTracker};

pub(in crate::issue_tracker) const TOKEN_FIELD: &str = "JIRA_API_TOKEN";
const COMMENT_PAGE: usize = 25;
pub(in crate::issue_tracker) type Tenant = Option<(String, String)>;
/// Distinct accounts checked for Edit issues; comments by further accounts are left out.
const MAX_AUTHOR_CHECKS: usize = 100;

pub(super) struct Access {
    /// REST base: the site, or the API gateway that scoped tokens and service accounts need.
    api: String,
    /// The site's tenant URL and the expected cloud ID when the gateway is used.
    tenant: Tenant,
    email: String,
    token: String,
}

impl Access {
    pub(super) fn from_environment(
        issue: &IssueRef,
        environment: &dyn Fn(&str) -> Option<OsString>,
    ) -> Result<Self, IssueReadError> {
        let email = required(environment, "JIRA_EMAIL")?;
        let token = required(environment, TOKEN_FIELD)?;
        let cloud = optional(environment, "JIRA_CLOUD_ID")?;
        let (api, tenant) = endpoint(&issue.site, cloud.as_deref())?;
        Ok(Self {
            api,
            tenant,
            email,
            token,
        })
    }

    #[cfg(test)]
    pub(super) fn fixture(api: &str, tenant: Tenant) -> Self {
        Self {
            api: api.to_owned(),
            tenant,
            email: "dev@example.invalid".to_owned(),
            token: "token".to_owned(),
        }
    }
}

pub(in crate::issue_tracker) fn endpoint(
    site: &str,
    cloud: Option<&str>,
) -> Result<(String, Tenant), IssueReadError> {
    let Some(id) = cloud else {
        return Ok((site.to_owned(), None));
    };
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(IssueReadError::new("JIRA_CLOUD_ID is malformed"));
    }
    Ok((
        format!("https://api.atlassian.com/ex/jira/{id}"),
        Some((format!("{site}/_edge/tenant_info"), id.to_owned())),
    ))
}

#[derive(Deserialize)]
struct IssueWire {
    key: String,
    fields: Fields,
}

#[derive(Deserialize)]
struct Fields {
    summary: String,
    description: Option<Value>,
    parent: Option<RelatedWire>,
    #[serde(default)]
    subtasks: Vec<RelatedWire>,
    #[serde(default)]
    attachment: Vec<AttachmentWire>,
}

#[derive(Deserialize)]
struct RelatedWire {
    key: String,
    fields: RelatedFields,
}

#[derive(Deserialize)]
struct RelatedFields {
    summary: String,
}

#[derive(Deserialize)]
struct AttachmentWire {
    filename: String,
}

#[derive(Deserialize)]
struct CommentPage {
    comments: Vec<CommentWire>,
    total: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommentWire {
    id: String,
    author: Option<Author>,
    update_author: Option<Author>,
    body: Value,
    created: String,
    jsd_author_can_see_request: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Author {
    account_id: String,
    account_type: Option<String>,
    display_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PermittedUser {
    account_id: String,
}

pub(super) async fn read(
    http: &reqwest::Client,
    access: &Access,
    issue: &IssueRef,
) -> Result<IssueTask, IssueReadError> {
    if let Some((tenant, cloud)) = &access.tenant {
        verify_tenant(http, tenant, cloud, &issue.site).await?;
    }
    let path = format!(
        "/rest/api/3/issue/{}?fields=summary,description,parent,subtasks,attachment",
        issue.key
    );
    let found: IssueWire = get(http, access, &path, &issue.key).await?.json("Jira")?;
    // A moved issue answers with its current key, which names the canonical URL.
    let current =
        crate::issue_tracker::parse_issue_url(&format!("{}/browse/{}", issue.site, found.key))
            .ok()
            .filter(|current| current.key == found.key)
            .ok_or_else(|| IssueReadError::new("Jira returned an unexpected issue key"))?;
    let (comments, total) = read_comments(http, access, &current.key).await?;
    let unread = (total > comments.len()).then_some(Some(total - comments.len()));
    let authority = authorize(http, access, &current.key, comments).await?;
    render(IssueText {
        tracker: IssueTracker::Jira,
        key: current.key.clone(),
        url: current.url,
        title: found.fields.summary,
        body: found
            .fields
            .description
            .as_ref()
            .map(adf::to_markdown)
            .unwrap_or_default(),
        parent: found.fields.parent.map(linked),
        children: found.fields.subtasks.into_iter().map(linked).collect(),
        attachments: found
            .fields
            .attachment
            .into_iter()
            .map(|file| file.filename)
            .collect(),
        more_related: false,
        comments: authority.kept,
        unauthorized: authority.unauthorized,
        unchecked: authority.unchecked,
        unread,
        authority_note: authority.refused,
    })
}

/// The gateway reads whichever site the cloud ID names, so it must name the pasted site.
pub(in crate::issue_tracker) async fn verify_tenant(
    http: &reqwest::Client,
    tenant: &str,
    cloud: &str,
    site: &str,
) -> Result<(), IssueReadError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Tenant {
        cloud_id: String,
    }
    let reply = send(http.get(tenant), "Jira").await?;
    let found: Option<Tenant> = (reply.status == 200)
        .then(|| reply.json("Jira").ok())
        .flatten();
    if found.is_some_and(|found| found.cloud_id.eq_ignore_ascii_case(cloud)) {
        return Ok(());
    }
    Err(IssueReadError::new(format!(
        "JIRA_CLOUD_ID does not belong to {site}; use the cloud ID of that site"
    )))
}

/// Newest first, so a cut at the page limit leaves out the oldest comments.
async fn read_comments(
    http: &reqwest::Client,
    access: &Access,
    key: &str,
) -> Result<(Vec<CommentWire>, usize), IssueReadError> {
    let mut comments = Vec::new();
    let mut total = 0;
    for _ in 0..MAX_COMMENT_PAGES {
        let path = format!(
            "/rest/api/3/issue/{key}/comment?orderBy=-created&startAt={}&maxResults={COMMENT_PAGE}",
            comments.len()
        );
        let reply: CommentPage = get(http, access, &path, key).await?.json("Jira")?;
        total = reply.total;
        let empty = reply.comments.is_empty();
        comments.extend(reply.comments);
        if empty || comments.len() >= total {
            break;
        }
    }
    let total = total.max(comments.len());
    Ok((comments, total))
}

struct Authority {
    kept: Vec<Comment>,
    unauthorized: usize,
    unchecked: usize,
    refused: Option<String>,
}

/// A comment counts when its author, and the account that last edited it, hold Edit issues: the
/// analog of repository write access. Customers, apps, unknown accounts and email replies the
/// author cannot see count without a check: they never do.
async fn authorize(
    http: &reqwest::Client,
    access: &Access,
    key: &str,
    comments: Vec<CommentWire>,
) -> Result<Authority, IssueReadError> {
    let total = comments.len();
    let mut checked = BTreeMap::new();
    let mut authority = Authority {
        kept: Vec::new(),
        unauthorized: 0,
        unchecked: 0,
        refused: None,
    };
    for comment in comments {
        let Some(author) = comment.author else {
            authority.unauthorized += 1;
            continue;
        };
        let editor = comment
            .update_author
            .filter(|editor| editor.account_id != author.account_id);
        // `Some(permitted)`, or `None` once an account is past the check limit.
        let mut verdict = Some(comment.jsd_author_can_see_request != Some(false));
        for account in std::iter::once(&author).chain(editor.as_ref()) {
            if verdict != Some(true) {
                break;
            }
            verdict = if account.account_type.as_deref() != Some("atlassian") {
                Some(false)
            } else if let Some(permitted) = checked.get(&account.account_id) {
                Some(*permitted)
            } else if checked.len() >= MAX_AUTHOR_CHECKS {
                None
            } else {
                let Some(permitted) = can_edit(http, access, key, &account.account_id).await?
                else {
                    return Ok(refused(key, total));
                };
                checked.insert(account.account_id.clone(), permitted);
                Some(permitted)
            };
        }
        match verdict {
            Some(true) => authority.kept.push(Comment {
                id: comment.id,
                author: author.display_name.unwrap_or(author.account_id),
                created: comment.created,
                body: adf::to_markdown(&comment.body),
            }),
            Some(false) => authority.unauthorized += 1,
            None => authority.unchecked += 1,
        }
    }
    Ok(authority)
}

fn refused(key: &str, total: usize) -> Authority {
    let project = key.rsplit_once('-').map_or(key, |(project, _)| project);
    Authority {
        kept: Vec::new(),
        unauthorized: total,
        unchecked: 0,
        refused: Some(format!(
            "Comments on {key} were not included: Jira refused to check whether their authors \
             may edit the issue. The Jira credential needs Administer Projects on project \
             {project} for comments to count."
        )),
    }
}

/// `None` when Jira refuses the check itself, which needs Administer Projects. Jira answers 400
/// or 404 for an account it cannot match to the issue, which therefore may not edit it.
async fn can_edit(
    http: &reqwest::Client,
    access: &Access,
    key: &str,
    account: &str,
) -> Result<Option<bool>, IssueReadError> {
    let request = http
        .get(format!("{}/rest/api/3/user/permission/search", access.api))
        .query(&[
            ("issueKey", key),
            ("accountId", account),
            ("permissions", "EDIT_ISSUES"),
            ("maxResults", "1000"),
        ])
        .basic_auth(&access.email, Some(&access.token));
    let reply = send(request, "Jira").await?;
    match reply.status {
        200 => {
            let users: Vec<PermittedUser> = reply.json("Jira")?;
            Ok(Some(users.iter().any(|user| user.account_id == account)))
        }
        400 | 404 => Ok(Some(false)),
        401 | 403 => Ok(None),
        _ => Err(status_error(&reply, access, key)),
    }
}

async fn get(
    http: &reqwest::Client,
    access: &Access,
    path: &str,
    key: &str,
) -> Result<Reply, IssueReadError> {
    let request = http
        .get(format!("{}{path}", access.api))
        .basic_auth(&access.email, Some(&access.token));
    let reply = send(request, "Jira").await?;
    if reply.status == 200 {
        return Ok(reply);
    }
    Err(status_error(&reply, access, key))
}

fn status_error(reply: &Reply, access: &Access, key: &str) -> IssueReadError {
    match reply.status {
        401 => IssueReadError::new(format!(
            "Jira rejected JIRA_EMAIL and JIRA_API_TOKEN: the token may be expired or revoked{}",
            if access.tenant.is_none() {
                ", or it is a scoped token, which also needs JIRA_CLOUD_ID"
            } else {
                ""
            }
        )),
        404 => IssueReadError::new(format!(
            "Jira issue {key} was not found or is not visible to {}",
            access.email
        )),
        429 => super::rate_limited("Jira", reply.retry_after()),
        status => IssueReadError::new(format!("Jira returned HTTP {status} for issue {key}")),
    }
}

fn linked(related: RelatedWire) -> Linked {
    Linked {
        key: related.key,
        title: related.fields.summary,
    }
}
