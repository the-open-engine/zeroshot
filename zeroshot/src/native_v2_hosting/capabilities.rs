//! Execution facts belong to the target. Discovery and reverse registration are
//! two projections of the same policy-filtered backend inventory.
#[cfg(target_os = "linux")]
use std::path::Path;

use openengine_cluster_protocol::{TARGET_EXECUTION_CAPABILITIES_KIND, TargetExecutionCapabilities};

use super::{
    ProductionTargetControllerFactory, TargetAuthorityError, TargetControllerFactory,
    kubernetes_coordinator,
};
use crate::native_v2_cli::OptionalCapability as Cap;
use crate::native_v2_files::registered::RunnerFiles;

impl ProductionTargetControllerFactory {
    pub(super) fn capabilities(&self) -> Result<TargetExecutionCapabilities, TargetAuthorityError> {
        let policy = &self.target_policy;
        let registered = self.registered_contained.is_some();
        let contained = self.registered_contained.unwrap_or(true) || kubernetes_coordinator();
        let slots = policy.max_concurrent_runs(registered);
        let mut providers = if !policy.offers(Cap::NativeLogin) {
            Vec::new()
        } else if contained {
            self.config
                .direct_chatgpt
                .as_ref()
                .filter(|auth| auth.has_credentials())
                .map(|_| vec!["codex/openai".to_owned()])
                .unwrap_or_default()
        } else {
            crate::native_v2_local::registered_providers()
        };
        providers.retain(|name| policy.provider(name));
        let mut connection_fields = if contained || !policy.offers(Cap::Connections) {
            std::collections::BTreeMap::new()
        } else {
            crate::native_v2_cli::local::connections::registered_keys().map_err(|_| {
                TargetAuthorityError::unavailable("cannot read target connection inventory")
            })?
        };
        connection_fields.retain(|key, _| policy.connection(key));
        let (files, file_inputs) = if registered {
            let files = RunnerFiles::new(policy, contained);
            (files.library, files.inputs)
        } else {
            let files = self.config.workspace_files.is_some() && policy.offers(Cap::Files);
            (files, files && policy.offers(Cap::FileInputs))
        };
        // Placement hints describe the resources available to one attempt.
        let divisor = slots.unwrap_or(1);
        let threads = std::thread::available_parallelism()
            .map_or(1, |n| n.get().try_into().unwrap_or(u32::MAX));
        Ok(TargetExecutionCapabilities {
            kind: TARGET_EXECUTION_CAPABILITIES_KIND.into(),
            contained,
            os: std::env::consts::OS.into(),
            architecture: std::env::consts::ARCH.into(),
            cpu: (threads / u32::from(divisor)).max(1),
            slots,
            native_login: !providers.is_empty(),
            native_providers: providers,
            connections: connection_fields.keys().cloned().collect(),
            connection_fields,
            history: self.exposes_history(),
            checkpoints: self.supports_workspace_checkpoints(),
            memory: self.supports_postmortem_runtime() && policy.offers(Cap::Memory),
            upstream_proxy: registered && policy.offers(Cap::UpstreamProxy),
            enforced_egress: false,
            managed_mcp: self.managed_mcp().is_some(),
            run_workspaces: self.supports_run_workspaces(),
            file_inputs,
            files,
            gpu_count: policy.gpu_count,
            labels: policy.labels.iter().cloned().collect(),
            #[cfg(target_os = "linux")]
            memory_mib: memory_mib()
                .map(|m| m / u64::from(divisor))
                .filter(|m| *m > 0),
            #[cfg(not(target_os = "linux"))]
            memory_mib: None,
        })
    }
}

// Memory is an optional placement hint. On Linux, account for the runner's
// cgroup and its parents so an image does not advertise all of the node's RAM.
#[cfg(target_os = "linux")]
fn memory_mib() -> Option<u64> {
    let mut bytes = std::fs::read_to_string("/proc/meminfo")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?
        .split_whitespace()
        .next()?
        .parse::<u64>()
        .ok()?
        .checked_mul(1024)?;
    let groups = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    for entry in groups.lines() {
        let mut parts = entry.splitn(3, ':');
        let (_, controllers, group) = (parts.next()?, parts.next()?, parts.next()?);
        let (base, filename) = if controllers.is_empty() {
            ("/sys/fs/cgroup", "memory.max")
        } else if controllers.split(',').any(|item| item == "memory") {
            ("/sys/fs/cgroup/memory", "memory.limit_in_bytes")
        } else {
            continue;
        };
        let relative = Path::new(group.strip_prefix('/')?);
        for parent in relative.ancestors() {
            let path = Path::new(base).join(parent).join(filename);
            if let Ok(limit) = std::fs::read_to_string(path)
                && let Ok(limit) = limit.trim().parse::<u64>()
            {
                bytes = bytes.min(limit);
            }
        }
    }
    let mib = bytes / (1024 * 1024);
    (mib > 0).then_some(mib)
}
