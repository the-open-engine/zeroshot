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
    RunWorkspaces,
    FileInputs,
    Files,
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
    /// Public scheduling label. Repeat with distinct keys.
    #[arg(long = "label", requires = "connect", value_name = "KEY=VALUE", value_parser = label)]
    pub(crate) labels: Vec<(String, String)>,
    /// Declare the number of GPUs accessible to a run.
    #[arg(long, requires = "connect")]
    pub(crate) gpu_count: Option<u16>,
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

fn label(value: &str) -> Result<(String, String), String> {
    let (key, value) = value.split_once('=').ok_or("expected KEY=VALUE")?;
    for s in [key, value] {
        if !(1..=64).contains(&s.len())
            || !s
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Err("use 1–64 ASCII letters, digits, dots, underscores or hyphens".into());
        }
    }
    Ok((key.to_owned(), value.to_owned()))
}

impl RunnerPolicy {
    pub(super) fn check_labels(&self) -> Result<(), super::NativeV2CliError> {
        let keys: std::collections::BTreeSet<_> = self.labels.iter().map(|(k, _)| k).collect();
        if keys.len() != self.labels.len() {
            return Err(super::NativeV2CliError::Usage(
                "use distinct runner label keys".into(),
            ));
        }
        Ok(())
    }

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
        self.validate_execution(
            &request.submission.runtime,
            request.upstream_proxy.is_some(),
            request.checkout_connection.iter().chain(
                request
                    .submission
                    .connection_requirements()
                    .keys()
                    .filter(|key| !request.connections.contains_key(*key)),
            ),
        )
    }

    pub(crate) fn validate_execution<'a>(
        &self,
        runtime: &openengine_cluster_protocol::RuntimePlan,
        proxy: bool,
        local: impl Iterator<Item = &'a ConnectionKey>,
    ) -> Result<(), TargetAuthorityError> {
        use OptionalCapability as Cap;
        let memory = runtime.active_memory();
        for (cap, required) in [
            (Cap::Memory, memory.graph || memory.repository),
            (Cap::Checkpoints, runtime.workspace_checkpoints),
            (Cap::ManagedMcp, !runtime.mcp_requirements().is_empty()),
            (Cap::UpstreamProxy, proxy),
        ] {
            if required && !self.offers(cap) {
                return Err(TargetAuthorityError::invalid(
                    "required capability disabled by runner",
                ));
            }
        }
        if local.into_iter().any(|key| !self.connection(key.as_str())) {
            return Err(TargetAuthorityError::invalid(
                "local connection disabled by runner",
            ));
        }
        Ok(())
    }
}
