//! Azure DevOps Services organization and Server collection locators.
use openengine_cluster_protocol::SourceForgeBaseUrl;
use percent_encoding::percent_decode_str;
use url::Url;
use crate::source_code_provider::{
    SourceCommentDestination, SourceDiscussionKind, SourceProviderId, SourceProviderRef,
};
use super::super::AZURE_DEVOPS_PROVIDER_ID;

fn organization(name: &str) -> Option<SourceForgeBaseUrl> {
    if name.is_empty()
        || name.len() >= 50
        || name.starts_with('-')
        || name.ends_with('-')
        || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
        return None;
    }
    SourceForgeBaseUrl::new(format!(
        "https://dev.azure.com/{}",
        name.to_ascii_lowercase()
    ))
    .ok()
}

pub(crate) fn is_org(base: &SourceForgeBaseUrl) -> bool {
    base.as_str()
        .strip_prefix("https://dev.azure.com/")
        .and_then(organization)
        .as_ref()
        == Some(base)
}

/// Azure DevOps Server uses the configured HTTPS collection URL, including its virtual directory.
fn collection(url: &Url, parts: &[&str]) -> Option<SourceForgeBaseUrl> {
    if url.scheme() != "https" || parts.is_empty() || parts.iter().any(|part| name(part).is_none())
    {
        return None;
    }
    if url.host_str()? == "dev.azure.com" {
        if url.port().is_some() {
            return None;
        }
        let [org] = parts else { return None };
        return organization(org);
    }
    SourceForgeBaseUrl::new(format!(
        "{}/{}",
        url.origin().ascii_serialization(),
        parts.join("/")
    ))
    .ok()
}

pub(super) fn is_collection(base: &SourceForgeBaseUrl) -> bool {
    let Ok(url) = Url::parse(base.as_str()) else {
        return false;
    };
    url.path_segments()
        .and_then(|s| collection(&url, &s.collect::<Vec<_>>()))
        .as_ref()
        == Some(base)
}

fn name(encoded: &str) -> Option<String> {
    let name = percent_decode_str(encoded).decode_utf8().ok()?;
    (!name.is_empty()
        && !matches!(&*name, "." | "..")
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control))
    .then(|| name.into_owned())
}

/// Azure's HTTPS clone button includes a redundant organization username. Strip only that exact
/// public username before the shared credential-free Git URL contract admits the remote.
pub(crate) fn clone_url(value: &str) -> Option<String> {
    let (user, path) = value
        .strip_prefix("https://")?
        .split_once("@dev.azure.com/")?;
    let clean = format!("https://dev.azure.com/{path}");
    (organization(user)? == repo_reference(&clean)?.0).then_some(clean)
}

pub(crate) fn repo_reference(remote: &str) -> Option<(SourceForgeBaseUrl, String)> {
    let url = super::super::instance::remote_url(remote)?;
    let parts = url.path_segments()?.collect::<Vec<_>>();
    if let [prefix @ .., project, "_git", repo] = parts.as_slice()
        && !prefix.is_empty()
        && !url.host_str()?.ends_with(".visualstudio.com")
    {
        return Some((
            collection(&url, prefix)?,
            format!("{}/{}", name(project)?, name(repo)?),
        ));
    }
    if url.port().is_some() {
        return None;
    }
    let (org, project, repo) = repository_parts(&url, &parts)?;
    Some((
        organization(org)?,
        format!("{}/{}", name(project)?, name(repo)?),
    ))
}

fn repository_parts<'a>(url: &'a Url, parts: &[&'a str]) -> Option<(&'a str, &'a str, &'a str)> {
    match (url.scheme(), url.host_str()?, parts) {
        ("https", "dev.azure.com", [org, project, "_git", repo]) => Some((org, project, repo)),
        ("https", "dev.azure.com", [org, "_git", repo]) => Some((org, repo, repo)),
        ("ssh", "ssh.dev.azure.com" | "vs-ssh.visualstudio.com", ["v3", org, project, repo])
            if url.username() == "git" =>
        {
            Some((org, project, repo))
        }
        ("https", host, [project, "_git", repo] | ["DefaultCollection", project, "_git", repo]) => {
            Some((host.strip_suffix(".visualstudio.com")?, project, repo))
        }
        _ => None,
    }
}

pub(crate) fn web_url(base: &SourceForgeBaseUrl, parts: &[&str]) -> Option<Url> {
    let mut url = Url::parse(base.as_str()).ok()?;
    url.path_segments_mut().ok()?.extend(parts);
    Some(url)
}

pub(crate) fn project_reference(value: &str) -> Option<(SourceForgeBaseUrl, String)> {
    let url = super::super::instance::public_discussion_url(value)?;
    let parts: Vec<_> = url.path_segments()?.collect();
    let (project, prefix) = parts.split_last()?;
    Some((collection(&url, prefix)?, name(project)?))
}

pub(crate) fn discussion(value: &str) -> Option<SourceCommentDestination> {
    let url = super::super::instance::public_discussion_url(value)?;
    let parts: Vec<_> = url.path_segments()?.collect();
    let marker = parts
        .iter()
        .rposition(|p| matches!(*p, "_git" | "_workitems"))?;
    let (identity, resource) = parts.split_at(marker);
    let (project, prefix) = identity.split_last()?;
    let (kind, repository, id) = resource_identity(project, resource)?;
    Some(SourceCommentDestination {
        provider: SourceProviderRef::new(SourceProviderId::new(AZURE_DEVOPS_PROVIDER_ID).ok()?, 1)
            .ok()?,
        base_url: Some(collection(&url, prefix)?.to_string()),
        repository,
        discussion_id: id.into(),
        kind,
        url: value.into(),
    })
}

fn resource_identity<'a>(
    project: &str,
    resource: &[&'a str],
) -> Option<(SourceDiscussionKind, String, &'a str)> {
    let project = name(project)?;
    let (kind, repository, id) = match resource {
        ["_git", repo, "pullrequest", id] => (
            SourceDiscussionKind::PullRequest,
            format!("{project}/{}", name(repo)?),
            *id,
        ),
        ["_workitems", "edit", id] => (SourceDiscussionKind::Issue, project, *id),
        _ => return None,
    };
    let number = id.parse::<u32>().ok()?;
    (number > 0 && number.to_string() == id).then_some((kind, repository, id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_collection_preserves_virtual_directory_and_port() {
        let base =
            SourceForgeBaseUrl::new("https://azure.test:8443/tfs/DefaultCollection").unwrap();
        let project = format!("{base}/My%20Project");
        assert_eq!(
            project_reference(&project),
            Some((base.clone(), "My Project".into()))
        );
        let repo = format!("{project}/_git/App");
        assert_eq!(
            repo_reference(&repo),
            Some((base.clone(), "My Project/App".into()))
        );
        for url in [
            format!("{repo}/pullrequest/2"),
            format!("{project}/_workitems/edit/3"),
        ] {
            assert_eq!(
                discussion(&url).unwrap().base_url.as_deref(),
                Some(base.as_str())
            );
        }
        assert!(is_collection(&base));
        assert!(!is_org(&base));
    }

    #[test]
    fn hosted_urls_cannot_drop_untrusted_port_or_adopt_nested_collection() {
        for url in [
            "https://dev.azure.com:8443/acme/p/_git/r",
            "https://dev.azure.com/other/acme/p/_git/r",
        ] {
            assert!(repo_reference(url).is_none());
        }
        assert!(repo_reference("https://dev.azure.com/acme/_git/r").is_some());
    }
}
