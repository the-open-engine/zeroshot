//! One explicit target address, independent of the CLI's persistent registrations.

use async_trait::async_trait;
use openengine_cluster_protocol::{RunConnectionRequirements, RunId};

use crate::native_v2_cli::{NativeV2CliError, TargetAdd};
use crate::native_v2_cli::oecp::TargetConnector;
use crate::target_client::TargetClient;

use super::{
    NativeV2TargetConnector, TargetConnectorError, TargetControlAuthority,
    TargetHttpControlAuthority, oecp::EndpointDialer, TargetRecord, TargetRegistry,
    cli_target_error, prepare_target,
};

/// A caller-supplied public endpoint. No target file, environment key or login is loaded.
/// All requests use the same discovery, origin checks and native transports as named CLI targets.
pub struct TargetEndpoint {
    reverse: bool,
    connector: NativeV2TargetConnector<FixedTarget, TargetHttpControlAuthority, EndpointDialer>,
}

impl TargetEndpoint {
    /// Connect to an unauthenticated direct target. Discovery is lazy.
    pub fn direct(origin: &str) -> Result<Self, NativeV2CliError> {
        Self::new(origin, None, None)
    }

    /// Use a hosted target with an explicit API key and optional organization.
    pub fn hosted(
        origin: &str,
        api_key: String,
        organization: Option<uuid::Uuid>,
    ) -> Result<Self, NativeV2CliError> {
        Self::new(origin, Some((api_key, organization)), None)
    }

    /// Connect through an authenticated, ephemeral loopback relay for an outbound target.
    /// The relay consumes this credential before forwarding ordinary direct requests.
    pub fn reverse(origin: &str, token: &str) -> Result<Self, NativeV2CliError> {
        validate_relay_origin(origin).map_err(cli_target_error)?;
        let mut relay = reqwest::header::HeaderValue::from_str(token)
            .ok()
            .filter(|_| !token.trim().is_empty())
            .ok_or_else(|| cli_target_error(TargetConnectorError::InvalidBearerToken))?;
        relay.set_sensitive(true);
        Self::new(origin, None, Some(relay))
    }

    fn new(
        origin: &str,
        key: Option<(String, Option<uuid::Uuid>)>,
        relay: Option<reqwest::header::HeaderValue>,
    ) -> Result<Self, NativeV2CliError> {
        let record = prepare_target(TargetAdd {
            allow_offline: false,
            name: "target".to_owned(),
            url: origin.to_owned(),
            direct: key.is_none(),
        })
        .map_err(cli_target_error)?;
        let authority = TargetHttpControlAuthority::explicit(key, relay.as_ref())
            .map_err(|err| err.into_cli(&record))?;
        Ok(Self {
            reverse: relay.is_some(),
            connector: NativeV2TargetConnector::new(
                FixedTarget(record),
                authority,
                EndpointDialer(relay),
            ),
        })
    }

    /// Bind run operations to this endpoint. Direct recovery requiring a local credential
    /// authorization fails closed. This endpoint never reads or creates a CLI recovery grant.
    pub fn client(&self) -> TargetClient<'_, impl TargetConnector> {
        TargetClient::new(&self.connector, &self.connector.registry.0.name)
    }

    async fn registered_extensions(
        &self,
    ) -> Result<openengine_cluster_protocol::TargetDiscoveryExtensions, NativeV2CliError> {
        let target = &self.connector.registry.0;
        let (_, wire) = self
            .connector
            .authority
            .discovery(target)
            .await
            .map_err(|e| e.into_cli(target))?;
        Ok(wire.extensions)
    }

    pub(super) async fn prepare_queued(
        &self,
        request: &openengine_cluster_protocol::TargetRunRequest,
        credentials: Option<&crate::native_v2_cli::DirectCredentials>,
    ) -> Result<super::controller_authority::RunPost<'_>, NativeV2CliError> {
        let target = &self.connector.registry.0;
        self.connector
            .authority
            .prepare_submission(target, request, credentials)
            .await
            .map_err(|error| error.into_cli(target))
    }

    /// Query services on this connection. An older peer offers none.
    pub async fn registered_workflows(
        &self,
    ) -> Result<Option<openengine_cluster_protocol::RegisteredWorkflows>, NativeV2CliError> {
        if !self.reverse {
            return Ok(None);
        }
        let extensions = self.registered_extensions().await?;
        Ok(extensions.registered_workflows.filter(|v| v.version == 1))
    }

    /// True when this authenticated registration owns each attempt and its native cursor.
    pub async fn supports_registered_recovery(&self) -> Result<bool, NativeV2CliError> {
        use openengine_cluster_protocol::REGISTERED_RECOVERY_KIND;
        if !self.reverse {
            return Err(NativeV2CliError::Target(
                "registered connection required".into(),
            ));
        }
        let extensions = self.registered_extensions().await?;
        // Workflow v1 also identifies physical ledgers (including initial
        // activation when failed-workspace recovery is not advertised).
        Ok(extensions
            .registered_workflows
            .is_some_and(|v| v.version == 1)
            || extensions
                .registered_recovery
                .is_some_and(|v| v.kind == REGISTERED_RECOVERY_KIND))
    }

    /// Negotiate recovery on the authenticated reverse tunnel. Legacy runners return None.
    pub async fn registered_recovery(
        &self,
        request: &openengine_cluster_protocol::RegisteredRecovery,
    ) -> Result<Option<openengine_cluster_protocol::RegisteredRecoveryReply>, NativeV2CliError>
    {
        use openengine_cluster_protocol::REGISTERED_RECOVERY_PATH;
        if !self.supports_registered_recovery().await? {
            return Ok(None);
        }
        let body = serde_json::to_value(request)
            .map_err(|_| NativeV2CliError::Protocol("invalid recovery request".into()))?;
        let value = self.registered_post(REGISTERED_RECOVERY_PATH, body).await?;
        serde_json::from_value(value)
            .map(Some)
            .map_err(|_| NativeV2CliError::Protocol("invalid recovery receipt".into()))
    }

    /// Read the credential-free admitted definition over a registered connection.
    pub async fn history_definition(
        &self,
        run_id: &RunId,
    ) -> Result<serde_json::Value, NativeV2CliError> {
        self.registered_post(
            "/native-v2/history/definition",
            serde_json::json!({"runId": run_id}),
        )
        .await
    }

    /// Read one history page. Pass the last observed cursor when reconnecting.
    pub async fn history_page(
        &self,
        run_id: &RunId,
        after: Option<openengine_cluster_protocol::Cursor>,
    ) -> Result<serde_json::Value, NativeV2CliError> {
        self.registered_post(
            "/native-v2/history/page",
            serde_json::json!({"runId": run_id, "after": after}),
        )
        .await
    }

    async fn registered_post(
        &self,
        path: &'static str,
        body: serde_json::Value,
    ) -> Result<serde_json::Value, NativeV2CliError> {
        if !self.reverse {
            return Err(NativeV2CliError::Target(
                "history export requires a registered connection".into(),
            ));
        }
        let target = &self.connector.registry.0;
        self.connector
            .authority
            .history_post(&target.origin, path, body)
            .await
            .map_err(|error| error.into_cli(target))
    }

    /// Use the same lazy history transport as the local UI.
    #[cfg(feature = "ui")]
    pub fn history(
        &self,
    ) -> Result<impl crate::profile_ui::RunHistoryTransport + use<>, NativeV2CliError> {
        let record = &self.connector.registry.0;
        super::TargetRunHistoryTransport::new(self.connector.authority.clone(), record.clone())
            .map_err(|err| err.into_cli(record))
    }
}

pub(super) fn validate_relay_origin(origin: &str) -> Result<(), TargetConnectorError> {
    let port = origin
        .strip_prefix("http://127.0.0.1:")
        .and_then(|port| port.parse::<u16>().ok())
        .filter(|port| *port != 0)
        .ok_or(TargetConnectorError::InvalidOrigin)?;
    if origin != format!("http://127.0.0.1:{port}") {
        return Err(TargetConnectorError::InvalidOrigin);
    }
    Ok(())
}

/// Run operations need a lookup, but an explicit endpoint has no registration or local grants.
struct FixedTarget(TargetRecord);
#[async_trait]
impl TargetRegistry for FixedTarget {
    fn get(&self, name: &str) -> Result<TargetRecord, TargetConnectorError> {
        if name == self.0.name {
            Ok(self.0.clone())
        } else {
            Err(TargetConnectorError::NotFound(name.to_owned()))
        }
    }
    fn list(&self) -> Result<Vec<TargetRecord>, TargetConnectorError> {
        Ok(vec![self.0.clone()])
    }
    fn insert(&self, _target: TargetRecord) -> Result<(), TargetConnectorError> {
        Err(read_only())
    }
    async fn login(
        &self,
        _target: &TargetRecord,
        _authority: &dyn TargetControlAuthority,
    ) -> Result<(), TargetConnectorError> {
        Err(read_only())
    }
    async fn remove(
        &self,
        _name: &str,
        _authority: &dyn TargetControlAuthority,
    ) -> Result<(), TargetConnectorError> {
        Err(read_only())
    }
    fn record_recovery_authorization(
        &self,
        _target_id: &str,
        _run_id: &RunId,
        _requirements: &RunConnectionRequirements,
    ) -> Result<(), TargetConnectorError> {
        Err(TargetConnectorError::RecoveryAuthorizationUnavailable)
    }
    fn recovery_authorization(
        &self,
        _target_id: &str,
        _run_id: &RunId,
    ) -> Result<RunConnectionRequirements, TargetConnectorError> {
        Err(TargetConnectorError::RecoveryAuthorizationUnavailable)
    }
    fn remove_recovery_authorization(
        &self,
        _target_id: &str,
        _run_id: &RunId,
    ) -> Result<(), TargetConnectorError> {
        // This endpoint never records a local authorization.
        Ok(())
    }
}

fn read_only() -> TargetConnectorError {
    TargetConnectorError::RegistryPath("explicit endpoints have no local registry")
}
