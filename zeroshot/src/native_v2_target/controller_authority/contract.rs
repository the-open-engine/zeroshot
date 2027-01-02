use openengine_cluster_protocol::{
    NODE_RUNTIME_LANES_KIND, WORKSPACE_CHECKPOINTS_KIND, WORKSPACE_RECOVERY_KIND,
};
use reqwest::Url;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use zeroshot_engine::native_v2_target_authority::{
    CONTROLLER_AUDIENCE, DISCOVERY_KIND, TargetAuthentication, TargetDiscoveryDocument,
};

mod connections;
#[cfg(feature = "ui")]
mod history;
mod hosted_runs;
mod http_error;
mod profiles;

use hosted_runs::{build_hosted_runs_descriptor, build_stacks_descriptor};
pub(super) use hosted_runs::{HostedRunsDescriptor, StacksDescriptor};
#[cfg(feature = "ui")]
pub(super) use history::{RunHistoryDescriptor, build_run_history_descriptor};
pub(super) use http_error::{http_error, read_success_json, read_success_json_with_limit};
use connections::build_connections_descriptor;
pub(super) use connections::ConnectionsDescriptor;
use profiles::build_profiles_descriptor;
pub(super) use profiles::RunProfilesDescriptor;

use super::DEVICE_GRANT;
use crate::native_v2_target::TargetAuthorityError;

pub(super) const MAX_RESPONSE_BYTES: usize = 64 * 1024;
// A full catalog can exceed 512 KiB when Unicode IDs and descriptions are JSON-escaped.
pub(super) const MAX_DISCOVERY_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_TOKEN_BYTES: usize = 16 * 1024;

#[derive(Deserialize)]
pub(super) struct OAuthMetadataWire {
    pub(super) device_authorization_endpoint: String,
    pub(super) token_endpoint: String,
    pub(super) revocation_endpoint: String,
}

#[derive(Clone)]
pub(super) struct HostedAuthDescriptor {
    pub(super) metadata_url: Url,
    pub(super) device_authorization_endpoint: Url,
    pub(super) token_endpoint: Url,
    pub(super) revocation_endpoint: Url,
    pub(super) client_id: String,
    pub(super) device_grant_type: String,
    pub(super) session_endpoint: Url,
    pub(super) hosted_runs: HostedRunsDescriptor,
    pub(super) stacks: Option<StacksDescriptor>,
    pub(super) connections: Option<ConnectionsDescriptor>,
    pub(super) delegations: Option<Url>,
}

pub(super) struct ControllerDescriptor {
    pub(super) execution_capabilities:
        Option<openengine_cluster_protocol::TargetExecutionCapabilities>,
    pub(super) run_profiles: Option<RunProfilesDescriptor>,
    pub(super) run_url: Url,
    pub(super) session_url: Url,
    pub(super) audience: String,
    pub(super) workspace_recovery: bool,
    pub(super) run_suspension: bool,
    pub(super) steering: bool,
    pub(super) run_vectors: bool,
    pub(super) log_selection: bool,
    pub(super) workspace_checkpoints: bool,
    pub(super) workspace_checkpoint_opt_out: bool,
    pub(super) node_runtime_lanes: bool,
    pub(super) deferred_provider_access: bool,
    pub(super) saved_profile_imports: bool,
    pub(super) run_launch_names: bool,
    pub(super) managed_mcp: Option<openengine_cluster_protocol::TargetMcpDiscovery>,
    pub(super) runtime_harnesses: Option<Vec<openengine_cluster_protocol::RuntimeLane>>,
    pub(super) run_sizes: Option<openengine_cluster_protocol::TargetRunSizesDiscovery>,
    pub(super) request_inbox: bool,
    pub(super) request_wait: bool,
    pub(super) request_ask: bool,
    pub(super) request_ids: bool,
    pub(super) script_bindings: bool,
    pub(super) postmortem_runtime: bool,
    pub(super) decision_models: bool,
    pub(super) issue_references: bool,
    pub(super) git_transport: bool,
    pub(super) run_workspaces: bool,
    pub(super) comment_delivery: bool,
    pub(super) issue_delivery: bool,
    pub(super) resource_delivery: bool,
    pub(super) task_resolution: Option<Url>,
    pub(super) resource_resolution: Option<Url>,
}

pub(super) fn build_controller_descriptor(
    origin: &Url,
    wire: TargetDiscoveryDocument,
    authentication: TargetAuthentication,
) -> Result<ControllerDescriptor, TargetAuthorityError> {
    validate_controller_discovery(&wire, authentication)?;
    let workspace_recovery = parse_workspace_recovery(&wire)?;
    let workspace_checkpoints = parse_workspace_checkpoints(&wire)?;
    let node_runtime_lanes = parse_node_runtime_lanes(&wire);
    let runtime_harnesses = wire
        .extensions
        .runtime_harnesses
        .as_ref()
        .filter(|catalog| catalog.kind == openengine_cluster_protocol::RUNTIME_HARNESSES_KIND)
        .map(|catalog| {
            catalog
                .validate()
                .map_err(|error| authority_error(error.to_string()))?;
            Ok::<_, TargetAuthorityError>(catalog.lanes.clone())
        })
        .transpose()?;
    let run_sizes = wire
        .extensions
        .run_size_catalog
        .as_ref()
        .filter(|catalog| catalog.kind == openengine_cluster_protocol::RUN_SIZES_KIND)
        .map(|catalog| {
            catalog
                .validate()
                .map_err(|error| authority_error(error.to_string()))?;
            Ok::<_, TargetAuthorityError>(catalog.clone())
        })
        .transpose()?;
    let run_workspaces = wire
        .extensions
        .run_workspaces
        .as_ref()
        .is_some_and(|marker| marker.kind == openengine_cluster_protocol::RUN_WORKSPACES_KIND);
    let decision_models = wire
        .extensions
        .decision_models
        .as_ref()
        .is_some_and(|marker| marker.kind == openengine_cluster_protocol::DECISION_MODELS_KIND);
    let issue_references = wire
        .extensions
        .issue_references
        .as_ref()
        .is_some_and(|marker| marker.kind == openengine_cluster_protocol::ISSUE_REFERENCES_KIND);
    let git_transport = wire
        .extensions
        .git_transport
        .as_ref()
        .is_some_and(|marker| marker.kind == openengine_cluster_protocol::GIT_TRANSPORT_KIND);
    let comment_delivery = wire
        .extensions
        .comment_delivery
        .as_ref()
        .is_some_and(|marker| marker.kind == openengine_cluster_protocol::COMMENT_DELIVERY_KIND);
    let task_resolution = wire
        .extensions
        .task_resolution
        .as_ref()
        .filter(|routes| routes.kind == openengine_cluster_protocol::TASK_RESOLUTION_KIND)
        .map(|routes| same_origin_path(origin, &routes.resolve))
        .transpose()?;
    let resource_resolution = wire
        .extensions
        .resource_resolution
        .as_ref()
        .filter(|routes| routes.kind == openengine_cluster_protocol::RESOURCE_RESOLUTION_KIND)
        .map(|routes| same_origin_path(origin, &routes.resolve))
        .transpose()?;
    let run_profiles = build_profiles_descriptor(origin, &wire.extensions)?;
    Ok(ControllerDescriptor {
        execution_capabilities: wire.extensions.execution_capabilities,
        run_profiles,
        run_url: same_origin_path(origin, &wire.run_path)?,
        session_url: same_origin_path(origin, &wire.session_path)?,
        audience: wire.audience,
        workspace_recovery,
        steering: wire
            .extensions
            .steering
            .as_ref()
            .is_some_and(|marker| marker.kind == openengine_cluster_protocol::STEERING_KIND),
        run_suspension: wire
            .extensions
            .run_suspension
            .as_ref()
            .is_some_and(|marker| marker.kind == openengine_cluster_protocol::RUN_SUSPENSION_KIND),
        run_vectors: wire
            .extensions
            .run_vectors
            .as_ref()
            .is_some_and(|marker| marker.kind == openengine_cluster_protocol::RUN_VECTORS_KIND),
        workspace_checkpoints,
        workspace_checkpoint_opt_out: wire
            .extensions
            .workspace_checkpoint_opt_out
            .as_ref()
            .is_some_and(|marker| {
                marker.kind == openengine_cluster_protocol::WORKSPACE_CHECKPOINT_OPT_OUT_KIND
            }),
        node_runtime_lanes,
        run_launch_names: wire
            .extensions
            .run_launch_names
            .as_ref()
            .is_some_and(|marker| {
                marker.kind == openengine_cluster_protocol::RUN_LAUNCH_NAMES_KIND
            }),
        deferred_provider_access: wire
            .extensions
            .deferred_provider_access
            .as_ref()
            .is_some_and(|marker| {
                marker.kind == openengine_cluster_protocol::DEFERRED_PROVIDER_ACCESS_KIND
            }),
        log_selection: wire.extensions.hosted_runs.is_none()
            && wire
                .extensions
                .log_selection
                .as_ref()
                .is_some_and(|marker| {
                    marker.kind == openengine_cluster_protocol::LOG_SELECTION_KIND
                }),
        saved_profile_imports: wire.extensions.saved_profile_imports.as_ref().is_some_and(
            |marker| marker.kind == openengine_cluster_protocol::SAVED_PROFILE_IMPORTS_KIND,
        ),
        managed_mcp: wire.extensions.managed_mcp.clone(),
        runtime_harnesses,
        run_sizes,
        request_inbox: wire
            .extensions
            .request_inbox
            .as_ref()
            .is_some_and(|marker| marker.kind == openengine_cluster_protocol::REQUEST_INBOX_KIND),
        request_ids: wire
            .extensions
            .request_ids
            .as_ref()
            .is_some_and(|marker| marker.kind == openengine_cluster_protocol::REQUEST_IDS_KIND),
        request_ask: wire
            .extensions
            .request_ask
            .as_ref()
            .is_some_and(|marker| marker.kind == openengine_cluster_protocol::REQUEST_ASK_KIND),
        request_wait: wire
            .extensions
            .request_wait
            .as_ref()
            .is_some_and(|marker| marker.kind == openengine_cluster_protocol::REQUEST_WAIT_KIND),
        script_bindings: wire
            .extensions
            .script_bindings
            .as_ref()
            .is_some_and(|marker| marker.kind == openengine_cluster_protocol::SCRIPT_BINDINGS_KIND),
        postmortem_runtime: wire
            .extensions
            .postmortem_runtime
            .as_ref()
            .is_some_and(|marker| {
                marker.kind == openengine_cluster_protocol::POSTMORTEM_RUNTIME_KIND
            }),
        decision_models,
        issue_references,
        git_transport,
        run_workspaces,
        comment_delivery,
        resource_delivery: wire
            .extensions
            .resource_delivery
            .as_ref()
            .is_some_and(|marker| {
                marker.kind == openengine_cluster_protocol::RESOURCE_DELIVERY_KIND
            }),
        issue_delivery: wire
            .extensions
            .issue_delivery
            .as_ref()
            .is_some_and(|marker| marker.kind == openengine_cluster_protocol::ISSUE_DELIVERY_KIND),
        task_resolution,
        resource_resolution,
    })
}

pub(super) fn validate_controller_discovery(
    wire: &TargetDiscoveryDocument,
    authentication: TargetAuthentication,
) -> Result<(), TargetAuthorityError> {
    if wire.kind != DISCOVERY_KIND {
        return Err(authority_error(format!(
            "native-v2 controller discovery is incompatible (requires {DISCOVERY_KIND}); upgrade the Zeroshot client and target together to a release with the same wire contract"
        )));
    }
    if wire.authentication != authentication
        || wire.audience != CONTROLLER_AUDIENCE
        || !valid_audience(&wire.audience)
    {
        return Err(authority_error(
            "native-v2 controller discovery is incompatible",
        ));
    }
    Ok(())
}

fn parse_workspace_recovery(wire: &TargetDiscoveryDocument) -> Result<bool, TargetAuthorityError> {
    Ok(match wire.extensions.workspace_recovery.as_ref() {
        Some(capability) if capability.kind == WORKSPACE_RECOVERY_KIND => true,
        Some(_) => {
            return Err(authority_error(
                "workspace-recovery discovery is incompatible",
            ));
        }
        None => false,
    })
}

fn parse_workspace_checkpoints(
    wire: &TargetDiscoveryDocument,
) -> Result<bool, TargetAuthorityError> {
    Ok(match wire.extensions.workspace_checkpoints.as_ref() {
        Some(capability) if capability.kind == WORKSPACE_CHECKPOINTS_KIND => true,
        Some(_) => {
            return Err(authority_error(
                "workspace-checkpoints discovery is incompatible",
            ));
        }
        None => false,
    })
}

/// Unlike the workspace markers, another kind reads as unsupported so lane-free plans still run.
fn parse_node_runtime_lanes(wire: &TargetDiscoveryDocument) -> bool {
    wire.extensions
        .node_runtime_lanes
        .as_ref()
        .is_some_and(|capability| capability.kind == NODE_RUNTIME_LANES_KIND)
}

pub(super) struct DevicePoll<'a> {
    pub(super) device_token: &'a str,
    pub(super) auth: &'a HostedAuthDescriptor,
    pub(super) audience: &'a str,
    pub(super) code: &'a DeviceCodeWire,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DeviceCodeWire {
    pub(super) device_code: String,
    pub(super) user_code: String,
    pub(super) verification_uri: String,
    pub(super) verification_uri_complete: Option<String>,
    pub(super) expires_in: u64,
    pub(super) interval: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TokenWire {
    pub(super) access_token: String,
    pub(super) refresh_token: String,
    pub(super) token_type: String,
    pub(super) expires_in: u64,
    pub(super) refresh_expires_in: u64,
    pub(super) scope: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OAuthErrorWire {
    pub(super) error: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TargetSessionWire {
    pub(super) kind: String,
    pub(super) organization_id: String,
}

pub(super) fn parse_origin(origin: &str) -> Result<Url, TargetAuthorityError> {
    Url::parse(origin).map_err(|_| authority_error("stored target origin is invalid"))
}

pub(super) fn same_origin_url(origin: &Url, value: &str) -> Result<Url, TargetAuthorityError> {
    if value
        .bytes()
        .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
    {
        return Err(authority_error("target route is invalid"));
    }
    let url = Url::parse(value).map_err(|_| authority_error("target route is invalid"))?;
    if url.origin() != origin.origin()
        || url.as_str() != value
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(authority_error("target route changed authority"));
    }
    Ok(url)
}

pub(super) fn capability_base_url(origin: &Url, value: &str) -> Result<Url, TargetAuthorityError> {
    if origin
        .as_str()
        .strip_suffix('/')
        .is_some_and(|root| root == value)
    {
        Ok(origin.clone())
    } else {
        same_origin_url(origin, value)
    }
}

pub(super) fn same_origin_path(origin: &Url, path: &str) -> Result<Url, TargetAuthorityError> {
    if !path.starts_with('/')
        || path.starts_with("//")
        || path.contains('?')
        || path.contains('#')
        || path.bytes().any(|byte| byte.is_ascii_control())
    {
        return Err(authority_error("target route path is invalid"));
    }
    let url = origin
        .join(path)
        .map_err(|_| authority_error("target route path is invalid"))?;
    same_origin_url(origin, url.as_str())
}

pub(super) fn valid_literal_route_segment(value: &str) -> bool {
    !value.is_empty()
        && !matches!(value, "." | "..")
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~'))
}

#[derive(Clone)]
pub(super) enum RunIdRouteSegment {
    Literal(String),
    RunId,
}

pub(super) fn validate_route_template(
    value: &str,
    kind: &'static str,
) -> Result<(), TargetAuthorityError> {
    if value.len() > 2_048
        || !value.starts_with('/')
        || value.starts_with("//")
        || value.contains(['\\', '#'])
        || value
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
    {
        return Err(authority_error(format!("{kind} route template is invalid")));
    }
    Ok(())
}

pub(super) fn compile_run_id_route_segments(
    path: &str,
    kind: &'static str,
) -> Result<(Vec<RunIdRouteSegment>, bool), TargetAuthorityError> {
    let mut found_run_id = false;
    let mut segments = Vec::new();
    for segment in path.split('/').skip(1) {
        if segment == "{run_id}" {
            if found_run_id {
                return Err(authority_error(format!(
                    "{kind} route template declares unsupported variables"
                )));
            }
            found_run_id = true;
            segments.push(RunIdRouteSegment::RunId);
        } else if valid_literal_route_segment(segment) {
            segments.push(RunIdRouteSegment::Literal(segment.to_owned()));
        } else {
            return Err(authority_error(format!("{kind} route template is invalid")));
        }
    }
    Ok((segments, found_run_id))
}

pub(super) fn compile_literal_route(
    base_url: &Url,
    route: &str,
    kind: &'static str,
) -> Result<Url, TargetAuthorityError> {
    if route.len() > 2_048
        || !route.starts_with('/')
        || route.starts_with("//")
        || route.contains(['?', '#', '\\'])
        || route
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
    {
        return Err(authority_error(format!("{kind} route template is invalid")));
    }
    let segments = route.split('/').skip(1).collect::<Vec<_>>();
    if !segments
        .iter()
        .all(|segment| valid_literal_route_segment(segment))
    {
        return Err(authority_error(format!("{kind} route template is invalid")));
    }
    let mut url = base_url.clone();
    let mut path = url
        .path_segments_mut()
        .map_err(|_| authority_error(format!("{kind} base URL is invalid")))?;
    path.pop_if_empty();
    path.extend(segments);
    drop(path);
    Ok(url)
}

pub(super) fn require_response_route(
    response: &reqwest::Response,
    expected: &Url,
) -> Result<(), TargetAuthorityError> {
    if response.url() != expected {
        return Err(authority_error(
            "target response changed route or authority",
        ));
    }
    Ok(())
}

pub(super) async fn read_json<T: DeserializeOwned>(
    response: reqwest::Response,
    operation: &'static str,
) -> Result<T, TargetAuthorityError> {
    read_json_with_limit(response, operation, MAX_RESPONSE_BYTES).await
}

pub(super) async fn read_json_with_limit<T: DeserializeOwned>(
    mut response: reqwest::Response,
    operation: &'static str,
    maximum_bytes: usize,
) -> Result<T, TargetAuthorityError> {
    if response
        .content_length()
        .is_some_and(|length| length > maximum_bytes as u64)
    {
        return Err(authority_error(format!(
            "{operation} response is too large"
        )));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        TargetAuthorityError::request_failed(&format!("{operation} response read"), &error)
    })? {
        if bytes.len().saturating_add(chunk.len()) > maximum_bytes {
            return Err(authority_error(format!(
                "{operation} response is too large"
            )));
        }
        bytes.extend_from_slice(&chunk);
    }
    openengine_cluster_protocol::bounded_json_from_slice(&bytes)
        .map_err(|_| authority_error(format!("{operation} response is malformed")))
}

pub(super) fn validate_hosted_discovery(
    wire: &TargetDiscoveryDocument,
) -> Result<(), TargetAuthorityError> {
    if wire.kind != DISCOVERY_KIND {
        return Err(authority_error(format!(
            "hosted target discovery is incompatible (requires {DISCOVERY_KIND}); upgrade the Zeroshot client and target together to a release with the same wire contract"
        )));
    }
    let valid = wire.authentication == TargetAuthentication::HostedOauth
        && wire.oauth.as_ref().is_some_and(|oauth| {
            oauth.device_grant_type == DEVICE_GRANT
                && valid_device_exchange_fields(&oauth.device_exchange_fields)
        })
        && wire
            .login_session
            .as_ref()
            .is_some_and(valid_session_discovery);
    if !valid {
        return Err(authority_error("hosted target discovery is incompatible"));
    }
    Ok(())
}

pub(super) fn build_auth_descriptor(
    origin: &Url,
    wire: &TargetDiscoveryDocument,
) -> Result<HostedAuthDescriptor, TargetAuthorityError> {
    validate_hosted_discovery(wire)?;
    let oauth = wire
        .oauth
        .as_ref()
        .ok_or_else(|| authority_error("hosted target discovery is incompatible"))?;
    let session = wire
        .login_session
        .as_ref()
        .ok_or_else(|| authority_error("hosted target discovery is incompatible"))?;
    let hosted_runs = build_hosted_runs_descriptor(origin, &wire.extensions)?;
    let capabilities = build_optional_capabilities(origin, &wire.extensions)?;
    let (metadata_url, device_authorization_endpoint, token_endpoint, revocation_endpoint) =
        oauth_routes(origin, oauth)?;
    Ok(HostedAuthDescriptor {
        metadata_url,
        device_authorization_endpoint,
        token_endpoint,
        revocation_endpoint,
        client_id: bounded_value(&oauth.client_id, 256, "OAuth client ID")?,
        device_grant_type: oauth.device_grant_type.clone(),
        session_endpoint: same_origin_path(origin, &session.route_template)?,
        hosted_runs,
        stacks: capabilities.stacks,
        connections: capabilities.connections,
        delegations: wire
            .extensions
            .api_key
            .as_ref()
            .map(|capability| {
                super::machine::validate_discovery(origin, wire)?;
                same_origin_path(origin, &capability.delegations_path)
            })
            .transpose()?,
    })
}

struct OptionalCapabilities {
    stacks: Option<StacksDescriptor>,
    connections: Option<ConnectionsDescriptor>,
}

fn build_optional_capabilities(
    origin: &Url,
    extensions: &openengine_cluster_protocol::TargetDiscoveryExtensions,
) -> Result<OptionalCapabilities, TargetAuthorityError> {
    Ok(OptionalCapabilities {
        stacks: build_stacks_descriptor(origin, extensions)?,
        connections: build_connections_descriptor(origin, extensions)?,
    })
}

fn oauth_routes(
    origin: &Url,
    oauth: &openengine_cluster_protocol::TargetOAuthDiscovery,
) -> Result<(Url, Url, Url, Url), TargetAuthorityError> {
    Ok((
        same_origin_url(origin, &oauth.metadata_url)?,
        same_origin_url(origin, &oauth.device_authorization_endpoint)?,
        same_origin_url(origin, &oauth.token_endpoint)?,
        same_origin_url(origin, &oauth.revocation_endpoint)?,
    ))
}

pub(super) fn validate_metadata_routes(
    origin: &Url,
    descriptor: &HostedAuthDescriptor,
    metadata: &OAuthMetadataWire,
) -> Result<(), TargetAuthorityError> {
    let routes = [
        same_origin_url(origin, &metadata.device_authorization_endpoint)?,
        same_origin_url(origin, &metadata.token_endpoint)?,
        same_origin_url(origin, &metadata.revocation_endpoint)?,
    ];
    let expected = [
        descriptor.device_authorization_endpoint.clone(),
        descriptor.token_endpoint.clone(),
        descriptor.revocation_endpoint.clone(),
    ];
    if routes != expected {
        return Err(authority_error(
            "OAuth metadata does not match hosted target discovery",
        ));
    }
    Ok(())
}

fn valid_device_exchange_fields(fields: &[String]) -> bool {
    fields.len() == 2
        && fields.iter().any(|field| field == "device_token")
        && fields.iter().any(|field| field == "device_label")
}

fn valid_session_discovery(
    session: &openengine_cluster_protocol::TargetLoginSessionDiscovery,
) -> bool {
    session.method == "GET" && session.cache_policy == "no-store"
}

pub(super) fn validate_device_code(code: &DeviceCodeWire) -> Result<(), TargetAuthorityError> {
    bounded_value(&code.device_code, MAX_TOKEN_BYTES, "device code")?;
    bounded_value(&code.user_code, 256, "device user code")?;
    if !valid_device_code_metadata(code) || !valid_complete_verification_url(code) {
        return Err(authority_error(
            "device authorization response is malformed",
        ));
    }
    Ok(())
}

fn valid_device_code_metadata(code: &DeviceCodeWire) -> bool {
    code.expires_in > 0
        && code.expires_in <= 86_400
        && code.interval <= 300
        && safe_verification_url(&code.verification_uri, false)
}

fn valid_complete_verification_url(code: &DeviceCodeWire) -> bool {
    code.verification_uri_complete
        .as_deref()
        .is_none_or(|complete| {
            safe_verification_url(complete, true)
                && Url::parse(complete).ok().map(|url| url.origin())
                    == Url::parse(&code.verification_uri)
                        .ok()
                        .map(|url| url.origin())
        })
}

fn safe_verification_url(value: &str, allow_query: bool) -> bool {
    if value.len() > 4096
        || value
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
    {
        return false;
    }
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    valid_verification_url_shape(&url, allow_query)
}

fn valid_verification_url_shape(url: &Url, allow_query: bool) -> bool {
    let loopback = matches!(url.host_str(), Some("127.0.0.1" | "::1"));
    (url.scheme() == "https" || (url.scheme() == "http" && loopback))
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && (allow_query || url.query().is_none())
}

pub(super) fn validate_token(token: &TokenWire) -> Result<(), TargetAuthorityError> {
    validate_secret(&token.access_token, "access token")?;
    validate_secret(&token.refresh_token, "refresh token")?;
    if !valid_token_metadata(token) {
        return Err(authority_error("OAuth token response is malformed"));
    }
    Ok(())
}

fn valid_token_metadata(token: &TokenWire) -> bool {
    token.token_type == "Bearer"
        && token.expires_in > 0
        && token.expires_in <= 86_400
        && token.refresh_expires_in > 0
        && token.refresh_expires_in <= 31_536_000
        && !token.scope.is_empty()
        && token.scope.len() <= 512
        && !token.scope.bytes().any(|byte| byte.is_ascii_control())
}

pub(super) fn validate_secret(
    value: &str,
    field: &'static str,
) -> Result<(), TargetAuthorityError> {
    let valid = !value.is_empty()
        && value.len() <= MAX_TOKEN_BYTES
        && !value.bytes().any(|byte| byte.is_ascii_control());
    if valid {
        Ok(())
    } else {
        Err(authority_error(format!("{field} is malformed")))
    }
}

pub(super) fn bounded_value(
    value: &str,
    max_bytes: usize,
    field: &'static str,
) -> Result<String, TargetAuthorityError> {
    if value.is_empty()
        || value.len() > max_bytes
        || value.bytes().any(|byte| byte.is_ascii_control())
    {
        return Err(authority_error(format!("{field} is malformed")));
    }
    Ok(value.to_owned())
}

pub(super) fn valid_audience(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'))
}

pub(super) fn authority_error(message: impl Into<String>) -> TargetAuthorityError {
    TargetAuthorityError::new(message)
}

#[cfg(test)]
#[path = "contract/tests.rs"]
mod tests;
