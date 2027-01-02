//! Contained placement selects only the host's enabled core registrations.
use crate::execution::process::HostedProcessPool;
use crate::harnesses::{HarnessBuildContext, HarnessHost};
use crate::native_v2_candidate::{NativeV2HarnessConfig, ScriptAdapter};
use std::collections::BTreeMap;
use std::path::Path;
use crate::native_v2_capsule::CapsuleFilesystem;
use crate::native_v2_contract::AdmittedRun;
use crate::native_v2_platform::CapsuleAllocationUnavailable;
use crate::native_v2_hosting::environment;
use super::ProductionCapsuleAllocator;

fn workspace_environment(admitted: &AdmittedRun, root: &Path) -> BTreeMap<String, String> {
    let tools = environment::tools_directory(root)
        .to_string_lossy()
        .into_owned();
    let mut values = BTreeMap::from([("ZEROSHOT_TOOLS".to_owned(), tools)]);
    if !admitted.context_sources.is_empty() {
        values.extend(super::context::process_environment(root));
    }
    values
}

impl ProductionCapsuleAllocator {
    pub(super) fn mcp_inventory(
        &self,
        run: &openengine_cluster_protocol::RunId,
        admitted: &AdmittedRun,
    ) -> Result<crate::harnesses::mcp::Inventory, CapsuleAllocationUnavailable> {
        self.config
            .mcp_inventory(run, &admitted.runtime)
            .map_err(|_| CapsuleAllocationUnavailable::Runtime)
    }

    // A script-only run has no harness lane from which to obtain containment.
    pub(super) fn scripts(
        &self,
        admitted: &AdmittedRun,
        filesystem: &CapsuleFilesystem,
        pool: HostedProcessPool,
    ) -> Result<Option<ScriptAdapter>, CapsuleAllocationUnavailable> {
        if !admitted.runtime.has_scripts() {
            return Ok(None);
        }
        let root = filesystem
            .workspace
            .parent()
            .ok_or(CapsuleAllocationUnavailable::Runtime)?;
        let mut values = workspace_environment(admitted, root);
        values.insert(
            "PATH".into(),
            environment::search_path(root, &self.config.executable_search_path),
        );
        Ok(Some(ScriptAdapter::hosted(
            filesystem,
            pool,
            values,
            self.config.script_transport.clone(),
        )))
    }

    pub(super) fn lanes(
        &self,
        admitted: &AdmittedRun,
        filesystem: &CapsuleFilesystem,
        process_pool: HostedProcessPool,
    ) -> Result<Vec<NativeV2HarnessConfig>, CapsuleAllocationUnavailable> {
        Self::contained_lanes(&self.config, admitted, filesystem, process_pool)
    }

    pub(super) fn contained_lanes(
        config: &crate::native_v2_hosting::ProductionHostingConfig,
        admitted: &AdmittedRun,
        filesystem: &CapsuleFilesystem,
        process_pool: HostedProcessPool,
    ) -> Result<Vec<NativeV2HarnessConfig>, CapsuleAllocationUnavailable> {
        let run_root = filesystem
            .workspace
            .parent()
            .ok_or(CapsuleAllocationUnavailable::Runtime)?;
        let search_path = environment::search_path(run_root, &config.executable_search_path);
        let shared = workspace_environment(admitted, run_root);
        let registry = config.harnesses();
        admitted
            .runtime
            .lanes()
            .into_iter()
            .map(|lane| {
                let launch =
                    crate::harnesses::adapters::core::contained_launch(config, lane.harness_name())
                        .ok_or(CapsuleAllocationUnavailable::Runtime)?;
                let mut base_environment = launch.environment;
                base_environment.extend(shared.clone());
                registry
                    .configure(HarnessBuildContext {
                        lane,
                        workspace: filesystem.workspace.clone(),
                        runtime_home: filesystem.runtime_home.clone(),
                        executable: launch.executable,
                        prefix_arguments: launch.arguments,
                        search_path: search_path.clone(),
                        base_environment,
                        host: HarnessHost::Contained {
                            process_pool,
                            chatgpt: config.direct_chatgpt.clone(),
                        },
                    })
                    .map_err(|_| CapsuleAllocationUnavailable::Runtime)
            })
            .collect()
    }
}
