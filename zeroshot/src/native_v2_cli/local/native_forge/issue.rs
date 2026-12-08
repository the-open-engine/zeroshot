//! Local issue reads use the same instance binding, native credentials and HTTP adapter as delivery.
use std::ffi::OsString;

use super::*;
use crate::issue_tracker::{IssueRef, read::IssueTask};
use crate::native_v2_cli::RunSourceForge;
use crate::native_v2_issue_delivery::destination::{Destination, classify, classify_at};
use crate::source_code_provider::adapters::{
    core::{forge_identity_for, network::ForgeNetwork},
    contributed::forgejo::FORGEJO_PROVIDER_ID,
    issues::{IssueApi, IssueRequest},
};

pub(crate) struct IssueReader {
    forge: SourceForgeIdentity,
    destination: Destination,
    token: String,
    api: IssueApi,
}

impl IssueReader {
    pub(crate) async fn new(
        issue: &IssueRef,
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
        let forge = match configured(issue, selected, &environment)? {
            Some(forge) => forge,
            None => {
                // Only per-host native logins can identify an otherwise unknown GitHub/GitLab host.
                let repository = issue
                    .key
                    .rsplit_once('#')
                    .ok_or_else(|| local_message("invalid forge issue"))?
                    .0;
                let remote = GitRemoteUrl::new(format!("{}/{repository}", issue.site))
                    .map_err(|e| local_message(e.to_string()))?;
                let identified = identify_remote(&remote, context).await?;
                bind(issue, identified.provider.as_str(), &base_url(&identified)?)?
            }
        };
        let destination = classify(&issue.url, &forge).map_err(|e| local_message(e.to_string()))?;
        // No credential is looked up until the complete host, port and installation path match.
        let token = if forge.provider.as_str() == FORGEJO_PROVIDER_ID {
            environment
                .get("FORGEJO_TOKEN")
                .filter(|token| !token.is_empty())
                .cloned()
                .ok_or_else(|| local_message("FORGEJO_TOKEN is required to read this issue"))?
        } else {
            token_for(&forge, context).await?
        };
        super::process::checked_token(&token)?;
        let api = IssueApi::new(&forge, ForgeNetwork::from_snapshot(&environment))
            .map_err(local_message)?;
        Ok(Self {
            forge,
            destination,
            token,
            api,
        })
    }

    /// Private identity passed only to the existing hashed retry-cache namespace.
    pub(crate) fn cache_identity(&self) -> String {
        format!(
            "{}\n{}\n{}",
            self.forge.provider,
            self.forge
                .base_url
                .as_ref()
                .map_or("", |base| base.as_str()),
            self.token
        )
    }

    pub(crate) async fn read(&self) -> Result<IssueTask, NativeV2CliError> {
        let found = self
            .api
            .request(IssueRequest {
                method: reqwest::Method::GET,
                path: &self.api.issue_path(&self.destination),
                body: None,
                token: &self.token,
            })
            .await
            .map_err(|error| local_message(error.message))?;
        let (number, url, body) = if self.api.gitlab() {
            ("iid", "web_url", "description")
        } else {
            ("number", "html_url", "body")
        };
        let invalid =
            || local_message("forge issue response changed identity or omitted its title/body");
        let canonical = found[url]
            .as_str()
            .and_then(|url| crate::issue_tracker::parse_issue_url(url).ok())
            .ok_or_else(invalid)?;
        let observed = classify(&canonical.url, &self.forge).map_err(|_| invalid())?;
        let same_repository = if self.forge.provider.as_str() == GITHUB {
            observed
                .repository
                .eq_ignore_ascii_case(&self.destination.repository)
        } else {
            observed.repository == self.destination.repository
        };
        if found
            .get("pull_request")
            .is_some_and(|value| !value.is_null())
            || found[number].as_u64() != self.destination.issue
            || observed.issue != self.destination.issue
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
        let text = crate::issue_tracker::read::issue_task(&canonical, title, body)
            .map_err(|e| local_message(e.to_string()))?;
        Ok(IssueTask {
            url: canonical.url,
            text,
            warnings: Vec::new(),
        })
    }
}

fn snapshot(
    available: &dyn Fn(&str) -> Option<OsString>,
) -> Result<BTreeMap<String, String>, NativeV2CliError> {
    super::process::NATIVE_CONTEXT_FIELDS
        .iter()
        .chain(crate::source_code_provider::adapters::core::network::NETWORK_FIELDS)
        .chain(&[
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
    issue: &IssueRef,
    selected: Option<&RunSourceForge>,
    environment: &BTreeMap<String, String>,
) -> Result<Option<SourceForgeIdentity>, NativeV2CliError> {
    let origin = url::Url::parse(&issue.url)
        .map_err(|_| local_message("invalid forge issue"))?
        .origin();
    if let Some(selected) = selected
        && url::Url::parse(selected.base_url.as_str()).is_ok_and(|base| base.origin() == origin)
        && classify_at(&issue.url, selected.provider.as_str(), &selected.base_url)
            .is_ok_and(|destination| destination.issue.is_some())
    {
        let selector = match selected.provider.as_str() {
            GITHUB => "GH_HOST",
            GITLAB => "GITLAB_HOST",
            _ => "FORGEJO_HOST",
        };
        // Source flags cannot rebind a token already assigned to a different issue instance.
        if environment.get(selector).is_none_or(String::is_empty) {
            return bind(issue, selected.provider.as_str(), &selected.base_url).map(Some);
        }
    }
    let mut matched = None;
    let mut same_origin = false;
    for (selector, provider) in [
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
            let Ok(forge) = bind(issue, provider, &base) else {
                continue;
            };
            if matched.replace(forge).is_some() {
                return Err(local_message(
                    "multiple forge host selectors match this issue; select one instance",
                ));
            }
        }
    }
    if matched.is_some() {
        return Ok(matched);
    }
    if same_origin {
        return Err(local_message(
            "issue URL does not match the configured forge instance",
        ));
    }
    let host = origin.ascii_serialization();
    let base = SourceForgeBaseUrl::new(host).map_err(|_| local_message("invalid issue origin"))?;
    let provider = if base.as_str() == "https://gitlab.com" {
        Some(GITLAB)
    } else if crate::source_code_provider::adapters::core::github::is_cloud(&base) {
        Some(GITHUB)
    } else {
        None
    };
    provider
        .map(|provider| bind(issue, provider, &base))
        .transpose()
}

fn bind(
    issue: &IssueRef,
    provider: &str,
    base: &SourceForgeBaseUrl,
) -> Result<SourceForgeIdentity, NativeV2CliError> {
    let destination = classify_at(&issue.url, provider, base)
        .map_err(|_| local_message("issue URL does not match the configured forge instance"))?;
    if destination.issue.is_none() {
        return Err(local_message("expected a forge issue URL"));
    }
    let remote =
        GitRemoteUrl::new(destination.repository_url).map_err(|e| local_message(e.to_string()))?;
    forge_identity_for(&remote, provider, base).map_err(|e| local_message(e.to_string()))
}
