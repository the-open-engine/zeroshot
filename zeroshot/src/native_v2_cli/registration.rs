//! Operators can reduce the advertised and accepted workload surface of an outbound runner.
use crate::native_v2_target_authority::TargetAuthorityError;
use openengine_cluster_protocol::{ConnectionKey, TargetRunRequest};

#[derive(Clone, Copy, Debug, Eq, PartialEq, clap::ValueEnum)]
pub enum OptionalCapability {
    NativeLogin,
    Connections,
    History,
    Checkpoints,
    Memory,
    UpstreamProxy,
    ManagedMcp,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, clap::Args)]
pub struct RunnerPolicy {
    /// Withhold an optional runner capability. Repeat to disable more than one.
    #[arg(
        long = "disable-capability",
        requires = "connect",
        value_enum,
        value_delimiter = ','
    )]
    disabled: Vec<OptionalCapability>,
    /// Exclude a named local connection from runner resolution. Repeat for more keys.
    #[arg(long = "hide-connection", requires = "connect", value_name = "KEY", value_parser = key)]
    connections: Vec<String>,
    /// Exclude one login from native provider discovery. Repeat for more providers.
    #[arg(long = "hide-provider", requires = "connect", value_name = "HARNESS/PROVIDER", value_parser = lane)]
    providers: Vec<String>,
}

fn key(value: &str) -> Result<String, String> {
    ConnectionKey::new(value)
        .map(|_| value.to_owned())
        .map_err(|_| "invalid connection key".into())
}

fn lane(value: &str) -> Result<String, String> {
    let (harness, provider) = value.split_once('/').ok_or("expected HARNESS/PROVIDER")?;
    openengine_cluster_protocol::RuntimeLane::new(harness, provider)
        .map_err(|_| "expected HARNESS/PROVIDER")?;
    Ok(value.to_owned())
}

impl RunnerPolicy {
    pub(crate) fn offers(&self, capability: OptionalCapability) -> bool {
        !self.disabled.contains(&capability)
            && (capability != OptionalCapability::ManagedMcp
                || !self.disabled.contains(&OptionalCapability::UpstreamProxy))
    }

    pub(crate) fn provider(&self, name: &str) -> bool {
        self.offers(OptionalCapability::NativeLogin)
            && !self.providers.iter().any(|key| key == name)
    }

    pub(crate) fn connection(&self, name: &str) -> bool {
        self.offers(OptionalCapability::Connections)
            && !self.connections.iter().any(|key| key == name)
    }

    pub(crate) fn validate(&self, request: &TargetRunRequest) -> Result<(), TargetAuthorityError> {
        use OptionalCapability as Cap;
        let runtime = &request.submission.runtime;
        let memory = runtime.active_memory();
        for (cap, required) in [
            (Cap::Memory, memory.graph || memory.repository),
            (Cap::Checkpoints, runtime.workspace_checkpoints),
            (Cap::ManagedMcp, !runtime.mcp_requirements().is_empty()),
            (Cap::UpstreamProxy, request.upstream_proxy.is_some()),
        ] {
            if required && !self.offers(cap) {
                return Err(TargetAuthorityError::invalid(
                    "required capability disabled by runner",
                ));
            }
        }
        let hidden = |key: &ConnectionKey| !self.connection(key.as_str());
        if request.checkout_connection.as_ref().is_some_and(hidden)
            || request
                .submission
                .connection_requirements()
                .keys()
                .any(|key| !request.connections.contains_key(key) && hidden(key))
        {
            return Err(TargetAuthorityError::invalid(
                "local connection disabled by runner",
            ));
        }
        Ok(())
    }
}
