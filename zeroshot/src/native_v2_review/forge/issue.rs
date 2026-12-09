//! Issues share the identity checks and HTTP transport used by issue publication.
use super::ResourceSnapshot;
use crate::native_v2_issue_delivery::destination::{Destination, classify};
use crate::source_code_provider::adapters::{
    core::GITHUB_PROVIDER_ID,
    issues::{IssueApi, IssueRequest},
};
use openengine_cluster_protocol::{SourceForgeIdentity, ResourceKind};

pub(super) async fn read(
    api: &IssueApi,
    forge: &SourceForgeIdentity,
    destination: &Destination,
    token: &str,
) -> Result<ResourceSnapshot, String> {
    if let Some(api) = &api.boards {
        use crate::source_code_provider::adapters::issues::azure;
        let id = destination
            .issue
            .ok_or_else(|| String::from("missing Azure work item ID"))?;
        let found = azure::work_item(
            api,
            &destination.repository,
            id,
            crate::source_code_provider::SourceDeliveryCredential::token(token),
        )
        .await
        .map_err(|e| e.to_string())?;
        let url = destination.issue_url(id);

        let title = found["fields"]["System.Title"]
            .as_str()
            .ok_or_else(|| String::from("Azure work item has no title"))?;
        // Work item text is HTML-sanitized even when the project uses Markdown.
        let body = azure::decode_text(
            found["fields"]["System.Description"]
                .as_str()
                .unwrap_or_default(),
        );
        return Ok(snapshot(url, title, &body));
    }
    let found = api
        .request(IssueRequest {
            method: reqwest::Method::GET,
            path: &api.issue_path(destination),
            body: None,
            token,
        })
        .await
        .map_err(|error| error.message)?;
    let (number, url, body) = if api.gitlab() {
        ("iid", "web_url", "description")
    } else {
        ("number", "html_url", "body")
    };
    let invalid =
        || String::from("forge issue response changed identity or omitted its title/body");
    let canonical = found[url]
        .as_str()
        .and_then(|url| crate::issue_tracker::parse_issue_url(url).ok())
        .ok_or_else(invalid)?;
    let observed = classify(&canonical.url, forge).map_err(|_| invalid())?;
    let same_repository = if forge.provider.as_str() == GITHUB_PROVIDER_ID {
        observed
            .repository
            .eq_ignore_ascii_case(&destination.repository)
    } else {
        observed.repository == destination.repository
    };
    if found
        .get("pull_request")
        .is_some_and(|value| !value.is_null())
        || found[number].as_u64() != destination.issue
        || observed.issue != destination.issue
        || !same_repository
    {
        return Err(invalid());
    }
    let title = found["title"].as_str().ok_or_else(invalid)?;
    let body = match found.get(body) {
        Some(serde_json::Value::String(body)) => body.as_str(),
        Some(serde_json::Value::Null) => "",
        _ => return Err(invalid()),
    };
    Ok(snapshot(canonical.url, title, body))
}
fn snapshot(url: String, title: &str, body: &str) -> ResourceSnapshot {
    ResourceSnapshot {
        url,
        kind: ResourceKind::Issue,
        context: serde_json::json!({"title":title,"body":body,"reviewScope":{}}),
        task: None,
        source: None,
        warnings: vec![],
    }
}
