//! Trusted resource installation shared by URL readers and destination-bound publishers.
use openengine_cluster_protocol::{SourceForgeBaseUrl, SourceForgeProviderId};
use url::Url;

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
