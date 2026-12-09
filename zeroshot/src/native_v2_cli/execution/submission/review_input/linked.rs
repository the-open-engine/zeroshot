//! Explicit external requirements use the same target-owned read connection and retry contract.
use super::*;
use openengine_cluster_protocol::{
    ConnectionKey, IdempotencyKey, PayloadType, PreparedResource, ResourceKind, ResourceRequest,
};
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IssueLink {
    url: String,
    connection: ConnectionKey,
}

pub(super) async fn append<B: NativeV2CliBackend>(
    run: &RunCommand,
    profile: &super::super::ResolvedRunProfile,
    backend: &B,
    (prepared, links): (&mut PreparedResource, Value),
) -> Result<(), NativeV2CliError> {
    use crate::native_v2_review::resource::{field_type, resource_url, select};
    let links: Vec<IssueLink> = serde_json::from_value(links)
        .map_err(|_| invalid("linkedIssueUrls expects an array of {url, connection}"))?;
    if links.len() > 32 || prepared.kind != ResourceKind::PullRequest {
        return Err(invalid(
            "linkedIssueUrls accepts up to 32 requirements for a PR",
        ));
    }
    let Some(PayloadType::Array { items }) = field_type(&profile.graph.initial_input, "context")
        .and_then(|f| field_type(f, "linkedIssues"))
    else {
        return Err(invalid(
            "linkedIssueUrls requires a context.linkedIssues array",
        ));
    };
    let resolved = prepared
        .initial_input
        .pointer_mut("/context/linkedIssues")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| invalid("resource snapshot is missing linkedIssues"))?;
    let text = json!({"required":true,"type":{"kind":"string"}});
    let input: PayloadType = serde_json::from_value(json!({"kind":"record","fields":{"context":{"required":true,"type":{"kind":"record","fields":{"title":text,"body":text}}}}})).map_err(|e|invalid(&e.to_string()))?;
    let mut seen: std::collections::BTreeSet<_> = resolved
        .iter()
        .filter_map(|issue| issue["url"].as_str().map(str::to_owned))
        .collect();
    for (index, link) in links.into_iter().enumerate() {
        let (url, kind) = resource_url(&link.url).map_err(|e| invalid(&e))?;
        if kind != ResourceKind::Issue {
            return Err(invalid("linkedIssueUrls requires issue URLs"));
        }
        let key = run
            .submission_key
            .as_ref()
            .map(|key| {
                IdempotencyKey::new(format!(
                    "requirement-{:x}-{index}",
                    Sha256::digest(key.as_str().as_bytes())
                ))
            })
            .transpose()
            .map_err(invalid)?;
        let request = ResourceRequest {
            url,
            connection: Some(link.connection),
            input: input.clone(),
            submission_key: key,
            branch: None,
            revision: None,
        };
        let issue = backend
            .resolve_resource(run.target.as_deref(), request, &profile.runtime)
            .await?
            .ok_or_else(|| invalid("target does not support the linked issue connection"))?;
        if issue.kind != ResourceKind::Issue {
            return Err(invalid("linked issue resolved to a pull request"));
        }
        if seen.insert(issue.url.clone()) {
            let context = &issue.initial_input["context"];
            let value = select(
                &json!({"url":issue.url,"title":context["title"],"body":context["body"],"relation":"caller_supplied"}),
                items,
            );
            resolved.push(value);
        }
    }
    Ok(())
}
