//! Versioned Azure DevOps REST requests bound to the admitted organization or collection. Continuations are data,
//! never links to follow with credentials.
use std::time::Duration;
use openengine_cluster_protocol::SourceForgeBaseUrl;
use reqwest::{Client, Method};
use serde::de::DeserializeOwned;
use serde_json::Value;
use crate::http_body::{bounded_body, BodyFailure};
use crate::source_code_provider::{SourceDeliveryCredential, SourceDeliveryError};
use crate::source_code_provider::adapters::{core::network::ForgeNetwork, forge_http};

#[derive(Clone)]
pub(crate) struct Api {
    base: SourceForgeBaseUrl,
    client: Client,
    network: ForgeNetwork,
}

enum Service {
    Core,
    Identity,
    Entitlement,
}

impl Service {
    // Only Azure-managed services on the admitted organization path receive credentials.
    fn host(&self) -> &'static str {
        match self {
            Self::Core => "dev.azure.com",
            Self::Identity => "vssps.dev.azure.com",
            Self::Entitlement => "vsaex.dev.azure.com",
        }
    }
}

pub(crate) fn origins(base: &SourceForgeBaseUrl) -> Result<Vec<String>, SourceDeliveryError> {
    if !super::urls::is_collection(base) {
        return Err(SourceDeliveryError::Rejected);
    }
    if super::urls::is_org(base) {
        return Ok([Service::Core, Service::Identity, Service::Entitlement]
            .map(|service| format!("https://{}", service.host()))
            .into());
    }
    let url = reqwest::Url::parse(base.as_str()).map_err(|_| SourceDeliveryError::Rejected)?;
    Ok(vec![url.origin().ascii_serialization()])
}

pub(crate) struct ApiRequest<'a> {
    service: Service,
    method: Method,
    parts: &'a [&'a str],
    query: Vec<(&'a str, String)>,
    version: &'a str,
    body: Option<Value>,
    patch_document: bool,
}
impl<'a> ApiRequest<'a> {
    pub(crate) fn get(parts: &'a [&'a str]) -> Self {
        Self {
            service: Service::Core,
            method: Method::GET,
            parts,
            query: vec![],
            version: "7.1",
            body: None,
            patch_document: false,
        }
    }
    pub(super) fn identity(parts: &'a [&'a str]) -> Self {
        Self {
            service: Service::Identity,
            ..Self::get(parts)
        }
    }
    pub(super) fn entitlement(parts: &'a [&'a str]) -> Self {
        Self {
            service: Service::Entitlement,
            ..Self::get(parts)
        }
    }
    pub(crate) fn write(parts: &'a [&'a str], method: Method, body: Value) -> Self {
        Self {
            method,
            body: Some(body),
            ..Self::get(parts)
        }
    }
    pub(crate) fn query(mut self, key: &'a str, value: impl Into<String>) -> Self {
        self.query.push((key, value.into()));
        self
    }
    pub(crate) fn version(mut self, version: &'a str) -> Self {
        self.version = version;
        self
    }
    pub(crate) fn patch_document(mut self) -> Self {
        self.patch_document = true;
        self
    }
}
impl Api {
    pub(super) fn network_secrets(&self) -> Vec<String> {
        self.network.secrets()
    }

    pub(crate) fn organization(&self) -> &SourceForgeBaseUrl {
        &self.base
    }

    pub(crate) fn new(
        base: &SourceForgeBaseUrl,
        network: ForgeNetwork,
    ) -> Result<Self, SourceDeliveryError> {
        if !super::urls::is_collection(base) {
            return Err(SourceDeliveryError::identity(
                "Azure DevOps requires a canonical organization or collection URL",
            ));
        }
        let client = network
            .client(
                Client::builder()
                    .timeout(Duration::from_secs(60))
                    .connect_timeout(Duration::from_secs(10))
                    .redirect(reqwest::redirect::Policy::none()),
            )?
            .build()
            .map_err(|_| SourceDeliveryError::Unavailable)?;
        Ok(Self {
            base: base.clone(),
            client,
            network,
        })
    }
    async fn send(
        &self,
        req: ApiRequest<'_>,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<reqwest::Response, SourceDeliveryError> {
        if req
            .parts
            .iter()
            .any(|p| p.is_empty() || matches!(*p, "." | ".."))
        {
            return Err(SourceDeliveryError::Rejected);
        }
        let mut url =
            super::urls::web_url(&self.base, req.parts).ok_or(SourceDeliveryError::Rejected)?;
        if super::urls::is_org(&self.base) {
            url.set_host(Some(req.service.host()))
                .map_err(|_| SourceDeliveryError::Rejected)?;
        } else if matches!(req.service, Service::Entitlement) {
            // Server licenses are not exposed through the hosted user-entitlements service.
            return Err(SourceDeliveryError::api(
                Some(404),
                "Azure Server user entitlement is unavailable",
            ));
        }
        url.query_pairs_mut()
            .extend_pairs(req.query)
            .append_pair("api-version", req.version);
        let mut request = self
            .client
            .request(req.method, url)
            // Azure accepts both Entra access tokens and PATs as the password. The shared
            // redactor covers this exact Basic authorization encoding.
            .basic_auth("x-access-token", Some(credential.expose()))
            .header("User-Agent", "zeroshot")
            .header("X-TFS-FedAuthRedirect", "Suppress");
        if let Some(body) = req.body {
            if req.patch_document {
                request =
                    request.header(reqwest::header::CONTENT_TYPE, "application/json-patch+json");
            }
            request = request.json(&body);
        }
        let secrets = || forge_http::diagnostic_secrets(credential, &self.network.secrets());
        let mut response = request.send().await.map_err(|e| {
            SourceDeliveryError::api(
                None,
                forge_http::display_text(
                    forge_http::transport_detail("Azure DevOps network failure".into(), e)
                        .into_bytes(),
                    false,
                    &secrets(),
                ),
            )
            .temporary()
        })?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let (bytes, truncated) = forge_http::rejection_body(&mut response).await;
            return Err(SourceDeliveryError::api(
                Some(status),
                forge_http::display_text(bytes, truncated, &secrets()),
            ));
        }
        Ok(response)
    }
    pub(crate) async fn bytes(
        &self,
        req: ApiRequest<'_>,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<Vec<u8>, SourceDeliveryError> {
        read_body(self.send(req, credential).await?).await
    }
    pub(crate) async fn page<T: DeserializeOwned>(
        &self,
        req: ApiRequest<'_>,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<(T, Option<String>), SourceDeliveryError> {
        let response = self.send(req, credential).await?;
        let next = response
            .headers()
            .get("x-ms-continuationtoken")
            .map(|h| {
                h.to_str()
                    .ok()
                    .filter(|value| !value.is_empty() && value.len() <= 4096)
                    .map(str::to_owned)
                    .ok_or(SourceDeliveryError::Rejected)
            })
            .transpose()?;
        let bytes = read_body(response).await?;
        let data = serde_json::from_slice(&bytes)
            .map_err(|_| SourceDeliveryError::api(None, "Azure DevOps returned invalid JSON"))?;
        Ok((data, next))
    }
    pub(crate) async fn json<T: DeserializeOwned>(
        &self,
        req: ApiRequest<'_>,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<T, SourceDeliveryError> {
        self.page(req, credential).await.map(|(value, _)| value)
    }
}
async fn read_body(response: reqwest::Response) -> Result<Vec<u8>, SourceDeliveryError> {
    bounded_body(response, 8 * 1024 * 1024)
        .await
        .map_err(|failure| match failure {
            BodyFailure::TooLarge => {
                SourceDeliveryError::api(None, "Azure DevOps response exceeded 8 MiB")
            }
            BodyFailure::Transport { .. } => {
                SourceDeliveryError::api(None, "Azure DevOps response was interrupted").temporary()
            }
        })
}
