//! Bind native read credentials to the complete installation before invoking its adapter.
use std::ffi::OsString;
use super::*;
use crate::native_v2_cli::RunSourceForge;
use crate::native_v2_review::resource::{ResourceRequest, ResourceSnapshot};
use crate::source_code_provider::adapters::{core, contributed::forgejo::FORGEJO_PROVIDER_ID};

pub(crate) struct ResourceReader {
    forge: SourceForgeIdentity,
    token: String,
    environment: BTreeMap<String, String>,
}
impl ResourceReader {
    pub(crate) async fn new(
        url: &str,
        selected: Option<&RunSourceForge>,
        available: &dyn Fn(&str) -> Option<OsString>,
    ) -> Result<Self, NativeV2CliError> {
        let environment = snapshot(available)?;
        let directory =
            std::env::current_dir().map_err(|_| local_message("invoking folder is unavailable"))?;
        let context = NativeContext {
            environment: &environment,
            directory: &directory,
        };
        let forge = match configured(url, selected, &environment)? {
            Some(forge) => forge,
            None => {
                // A stored per-host login identifies an unknown GitHub or GitLab installation.
                let (path, _) = url
                    .rsplit_once('/')
                    .ok_or_else(|| local_message("invalid resource URL"))?;
                let (repository, _) = path
                    .rsplit_once('/')
                    .ok_or_else(|| local_message("invalid resource URL"))?;
                let remote = GitRemoteUrl::new(repository.trim_end_matches("/-"))
                    .map_err(|e| local_message(e.to_string()))?;
                let identified = identify_remote(&remote, context).await?;
                bind(url, identified.provider.as_str(), &base_url(&identified)?)?
            }
        };
        let token = token_for(&forge, context).await?;
        process::checked_token(forge.provider.as_str(), &token)?;
        Ok(Self {
            forge,
            token,
            environment,
        })
    }
    pub(crate) fn cache_identity(&self) -> String {
        format!(
            "{}\n{}\n{}",
            self.forge.provider,
            self.forge.base_url.as_ref().map_or("", |b| b.as_str()),
            self.token
        )
    }
    pub(crate) async fn read(
        &self,
        request: &ResourceRequest,
    ) -> Result<ResourceSnapshot, NativeV2CliError> {
        crate::native_v2_review::forge::read(
            request,
            self.forge.provider.as_str(),
            &base_url(&self.forge)?,
            (
                &self.token,
                &crate::native_v2_review::resource::ResourceNetwork::from_snapshot(
                    &self.environment,
                ),
            ),
        )
        .await
        .map_err(local_message)
    }
}
fn snapshot(
    available: &dyn Fn(&str) -> Option<OsString>,
) -> Result<BTreeMap<String, String>, NativeV2CliError> {
    super::process::NATIVE_CONTEXT_FIELDS
        .iter()
        .chain(crate::source_code_provider::adapters::core::network::NETWORK_FIELDS)
        .chain(&[
            "AZURE_DEVOPS_ORG",
            "AZURE_DEVOPS_TOKEN",
            "GH_HOST",
            "GITLAB_HOST",
            "FORGEJO_HOST",
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "GH_ENTERPRISE_TOKEN",
            "GITHUB_ENTERPRISE_TOKEN",
            "GITLAB_TOKEN",
            "GITLAB_ACCESS_TOKEN",
            "OAUTH_TOKEN",
            "FORGEJO_TOKEN",
        ])
        .filter_map(|name| available(name).map(|value| ((*name).to_owned(), value)))
        .map(|(name, value)| {
            value
                .into_string()
                .map(|value| (name, value))
                .map_err(|_| local_message("forge environment is not valid UTF-8"))
        })
        .collect()
}

fn configured(
    url: &str,
    selected: Option<&RunSourceForge>,
    environment: &BTreeMap<String, String>,
) -> Result<Option<SourceForgeIdentity>, NativeV2CliError> {
    let origin = url::Url::parse(url)
        .map_err(|_| local_message("invalid forge URL"))?
        .origin();
    let mut matched = None;
    let mut same_origin = false;
    for (selector, provider) in [
        ("AZURE_DEVOPS_ORG", AZURE),
        ("GH_HOST", GITHUB),
        ("GITLAB_HOST", GITLAB),
        ("FORGEJO_HOST", FORGEJO_PROVIDER_ID),
    ] {
        let Some(value) = environment.get(selector).filter(|value| !value.is_empty()) else {
            continue;
        };
        let value = if value.contains("://") {
            value.clone()
        } else {
            format!("https://{value}")
        };
        if value.chars().any(char::is_whitespace)
            || value.split('/').any(|part| matches!(part, "." | ".."))
        {
            return Err(local_message(format!("invalid {selector} instance URL")));
        }
        let normalized = url::Url::parse(&value)
            .map_err(|_| local_message(format!("invalid {selector} instance URL")))?;
        let base = SourceForgeBaseUrl::new(normalized.as_str().trim_end_matches('/'))
            .map_err(|_| local_message(format!("invalid {selector} instance URL")))?;
        if url::Url::parse(base.as_str()).is_ok_and(|base| base.origin() == origin) {
            same_origin = true;
            let Ok(forge) = bind(url, provider, &base) else {
                continue;
            };
            if matched.replace(forge).is_some() {
                return Err(local_message(
                    "multiple forge host selectors match this resource; select one instance",
                ));
            }
        }
    }
    if matched.is_some() {
        return Ok(matched);
    }
    if same_origin {
        return Err(local_message(
            "resource URL does not match the configured forge instance",
        ));
    }
    if let Some(selected) = selected
        && url.starts_with(&format!("{}/", selected.base_url))
    {
        return bind(url, selected.provider.as_str(), &selected.base_url).map(Some);
    }
    if let Ok(destination) = core::comment_destination(url)
        && let Some(base) = destination.base_url
    {
        let base = SourceForgeBaseUrl::new(base).map_err(|e| local_message(e.to_string()))?;
        return bind(url, destination.provider.id().as_str(), &base).map(Some);
    }
    Ok(None)
}

fn bind(
    url: &str,
    provider: &str,
    base: &SourceForgeBaseUrl,
) -> Result<SourceForgeIdentity, NativeV2CliError> {
    let repository = if let Ok(destination) =
        crate::native_v2_issue_delivery::destination::classify_at(url, provider, base)
        && destination.issue.is_some()
    {
        destination.repository
    } else {
        core::discussion_at(url, provider, base)
            .map_err(|e| local_message(e.to_string()))?
            .repository
    };
    Ok(SourceForgeIdentity {
        provider: openengine_cluster_protocol::SourceForgeProviderId::new(provider)
            .map_err(|e| local_message(e.to_string()))?,
        repository: openengine_cluster_protocol::SourceRepositoryId::new(repository)
            .map_err(|e| local_message(e.to_string()))?,
        base_url: Some(base.clone()),
    })
}

#[cfg(test)]
#[path = "issue_tests.rs"]
mod tests;
