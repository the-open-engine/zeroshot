//! Bounded issue reads and mutations through the selected forge. No searching or mutation retries.
use std::collections::BTreeMap;
use std::time::Duration;
use openengine_cluster_protocol::SourceForgeIdentity;
use reqwest::{Client, Method, Url};
use serde_json::{Value, json};
use super::{
    forge_http,
    core::{forge_base_url, network::ForgeNetwork, GITHUB_PROVIDER_ID, GITLAB_PROVIDER_ID},
};
use crate::native_v2_issue_delivery::{contract::IssueEntry, destination::Destination};
use crate::source_code_provider::SourceDeliveryCredential;

pub(crate) mod azure;

const RESPONSE_LIMIT: usize = 8 * 1024 * 1024;

pub(crate) struct IssueRequest<'a> {
    pub method: Method,
    pub path: &'a [String],
    pub body: Option<Value>,
    pub token: &'a str,
}

pub(crate) struct IssueApi {
    pub(crate) tracker: Option<crate::issue_tracker::write::TrackerApi>,
    pub(crate) boards: Option<super::core::azure_devops::api::Api>,
    client: Client,
    endpoint: Url,
    graphql: Option<Url>,
    provider: String,
    network: ForgeNetwork,
    cloud_github: bool,
    verified: tokio::sync::OnceCell<()>,
}
#[derive(Debug)]
pub(crate) struct IssueFailure {
    pub stop: bool,
    pub message: String,
    pub status: Option<u16>,
}
impl IssueFailure {
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self {
            stop: true,
            message: message.into(),
            status: None,
        }
    }
}
impl IssueApi {
    pub fn new(forge: &SourceForgeIdentity, network: ForgeNetwork) -> Result<Self, String> {
        Self::build(forge, network, None)
    }
    pub(crate) fn with_tracker(
        forge: &SourceForgeIdentity,
        network: ForgeNetwork,
        tracker: crate::issue_tracker::write::TrackerApi,
    ) -> Result<Self, String> {
        Self::build(forge, network, Some(tracker))
    }
    fn build(
        forge: &SourceForgeIdentity,
        network: ForgeNetwork,
        tracker: Option<crate::issue_tracker::write::TrackerApi>,
    ) -> Result<Self, String> {
        let base = forge_base_url(forge).map_err(|e| e.to_string())?;
        let provider = forge.provider.as_str().to_owned();
        let cloud_github = provider == GITHUB_PROVIDER_ID && super::core::github::is_cloud(&base);
        let github = (provider == GITHUB_PROVIDER_ID)
            .then(|| super::core::github::api_urls(&base))
            .transpose()
            .map_err(|e| e.to_string())?;
        let endpoint = match provider.as_str() {
            _ if tracker.is_some() => base.to_string(),
            super::core::AZURE_DEVOPS_PROVIDER_ID => base.to_string(),
            GITHUB_PROVIDER_ID => github
                .as_ref()
                .expect("GitHub endpoints selected")
                .0
                .as_str()
                .trim_end_matches('/')
                .to_owned(),
            GITLAB_PROVIDER_ID => format!("{}/api/v4", base.as_str().trim_end_matches('/')),
            super::contributed::forgejo::FORGEJO_PROVIDER_ID => {
                format!("{}/api/v1", base.as_str().trim_end_matches('/'))
            }
            _ => return Err("source forge does not support issue delivery".into()),
        };
        let graphql = github.map(|(_, graphql)| graphql);
        let client = network
            .client(
                Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(60)),
            )
            .map_err(|e| e.to_string())?
            .build()
            .map_err(|_| "cannot build issue HTTP client".to_owned())?;
        Ok(Self {
            tracker,
            boards: (provider == super::core::AZURE_DEVOPS_PROVIDER_ID)
                .then(|| super::core::azure_devops::api::Api::new(&base, network.clone()))
                .transpose()
                .map_err(|e| e.to_string())?,
            client,
            graphql,
            endpoint: Url::parse(&endpoint).map_err(|_| "invalid issue API base")?,
            provider,
            network,
            cloud_github,
            verified: tokio::sync::OnceCell::new(),
        })
    }
    pub(crate) fn comment_authority(
        &self,
        dest: &crate::source_code_provider::SourceCommentDestination,
    ) -> Result<std::sync::Arc<dyn crate::source_code_provider::SourceCommentAuthority>, IssueFailure>
    {
        super::core::comment_authority_on_network(
            super::core::GhCliAuthorityConfig::hosted(Default::default()),
            dest,
            Some(self.network.clone()),
        )
        .map_err(|e| IssueFailure::unavailable(e.to_string()))
    }
    pub async fn require_supported(&self, token: &str) -> Result<(), IssueFailure> {
        if self.cloud_github || self.boards.is_some() || self.tracker.is_some() {
            return Ok(());
        }
        self.verified
            .get_or_try_init(|| async {
                let path = [if self.github() { "meta" } else { "version" }.to_owned()];
                let response = self
                    .request(IssueRequest {
                        method: Method::GET,
                        path: &path,
                        body: None,
                        token,
                    })
                    .await?;
                let field = if self.github() {
                    "installed_version"
                } else {
                    "version"
                };
                let version = response[field].as_str().unwrap_or_default();
                let result = if self.github() {
                    super::core::github::require_version(version)
                } else if self.gitlab() {
                    super::core::gitlab::require_version(version)
                } else {
                    super::contributed::forgejo::require_version(version)
                };
                result.map_err(|error| IssueFailure::unavailable(error.to_string()))
            })
            .await
            .map(|_| ())
    }
    pub fn gitlab(&self) -> bool {
        self.provider == GITLAB_PROVIDER_ID
    }
    pub fn github(&self) -> bool {
        self.provider == GITHUB_PROVIDER_ID
    }
    pub fn forgejo(&self) -> bool {
        self.provider == super::contributed::forgejo::FORGEJO_PROVIDER_ID
    }
    pub fn credential_field(&self) -> Result<&'static str, String> {
        if let Some(tracker) = &self.tracker {
            use crate::source_code_provider::SourceCommentAuthority;
            return Ok(tracker.comment_credential_field());
        }
        super::core::forge_credential_field(&self.provider)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "source forge has no token credential".to_owned())
    }
    pub fn issue_path(&self, destination: &Destination) -> Vec<String> {
        let mut path = if self.gitlab() {
            vec![
                "projects".into(),
                destination.repository.clone(),
                "issues".into(),
            ]
        } else {
            let mut p = vec!["repos".into()];
            p.extend(destination.repository.split('/').map(str::to_owned));
            p.push("issues".into());
            p
        };
        if let Some(number) = destination.issue {
            path.push(number.to_string());
        }
        path
    }
    pub(crate) async fn numbered_issue(
        &self,
        dest: &Destination,
        token: &str,
    ) -> Result<Value, IssueFailure> {
        let number = dest
            .issue
            .ok_or_else(|| IssueFailure::unavailable("missing issue number"))?;
        let value = self
            .request(IssueRequest {
                method: Method::GET,
                path: &self.issue_path(dest),
                body: None,
                token,
            })
            .await?;
        super::core::verify_numbered_discussion(
            &value,
            number,
            crate::source_code_provider::SourceDiscussionKind::Issue,
        )
        .map_err(|_| IssueFailure {
            stop: false,
            message: format!("{} is not the requested issue", dest.issue_url(number)),
            status: None,
        })?;
        Ok(value)
    }
    pub(crate) async fn github_graphql(
        &self,
        query: &str,
        variables: Value,
        token: &str,
    ) -> Result<Value, IssueFailure> {
        let url = self
            .graphql
            .clone()
            .ok_or_else(|| IssueFailure::unavailable("forge does not support GitHub GraphQL"))?;
        self.send(
            url,
            IssueRequest {
                method: Method::POST,
                path: &[],
                body: Some(json!({"query":query,"variables":variables})),
                token,
            },
        )
        .await
        .map(|(v, _)| v)
    }
    pub async fn request(&self, request: IssueRequest<'_>) -> Result<Value, IssueFailure> {
        self.request_reply(request).await.map(|(value, _)| value)
    }
    async fn request_reply(
        &self,
        request: IssueRequest<'_>,
    ) -> Result<(Value, bool), IssueFailure> {
        self.request_query(request, &[]).await
    }
    pub(crate) async fn request_query(
        &self,
        request: IssueRequest<'_>,
        query: &[(&str, &str)],
    ) -> Result<(Value, bool), IssueFailure> {
        if self.tracker.is_some() {
            return Err(IssueFailure::unavailable(
                "invalid forge operation on tracker connection",
            ));
        }
        let mut url = self.endpoint.clone();
        url.path_segments_mut()
            .map_err(|_| IssueFailure::unavailable("invalid issue API URL"))?
            .extend(request.path);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query.iter().copied());
        }
        self.send(url, request).await
    }
    async fn send(
        &self,
        url: Url,
        request: IssueRequest<'_>,
    ) -> Result<(Value, bool), IssueFailure> {
        let IssueRequest {
            method,
            body,
            token,
            ..
        } = request;
        let mut request = self
            .client
            .request(method, url)
            .header("User-Agent", "zeroshot")
            .header("Accept", "application/json")
            // Not PRIVATE-TOKEN: credential proxies substitute only standard auth headers.
            .bearer_auth(token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.map_err(|e| self.transport(e, token))?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let rate_limited = response.headers().contains_key("retry-after")
                || ["ratelimit-remaining", "x-ratelimit-remaining"]
                    .iter()
                    .any(|name| {
                        response
                            .headers()
                            .get(*name)
                            .is_some_and(|value| value == "0")
                    });
            let mut bytes = crate::http_body::bounded_body(response, RESPONSE_LIMIT)
                .await
                .map_err(|_| {
                    IssueFailure::unavailable(format!(
                        "forge HTTP {status}: issue API response incomplete or oversized"
                    ))
                })?;
            // Classify the complete protocol before redacting credentials that may collide with it.
            let stop = rate_limited || !self.entry_refusal(status, &bytes);
            let secrets = forge_http::diagnostic_secrets(
                SourceDeliveryCredential::token(token),
                &self.network.secrets(),
            );
            let truncated = bytes.len() > forge_http::ERROR_BODY_LIMIT;
            bytes.truncate(forge_http::ERROR_BODY_LIMIT);
            let message = forge_http::display_text(bytes, truncated, &secrets);
            return Err(IssueFailure {
                stop,
                message: format!("forge HTTP {status}: {message}"),
                status: Some(status),
            });
        }
        let more = response
            .headers()
            .get("link")
            .and_then(|h| h.to_str().ok())
            .is_some_and(|link| link.split(',').any(|part| part.contains("rel=\"next\"")));
        let more = more
            || response
                .headers()
                .get("x-next-page")
                .is_some_and(|v| !v.is_empty());
        // Like comment delivery, leave room for the forge to echo and render the admitted text.
        let bytes = crate::http_body::bounded_body(response, RESPONSE_LIMIT)
            .await
            .map_err(|_| IssueFailure::unavailable("issue API response incomplete or oversized"))?;
        if bytes.is_empty() {
            return Ok((Value::Null, more));
        }
        serde_json::from_slice(&bytes)
            .map(|value| (value, more))
            .map_err(|_| IssueFailure::unavailable("invalid issue API response"))
    }
    fn entry_refusal(&self, status: u16, bytes: &[u8]) -> bool {
        if matches!(status, 400 | 404 | 409 | 410 | 422 | 423) {
            return true;
        }
        if status != 403 {
            return false;
        }
        let Ok(body) = serde_json::from_slice::<Value>(bytes) else {
            return false;
        };
        if body.get("error").is_some() {
            return false;
        }
        body["message"].as_str().is_some_and(|message| {
            // GitLab's locked-note authorization returns its ordinary resource-level refusal.
            (self.gitlab() && message == "403 Forbidden")
                || ["issue is locked", "conversation is locked"]
                    .iter()
                    .any(|phrase| message.to_ascii_lowercase().contains(phrase))
        })
    }
    fn transport(&self, error: reqwest::Error, token: &str) -> IssueFailure {
        let text = forge_http::transport_detail("forge network failure".into(), error);
        let secrets = forge_http::diagnostic_secrets(
            SourceDeliveryCredential::token(token),
            &self.network.secrets(),
        );
        IssueFailure::unavailable(forge_http::display_text(text.into_bytes(), false, &secrets))
    }
    pub async fn labels(
        &self,
        destination: &Destination,
        token: &str,
    ) -> Result<BTreeMap<String, u64>, IssueFailure> {
        let mut repository = destination.clone();
        repository.issue = None;
        let mut path = self.issue_path(&repository);
        path.pop();
        path.push("labels".into());
        let mut labels = BTreeMap::new();
        // Forgejo paginates label definitions. Cache the complete catalogue once per repository/execution.
        let mut page = 1_u64;
        loop {
            // request uses escaped segments; query construction lives in request_page.
            let (result, more) = self.request_page(&path, page, token).await?;
            let items = result
                .as_array()
                .ok_or_else(|| IssueFailure::unavailable("invalid Forgejo labels response"))?;
            for item in items {
                let name = item["name"]
                    .as_str()
                    .ok_or_else(|| IssueFailure::unavailable("invalid Forgejo label name"))?;
                let id = item["id"]
                    .as_u64()
                    .filter(|id| *id > 0)
                    .ok_or_else(|| IssueFailure::unavailable("invalid Forgejo label ID"))?;
                labels.insert(name.into(), id);
            }
            if !more {
                return Ok(labels);
            }
            page = page
                .checked_add(1)
                .ok_or_else(|| IssueFailure::unavailable("label pagination overflow"))?;
        }
    }
    async fn request_page(
        &self,
        path: &[String],
        page: u64,
        token: &str,
    ) -> Result<(Value, bool), IssueFailure> {
        self.request_query(
            IssueRequest {
                method: Method::GET,
                path,
                body: None,
                token,
            },
            &[("limit", "100"), ("page", &page.to_string())],
        )
        .await
    }
    pub fn create_body(&self, entry: &IssueEntry, label_ids: &[u64]) -> Value {
        if self.gitlab() {
            json!({"title":entry.title,"description":super::core::gitlab::literal_issue_body(entry.body.as_deref().unwrap_or_default()),"labels":entry.labels.as_deref().unwrap_or_default().join(",")})
        } else if self.forgejo() {
            json!({"title":entry.title,"body":entry.body.as_deref().unwrap_or_default(),"labels":label_ids})
        } else {
            json!({"title":entry.title,"body":entry.body.as_deref().unwrap_or_default(),"labels":entry.labels.as_deref().unwrap_or_default()})
        }
    }
    pub fn comment_body(&self, text: &str) -> Value {
        if self.gitlab() {
            json!({"body":super::core::gitlab::literal_issue_body(text)})
        } else {
            json!({"body":text})
        }
    }
}

pub(crate) fn verify_github_labels(
    observed: &Value,
    entry: &IssueEntry,
) -> Result<(), IssueFailure> {
    let labels = observed["labels"]
        .as_array()
        .ok_or_else(|| IssueFailure::unavailable("GitHub issue response omitted labels"))?;
    let names = labels
        .iter()
        .map(|label| {
            label["name"]
                .as_str()
                .ok_or_else(|| IssueFailure::unavailable("invalid GitHub label name"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    for (expected, requested) in [(true, &entry.labels), (false, &entry.remove_labels)] {
        for name in requested.iter().flatten() {
            if names.iter().any(|s| s.eq_ignore_ascii_case(name)) != expected {
                return Err(IssueFailure {
                    stop: false,
                    message: format!(
                        "GitHub did not {} the requested label {name}",
                        if expected { "apply" } else { "remove" }
                    ),
                    status: None,
                });
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;

impl From<crate::source_code_provider::SourceDeliveryError> for IssueFailure {
    fn from(error: crate::source_code_provider::SourceDeliveryError) -> Self {
        let status = error.api_status();
        Self {
            stop: !matches!(status, Some(400 | 404 | 409 | 410 | 412 | 422 | 423)),
            message: error.to_string(),
            status,
        }
    }
}
