//! The supervisor keeps checkout, publication and task credentials. The repair
//! agent is a new contained candidate with an isolated workspace and no delivery.
use super::super::*;
use crate::native_v2_request::handoff::{
    self, ReturnAuthority,
    hosted::{Containment, GitController, GitLaunchPort, GitLaunchRequest},
};
use crate::native_v2_request::launch::{LaunchError, RunLaunchController};
use crate::native_v2_delivery::validation::TrustedDeliveryValidator;
use crate::native_v2_hosting::ProductionHostingConfig;
use crate::native_v2_runner::NodeRunner;

pub(in crate::native_v2_hosting::allocator) struct FileContext<'a> {
    pub(in crate::native_v2_hosting::allocator) state: Arc<ProductionCapsuleState>,
    pub(in crate::native_v2_hosting::allocator) active_process_pool: HostedProcessPool,
    pub(in crate::native_v2_hosting::allocator) workspace: &'a Path,
    pub(in crate::native_v2_hosting::allocator) runner: Arc<dyn NodeRunner>,
}

impl ProductionCapsuleAllocator {
    // A registered runner's private successor id is not a Cloud assignment.
    // Installed hosts bind both callbacks to the currently assigned task.
    fn launch_owner<'a>(&self, run: &'a RunId, admitted: &'a AdmittedRun) -> &'a RunId {
        if self.config.registered_launches.is_some() {
            admitted.public_run_id.as_ref().unwrap_or(run)
        } else {
            run
        }
    }

    pub(super) fn git_port(&self, run: &RunId) -> Option<Arc<dyn GitLaunchPort>> {
        if let Some(factory) = &self.config.registered_launches {
            return Some(factory(run));
        }
        self.config.workspace_storage.as_ref()?.git_launch_port(run)
    }

    pub(in crate::native_v2_hosting::allocator) fn launch_controller(
        &self,
        run: &RunId,
    ) -> Option<Arc<dyn crate::native_v2_request::launch::RunLaunchController>> {
        if let Some(factory) = &self.config.registered_launches {
            return Some(factory(run));
        }
        self.config
            .workspace_storage
            .as_ref()?
            .launch_controller(run)
    }

    pub(in crate::native_v2_hosting::allocator) fn with_launch_files(
        &self,
        launch_controller: Option<Arc<dyn RunLaunchController>>,
        request: &CapsuleBuildRequest<'_>,
        FileContext {
            state,
            active_process_pool,
            workspace,
            runner,
        }: FileContext<'_>,
    ) -> Option<Arc<dyn RunLaunchController>> {
        let owner_id = self.launch_owner(request.run_id, request.admitted);
        let launch_controller = launch_controller.or_else(|| self.launch_controller(owner_id));
        launch_controller.map(|inner| {
            let Some(files) = self.config.workspace_files.clone() else {
                return inner;
            };

            let owner = state.file_input_owner.clone();
            let materializer = files.clone();
            Arc::new(crate::native_v2_files::launch::LaunchFiles {
                inner,
                files,
                workspace: workspace.to_owned(),
                run: owner_id.clone(),
                owner,
                schemas: crate::native_v2_files::launch::schemas(&request.admitted.graph.root),
                runner,
                materialize: Box::new(move || {
                    let roots = state
                        .materialize_inputs(
                            &materializer,
                            false,
                            workspace::FileInputPreparation {
                                process_pool: active_process_pool,
                                restored: false,
                            },
                        )
                        .map_err(|_| std::io::Error::other("handoff file preparation failed"))?;
                    crate::native_v2_files::WorkspaceFiles::canonical_input_roots(roots)
                }),
            }) as Arc<dyn crate::native_v2_request::launch::RunLaunchController>
        })
    }

    pub(in crate::native_v2_hosting::allocator) fn handoff_network(
        &self,
        run: &RunId,
    ) -> BTreeMap<String, String> {
        let mut network = self.config.forge_network.clone();
        network.extend(crate::native_v2_hosting::remote_proxy::environment(run));
        network
    }

    pub(in crate::native_v2_hosting::allocator) async fn handoff_return(
        &self,
        run: &RunId,
        admitted: &AdmittedRun,
        root: &Path,
    ) -> Result<Option<ReturnAuthority>, CapsuleAllocationUnavailable> {
        if admitted
            .source
            .as_ref()
            .is_none_or(|s| !s.branch.as_str().starts_with("zeroshot/visit-"))
            || !handoff::hosted::requires_child_grant(&admitted.graph.root)
        {
            return Ok(None);
        }
        let Some(port) = self.git_port(self.launch_owner(run, admitted)) else {
            return Ok(None);
        };
        let grant = port
            .exchange(&GitLaunchRequest::Child)
            .await
            .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        let Some(source) = grant.source else {
            // A checkout-only child keeps its ordinary independent delivery.
            return Ok(None);
        };
        let state = root.join("handoff-delivery");
        crate::execution::platform::ensure_private_directory(&state)
            .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        ReturnAuthority::granted(&state, admitted, source)
            .map(Some)
            .map_err(|_| CapsuleAllocationUnavailable::Runtime)
    }

    pub(in crate::native_v2_hosting::allocator) fn handoff_controller(
        &self,
        request: &CapsuleBuildRequest<'_>,
        pending: &PendingCapsule<'_>,
        (filesystem, validator): (&CapsuleFilesystem, Option<TrustedDeliveryValidator>),
    ) -> Option<Arc<dyn RunLaunchController>> {
        handoff::publishing_node(&request.admitted.graph.root, false)?;
        let owner = self.launch_owner(request.run_id, request.admitted);
        let port = self.git_port(owner)?;
        let inner = self.launch_controller(owner)?;
        let config = self.config.clone();
        let pool = pending.process_pool;
        let workspace = filesystem.workspace.clone();
        Some(Arc::new(GitController {
            attempt: request.run_id.clone(),
            inner,
            port,
            validator,
            admitted: request.admitted.clone(),
            environment: request.preparation.environment.clone(),
            workspace: workspace.clone(),
            storage: pending.state.run_root.join("handoffs"),
            git: self.config.git_program.clone(),
            network: self.handoff_network(request.run_id),
            token: request.github_token.map(str::to_owned),
            credentials: request.git_credentials.cloned(),
            containment: Some(Containment {
                identity: pending.git_identity,
                repair: Box::new(move |admitted, dir| {
                    contained_repair(&config, pool, admitted, dir)
                }),
                restore_writer: Box::new(move || {
                    transfer_retained_workspace_to_writer(&workspace, pool)
                        .map_err(|_| LaunchError::Unsupported)
                }),
            }),
        }))
    }
}

fn contained_repair(
    config: &ProductionHostingConfig,
    pool: HostedProcessPool,
    admitted: &AdmittedRun,
    workspace: &Path,
) -> Result<Arc<dyn NodeRunner>, String> {
    let root = workspace.parent().ok_or("missing isolated repair root")?;
    crate::native_v2_hosting::set_traversable_directory(root).map_err(|e| e.to_string())?;
    let filesystem = prepare_capsule_filesystem(CapsuleFilesystemSpec {
        workspace,
        runtime_home: &root.join("runtime"),
        process_pool: pool,
    })
    .map_err(|e| e.to_string())?;
    transfer_retained_workspace_to_writer(workspace, pool).map_err(|e| e.to_string())?;
    let lanes = ProductionCapsuleAllocator::contained_lanes(config, admitted, &filesystem, pool)
        .map_err(|e| e.to_string())?;
    let candidate = build_hosted_native_v2_candidate(
        admitted,
        NativeV2CandidateConfig {
            lanes,
            workspace: workspace.into(),
            delivery: None,
            comment_delivery: None,
            active_memory: None,
        },
        Default::default(),
    )
    .map_err(|e| e.to_string())?;
    Ok(Arc::new(candidate))
}
