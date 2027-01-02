mod access;
mod connections;
mod contract;
mod control;
pub(super) mod credentials;
#[cfg(feature = "world")]
mod factories;
pub(super) mod files;
#[cfg(feature = "ui")]
mod history;
mod hosted_runs;
mod machine;
mod management;
mod memory;
mod profiles;
mod review;

#[cfg(feature = "world")]
pub use factories::{
    HostedFactoriesSnapshot, HostedFactoryExecution, HostedFactoryRecord, HostedFactoryWorkspace,
    HostedRepositoryWorkspace,
};
#[cfg(all(feature = "world", test))]
pub use factories::{
    HostedFactoryConfiguration, HostedFactoryProfileRef, HostedRepositoryRef,
    HostedRepositorySelection,
};
#[cfg(feature = "ui")]
pub use history::TargetRunHistoryTransport;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use openengine_cluster_protocol::{NODE_RUNTIME_LANES_KIND, RuntimePlan};
use reqwest::header::{ACCEPT, AUTHORIZATION, CACHE_CONTROL, HeaderValue};
use reqwest::{Client, Url};
use serde::de::DeserializeOwned;
use zeroshot_engine::native_v2_target_authority::{DISCOVERY_PATH, TargetDiscoveryDocument};

use self::contract::{
    build_auth_descriptor, build_controller_descriptor, validate_metadata_routes,
    ControllerDescriptor, DeviceCodeWire, DevicePoll, HostedAuthDescriptor, StacksDescriptor,
    OAuthErrorWire, OAuthMetadataWire, TargetSessionWire, TokenWire, authority_error, parse_origin,
    read_json, read_success_json, require_response_route, validate_device_code, validate_secret,
    validate_token,
};
use self::credentials::{
    CredentialStorePreparation, DeviceCodeNotifier, StderrDeviceCodeNotifier, TargetRefreshGuard,
    credential_service, open_refresh_lock, production_target_credential_store,
};
use super::registry::default_target_registry_path;
use super::{TargetAccess, TargetAuthorityError, TargetRecord, TargetSessionPurpose};
use self::access::{AccessToken, CachedHostedAccess};

const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const SESSION_KIND: &str = "openengine.target-session/v1";
const DEVICE_LABEL: &str = "zeroshot-cli";
const ACCESS_TOKEN_EXPIRY_SKEW: Duration = Duration::from_secs(30);
const ADMIN_AUDIENCE: &str = "admin";

struct DiscoveryExtension {
    key: &'static str,
    kind: &'static str,
    missing: &'static str,
}

struct HostedLogin<'a> {
    target_id: &'a str,
    device_token: &'a str,
    auth: &'a HostedAuthDescriptor,
    audience: &'a str,
}

struct IssuedAccessToken {
    value: String,
    reusable_until: Instant,
}

/// Only the CLI composition has a login, refresh store or filesystem authority.
#[derive(Clone)]
struct LocalCredentials {
    credentials: Arc<dyn TargetCredentialStore>,
    notifier: Arc<dyn DeviceCodeNotifier>,
    refresh_lock_directory: PathBuf,
}

/// One named-target HTTP authority. Hosted access retains the existing OAuth refresh-family flow;
/// explicit direct access never touches hosted discovery, the credential store, or Authorization.
#[derive(Clone)]
pub struct TargetHttpControlAuthority {
    environment_ref: Option<zeroshot_engine::native_v2_cli::SavedEnvironment>,
    client: Client,
    stream_client: Client,
    local: Option<LocalCredentials>,
    hosted_access: Arc<tokio::sync::Mutex<Option<CachedHostedAccess>>>,
    machine: Option<machine::MachineCredential>,
}

#[derive(Clone, Copy, Default)]
struct RequestCapabilities<'a> {
    runtime: Option<&'a RuntimePlan>,
    git_transport: bool,
    run_workspaces: bool,
    task_resolution: bool,
    resource_resolution: bool,
    issue_references: bool,
    request_ask: bool,
    run_launches: bool,
    request_wait: bool,
    request_inbox: bool,
}

impl TargetHttpControlAuthority {
    pub fn production() -> Result<Self, TargetAuthorityError> {
        let registry_path = default_target_registry_path()
            .map_err(|_| authority_error("target refresh lock path is unavailable"))?;
        let refresh_lock_directory = registry_path
            .parent()
            .ok_or_else(|| authority_error("target refresh lock path is unavailable"))?
            .to_owned();
        let credentials =
            production_target_credential_store(refresh_lock_directory.join("credentials"))?;
        let (client, stream_client) = Self::http_clients(None)?;
        Ok(Self {
            client,
            stream_client,
            local: Some(LocalCredentials {
                credentials,
                notifier: Arc::new(StderrDeviceCodeNotifier),
                refresh_lock_directory,
            }),
            environment_ref: None,
            hosted_access: Arc::new(tokio::sync::Mutex::new(None)),
            machine: machine::MachineCredential::from_environment()?,
        })
    }

    fn http_clients(
        relay: Option<&reqwest::header::HeaderValue>,
    ) -> Result<(Client, Client), TargetAuthorityError> {
        let builder = || {
            let builder = Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .user_agent(concat!("zeroshot/", env!("CARGO_PKG_VERSION")));
            if let Some(relay) = relay {
                let mut headers = reqwest::header::HeaderMap::new();
                headers.insert("x-zeroshot-relay", relay.clone());
                builder.no_proxy().default_headers(headers)
            } else {
                builder
            }
        };
        let error = |_| authority_error("target HTTP client could not be initialized");
        let client = builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(error)?;
        Ok((client, builder().build().map_err(error)?))
    }

    pub(super) fn explicit(
        key: Option<(String, Option<uuid::Uuid>)>,
        relay: Option<&reqwest::header::HeaderValue>,
    ) -> Result<Self, TargetAuthorityError> {
        let machine = key
            .map(|(key, org)| machine::MachineCredential::new(key, org))
            .transpose()?;
        let (client, stream_client) = Self::http_clients(relay)?;
        Ok(Self {
            client,
            stream_client,
            local: None,
            environment_ref: None,
            hosted_access: Arc::new(tokio::sync::Mutex::new(None)),
            machine,
        })
    }

    pub(super) async fn resume_registered(
        &self,
        origin: &str,
        request: crate::native_v2_target_authority::RegisteredResume,
    ) -> Result<openengine_cluster_protocol::RunResumeResult, TargetAuthorityError> {
        let path = crate::native_v2_target_authority::REGISTERED_RESUME_PATH;
        let route = Url::parse(&format!("{origin}{path}"))
            .map_err(|_| authority_error("invalid handoff endpoint"))?;
        let response = self
            .client
            .post(route.clone())
            .json(&request)
            .send()
            .await
            .map_err(|error| {
                TargetAuthorityError::request_failed("handoff continuation", &error)
            })?;
        read_success_json(response, &route, "handoff continuation").await
    }

    pub(super) async fn history_post(
        &self,
        origin: &str,
        path: &'static str,
        body: serde_json::Value,
    ) -> Result<serde_json::Value, TargetAuthorityError> {
        let route = reqwest::Url::parse(&format!("{origin}{path}"))
            .map_err(|_| authority_error("invalid history endpoint"))?;
        let response = self
            .client
            .post(route.clone())
            .header(
                openengine_cluster_protocol::RUN_LAUNCH_NAMES_HEADER,
                openengine_cluster_protocol::RUN_LAUNCH_NAMES_KIND,
            )
            .json(&body)
            .send()
            .await
            .map_err(|error| TargetAuthorityError::request_failed("run history", &error))?;
        contract::read_success_json_with_limit(response, &route, "run history", 16 * 1024 * 1024)
            .await
    }

    fn local(&self) -> Result<&LocalCredentials, TargetAuthorityError> {
        self.local
            .as_ref()
            .ok_or_else(|| authority_error("target has no local credential store"))
    }

    #[cfg(test)]
    pub(super) fn with_dependencies(
        credentials: Arc<dyn TargetCredentialStore>,
        notifier: Arc<dyn DeviceCodeNotifier>,
        refresh_lock_directory: PathBuf,
    ) -> Self {
        Self {
            client: Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default(),
            stream_client: Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default(),
            local: Some(LocalCredentials {
                credentials,
                notifier,
                refresh_lock_directory,
            }),
            environment_ref: None,
            hosted_access: Arc::new(tokio::sync::Mutex::new(None)),
            machine: None,
        }
    }

    #[cfg(test)]
    pub(super) fn with_machine_key(mut self, api_key: &str, organization: Option<&str>) -> Self {
        self.machine = Some(machine::MachineCredential {
            api_key: api_key.to_owned(),
            organization: organization.map(|value| {
                HeaderValue::from_str(value).unwrap_or_else(|_| panic!("invalid test organization"))
            }),
        });
        self
    }

    async fn lock_refresh_family(
        &self,
        target_id: &str,
    ) -> Result<TargetRefreshGuard, TargetAuthorityError> {
        credential_service(target_id)?;
        let directory = self.local()?.refresh_lock_directory.clone();
        let path = directory.join(format!("target-{target_id}-refresh.lock"));
        tokio::task::spawn_blocking(move || open_refresh_lock(&directory, &path))
            .await
            .map_err(|_| authority_error("target refresh lock task failed"))?
    }

    async fn descriptors(
        &self,
        target: &TargetRecord,
    ) -> Result<(HostedAuthDescriptor, ControllerDescriptor), TargetAuthorityError> {
        self.descriptors_inner(target, TargetSessionPurpose::General)
            .await
    }

    async fn descriptors_inner(
        &self,
        target: &TargetRecord,
        purpose: TargetSessionPurpose,
    ) -> Result<(HostedAuthDescriptor, ControllerDescriptor), TargetAuthorityError> {
        let (origin, wire) = self.discovery(target).await?;
        let auth = self.hosted_auth_descriptor(&origin, &wire)?;
        let controller =
            build_controller_descriptor(&origin, wire, target.access.authentication())?;
        require_session_capability(&controller, purpose)?;
        self.validate_hosted_metadata(&origin, &auth).await?;
        Ok((auth, controller))
    }

    fn hosted_auth_descriptor(
        &self,
        origin: &Url,
        wire: &TargetDiscoveryDocument,
    ) -> Result<HostedAuthDescriptor, TargetAuthorityError> {
        if self.machine.is_some() {
            machine::validate_discovery(origin, wire)?;
        }
        build_auth_descriptor(origin, wire)
    }

    async fn validate_hosted_metadata(
        &self,
        origin: &Url,
        auth: &HostedAuthDescriptor,
    ) -> Result<(), TargetAuthorityError> {
        if self.machine.is_none() {
            let metadata: OAuthMetadataWire =
                self.get_json(&auth.metadata_url, "OAuth metadata").await?;
            validate_metadata_routes(origin, auth, &metadata)?;
        }
        Ok(())
    }

    async fn discovery(
        &self,
        target: &TargetRecord,
    ) -> Result<(Url, TargetDiscoveryDocument), TargetAuthorityError> {
        let required = self.environment_ref.as_ref().map(|_| DiscoveryExtension {
            key: "run_environments",
            kind: "openengine.run-environments/v1",
            missing: "target does not support saved run environments",
        });
        self.discovery_requiring(target, required).await
    }

    async fn discovery_requiring(
        &self,
        target: &TargetRecord,
        required: Option<DiscoveryExtension>,
    ) -> Result<(Url, TargetDiscoveryDocument), TargetAuthorityError> {
        let origin = parse_origin(&target.origin)?;
        let discovery_url = origin
            .join(DISCOVERY_PATH)
            .map_err(|_| authority_error("hosted target discovery URL is invalid"))?;
        let operation = "native-v2 target discovery";
        let limit = contract::MAX_DISCOVERY_RESPONSE_BYTES;
        let wire = if let Some(extension) = required {
            // Keep optional controller extensions out of the standalone target contract.
            let document: serde_json::Value = self
                .get_json_with_limit(&discovery_url, operation, limit)
                .await?;
            if document["extensions"][extension.key]["kind"] != extension.kind {
                return Err(authority_error(extension.missing));
            }
            serde_json::from_value(document)
                .map_err(|_| authority_error("invalid target discovery document"))?
        } else {
            self.get_json_with_limit(&discovery_url, operation, limit)
                .await?
        };
        Ok((origin, wire))
    }

    async fn controller_descriptor(
        &self,
        target: &TargetRecord,
    ) -> Result<ControllerDescriptor, TargetAuthorityError> {
        let (origin, wire) = self.discovery(target).await?;
        build_controller_descriptor(&origin, wire, target.access.authentication())
    }

    async fn login_inner(&self, request: HostedLogin<'_>) -> Result<(), TargetAuthorityError> {
        match self
            .local()?
            .credentials
            .prepare_for_login(request.target_id)
            .await?
        {
            #[cfg(target_os = "linux")]
            CredentialStorePreparation::PrivateFile(path) => eprintln!(
                concat!(
                    "\nWarning: the refresh token will be stored unencrypted in this private ",
                    "file:\n  {}\nSet ZEROSHOT_CREDENTIAL_STORE=system to require Secret ",
                    "Service.\n"
                ),
                path.display()
            ),
            CredentialStorePreparation::Managed => {}
        }
        let code: DeviceCodeWire = self
            .post_form_json(
                &request.auth.device_authorization_endpoint,
                &[("client_id", request.auth.client_id.as_str())],
                "device authorization",
            )
            .await?;
        validate_device_code(&code)?;
        self.local()?.notifier.show(
            code.verification_uri_complete
                .as_deref()
                .unwrap_or(&code.verification_uri),
            &code.user_code,
        );
        let token = self
            .poll_for_token(DevicePoll {
                device_token: request.device_token,
                auth: request.auth,
                audience: request.audience,
                code: &code,
            })
            .await?;
        self.verify_access(request.auth, request.audience, &token.access_token)
            .await?;
        self.local()?
            .credentials
            .set(request.target_id, &token.refresh_token)
            .await
    }

    async fn poll_for_token(
        &self,
        request: DevicePoll<'_>,
    ) -> Result<TokenWire, TargetAuthorityError> {
        let deadline = Instant::now() + Duration::from_secs(request.code.expires_in);
        let mut delay = request.code.interval;
        loop {
            if Instant::now() >= deadline {
                return Err(authority_error("device authorization expired"));
            }
            tokio::time::sleep(Duration::from_secs(delay)).await;
            match self.poll_token_once(&request).await? {
                TokenPollOutcome::Ready(token) => return Ok(token),
                TokenPollOutcome::Pending => {}
                TokenPollOutcome::SlowDown => delay = delay.saturating_add(5).min(300),
            }
        }
    }

    async fn poll_token_once(
        &self,
        request: &DevicePoll<'_>,
    ) -> Result<TokenPollOutcome, TargetAuthorityError> {
        let response = self
            .client
            .post(request.auth.token_endpoint.clone())
            .form(&[
                ("grant_type", request.auth.device_grant_type.as_str()),
                ("device_code", request.code.device_code.as_str()),
                ("client_id", request.auth.client_id.as_str()),
                ("device_token", request.device_token),
                ("device_label", DEVICE_LABEL),
                ("audience", request.audience),
            ])
            .send()
            .await
            .map_err(|error| {
                TargetAuthorityError::request_failed("device token request", &error)
            })?;
        require_response_route(&response, &request.auth.token_endpoint)?;
        read_token_poll(response).await
    }
}

async fn read_token_poll(
    response: reqwest::Response,
) -> Result<TokenPollOutcome, TargetAuthorityError> {
    if response.status().is_success() {
        let token: TokenWire = read_json(response, "device token").await?;
        validate_token(&token)?;
        return Ok(TokenPollOutcome::Ready(token));
    }
    let error: OAuthErrorWire = read_json(response, "OAuth error").await?;
    match error.error.as_str() {
        "authorization_pending" => Ok(TokenPollOutcome::Pending),
        "slow_down" => Ok(TokenPollOutcome::SlowDown),
        "access_denied" => Err(authority_error("device authorization denied")),
        "expired_token" => Err(authority_error("device authorization expired")),
        _ => Err(authority_error("unsupported OAuth token response")),
    }
}

impl TargetHttpControlAuthority {
    async fn issue_access_token(
        &self,
        target: &TargetRecord,
        auth: &HostedAuthDescriptor,
        audience: &str,
    ) -> Result<IssuedAccessToken, TargetAuthorityError> {
        let _refresh_guard = self.lock_refresh_family(&target.id).await?;
        let refresh_token = self
            .local()?
            .credentials
            .get(&target.id)
            .await?
            .ok_or_else(|| authority_error("target login required"))?;
        validate_secret(&refresh_token, "stored refresh token")?;
        let issued_at = Instant::now();
        let token: TokenWire = self
            .post_form_json(
                &auth.token_endpoint,
                &[
                    ("grant_type", "refresh_token"),
                    ("client_id", auth.client_id.as_str()),
                    ("refresh_token", refresh_token.as_str()),
                    ("audience", audience),
                ],
                "target token exchange",
            )
            .await?;
        validate_token(&token)?;
        self.verify_access(auth, audience, &token.access_token)
            .await?;
        self.local()?
            .credentials
            .set(&target.id, &token.refresh_token)
            .await?;
        let reusable_for =
            Duration::from_secs(token.expires_in).saturating_sub(ACCESS_TOKEN_EXPIRY_SKEW);
        Ok(IssuedAccessToken {
            value: token.access_token,
            reusable_until: issued_at + reusable_for,
        })
    }

    async fn verify_session(
        &self,
        auth: &HostedAuthDescriptor,
        access_token: &str,
    ) -> Result<(), TargetAuthorityError> {
        let response = self
            .authorized(self.client.get(auth.session_endpoint.clone()), access_token)?
            .header(ACCEPT, "application/json")
            .header(CACHE_CONTROL, "no-store")
            .send()
            .await
            .map_err(|error| {
                TargetAuthorityError::request_failed("target session verification", &error)
            })?;
        let session: TargetSessionWire =
            read_success_json(response, &auth.session_endpoint, "target session").await?;
        if session.kind != SESSION_KIND
            || session.organization_id.is_empty()
            || session.organization_id.len() > 256
        {
            return Err(authority_error("target session response is malformed"));
        }
        Ok(())
    }

    async fn verify_access(
        &self,
        auth: &HostedAuthDescriptor,
        audience: &str,
        access_token: &str,
    ) -> Result<(), TargetAuthorityError> {
        if audience == ADMIN_AUDIENCE {
            self.verify_admin_session(auth, access_token).await
        } else {
            self.verify_session(auth, access_token).await
        }
    }

    fn authorized(
        &self,
        request: reqwest::RequestBuilder,
        token: &str,
    ) -> Result<reqwest::RequestBuilder, TargetAuthorityError> {
        validate_secret(token, "access token")?;
        let mut value = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| authority_error("access token is malformed"))?;
        value.set_sensitive(true);
        let request = request.header(AUTHORIZATION, value);
        Ok(
            match self
                .machine
                .as_ref()
                .and_then(|machine| machine.organization.as_ref())
            {
                Some(organization) => request.header(
                    openengine_cluster_protocol::MACHINE_ORGANIZATION_HEADER,
                    organization.clone(),
                ),
                None => request,
            },
        )
    }

    async fn controller_access(
        &self,
        target: &TargetRecord,
    ) -> Result<(ControllerDescriptor, Option<AccessToken>), TargetAuthorityError> {
        self.controller_access_inner(
            target,
            TargetSessionPurpose::General,
            RequestCapabilities::default(),
        )
        .await
    }

    async fn controller_access_for_submission(
        &self,
        target: &TargetRecord,
        request: &openengine_cluster_protocol::TargetRunRequest,
    ) -> Result<(ControllerDescriptor, Option<AccessToken>), TargetAuthorityError> {
        if request.requests.is_some() && matches!(target.access, TargetAccess::Direct) {
            return Err(authority_error(
                "--requests requires an ordinary hosted launch",
            ));
        }
        self.controller_access_inner(
            target,
            TargetSessionPurpose::General,
            RequestCapabilities {
                runtime: Some(&request.submission.runtime),
                git_transport: request.requires_git_transport(),
                run_workspaces: request.submission.workspace.is_some(),
                task_resolution: false,
                resource_resolution: request
                    .submission
                    .source
                    .iter()
                    .chain(&request.submission.context_sources)
                    .any(|s| s.comparison.is_some()),
                issue_references: zeroshot_engine::native_v2_admission::carries_issue_url(
                    &request.submission.graph,
                    &request.submission.initial_input,
                ),
                request_ask: graph_has_worker(
                    &request.submission.graph.root,
                    zeroshot_engine::native_v2_request::ASK_WORKER_REF,
                ),
                request_inbox: request.requests.is_some()
                    || graph_has_worker(
                        &request.submission.graph.root,
                        zeroshot_engine::native_v2_request::inbox::INBOX_WORKER_REF,
                    ),
                run_launches: !crate::native_v2_request::launch::nodes(
                    &request.submission.graph.root,
                )
                .is_empty(),
                request_wait: graph_has_worker(
                    &request.submission.graph.root,
                    zeroshot_engine::native_v2_wait::WAIT_WORKER_REF,
                ),
            },
        )
        .await
    }

    async fn workspace_recovery_controller_access(
        &self,
        target: &TargetRecord,
    ) -> Result<(ControllerDescriptor, Option<AccessToken>), TargetAuthorityError> {
        self.controller_access_inner(
            target,
            TargetSessionPurpose::WorkspaceRecovery,
            RequestCapabilities::default(),
        )
        .await
    }

    async fn workspace_checkpoints_controller_access(
        &self,
        target: &TargetRecord,
    ) -> Result<(ControllerDescriptor, Option<AccessToken>), TargetAuthorityError> {
        self.controller_access_inner(
            target,
            TargetSessionPurpose::WorkspaceCheckpoints,
            RequestCapabilities::default(),
        )
        .await
    }

    async fn controller_access_inner(
        &self,
        target: &TargetRecord,
        purpose: TargetSessionPurpose,
        capabilities: RequestCapabilities<'_>,
    ) -> Result<(ControllerDescriptor, Option<AccessToken>), TargetAuthorityError> {
        match &target.access {
            TargetAccess::Hosted { .. } => {
                let (auth, controller) = self.descriptors_inner(target, purpose).await?;
                require_request_capabilities(&controller, capabilities)?;
                let access = self
                    .access_token(target, &auth, &controller.audience)
                    .await?;
                Ok((controller, Some(access)))
            }
            TargetAccess::Direct => {
                self.require_no_machine_for_direct()?;
                let controller = self.controller_descriptor(target).await?;
                require_session_capability(&controller, purpose)?;
                require_request_capabilities(&controller, capabilities)?;
                Ok((controller, None))
            }
        }
    }

    fn with_access(
        &self,
        request: reqwest::RequestBuilder,
        access: Option<&str>,
    ) -> Result<reqwest::RequestBuilder, TargetAuthorityError> {
        match access {
            Some(access) => self.authorized(request, access),
            None => Ok(request),
        }
    }

    async fn get_json<T: DeserializeOwned>(
        &self,
        url: &Url,
        operation: &'static str,
    ) -> Result<T, TargetAuthorityError> {
        self.get_json_with_limit(url, operation, contract::MAX_RESPONSE_BYTES)
            .await
    }

    async fn get_json_with_limit<T: DeserializeOwned>(
        &self,
        url: &Url,
        operation: &'static str,
        maximum_bytes: usize,
    ) -> Result<T, TargetAuthorityError> {
        let response = self
            .client
            .get(url.clone())
            .header(ACCEPT, "application/json")
            .send()
            .await
            .map_err(|error| TargetAuthorityError::request_failed(operation, &error))?;
        contract::read_success_json_with_limit(response, url, operation, maximum_bytes).await
    }

    async fn post_form_json<T: DeserializeOwned>(
        &self,
        url: &Url,
        form: &[(&str, &str)],
        operation: &'static str,
    ) -> Result<T, TargetAuthorityError> {
        let response = self
            .client
            .post(url.clone())
            .form(form)
            .send()
            .await
            .map_err(|error| TargetAuthorityError::request_failed(operation, &error))?;
        read_success_json(response, url, operation).await
    }
}

fn require_session_capability(
    controller: &ControllerDescriptor,
    purpose: TargetSessionPurpose,
) -> Result<(), TargetAuthorityError> {
    match purpose {
        TargetSessionPurpose::Steering if !controller.steering => {
            Err(authority_error("target does not advertise steering"))
        }
        TargetSessionPurpose::WorkspaceRecovery if !controller.workspace_recovery => Err(
            authority_error("target does not advertise workspace recovery"),
        ),
        TargetSessionPurpose::RunSuspension if !controller.run_suspension => Err(authority_error(
            "target does not advertise openengine.run-suspension/v1",
        )),
        TargetSessionPurpose::RequestAsk if !controller.request_ask => Err(authority_error(
            "target does not advertise openengine.request-ask/v1",
        )),
        TargetSessionPurpose::LogSelection if !controller.log_selection => Err(authority_error(
            "--no-follow and --tail require a direct target advertising openengine.log-selection/v1",
        )),
        TargetSessionPurpose::RunVectors if !controller.run_vectors => Err(authority_error(
            "target does not advertise openengine.run-vectors/v1",
        )),
        TargetSessionPurpose::WorkspaceCheckpoints if !controller.workspace_checkpoints => Err(
            authority_error("target does not advertise workspace checkpoints"),
        ),
        _ => Ok(()),
    }
}

/// Checked before any access token is requested, so a refused plan sends no request body.
fn require_request_capabilities(
    controller: &ControllerDescriptor,
    capabilities: RequestCapabilities<'_>,
) -> Result<(), TargetAuthorityError> {
    if capabilities.run_workspaces && !controller.run_workspaces {
        return Err(authority_error(
            "target does not advertise openengine.run-workspaces/v1",
        ));
    }
    if capabilities.run_launches && !controller.run_launches {
        return Err(authority_error(
            "target does not advertise controller-owned run launches",
        ));
    }
    if capabilities.request_inbox && !controller.request_inbox {
        return Err(authority_error(
            "target does not advertise openengine.request-inbox/v1",
        ));
    }
    if capabilities.request_ask && !controller.request_ask {
        return Err(authority_error(
            "target does not advertise openengine.request-ask/v1",
        ));
    }
    if capabilities.request_wait && !controller.request_wait {
        return Err(authority_error(
            "target does not advertise openengine.request-wait/v1",
        ));
    }
    if let Some(runtime) = capabilities.runtime {
        require_runtime_capabilities(controller, runtime)?;
    }
    if capabilities.issue_references && !controller.issue_references {
        return Err(authority_error(
            "target cannot link issue URLs yet (openengine.issue-references/v1); run locally, or give issueNumber a GitHub issue number or leave it empty",
        ));
    }
    if capabilities.resource_resolution && controller.resource_resolution.is_none() {
        return Err(authority_error(
            "captured comparisons require openengine.resource-resolution/v1",
        ));
    }
    if capabilities.task_resolution && controller.task_resolution.is_none() {
        return Err(authority_error(
            "target does not advertise task resolution (openengine.task-resolution/v1)",
        ));
    }
    require_git_transport(controller, capabilities.git_transport)
}

fn require_git_transport(
    controller: &ControllerDescriptor,
    required: bool,
) -> Result<(), TargetAuthorityError> {
    if required && !controller.git_transport {
        return Err(authority_error(
            "target does not support generic Git transport (openengine.git-transport/v1)",
        ));
    }
    Ok(())
}

fn require_script_bindings(controller: &ControllerDescriptor) -> Result<(), TargetAuthorityError> {
    if !controller.script_bindings {
        return Err(authority_error(
            "target does not advertise openengine.script-bindings/v1",
        ));
    }
    Ok(())
}

fn require_runtime_capabilities(
    controller: &ControllerDescriptor,
    runtime: &RuntimePlan,
) -> Result<(), TargetAuthorityError> {
    if runtime.has_script_effects() {
        return Err(authority_error(
            openengine_cluster_protocol::SCRIPT_EFFECTS_LOCAL_ONLY,
        ));
    }
    if runtime.has_scripts() {
        require_script_bindings(controller)?;
    }
    if runtime.global_agents().postmortem.runtime.is_some() && !controller.postmortem_runtime {
        return Err(authority_error(
            "target does not advertise openengine.postmortem-runtime/v1",
        ));
    }
    require_profile_capabilities(controller, runtime)
}

fn require_profile_capabilities(
    controller: &ControllerDescriptor,
    runtime: &RuntimePlan,
) -> Result<(), TargetAuthorityError> {
    if runtime.nodes().values().any(|binding| {
        matches!(
            binding,
            openengine_cluster_protocol::NodeRuntimeBinding::Request {}
        )
    }) && !controller.request_wait
        && !controller.request_ask
        && !controller.run_launches
    {
        return Err(authority_error(
            "target does not advertise openengine.request-wait/v1",
        ));
    }
    require_node_runtime_lanes(controller, runtime)?;
    require_runtime_harnesses(controller, runtime)?;
    zeroshot_engine::harnesses::mcp::validate_capability(runtime, controller.managed_mcp.as_ref())
        .map_err(authority_error)?;
    if !runtime.workspace_checkpoints && !controller.workspace_checkpoint_opt_out {
        return Err(authority_error(
            "this target does not support disabling workspace checkpoints",
        ));
    }
    if runtime.nodes().values().any(|binding| {
        matches!(
            binding,
            openengine_cluster_protocol::NodeRuntimeBinding::Decision { .. }
        )
    }) && !controller.decision_models
    {
        return Err(authority_error(
            "target does not support decision models (openengine.decision-models/v1)",
        ));
    }
    if !controller.resource_delivery
        && runtime
            .nodes()
            .values()
            .any(openengine_cluster_protocol::NodeRuntimeBinding::uses_resource_connection)
    {
        return Err(authority_error(
            "target does not advertise openengine.resource-delivery/v1",
        ));
    }
    if runtime.nodes().values().any(|binding| {
        matches!(
            binding,
            openengine_cluster_protocol::NodeRuntimeBinding::IssueDelivery { .. }
        )
    }) && !controller.issue_delivery
    {
        return Err(authority_error(
            "target cannot retain issue delivery records (openengine.issue-delivery/v1)",
        ));
    }
    if runtime.nodes().values().any(|binding| {
        matches!(
            binding,
            openengine_cluster_protocol::NodeRuntimeBinding::CommentDelivery { .. }
        )
    }) && !controller.comment_delivery
    {
        return Err(authority_error(
            "target does not support comment delivery (openengine.comment-delivery/v1)",
        ));
    }
    Ok(())
}

fn require_runtime_harnesses(
    controller: &ControllerDescriptor,
    runtime: &RuntimePlan,
) -> Result<(), TargetAuthorityError> {
    let legacy = zeroshot_engine::harnesses::HarnessRegistry::core();
    let mut required = runtime.lanes();
    required.insert(runtime.lane());
    for lane in required {
        let supported = match &controller.runtime_harnesses {
            Some(lanes) => lanes.contains(&lane),
            None => legacy.descriptor(&lane).is_ok(),
        };
        if !supported {
            return Err(authority_error(format!(
                "target does not advertise runtime lane {lane}"
            )));
        }
    }
    Ok(())
}

fn require_node_runtime_lanes(
    controller: &ControllerDescriptor,
    runtime: &RuntimePlan,
) -> Result<(), TargetAuthorityError> {
    if runtime.has_lane_overrides() && !controller.node_runtime_lanes {
        return Err(authority_error(format!(
            "target does not support per-node runtime lanes ({NODE_RUNTIME_LANES_KIND})"
        )));
    }
    Ok(())
}

enum TokenPollOutcome {
    Ready(TokenWire),
    Pending,
    SlowDown,
}

pub(super) use credentials::TargetCredentialStore;

#[cfg(test)]
#[path = "controller_authority/tests.rs"]
mod tests;

pub(super) fn graph_has_worker(
    root: &openengine_cluster_protocol::GraphNode,
    worker: &str,
) -> bool {
    match root {
        openengine_cluster_protocol::GraphNode::Verifier(node)
            if node.worker.as_str() == worker =>
        {
            true
        }
        openengine_cluster_protocol::GraphNode::Step(node) if node.worker.as_str() == worker => {
            true
        }
        _ => openengine_cluster_server::graph_verifier::graph_node_children(root)
            .into_iter()
            .any(|child| graph_has_worker(child, worker)),
    }
}
