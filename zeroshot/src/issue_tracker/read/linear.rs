//! Linear issues through its GraphQL API, authorized with a personal API key sent as-is in
//! `Authorization` (OAuth access tokens would need a `Bearer` prefix).
use reqwest::header::{AUTHORIZATION, HeaderValue};
use serde::Deserialize;
use serde_json::{Value, json};

use super::task::{Comment, IssueText, Linked, render};
use super::{IssueReadError, IssueTask, MAX_COMMENT_PAGES, Reply};
use crate::issue_tracker::{IssueRef, IssueTracker};

pub(in crate::issue_tracker) const TOKEN_FIELD: &str = "LINEAR_API_KEY";
pub(in crate::issue_tracker) const ENDPOINT: &str = "https://api.linear.app/graphql";

const COMMENTS: &str = "comments(first: 50, after: $after, orderBy: createdAt) { \
     nodes { id createdAt body user { name active } externalUser { id } } \
     pageInfo { hasNextPage endCursor } }";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Issue {
    identifier: String,
    url: String,
    title: String,
    description: Option<String>,
    parent: Option<Related>,
    children: Connection<Related>,
    attachments: Connection<Attachment>,
    comments: Connection<CommentNode>,
}

#[derive(Deserialize)]
struct Related {
    identifier: String,
    title: String,
}

#[derive(Deserialize)]
struct Attachment {
    title: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommentNode {
    id: String,
    created_at: String,
    body: String,
    user: Option<User>,
    external_user: Option<Value>,
}

#[derive(Deserialize)]
struct User {
    name: String,
    active: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connection<T> {
    nodes: Vec<T>,
    #[serde(default)]
    page_info: Option<PageInfo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
struct Envelope {
    data: Option<Value>,
    #[serde(default)]
    errors: Vec<GraphqlError>,
}

#[derive(Deserialize)]
struct GraphqlError {
    message: String,
    #[serde(default)]
    extensions: Value,
}

pub(super) async fn read(
    http: &reqwest::Client,
    endpoint: &str,
    issue: &IssueRef,
    key: &str,
) -> Result<IssueTask, IssueReadError> {
    let query = format!(
        "query Issue($id: String!, $after: String) {{ issue(id: $id) {{ identifier url title \
         description parent {{ identifier title }} children(first: 250) {{ nodes {{ identifier \
         title }} pageInfo {{ hasNextPage }} }} attachments(first: 250) {{ nodes {{ title }} \
         pageInfo {{ hasNextPage }} }} {COMMENTS} }} }}"
    );
    let mut authorization = HeaderValue::from_str(key)
        .map_err(|_| IssueReadError::new("LINEAR_API_KEY is malformed"))?;
    authorization.set_sensitive(true);
    let api = Api {
        http,
        endpoint,
        authorization,
    };
    let data = request(&api, &query, &issue.key, None).await?;
    let found: Issue =
        serde_json::from_value(data["issue"].clone()).map_err(|_| not_found(&issue.key))?;
    let url = canonical_url(issue, &found)?;
    let mut comments = found.comments;
    let mut pages = 1;
    let mut nodes = std::mem::take(&mut comments.nodes);
    let mut unread = None;
    while let Some(after) = next_cursor(comments.page_info.as_ref()) {
        if pages == MAX_COMMENT_PAGES {
            unread = Some(None);
            break;
        }
        let query = format!(
            "query Comments($id: String!, $after: String) {{ issue(id: $id) {{ {COMMENTS} }} }}"
        );
        let data = request(&api, &query, &found.identifier, Some(&after)).await?;
        comments = serde_json::from_value(data["issue"]["comments"].clone())
            .map_err(|_| IssueReadError::new("Linear returned an unexpected comment page"))?;
        nodes.append(&mut comments.nodes);
        pages += 1;
    }
    let (kept, unauthorized) = authorized(nodes);
    let more_related = [&found.children.page_info, &found.attachments.page_info]
        .iter()
        .any(|page| page.as_ref().is_some_and(|page| page.has_next_page));
    render(IssueText {
        tracker: IssueTracker::Linear,
        key: found.identifier,
        url,
        title: found.title,
        body: found.description.unwrap_or_default(),
        parent: found.parent.map(linked),
        children: found.children.nodes.into_iter().map(linked).collect(),
        attachments: found
            .attachments
            .nodes
            .into_iter()
            .map(|node| node.title)
            .collect(),
        more_related,
        comments: kept,
        unauthorized,
        unchecked: 0,
        unread,
        authority_note: None,
    })
}

/// An API key reads only its own workspace, which could hold an unrelated issue with this key.
fn canonical_url(issue: &IssueRef, found: &Issue) -> Result<String, IssueReadError> {
    let expected = format!("{}/issue/", issue.site);
    let identifier = crate::issue_tracker::parse_issue_url(&found.url)
        .ok()
        .filter(|parsed| found.url.starts_with(&expected) && parsed.key == found.identifier);
    identifier.map(|parsed| parsed.url).ok_or_else(|| {
        IssueReadError::new(format!(
            "LINEAR_API_KEY belongs to another Linear workspace than {}; use a key from that workspace",
            issue.site
        ))
    })
}

/// Comments by active Linear accounts count: members, guests and apps. Comments relayed from
/// Slack or email (`externalUser`) and comments without a recorded author do not.
fn authorized(nodes: Vec<CommentNode>) -> (Vec<Comment>, usize) {
    let mut unauthorized = 0;
    let kept = nodes
        .into_iter()
        .filter_map(|node| match node.user {
            Some(user) if user.active && node.external_user.is_none() => Some(Comment {
                id: node.id,
                author: user.name,
                created: node.created_at,
                body: node.body,
            }),
            _ => {
                unauthorized += 1;
                None
            }
        })
        .collect();
    (kept, unauthorized)
}

fn linked(related: Related) -> Linked {
    Linked {
        key: related.identifier,
        title: related.title,
    }
}

fn next_cursor(page: Option<&PageInfo>) -> Option<String> {
    page.filter(|page| page.has_next_page)
        .and_then(|page| page.end_cursor.clone())
}

/// The endpoint and the key, marked sensitive so it stays out of debug output.
struct Api<'a> {
    http: &'a reqwest::Client,
    endpoint: &'a str,
    authorization: HeaderValue,
}

async fn request(
    api: &Api<'_>,
    query: &str,
    id: &str,
    after: Option<&str>,
) -> Result<Value, IssueReadError> {
    let request = api
        .http
        .post(api.endpoint)
        .header(AUTHORIZATION, api.authorization.clone())
        .json(&json!({"query": query, "variables": {"id": id, "after": after}}));
    let reply = super::send(request, "Linear").await?;
    if matches!(reply.status, 401 | 429) {
        return Err(status_error(&reply, id));
    }
    let envelope: Envelope =
        serde_json::from_slice(&reply.body).map_err(|_| status_error(&reply, id))?;
    if let Some(error) = envelope.errors.first() {
        return Err(graphql_error(&reply, error, id));
    }
    if !(200..300).contains(&reply.status) {
        return Err(status_error(&reply, id));
    }
    envelope
        .data
        .filter(|data| !data["issue"].is_null())
        .ok_or_else(|| not_found(id))
}

fn graphql_error(reply: &Reply, error: &GraphqlError, id: &str) -> IssueReadError {
    match error.extensions["code"].as_str() {
        Some("RATELIMITED") => rate_limited(reply),
        Some("AUTHENTICATION_ERROR") => unauthorized(),
        _ if reply.status == 401 => unauthorized(),
        _ if error.message.to_ascii_lowercase().contains("not found") => not_found(id),
        _ => IssueReadError::new(format!(
            "Linear refused to read issue {id}: {}",
            super::one_line(&error.message.chars().take(300).collect::<String>())
        )),
    }
}

fn status_error(reply: &Reply, id: &str) -> IssueReadError {
    match reply.status {
        401 | 403 => unauthorized(),
        429 => rate_limited(reply),
        status => IssueReadError::new(format!("Linear returned HTTP {status} for issue {id}")),
    }
}

/// `Retry-After` in seconds, else the reset time in epoch milliseconds.
fn rate_limited(reply: &Reply) -> IssueReadError {
    let retry = reply.retry_after().or_else(|| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |now| now.as_secs());
        reply
            .header("x-ratelimit-requests-reset")
            .and_then(|reset| reset.parse::<u64>().ok())
            .map(|reset| (reset / 1000).saturating_sub(now))
    });
    super::rate_limited("Linear", retry)
}

fn unauthorized() -> IssueReadError {
    IssueReadError::new("Linear rejected LINEAR_API_KEY: it may be revoked or lack read access")
}

fn not_found(id: &str) -> IssueReadError {
    IssueReadError::new(format!(
        "Linear issue {id} was not found or is not visible to LINEAR_API_KEY"
    ))
}
