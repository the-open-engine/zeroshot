//! Native requirements only. Never treat prose links or a truncated page as a complete relation.
use super::*;
use crate::source_code_provider::{SourceDeliveryCredential, adapters::issues::azure};
use super::core::azure_devops::{
    api::{Api, ApiRequest},
    urls,
};

type Links = (Vec<Value>, Value);
const LIMIT: usize = 100;
fn complete() -> Value {
    json!({"status":"complete"})
}
fn partial(reason: &str) -> Value {
    json!({"status":"partial","reason":reason})
}
fn unavailable() -> Links {
    (
        vec![],
        json!({"status":"unavailable","reason":"The forge did not expose its linked requirements."}),
    )
}
fn confirmed_issue(
    value: &Value,
    forge: &SourceForgeIdentity,
    fields: (&str, &str, &str),
) -> Result<Value, String> {
    let (url, number, body) = fields;
    let raw = field(value, url)?;
    let dest = core::comment_destination_for(raw, forge).map_err(|e| e.to_string())?;
    require(
        dest.kind == SourceDiscussionKind::Issue
            && value[number]
                .as_u64()
                .is_some_and(|n| n.to_string() == dest.discussion_id),
    )?;
    Ok(json!({"url":raw,"title":field(value,"title")?,"body":text(value,body)?}))
}
pub(super) async fn read(
    api: &IssueApi,
    resource: (&SourceForgeIdentity, &SourceCommentDestination),
    snapshot: &ResourceSnapshot,
    token: &str,
) -> Result<Links, String> {
    let (forge, d) = resource;
    if let Some(az) = &api.boards {
        return boards(az, d, token).await;
    }
    if api.github() {
        return github(api, resource, snapshot, token).await;
    }
    let path = if api.gitlab() {
        segments(&[
            "projects",
            &d.repository,
            "merge_requests",
            &d.discussion_id,
            "closes_issues",
        ])
    } else {
        let mut path = pull::repo_path(d);
        path.extend(segments(&["issues", &d.discussion_id, "dependencies"]));
        path
    };
    let response = api
        .request_query(
            IssueRequest {
                method: reqwest::Method::GET,
                path: &path,
                body: None,
                token,
            },
            &[(if api.gitlab() { "per_page" } else { "limit" }, "100")],
        )
        .await;
    let (values, more) = match response {
        Ok(result) => result,
        Err(_) => return Ok(unavailable()),
    };
    let entries = values
        .as_array()
        .ok_or("forge linked issues are malformed")?;
    // GitLab external-tracker responses contain only an issue key and a title. They have
    // no resource URL or description authenticated by this connection.
    let external = |v: &Value| {
        api.gitlab() && v["web_url"].is_null() && v["id"].is_string() && v["title"].is_string()
    };
    let external_missing = entries.iter().any(external);
    let compact = entries
        .iter()
        .take(LIMIT)
        .filter(|v| !external(v))
        .map(|v| {
            confirmed_issue(
                v,
                forge,
                if api.gitlab() {
                    ("web_url", "iid", "description")
                } else {
                    ("html_url", "number", "body")
                },
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    let status = if api.forgejo() {
        partial("Forgejo exposes dependencies, but has no read API for all PR closing references.")
    } else if external_missing {
        partial("GitLab identified external tracker issues without a verified URL or description.")
    } else if more || entries.len() > LIMIT {
        partial("Linked issue pagination exceeded the read bound.")
    } else {
        complete()
    };
    Ok((compact, status))
}
async fn github(
    api: &IssueApi,
    resource: (&SourceForgeIdentity, &SourceCommentDestination),
    snapshot: &ResourceSnapshot,
    token: &str,
) -> Result<Links, String> {
    let (forge, d) = resource;
    let (owner, name) = d
        .repository
        .split_once('/')
        .ok_or("invalid GitHub repository")?;
    let id: u64 = d.discussion_id.parse().map_err(|_| "invalid PR number")?;
    let variables = json!({"owner":owner,"name":name,"number":id});
    let value = match api
        .github_graphql(core::github::review_task::PR_QUERY, variables, token)
        .await
    {
        Ok(v) => v,
        Err(_) => return Ok(unavailable()),
    };
    let pr = &value["data"]["repository"]["pullRequest"];
    if pr.is_null() {
        return Ok(unavailable());
    }
    require(
        pr["number"] == id
            && pr["url"] == snapshot.url
            && snapshot.context.get("reviewScope").is_none_or(|scope| {
                pr["headRefOid"] == scope["headRevision"]
                    && pr["baseRefOid"] == scope["baseRevision"]
            }),
    )?;
    let links = &pr["closingIssuesReferences"];
    let Some(entries) = links["nodes"].as_array() else {
        return Ok(unavailable());
    };
    let mut issues = Vec::new();
    for v in entries.iter().take(LIMIT).filter(|v| !v.is_null()) {
        let issue = confirmed_issue(v, forge, ("url", "number", "body"))?;
        let d = core::comment_destination_for(field(&issue, "url")?, forge)
            .map_err(|e| e.to_string())?;
        require(
            d.repository
                .eq_ignore_ascii_case(field(&v["repository"], "nameWithOwner")?),
        )?;
        issues.push(issue);
    }
    let status = if links["pageInfo"]["hasNextPage"] == false
        && links["totalCount"].as_u64() == Some(issues.len() as u64)
        && value["errors"].is_null()
    {
        complete()
    } else {
        partial("GitHub returned incomplete closing issue references.")
    };
    Ok((issues, status))
}
async fn boards(api: &Api, d: &SourceCommentDestination, token: &str) -> Result<Links, String> {
    let (p, r) = d
        .repository
        .split_once('/')
        .ok_or("invalid Azure repository")?;
    let cred = SourceDeliveryCredential::token(token);
    let response = api
        .page::<Value>(
            ApiRequest::get(&[
                p,
                "_apis",
                "git",
                "repositories",
                r,
                "pullRequests",
                &d.discussion_id,
                "workitems",
            ]),
            cred,
        )
        .await;
    let (list, next) = match response {
        Ok(v) => v,
        Err(_) => return Ok(unavailable()),
    };
    let records = list["value"]
        .as_array()
        .ok_or("invalid linked Azure work item response")?;
    // Azure accepts a collection-wide list of up to 200 work item IDs. Omit inaccessible
    // items and mark the resulting native relation set partial.
    let requested = records
        .iter()
        .take(LIMIT)
        .map(|record| {
            let raw = field(record, "id")?;
            raw.parse::<u64>()
                .ok()
                .filter(|id| *id > 0 && id.to_string() == raw)
                .ok_or_else(|| "invalid linked work item ID".to_owned())
        })
        .collect::<Result<std::collections::BTreeSet<_>, _>>()?;
    let mut incomplete = next.is_some() || records.len() > LIMIT;
    if requested.is_empty() {
        return Ok((
            vec![],
            if incomplete {
                partial("Linked issue pagination exceeded the read bound.")
            } else {
                complete()
            },
        ));
    }
    let ids = requested
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let batch: Value = match api
        .json(
            ApiRequest::get(&["_apis", "wit", "workitems"])
                .query("ids", ids)
                .query(
                    "fields",
                    "System.TeamProject,System.Title,System.Description",
                )
                .query("errorPolicy", "Omit"),
            cred,
        )
        .await
    {
        Ok(value) => value,
        Err(_) => return Ok(unavailable()),
    };
    let mut remaining = requested;
    let mut items = Vec::new();
    for item in batch["value"]
        .as_array()
        .ok_or("invalid Azure work item batch")?
    {
        let id = item["id"].as_u64().ok_or("invalid Azure work item ID")?;
        require(remaining.remove(&id))?;
        let project = field(&item["fields"], "System.TeamProject")?;
        let url = urls::web_url(
            api.organization(),
            &[project, "_workitems", "edit", &id.to_string()],
        )
        .ok_or("invalid work item URL")?;
        let desc = item["fields"]["System.Description"]
            .as_str()
            .unwrap_or_default();
        items.push(json!({"url":url.as_str(),"title":field(&item["fields"],"System.Title")?,"body":azure::decode_text(desc)}));
    }
    incomplete |= !remaining.is_empty();
    Ok((
        items,
        if incomplete {
            partial("Some linked Azure work items could not be read.")
        } else {
            complete()
        },
    ))
}
