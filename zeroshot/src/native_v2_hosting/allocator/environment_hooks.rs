use super::*;
use crate::native_v2_hosting::environment::{HookRequest, PendingTeardown};

pub(super) struct HookContext<'a> {
    pub state: &'a ProductionCapsuleState,
    pub process_pool: HostedProcessPool,
    pub phase: HookPhase,
}

impl ProductionCapsuleAllocator {
    pub(super) async fn run_environment_hook(
        &self,
        request: &CapsuleBuildRequest<'_>,
        filesystem: &CapsuleFilesystem,
        context: HookContext<'_>,
    ) -> Result<(), CapsuleAllocationUnavailable> {
        let Some(definition) = request.admitted.environment.as_ref() else {
            return Ok(());
        };
        let HookContext {
            state,
            process_pool: pool,
            phase,
        } = context;
        let identity = pool
            .identity(HostedProcessScope::Environment)
            .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        let home = environment::prepare_environment(
            &state.run_root,
            &filesystem.runtime_home,
            identity,
            phase,
        )?;
        let mut values = request
            .preparation
            .environment
            .preparation_values(definition)
            .await
            .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        values.extend(crate::native_v2_hosting::remote_proxy::environment(
            request.run_id,
        ));
        let redactions: Vec<String> = definition
            .connections
            .environment_names()
            .filter_map(|name| values.get(name.as_str()))
            .flat_map(|value| value.lines().map(str::to_owned))
            .collect();
        values.insert(
            "ZEROSHOT_TOOLS".to_owned(),
            environment::tools_directory(&state.run_root)
                .to_string_lossy()
                .into_owned(),
        );
        values.insert(
            "ZEROSHOT_RUN_ID".to_owned(),
            request
                .admitted
                .public_run_id
                .as_ref()
                .unwrap_or(request.run_id)
                .as_str()
                .to_owned(),
        );
        if matches!(phase, HookPhase::Startup)
            && let Some(files) = &self.config.workspace_files
            && !files
                .file_input_roots(&state.file_input_owner)
                .map_err(|_| CapsuleAllocationUnavailable::Runtime)?
                .is_empty()
        {
            values.insert(
                "ZEROSHOT_INPUTS".into(),
                files
                    .input_location(&state.file_input_owner)
                    .map_err(|_| CapsuleAllocationUnavailable::Runtime)?
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        values.insert(
            "PATH".to_owned(),
            environment::search_path(&state.run_root, &self.config.executable_search_path),
        );
        crate::native_v2_hosting::remote_proxy::add_cli(request.run_id, &mut values);
        values.insert("HOME".to_owned(), home.to_string_lossy().into_owned());
        values.insert("LANG".to_owned(), "C.UTF-8".to_owned());
        let (script, directory) = match phase {
            HookPhase::Setup => (definition.setup.as_deref(), state.run_root.as_path()),
            HookPhase::Startup => (
                definition.startup.as_deref(),
                filesystem.workspace.as_path(),
            ),
            // Cleanup runs teardown from the copy armed below, never from here.
            HookPhase::Teardown => (None, filesystem.workspace.as_path()),
        };
        if matches!(phase, HookPhase::Startup) && !request.admitted.context_sources.is_empty() {
            values.extend(super::context::process_environment(&state.run_root));
        }
        if let Some(teardown) =
            (definition.teardown.as_deref()).filter(|script| !script.trim().is_empty())
        {
            // Armed once preparation begins; startup replaces it with its own, complete values.
            let mut environment = values.clone();
            if matches!(phase, HookPhase::Setup) {
                let home = identity
                    .prepare_private_home(&filesystem.runtime_home)
                    .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
                environment.insert("HOME".to_owned(), home.to_string_lossy().into_owned());
            }
            state.environment.arm_teardown(PendingTeardown {
                script: teardown.to_owned(),
                directory: filesystem.workspace.clone(),
                identity,
                environment,
                progress: request.preparation.progress.clone(),
                redactions: redactions.clone(),
            });
        }
        state
            .environment
            .run(HookRequest {
                phase,
                script,
                directory,
                identity,
                environment: &values,
                progress: &request.preparation.progress,
                redactions: &redactions,
            })
            .await
    }
}

impl ProductionCapsuleState {
    /// Settles preparation and runs teardown before startup services stop, in the run root this
    /// allocation created or captured.
    pub(super) async fn teardown_environment(&self) -> Result<(), CapsuleCleanupUnavailable> {
        let current = self
            .run_root_identity
            .get()
            .is_some_and(|identity| identity.is_current(&self.run_root));
        self.environment.tear_down(current).await
    }
}
