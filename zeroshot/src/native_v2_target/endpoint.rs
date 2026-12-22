//! One explicit target address, independent of the CLI's persistent registrations.

use async_trait::async_trait;
use openengine_cluster_protocol::{RunConnectionRequirements, RunId};

use crate::native_v2_cli::{NativeV2CliError, TargetAdd};
use crate::native_v2_cli::oecp::TargetConnector;
use crate::target_client::TargetClient;

use super::{
    NativeV2TargetConnector, TargetConnectorError, TargetControlAuthority,
    TargetHttpControlAuthority, TargetOecpWebSocketDialer, TargetRecord, TargetRegistry,
    cli_target_error, prepare_target,
};

/// A caller-supplied public endpoint. No target file, environment key or login is loaded.
/// All requests use the same discovery, origin checks and native transports as named CLI targets.
pub struct TargetEndpoint {
    connector:
        NativeV2TargetConnector<FixedTarget, TargetHttpControlAuthority, TargetOecpWebSocketDialer>,
}

impl TargetEndpoint {
    /// Connect to an unauthenticated direct target. Discovery is lazy.
    pub fn direct(origin: &str) -> Result<Self, NativeV2CliError> {
        Self::new(origin, None)
    }

    /// Use a hosted target with an explicit API key and optional organization.
    pub fn hosted(
        origin: &str,
        api_key: String,
        organization: Option<uuid::Uuid>,
    ) -> Result<Self, NativeV2CliError> {
        Self::new(origin, Some((api_key, organization)))
    }

    fn new(
        origin: &str,
        key: Option<(String, Option<uuid::Uuid>)>,
    ) -> Result<Self, NativeV2CliError> {
        let record = prepare_target(TargetAdd {
            name: "target".to_owned(),
            url: origin.to_owned(),
            direct: key.is_none(),
        })
        .map_err(cli_target_error)?;
        let authority =
            TargetHttpControlAuthority::explicit(key).map_err(|err| err.into_cli(&record))?;
        Ok(Self {
            connector: NativeV2TargetConnector::new(
                FixedTarget(record),
                authority,
                TargetOecpWebSocketDialer,
            ),
        })
    }

    /// Bind run operations to this endpoint. Direct recovery requiring a local credential
    /// authorization fails closed. This endpoint never reads or creates a CLI recovery grant.
    pub fn client(&self) -> TargetClient<'_, impl TargetConnector> {
        TargetClient::new(&self.connector, &self.connector.registry.0.name)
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
