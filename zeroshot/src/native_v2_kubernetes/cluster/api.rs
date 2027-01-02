//! The coordinator only talks to the in-cluster core/v1 API. Read the projected
//! credential for each request so kubelet token rotation needs no restart.
use std::{net::IpAddr, path::PathBuf, time::Duration};

use reqwest::{Client, Method, StatusCode, header::CONTENT_TYPE};
use serde_json::Value;

use super::Result;

/// Rejections before admission can release a reservation. Any other error
/// on create requires an ownership lookup, never a second launch.
pub(super) enum ApiFailure {
    Rejected(String),
    Unknown(String),
}

impl From<&str> for ApiFailure {
    fn from(error: &str) -> Self {
        Self::Unknown(error.into())
    }
}

impl From<ApiFailure> for String {
    fn from(error: ApiFailure) -> Self {
        match error {
            ApiFailure::Rejected(detail) | ApiFailure::Unknown(detail) => detail,
        }
    }
}

const ACCOUNT: &str = "/var/run/secrets/kubernetes.io/serviceaccount";

#[derive(Clone)]
pub(super) struct Api {
    client: Client,
    base: String,
    token: PathBuf,
}

impl Api {
    pub(super) fn in_cluster(namespace: &str) -> Result<Self> {
        let host: IpAddr = std::env::var("KUBERNETES_SERVICE_HOST")
            .ok()
            .and_then(|v| v.parse().ok())
            .ok_or("missing Kubernetes API address")?;
        let port = std::env::var("KUBERNETES_SERVICE_PORT")
            .unwrap_or_else(|_| "443".to_string())
            .parse::<u16>()
            .map_err(|_| "invalid Kubernetes API port")?;
        let addr = std::net::SocketAddr::new(host, port);
        let ca = std::fs::read(format!("{ACCOUNT}/ca.crt"))
            .map_err(|_| "missing Kubernetes API trust bundle")?;
        let roots = reqwest::Certificate::from_pem_bundle(&ca)
            .map_err(|_| "invalid Kubernetes API trust bundle")?;
        if roots.is_empty() {
            return Err("empty Kubernetes API trust bundle".into());
        }
        let mut builder = Client::builder().tls_built_in_root_certs(false);
        for root in roots {
            builder = builder.add_root_certificate(root);
        }
        let client = builder
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(25))
            .build()
            .map_err(|_| "cannot configure Kubernetes API client")?;
        Ok(Self {
            client,
            base: format!("https://{addr}/api/v1/namespaces/{namespace}"),
            token: PathBuf::from(ACCOUNT).join("token"),
        })
    }

    #[cfg(test)]
    pub(super) fn fixture(base: String, token: PathBuf) -> Self {
        Self {
            client: Client::builder().no_proxy().build().unwrap(),
            base,
            token,
        }
    }

    pub(super) async fn get(&self, path: &str) -> Result<Option<Value>> {
        self.request(Method::GET, path, None)
            .await
            .map_err(String::from)
    }

    pub(super) async fn mutate(
        &self,
        method: Method,
        path: &str,
        body: &Value,
    ) -> std::result::Result<Value, ApiFailure> {
        self.request(method, path, Some(body))
            .await?
            .ok_or_else(|| "Kubernetes object disappeared".into())
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> std::result::Result<Option<Value>, ApiFailure> {
        let token = tokio::fs::read_to_string(&self.token).await.map_err(|_| {
            ApiFailure::Rejected("cannot read Kubernetes service account token".into())
        })?;
        if token.trim().is_empty() {
            return Err(ApiFailure::Rejected(
                "missing Kubernetes service account token".into(),
            ));
        }
        let mut request = self
            .client
            .request(method.clone(), format!("{}/{path}", self.base))
            .bearer_auth(token.trim());
        if method == Method::PATCH {
            request = request.header(CONTENT_TYPE, "application/merge-patch+json");
        }
        if let Some(payload) = body {
            request = request.json(payload);
        }
        if method == Method::POST {
            request = request.query(&[("timeout", "20s")]);
        }
        let response = request.send().await.map_err(|e| {
            if e.is_connect() || e.is_builder() {
                ApiFailure::Rejected("Kubernetes API request could not be sent".into())
            } else {
                ApiFailure::Unknown("Kubernetes API response unavailable".into())
            }
        })?;
        let code = response.status();
        if code == StatusCode::NOT_FOUND && method == Method::GET {
            return Ok(None);
        }
        let bytes = crate::http_body::bounded_body(response, 4 * 1024 * 1024)
            .await
            .map_err(|_| "invalid or oversized Kubernetes API response")?;
        if code.is_success() {
            return serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|_| "invalid Kubernetes API document".into());
        }
        // Admission status text can echo the submitted object, including a Secret.
        let quota = code == StatusCode::FORBIDDEN
            && serde_json::from_slice::<Value>(&bytes).is_ok_and(|v| {
                v["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("exceeded quota"))
            });
        let reason = match code {
            _ if quota => "quota exceeded",
            StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED => "access or admission policy denied",
            StatusCode::CONFLICT => "object conflict",
            StatusCode::UNPROCESSABLE_ENTITY | StatusCode::BAD_REQUEST => "invalid object",
            StatusCode::TOO_MANY_REQUESTS => "rate limited",
            _ => "API failure",
        };
        let detail = format!("Kubernetes {method} {path} failed ({code}): {reason}");
        if code.is_client_error()
            && !matches!(code, StatusCode::REQUEST_TIMEOUT | StatusCode::CONFLICT)
        {
            Err(ApiFailure::Rejected(detail))
        } else {
            Err(ApiFailure::Unknown(detail))
        }
    }
}
