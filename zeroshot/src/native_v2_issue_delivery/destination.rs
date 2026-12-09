//! One pure classifier for repository and issue URLs in the selected source instance.
use openengine_cluster_protocol::SourceForgeIdentity;
use super::failure;
use crate::native_v2_runner::NodeRunnerError;
use crate::source_code_provider::adapters::core::{
    azure_devops::urls, forge_base_url, AZURE_DEVOPS_PROVIDER_ID, GITHUB_PROVIDER_ID,
    GITLAB_PROVIDER_ID,
};
use crate::source_code_provider::adapters::contributed::forgejo::FORGEJO_PROVIDER_ID;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Destination {
    pub repository: String,
    pub repository_url: String,
    pub issue: Option<u64>,
    issue_route: &'static str,
}
impl Destination {
    pub fn issue_url(&self, number: u64) -> String {
        format!("{}/{}/{number}", self.repository_url, self.issue_route)
    }
}

pub(crate) fn classify(
    value: &str,
    forge: &SourceForgeIdentity,
) -> Result<Destination, NodeRunnerError> {
    let base = forge_base_url(forge).map_err(|_| failure("invalid source forge instance"))?;
    classify_at(value, forge.provider.as_str(), &base)
}

/// Shared syntax for issue input and issue delivery; callers select the instance separately.
pub(crate) fn classify_at(
    value: &str,
    provider: &str,
    base: &openengine_cluster_protocol::SourceForgeBaseUrl,
) -> Result<Destination, NodeRunnerError> {
    let invalid = || failure("expected a repository or issue HTTPS URL on the source forge");
    let value = value.split(['?', '#']).next().unwrap_or_default();
    if provider == AZURE_DEVOPS_PROVIDER_ID {
        return azure_destination(value.trim_end_matches('/'), base).ok_or_else(invalid);
    }
    let mut url = url::Url::parse(value).map_err(|_| invalid())?;
    let base = url::Url::parse(base.as_str()).map_err(|_| invalid())?;
    if value.contains('%')
        || value.trim() != value
        || value.split('/').any(|part| matches!(part, "." | ".."))
        || value.chars().any(char::is_control)
        || value.contains('\\')
        || url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.origin() != base.origin()
    {
        return Err(invalid());
    }
    url.set_query(None);
    url.set_fragment(None);
    let path = url
        .path()
        .strip_prefix(base.path().trim_end_matches('/'))
        .and_then(|p| p.strip_prefix('/'))
        .ok_or_else(invalid)?
        .trim_end_matches('/');
    let parts: Vec<_> = path.split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == ".." || p.contains('%'))
    {
        return Err(invalid());
    }
    let gitlab = provider == GITLAB_PROVIDER_ID;
    let (repository, issue) = if gitlab {
        if let Some(index) = parts.iter().rposition(|p| *p == "-") {
            if index < 2
                || parts.len() != index + 3
                || !matches!(parts[index + 1], "issues" | "work_items")
            {
                return Err(invalid());
            }
            (parts[..index].join("/"), Some(number(parts[index + 2])?))
        } else {
            (parts.join("/"), None)
        }
    } else if [GITHUB_PROVIDER_ID, FORGEJO_PROVIDER_ID].contains(&provider) {
        match parts.as_slice() {
            [owner, repo] => (format!("{owner}/{repo}"), None),
            [owner, repo, "issues", id] => (format!("{owner}/{repo}"), Some(number(id)?)),
            _ => return Err(invalid()),
        }
    } else {
        return Err(failure("source forge does not support issue delivery"));
    };
    if repository.split('/').count() < 2 {
        return Err(invalid());
    }
    Ok(Destination {
        repository_url: format!("{}/{}", base.as_str().trim_end_matches('/'), repository),
        repository,
        issue,
        issue_route: if gitlab { "-/issues" } else { "issues" },
    })
}
fn number(value: &str) -> Result<u64, NodeRunnerError> {
    value
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0 && n.to_string() == value)
        .ok_or_else(|| failure("issue number must be a positive integer"))
}

fn azure_destination(
    value: &str,
    base: &openengine_cluster_protocol::SourceForgeBaseUrl,
) -> Option<Destination> {
    let (org, project, issue) = if let Some(d) = urls::discussion(value) {
        if d.kind != crate::source_code_provider::SourceDiscussionKind::Issue {
            return None;
        }
        (
            openengine_cluster_protocol::SourceForgeBaseUrl::new(d.base_url?).ok()?,
            d.repository,
            Some(d.discussion_id.parse().ok()?),
        )
    } else {
        let (org, project) = urls::project_reference(value)?;
        (org, project, None)
    };
    (org == *base).then_some(Destination {
        repository_url: urls::web_url(base, &[&project])?.to_string(),
        repository: project,
        issue,
        issue_route: "_workitems/edit",
    })
}
