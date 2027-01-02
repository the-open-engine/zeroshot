//! Target execution policy shared by direct and registered transports.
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
pub struct TargetPolicy {
    /// Limit concurrent run attempts (1–32767, subject to backend limits).
    ///
    /// Defaults to one for --connect. Direct listeners retain their existing
    /// admission behavior when omitted. Kubernetes uses execution.maxConcurrentRuns.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u16).range(1..=32767))]
    pub(crate) max_concurrent_runs: Option<u16>,
    /// Withhold an optional target capability. Repeat to disable more than one.
    #[arg(long = "disable-capability", value_enum, value_delimiter = ',')]
    disabled: Vec<OptionalCapability>,
    /// Exclude a named local connection from target resolution. Repeat for more keys.
    #[arg(long = "hide-connection", value_name = "KEY", value_parser = key)]
    connections: Vec<String>,
    /// Exclude one login from native provider discovery. Repeat for more providers.
    #[arg(long = "hide-provider", value_name = "HARNESS/PROVIDER", value_parser = lane)]
    providers: Vec<String>,
    /// Public scheduling label. Repeat with distinct keys.
    #[arg(long = "label", value_name = "KEY=VALUE", value_parser = label)]
    pub(crate) labels: Vec<(String, String)>,
    /// Declare the number of GPUs accessible to a run.
    #[arg(long)]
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
        if !openengine_cluster_protocol::TargetExecutionCapabilities::valid_label(s) {
            return Err("use 1–64 ASCII letters, digits, dots, underscores or hyphens".into());
        }
    }
    Ok((key.to_owned(), value.to_owned()))
}

impl TargetPolicy {
    pub(crate) fn max_concurrent_runs(&self, registered: bool) -> Option<u16> {
        self.max_concurrent_runs.or(registered.then_some(1))
    }

    pub(super) fn check_labels(&self) -> Result<(), super::NativeV2CliError> {
        let keys: std::collections::BTreeSet<_> = self.labels.iter().map(|(k, _)| k).collect();
        if keys.len() != self.labels.len() {
            return Err(super::NativeV2CliError::Usage(
                "use distinct target label keys".into(),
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

    pub(crate) fn validate_runtime(
        &self,
        runtime: &openengine_cluster_protocol::RuntimePlan,
        upstream_proxy: bool,
    ) -> Result<(), TargetAuthorityError> {
        use OptionalCapability as Cap;
        let memory = runtime.active_memory();
        for (cap, required) in [
            (Cap::Memory, memory.graph || memory.repository),
            (Cap::Checkpoints, runtime.workspace_checkpoints),
            (Cap::ManagedMcp, !runtime.mcp_requirements().is_empty()),
            (Cap::UpstreamProxy, upstream_proxy),
        ] {
            if required && !self.offers(cap) {
                return Err(TargetAuthorityError::invalid(
                    "required capability disabled by target",
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn validate(&self, request: &TargetRunRequest) -> Result<(), TargetAuthorityError> {
        self.validate_runtime(
            &request.submission.runtime,
            request.upstream_proxy.is_some(),
        )?;
        if !self.offers(OptionalCapability::RunWorkspaces) && request.submission.workspace.is_some()
        {
            return Err(TargetAuthorityError::invalid(
                "target workspaces are disabled",
            ));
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
                "local connection disabled by target",
            ));
        }
        Ok(())
    }
}
