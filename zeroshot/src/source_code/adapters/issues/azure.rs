//! Azure Boards work item IDs are organization-wide, even on project-qualified REST routes.
use std::collections::BTreeMap;
use reqwest::Method;
use serde_json::{Value, json};
use crate::native_v2_issue_delivery::{IssueAttempt, contract::IssueEntry, destination::Destination};
use crate::source_code_provider::{
    SourceDeliveryCredential, SourceDeliveryError, SourceReviewRequest, SourceDiscussionKind,
};
use super::super::core::azure_devops::{
    api::{Api, ApiRequest},
    urls,
};

/// Resolve only Azure's two spellings of the same project, before any entry in the batch writes.
pub(crate) async fn allowed_project(
    api: &Api,
    project: &str,
    allowed: &BTreeMap<String, Destination>,
    token: Option<&str>,
) -> Result<Destination, crate::native_v2_runner::NodeRunnerError> {
    use crate::native_v2_issue_delivery::failure;
    let outside = || failure("URL is outside destinations");
    if let Some(scope) = allowed
        .values()
        .find(|s| s.repository.eq_ignore_ascii_case(project))
    {
        return Ok(scope.clone());
    }
    // Different names cannot alias each other. This also keeps ordinary scope checks local.
    if uuid::Uuid::parse_str(project).is_err()
        && !allowed.keys().any(|p| uuid::Uuid::parse_str(p).is_ok())
    {
        return Err(outside());
    }
    let identity: Value = api
        .json(
            ApiRequest::get(&["_apis", "projects", project]),
            SourceDeliveryCredential::token(
                token.ok_or_else(|| failure("issue delivery forge token is missing"))?,
            ),
        )
        .await
        .map_err(|e| failure(e.to_string()))?;
    let id = identity["id"]
        .as_str()
        .filter(|s| uuid::Uuid::parse_str(s).is_ok_and(|v| !v.is_nil()))
        .ok_or_else(outside)?;
    let name = identity["name"].as_str().ok_or_else(outside)?;
    let matches = |p: &str| p.eq_ignore_ascii_case(name) || p.eq_ignore_ascii_case(id);
    if !matches(project) {
        return Err(outside());
    }
    allowed
        .values()
        .find(|s| matches(&s.repository))
        .cloned()
        .ok_or_else(outside)
}

pub(crate) async fn work_item(
    api: &Api,
    project: &str,
    id: u64,
    cred: SourceDeliveryCredential<'_>,
) -> Result<Value, SourceDeliveryError> {
    let value = api
        .json(
            ApiRequest::get(&[project, "_apis", "wit", "workitems", &id.to_string()]),
            cred,
        )
        .await?;
    verify(&value, project, Some(id))?;
    Ok(value)
}

fn verify(item: &Value, project: &str, id: Option<u64>) -> Result<u64, SourceDeliveryError> {
    let number = item["id"]
        .as_u64()
        .filter(|n| *n > 0 && id.is_none_or(|id| id == *n));
    let name = item["fields"]["System.TeamProject"].as_str();
    // Azure's web link carries the immutable project GUID. Accept either spelling of the project.
    let same_project = name.is_some_and(|p| p.eq_ignore_ascii_case(project))
        || item["_links"]["html"]["href"]
            .as_str()
            .and_then(urls::discussion)
            .is_some_and(|d| {
                d.repository.eq_ignore_ascii_case(project) && d.discussion_id.parse().ok() == number
            });
    number.filter(|_| same_project).ok_or_else(|| {
        SourceDeliveryError::identity(
            "work item is outside the selected project or changed identity",
        )
    })
}

pub(crate) async fn create(
    api: &Api,
    dest: &Destination,
    request: (&IssueEntry, IssueAttempt<'_>),
    cred: SourceDeliveryCredential<'_>,
) -> Result<u64, SourceDeliveryError> {
    let (entry, attempt) = request;
    let project = &dest.repository;
    let category: Value = api
        .json(
            ApiRequest::get(&[
                project,
                "_apis",
                "wit",
                "workitemtypecategories",
                "Microsoft.RequirementCategory",
            ]),
            cred,
        )
        .await?;
    let kind = category["defaultWorkItemType"]["name"]
        .as_str()
        .ok_or_else(|| {
            SourceDeliveryError::api(None, "project has no default backlog work item type")
        })?;
    let mut fields = vec![field("System.Title", json!(entry.title))];
    if let Some(body) = &entry.body {
        fields.extend(text_field(api, "System.Description", body));
    }
    if let Some(tags) = &entry.labels
        && !tags.is_empty()
    {
        fields.push(field("System.Tags", json!(tags.join("; "))));
    }
    attempt.reserve.await?;
    let value = api
        .json(
            ApiRequest::write(
                &[project, "_apis", "wit", "workitems", &format!("${kind}")],
                Method::POST,
                fields.into(),
            )
            .patch_document(),
            cred,
        )
        .await?;
    verify(&value, project, None)
}

fn field(name: &str, value: Value) -> Value {
    json!({"op":"add","path":format!("/fields/{name}"),"value":value})
}

fn entity(value: &str) -> Option<char> {
    match value {
        "lt" => Some('<'),
        "gt" => Some('>'),
        "amp" => Some('&'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{a0}'),
        _ => char::from_u32(value.strip_prefix('#')?.parse().ok()?),
    }
}
pub(crate) fn decode_text(raw: &str) -> String {
    let mut text = String::with_capacity(raw.len());
    // Explicit line breaks in Server HTML. Decode before entities so literal `<br>` survives.
    let html = raw.replace("<br>", "\n");
    let mut rest = html.as_str();
    while let Some((prefix, tail)) = rest.split_once('&') {
        text.push_str(prefix);
        let decoded = tail
            .bytes()
            .take(12)
            .position(|b| b == b';')
            .and_then(|end| entity(&tail[..end]).map(|ch| (ch, &tail[end + 1..])));
        if let Some((ch, after)) = decoded {
            text.push(ch);
            rest = after;
        } else {
            text.push('&');
            rest = tail;
        }
    }
    text.push_str(rest);
    text
}
fn text_field(api: &Api, name: &str, text: &str) -> Vec<Value> {
    // Work item update sanitizes HTML even in Markdown mode, including angle brackets inside code.
    let text = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    if urls::is_org(api.organization()) {
        vec![
            json!({"op":"add","path":format!("/multilineFieldsFormat/{name}"),"value":"Markdown"}),
            field(name, json!(text)),
        ]
    } else {
        // Server 2022.1 accepts HTML only and refuses the Services format operation.
        vec![field(name, json!(text.replace('\n', "<br>")))]
    }
}

pub(crate) enum Change<'a> {
    Edit(&'a IssueEntry),
    Tags(&'a IssueEntry),
    Close,
}

pub(crate) async fn change(
    api: &Api,
    dest: &Destination,
    change: Change<'_>,
    cred: SourceDeliveryCredential<'_>,
) -> Result<(), SourceDeliveryError> {
    let project = &dest.repository;
    let id = dest.issue.ok_or(SourceDeliveryError::Rejected)?;
    let item = work_item(api, project, id, cred).await?;
    let updates = change.operations(api, &item, cred).await?;
    if !updates.is_empty() {
        patch(api, &item, (updates, None), cred).await?;
    }
    Ok(())
}

pub(crate) async fn append_comment(
    api: &Api,
    item: &Value,
    comment: (&str, Option<IssueAttempt<'_>>),
    cred: SourceDeliveryCredential<'_>,
) -> Result<u64, SourceDeliveryError> {
    let (text, attempt) = comment;
    let updated = patch(
        api,
        item,
        (text_field(api, "System.History", text), attempt),
        cred,
    )
    .await?;
    updated["commentVersionRef"]["commentId"]
        .as_u64()
        .filter(|id| *id > 0)
        .ok_or_else(|| SourceDeliveryError::api(None, "work item update returned no comment ID"))
}

async fn patch(
    api: &Api,
    item: &Value,
    change: (Vec<Value>, Option<IssueAttempt<'_>>),
    cred: SourceDeliveryCredential<'_>,
) -> Result<Value, SourceDeliveryError> {
    let project = item["fields"]["System.TeamProject"]
        .as_str()
        .ok_or(SourceDeliveryError::Rejected)?;
    let id = item["id"].as_u64().ok_or(SourceDeliveryError::Rejected)?;
    let rev = item["rev"].as_u64().ok_or(SourceDeliveryError::Rejected)?;
    let mut ops = vec![json!({"op":"test","path":"/rev","value":rev})];
    ops.extend(change.0);
    if let Some(attempt) = change.1 {
        attempt.reserve.await?;
    }
    let item = api
        .json(
            ApiRequest::write(
                &[project, "_apis", "wit", "workitems", &id.to_string()],
                Method::PATCH,
                ops.into(),
            )
            .patch_document(),
            cred,
        )
        .await?;
    verify(&item, project, Some(id))?;
    Ok(item)
}

impl Change<'_> {
    async fn operations(
        self,
        api: &Api,
        item: &Value,
        cred: SourceDeliveryCredential<'_>,
    ) -> Result<Vec<Value>, SourceDeliveryError> {
        let fields = &item["fields"];
        let updates = match self {
            Change::Edit(entry) => {
                let mut edits = Vec::new();
                if let Some(title) = &entry.title
                    && fields["System.Title"].as_str() != Some(title)
                {
                    edits.push(field("System.Title", json!(title)));
                }
                if let Some(body) = &entry.body
                    && decode_text(fields["System.Description"].as_str().unwrap_or_default())
                        != *body
                {
                    edits.extend(text_field(api, "System.Description", body));
                }
                edits
            }
            Change::Tags(entry) => {
                let existing = fields["System.Tags"].as_str().unwrap_or_default();
                let tags = updated_tags(existing, entry);
                if existing == tags {
                    return Ok(Vec::new());
                }
                // Azure merges tag values on `add`; `replace` removes omitted tags, including the last.
                vec![json!({"op":"replace","path":"/fields/System.Tags","value":tags})]
            }
            Change::Close => {
                let completed = completed_state(api, fields, cred).await?;
                if fields["System.State"] == completed {
                    return Ok(Vec::new());
                }
                vec![field("System.State", json!(completed))]
            }
        };
        Ok(updates)
    }
}

async fn completed_state(
    api: &Api,
    fields: &Value,
    cred: SourceDeliveryCredential<'_>,
) -> Result<String, SourceDeliveryError> {
    let project = fields["System.TeamProject"]
        .as_str()
        .ok_or(SourceDeliveryError::Rejected)?;
    let kind = fields["System.WorkItemType"]
        .as_str()
        .ok_or(SourceDeliveryError::Rejected)?;
    let states: Value = api
        .json(
            ApiRequest::get(&[project, "_apis", "wit", "workitemtypes", kind, "states"]),
            cred,
        )
        .await?;
    states["value"]
        .as_array()
        .and_then(|states| states.iter().find(|s| s["category"] == "Completed"))
        .and_then(|state| state["name"].as_str())
        .ok_or_else(|| SourceDeliveryError::api(None, "work item type has no completed state"))
        .map(str::to_owned)
}

fn updated_tags(existing: &str, entry: &IssueEntry) -> String {
    let remove = entry.remove_labels.as_deref().unwrap_or_default();
    let mut tags: Vec<_> = existing
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty() && !remove.iter().any(|r| r.eq_ignore_ascii_case(s)))
        .collect();
    for tag in entry.labels.as_deref().unwrap_or_default() {
        if !tags.iter().any(|s| s.eq_ignore_ascii_case(tag)) {
            tags.push(tag);
        }
    }
    tags.join("; ")
}

/// Associate a PR with its same-project work item. Azure's PR update does not edit this relation.
pub(crate) async fn link_pull_request(
    api: &Api,
    review: &SourceReviewRequest,
    pull: (&str, &str),
    cred: SourceDeliveryCredential<'_>,
) -> Result<(), SourceDeliveryError> {
    let (project, artifact) = pull;
    let Some((id, explicit_project)) = linked_issue(api, review, project, artifact) else {
        return Ok(());
    };
    let item: Value = api
        .json(
            ApiRequest::get(&[project, "_apis", "wit", "workitems", &id.to_string()])
                .query("$expand", "relations"),
            cred,
        )
        .await?;
    if let Some(named) = explicit_project {
        verify(&item, &named, Some(id))?;
    }
    verify(&item, project, Some(id))?;
    if item["relations"].as_array().is_some_and(|relations| {
        relations.iter().any(|r| {
            r["rel"] == "ArtifactLink"
                && r["url"]
                    .as_str()
                    .is_some_and(|uri| uri.eq_ignore_ascii_case(artifact))
        })
    }) {
        return Ok(());
    }
    let relation = json!({"op":"add","path":"/relations/-","value":{"rel":"ArtifactLink","url":artifact,"attributes":{"name":"Pull Request"}}});
    patch(api, &item, (vec![relation], None), cred)
        .await
        .map(|_| ())
}

fn linked_issue(
    api: &Api,
    review: &SourceReviewRequest,
    project: &str,
    artifact: &str,
) -> Option<(u64, Option<String>)> {
    if let Some(issue) = &review.source_issue {
        return Some((issue.number, None));
    }
    let d = urls::discussion(review.issue_link.as_ref()?.strip_prefix("Issue: ")?)?;
    if d.kind != SourceDiscussionKind::Issue
        || d.base_url.as_deref() != Some(api.organization().as_str())
    {
        return None;
    }
    // Git returns the project GUID in the PR artifact ID; work item URLs may use this ID instead of its name.
    let pr_project_id = artifact
        .strip_prefix("vstfs:///Git/PullRequestId/")
        .and_then(|tail| tail.get(..36));
    if !project.eq_ignore_ascii_case(&d.repository)
        && !pr_project_id.is_some_and(|id| id.eq_ignore_ascii_case(&d.repository))
    {
        return None;
    }
    Some((d.discussion_id.parse().ok()?, Some(d.repository)))
}

#[cfg(test)]
#[path = "azure_tests.rs"]
mod tests;
