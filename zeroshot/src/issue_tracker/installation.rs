//! Trusted resource installation shared by URL readers and destination-bound publishers.
use openengine_cluster_protocol::{SourceForgeBaseUrl, SourceForgeProviderId};
use url::Url;

/// HTTPS origins contacted by a named forge or tracker. Web aliases are input selectors only.
pub struct ResourceOrigins {
    pub credential_field: &'static str,
    pub authenticated: Vec<String>,
    /// Jira Cloud verifies its tenant ID at the site before sending a scoped token to the API.
    pub anonymous: Option<String>,
}

/// Derive credential destinations from installation fields, before retrieving the secret.
pub fn resource_origins<'a>(
    get: impl Fn(&str) -> Option<&'a str>,
) -> Result<ResourceOrigins, String> {
    use crate::source_code_provider::adapters::core;
    use super::{read, write};
    let installation = ResourceConnection::from_fields(&get)?;
    let provider = installation.provider.as_str();
    let base = &installation.base;
    let origin = |url: &str| parse_web_url(url).map(|url| url.origin().ascii_serialization());
    let mut anonymous = None;
    let (credential_field, authenticated) = match provider {
        write::JIRA | write::LINEAR => {
            write::validate_site(provider, base.as_str()).map_err(|e| e.to_string())?;
            if provider == write::JIRA {
                let (api, tenant) = read::jira::endpoint(base.as_str(), get("JIRA_CLOUD_ID"))
                    .map_err(|e| e.to_string())?;
                if tenant.is_some() {
                    anonymous = Some(origin(base.as_str())?);
                }
                (read::jira::TOKEN_FIELD, vec![origin(&api)?])
            } else {
                (
                    read::linear::TOKEN_FIELD,
                    vec![origin(read::linear::ENDPOINT)?],
                )
            }
        }
        _ => {
            let field = core::forge_credential_field(provider)
                .map_err(|e| e.to_string())?
                .ok_or("unsupported resource provider")?;
            let origins = match provider {
                core::GITHUB_PROVIDER_ID => {
                    let (rest, _) = core::github::api_urls(base).map_err(|e| e.to_string())?;
                    vec![rest.origin().ascii_serialization()]
                }
                core::AZURE_DEVOPS_PROVIDER_ID => {
                    core::azure_devops::api::origins(base).map_err(|e| e.to_string())?
                }
                _ => vec![origin(base.as_str())?],
            };
            (field, origins)
        }
    };
    Ok(ResourceOrigins {
        credential_field,
        authenticated,
        anonymous,
    })
}

pub(crate) struct ResourceConnection {
    pub provider: SourceForgeProviderId,
    pub base: SourceForgeBaseUrl,
    alias: Option<SourceForgeBaseUrl>,
}

impl ResourceConnection {
    pub(crate) fn from_fields<'a>(get: impl Fn(&str) -> Option<&'a str>) -> Result<Self, String> {
        let required =
            |name| get(name).ok_or_else(|| format!("resource connection requires {name}"));
        let base = |text: &str| {
            parse_web_url(text)?;
            SourceForgeBaseUrl::new(text).map_err(|error| error.to_string())
        };
        Ok(Self {
            provider: SourceForgeProviderId::new(required("RESOURCE_PROVIDER")?)
                .map_err(|error| error.to_string())?,
            base: base(required("RESOURCE_BASE_URL")?)?,
            alias: get("RESOURCE_WEB_URL").map(base).transpose()?,
        })
    }

    pub(crate) fn canonical_url(&self, url: &str) -> Result<String, String> {
        parse_web_url(url)?;
        if let Some(suffix) = self
            .alias
            .as_ref()
            .and_then(|alias| url.strip_prefix(&format!("{alias}/")))
        {
            return Ok(format!("{}/{suffix}", self.base));
        }
        if !url.starts_with(&format!("{}/", self.base)) {
            return Err("resource is outside the connection's installation".into());
        }
        Ok(url.to_owned())
    }
}

pub(crate) fn parse_web_url(raw: &str) -> Result<Url, String> {
    if raw.len() > 2048
        || raw.trim() != raw
        || raw.chars().any(char::is_control)
        || raw.contains('\\')
    {
        return Err("invalid resource URL".into());
    }
    let path = raw.split(['?', '#']).next().unwrap_or_default();
    if path.split('/').any(|segment| {
        let decoded = percent_encoding::percent_decode_str(segment).decode_utf8_lossy();
        matches!(&*decoded, "." | "..")
            || decoded.contains(['/', '\\'])
            || decoded.chars().any(char::is_control)
    }) {
        return Err("invalid resource URL path".into());
    }
    let url = Url::parse(raw).map_err(|_| "invalid resource URL")?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host_str().is_none()
    {
        return Err("resource URLs require a credential-free HTTPS origin".into());
    }
    Ok(url)
}
