use std::sync::Arc;

use async_trait::async_trait;
use openengine_cluster_client::SubscriptionTransport;
use openengine_cluster_client::websocket::{MAX_WIRE_RESPONSE_BYTES, WebSocketTransport};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::Uri;
use reqwest::header::{self, AUTHORIZATION, HeaderValue};
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::WebSocketStream;

use super::contract::{canonical_host, default_port, uri_text_is_invalid};
use super::{TargetConnectorError, TargetOecpAccess, TargetRecord};

#[async_trait]
pub trait TargetOecpDialer: Send + Sync {
    type Transport: SubscriptionTransport + Send + Sync + 'static;

    async fn dial(
        &self,
        target: &TargetRecord,
        session: TargetOecpAccess,
    ) -> Result<Arc<Self::Transport>, TargetConnectorError>;
}

/// Concrete same-authority WebSocket binding. Session discovery and hosted token refresh stay in
/// the control authority; direct targets deliberately send no Authorization header.
#[derive(Clone, Copy, Debug, Default)]
pub struct TargetOecpWebSocketDialer;

#[async_trait]
impl TargetOecpDialer for TargetOecpWebSocketDialer {
    type Transport = WebSocketTransport<reqwest::Upgraded>;

    async fn dial(
        &self,
        target: &TargetRecord,
        session: TargetOecpAccess,
    ) -> Result<Arc<Self::Transport>, TargetConnectorError> {
        EndpointDialer(None).dial(target, session).await
    }
}

pub(super) struct EndpointDialer(pub Option<HeaderValue>);

#[async_trait]
impl TargetOecpDialer for EndpointDialer {
    type Transport = WebSocketTransport<reqwest::Upgraded>;

    async fn dial(
        &self,
        target: &TargetRecord,
        session: TargetOecpAccess,
    ) -> Result<Arc<Self::Transport>, TargetConnectorError> {
        validate_oecp_endpoint(&target.origin, session.endpoint())?;
        let mut request = session
            .endpoint()
            .into_client_request()
            .map_err(|_| TargetConnectorError::InvalidOecpEndpoint)?;
        if let Some(token) = session.bearer_token() {
            let mut value = HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|_| TargetConnectorError::InvalidBearerToken)?;
            value.set_sensitive(true);
            request.headers_mut().insert(AUTHORIZATION, value);
        }
        // Bound allocation before the shared transport validates inventory entries and envelopes.
        let config = WebSocketConfig::default()
            .max_frame_size(Some(MAX_WIRE_RESPONSE_BYTES))
            .max_message_size(Some(MAX_WIRE_RESPONSE_BYTES));
        // Use the same system proxy, bypass rules and TLS roots as hosted HTTP requests.
        // A target's same-origin bearer must never follow an HTTP redirect.
        let mut builder = reqwest::Client::builder();
        if let Some(relay) = &self.0 {
            builder = builder.no_proxy();
            request
                .headers_mut()
                .insert("x-zeroshot-relay", relay.clone());
        }
        let client = builder
            .http1_only()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(connection_error)?;
        let connection = upgrade(&client, &target.origin, request).await?;
        let stream = WebSocketStream::from_raw_socket(connection, Role::Client, Some(config)).await;
        Ok(Arc::new(WebSocketTransport::new(stream)))
    }
}

pub(crate) async fn upgrade(
    client: &reqwest::Client,
    origin: &str,
    request: tokio_tungstenite::tungstenite::handshake::client::Request,
) -> Result<reqwest::Upgraded, TargetConnectorError> {
    let path = request.uri().path();
    let mut url =
        reqwest::Url::parse(origin).map_err(|_| TargetConnectorError::InvalidOecpEndpoint)?;
    url.set_path(path);
    if url.path() != path {
        return Err(TargetConnectorError::InvalidOecpEndpoint);
    }
    let (parts, ()) = request.into_parts();
    let key = parts
        .headers
        .get(header::SEC_WEBSOCKET_KEY)
        .ok_or(TargetConnectorError::InvalidOecpEndpoint)?;
    let expected = derive_accept_key(key.as_bytes());
    let response = client
        .get(url)
        .headers(parts.headers)
        .send()
        .await
        .map_err(connection_error)?;
    validate_upgrade(
        response.version(),
        response.status(),
        response.headers(),
        &expected,
    )?;
    response.upgrade().await.map_err(connection_error)
}

fn connection_error(error: reqwest::Error) -> TargetConnectorError {
    TargetConnectorError::OecpConnection(error.without_url().to_string())
}

fn validate_upgrade(
    version: reqwest::Version,
    status: reqwest::StatusCode,
    headers: &header::HeaderMap,
    accept: &str,
) -> Result<(), TargetConnectorError> {
    let connection_upgrades = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|token| token.trim().eq_ignore_ascii_case("upgrade"));
    let mut upgrades = headers.get_all(header::UPGRADE).iter();
    let mut challenges = headers.get_all(header::SEC_WEBSOCKET_ACCEPT).iter();
    if version == reqwest::Version::HTTP_11
        && status == reqwest::StatusCode::SWITCHING_PROTOCOLS
        && connection_upgrades
        && upgrades
            .next()
            .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"))
        && upgrades.next().is_none()
        && challenges.next().is_some_and(|v| v == accept)
        && challenges.next().is_none()
        && !headers.contains_key(header::SEC_WEBSOCKET_PROTOCOL)
        && !headers.contains_key(header::SEC_WEBSOCKET_EXTENSIONS)
    {
        Ok(())
    } else {
        Err(TargetConnectorError::OecpConnection(
            "invalid WebSocket upgrade".into(),
        ))
    }
}

fn validate_oecp_endpoint(origin: &str, endpoint: &str) -> Result<(), TargetConnectorError> {
    if uri_text_is_invalid(endpoint) {
        return Err(TargetConnectorError::InvalidOecpEndpoint);
    }
    let origin: Uri = origin
        .parse()
        .map_err(|_| TargetConnectorError::InvalidOecpEndpoint)?;
    let endpoint: Uri = endpoint
        .parse()
        .map_err(|_| TargetConnectorError::InvalidOecpEndpoint)?;
    if !same_oecp_authority(&origin, &endpoint) {
        return Err(TargetConnectorError::InvalidOecpEndpoint);
    }
    Ok(())
}

fn same_oecp_authority(origin: &Uri, endpoint: &Uri) -> bool {
    let Some(origin_authority) = origin.authority() else {
        return false;
    };
    let Some(endpoint_authority) = endpoint.authority() else {
        return false;
    };
    let Some(origin_scheme) = origin.scheme_str() else {
        return false;
    };
    let Some(endpoint_scheme) = endpoint.scheme_str() else {
        return false;
    };
    let expected_scheme = if origin_scheme == "https" {
        "wss"
    } else {
        "ws"
    };
    endpoint_scheme == expected_scheme
        && canonical_host(endpoint_authority.host()) == canonical_host(origin_authority.host())
        && effective_port(endpoint_scheme, endpoint_authority.port_u16())
            == effective_port(origin_scheme, origin_authority.port_u16())
        && !endpoint_authority.as_str().contains('@')
        && endpoint.query().is_none()
}

fn effective_port(scheme: &str, port: Option<u16>) -> Option<u16> {
    port.or_else(|| default_port(scheme))
}

#[cfg(test)]
#[path = "oecp_tests.rs"]
mod tests;
