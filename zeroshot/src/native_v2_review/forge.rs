//! Read a forge resource within the independently selected installation.
use openengine_cluster_protocol::{
    GitRemoteUrl, ResolvedGitRemote, ResolvedSource, ResourceKind, SourceBranchId,
    SourceForgeBaseUrl, SourceForgeIdentity, SourceForgeProviderId, SourceRepositoryId,
    SourceRevisionId,
};
use serde_json::{Value, json};
use crate::source_code_provider::{
    SourceCommentDestination, SourceDiscussionKind,
    adapters::{
        core::{self, network::ForgeNetwork},
        issues::{IssueApi, IssueRequest},
    },
};
use super::resource::{ResourceRequest, ResourceSnapshot, requests_context};
mod discussion;
mod issue;
mod links;
mod pull;

pub(crate) async fn read(
    request: &ResourceRequest,
    provider: &str,
    base: &SourceForgeBaseUrl,
    access: (&str, &ForgeNetwork),
) -> Result<ResourceSnapshot, String> {
    read_with_checkout((request, false), provider, base, access).await
}

pub(super) async fn read_with_checkout(
    (request, checkout): (&ResourceRequest, bool),
    provider: &str,
    base: &SourceForgeBaseUrl,
    access: (&str, &ForgeNetwork),
) -> Result<ResourceSnapshot, String> {
    let (url, _) = super::resource::resource_url(&request.url)?;
    let destination = core::discussion_at(&url, provider, base).map_err(|e| e.to_string())?;
    let forge = SourceForgeIdentity {
        provider: SourceForgeProviderId::new(provider).map_err(|e| e.to_string())?,
        repository: SourceRepositoryId::new(&destination.repository).map_err(|e| e.to_string())?,
        base_url: Some(base.clone()),
    };
    let api = IssueApi::new(&forge, access.1.clone())?;
    let resolve_source = checkout || requests_context(&request.input, "reviewScope");
    let mut snapshot = match destination.kind {
        SourceDiscussionKind::Issue => {
            let d = crate::native_v2_issue_delivery::destination::classify(&url, &forge)
                .map_err(|e| e.to_string())?;
            let mut issue = issue::read(&api, &forge, &d, access.0).await?;
            if resolve_source || request.branch.is_some() || request.revision.is_some() {
                issue.source =
                    pull::issue_source(&api, (&forge, &destination), request, access.0).await?;
            }
            issue
        }
        SourceDiscussionKind::PullRequest => {
            if request.branch.is_some() || request.revision.is_some() {
                return Err(super::ReviewResolveError::PullRequestOverrides.to_string());
            }
            let mut snapshot =
                pull::read(&api, &forge, (&destination, resolve_source), access.0).await?;
            if requests_context(&request.input, "linkedIssues")
                || requests_context(&request.input, "linkedIssuesStatus")
            {
                let (items, status) =
                    links::read(&api, (&forge, &destination), &snapshot, access.0).await?;
                snapshot.context["linkedIssues"] = json!(items);
                snapshot.context["linkedIssuesStatus"] = status;
            }
            snapshot
        }
    };
    if requests_context(&request.input, "discussion") {
        let canonical =
            core::discussion_at(&snapshot.url, provider, base).map_err(|e| e.to_string())?;
        snapshot.context["discussion"] = discussion::read(&canonical, access.0, access.1).await?;
    }
    Ok(snapshot)
}
fn field<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("forge response is missing {key}"))
}
fn text(v: &Value, key: &str) -> Result<String, String> {
    match v.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(Value::Null) => Ok(String::new()),
        _ => Err(format!("forge response is missing {key}")),
    }
}
fn require(ok: bool) -> Result<(), String> {
    ok.then_some(()).ok_or_else(|| {
        "forge response differs from admitted resource or immutable comparison".into()
    })
}
fn segments(s: &[&str]) -> Vec<String> {
    s.iter().map(|s| s.to_string()).collect()
}
async fn get(api: &IssueApi, path: &[String], token: &str) -> Result<Value, String> {
    api.request(IssueRequest {
        method: reqwest::Method::GET,
        path,
        token,
        body: None,
    })
    .await
    .map_err(|e| e.message)
}
fn remote(forge: &SourceForgeIdentity, clone: &str) -> Result<ResolvedGitRemote, String> {
    let url = GitRemoteUrl::new(clone).map_err(|e| e.to_string())?;
    let base = core::forge_base_url(forge).map_err(|e| e.to_string())?;
    let confirmed = core::forge_identity_for(&url, forge.provider.as_str(), &base)
        .map_err(|e| e.to_string())?;
    require(super::resource::same_repository(
        forge,
        confirmed.repository.as_str(),
        forge.repository.as_str(),
    ))?;
    Ok(ResolvedGitRemote {
        url,
        forge: Some(forge.clone()),
        connection: None,
    })
}
