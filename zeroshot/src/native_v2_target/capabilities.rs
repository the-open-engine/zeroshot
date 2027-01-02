//! Execution facts may change on reconnect. Keep them separate from registration
//! identity and recovery authorizations, which must survive such changes.
use std::io::Read;
use openengine_cluster_protocol::{RunId, TargetExecutionCapabilities as Capabilities};
use crate::native_v2_cli::{DirectCredentials, DirectTarget, NativeV2CliError as Error};
use super::{
    NativeV2TargetConnector, TargetAccess, TargetControlAuthority, TargetRecord, TargetRegistry,
    cli_target_error, registry,
};

impl<R: TargetRegistry, A: TargetControlAuthority, D> NativeV2TargetConnector<R, A, D> {
    pub(super) async fn direct_execution_capabilities(
        &self,
        name: &str,
    ) -> Result<Option<DirectTarget>, Error> {
        let target = self.target(name)?;
        if target.access != TargetAccess::Direct {
            return Ok(None);
        }
        let capabilities = match self.authority.discover(&target).await {
            Ok(offer) => {
                // Only a valid legacy discovery can imply an empty inventory.
                let capabilities = offer.unwrap_or_default();
                self.cache_execution_capabilities(&target, &capabilities)?;
                capabilities
            }
            Err(error) if target.allow_offline && error.is_transport_failure() => {
                // A pre-upgrade registration has no inventory. Preserve legacy offline
                // submissions without inferring any target-owned login or connection.
                self.cached_capabilities(&target)?.unwrap_or_default()
            }
            Err(error) => return Err(self.authority.redact_error(error).into_cli(&target)),
        };
        Ok(Some(DirectTarget {
            registration_id: target.id,
            capabilities,
        }))
    }

    pub(super) fn cache_execution_capabilities(
        &self,
        target: &TargetRecord,
        capabilities: &Capabilities,
    ) -> Result<(), Error> {
        if !target.allow_offline || target.access != TargetAccess::Direct {
            return Ok(());
        }
        if let Some(path) = self.registry.capability_cache(target) {
            let bytes = serde_json::to_vec(&(target, capabilities))?;
            registry::create_private_directory(path.parent().expect("capabilities directory"))
                .map_err(cli_target_error)?;
            registry::write_private_file(&path, &bytes).map_err(cli_target_error)?;
        }
        Ok(())
    }

    fn cached_capabilities(&self, target: &TargetRecord) -> Result<Option<Capabilities>, Error> {
        let Some(path) = self.registry.capability_cache(target) else {
            return Ok(None);
        };
        let Some(file) = registry::open_registry(&path).map_err(cli_target_error)? else {
            return Ok(None);
        };
        let (stored, facts): (TargetRecord, Capabilities) =
            serde_json::from_reader(file.take(2 * 1024 * 1024))?;
        if stored != *target {
            return Err(cli_target_error(
                super::TargetConnectorError::RegistrationChanged,
            ));
        }
        facts
            .validate()
            .map_err(|message| Error::Target(message.into()))?;
        Ok(Some(facts))
    }

    pub(super) fn resume_credentials(
        &self,
        name: &str,
        run: &RunId,
    ) -> Result<Option<DirectCredentials>, Error> {
        let target = self.target(name)?;
        if target.access != TargetAccess::Direct {
            return Ok(None);
        }
        Ok(self
            .registry
            .recovery_authorization_with_source(&target.id, run)
            .map_err(cli_target_error)?
            .direct_credentials)
    }
}
