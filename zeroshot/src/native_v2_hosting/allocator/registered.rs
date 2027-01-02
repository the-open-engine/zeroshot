//! A trusted, single-user runner uses the local process adapter in a managed
//! workspace. Controller claims, status, checkpoint lookup and restart recovery
//! use the same durable ledger and paths as a contained target.
use super::super::*;
use crate::native_v2_files::WorkspaceFiles;
use crate::native_v2_local::{self as local, LocalProcessCandidateRequest};
use crate::native_v2_portable_controller::EnvironmentHooks;

type Failure = CapsuleAllocationUnavailable;

pub(in crate::native_v2_hosting) struct NativeAllocator {
    host: ProductionCapsuleAllocator,
    active: Arc<Mutex<BTreeMap<RunId, Arc<NativeAttempt>>>>,
}

struct NativeAttempt {
    run_id: RunId,
    hooks: Option<Arc<EnvironmentHooks>>,
    config: Arc<ProductionHostingConfig>,
    owner: RunId,
    root: PathBuf,
    identity: WorkspaceIdentity,
    lost: watch::Sender<bool>,
    active: Weak<Mutex<BTreeMap<RunId, Arc<Self>>>>,
}

impl NativeAllocator {
    pub(in crate::native_v2_hosting) fn new(host: ProductionCapsuleAllocator) -> Self {
        Self {
            host,
            active: Arc::default(),
        }
    }

    async fn checkout(
        &self,
        request: &CapsuleAllocationRequest<'_>,
        paths: &CapsuleBuildPaths,
        environment: &BTreeMap<String, String>,
    ) -> Result<(), Failure> {
        let Some(source) = &request.admitted.source else {
            return Ok(());
        };
        let program = local::local_delivery_git(environment, &paths.workspace)
            .map_err(|_| Failure::SourceCheckout)?;
        let references = crate::native_v2_review::checkout_references(request.admitted)
            .map_err(|_| Failure::SourceCheckout)?;
        crate::native_v2_hosting::repository::install_native_repository(RepositoryInstall {
            git_program: &program,
            source: &self.host.repository_source(source),
            resolved: source,
            checkout_references: &references,
            workspace: &paths.workspace,
            process_pool: self.host.config.process_pool,
            github_token: checkout_token(request),
            git_credentials: request.git_credentials,
            private_directory: &paths.runtime_home,
            proxy: crate::native_v2_hosting::remote_proxy::environment(request.run_id),
        })
        .await
        .map_err(|error| {
            error.record_diagnostic(request.run_id, &self.host.operator_diagnostics);
            error.checkout_failure(source)
        })?;
        Ok(())
    }

    fn inputs(
        &self,
        request: &CapsuleAllocationRequest<'_>,
        workspace: &Path,
        owner: &RunId,
    ) -> std::io::Result<Option<PathBuf>> {
        let Some(files) = &self.host.config.workspace_files else {
            return Ok(None);
        };
        if owner != request.run_id {
            // A missing retained input is a failed recovery. Do not restore stale admission bytes.
            for path in files.file_input_roots(owner)? {
                crate::execution::platform::open_directory(&path)?;
            }
            return Ok(None);
        }
        if request.admitted.workspace.is_some() {
            files.materialize(request.run_id, workspace)?;
        }
        if files.materialize_file_inputs(owner, false)?.is_empty() {
            return Ok(None);
        }
        files.input_location(owner).map(Some)
    }

    async fn begin(
        &self,
        request: &CapsuleAllocationRequest<'_>,
        (paths, environment): (&CapsuleBuildPaths, &BTreeMap<String, String>),
        owner: &RunId,
    ) -> Result<Arc<NativeAttempt>, Failure> {
        let root = run_directory(&self.host.config.storage_root, request.run_id);
        let continuing = owner != request.run_id;
        prepare_directories(&root, paths, continuing).map_err(|_| Failure::Runtime)?;
        let inputs = self
            .inputs(request, &paths.workspace, owner)
            .map_err(|_| Failure::Runtime)?;
        let hooks = if !continuing && request.admitted.environment.is_some() {
            Some(EnvironmentHooks::registered(
                (&paths.workspace, &paths.runtime_home),
                environment,
                request,
                inputs.as_deref(),
            )?)
        } else {
            None
        };
        let attempt = Arc::new(NativeAttempt {
            run_id: request.run_id.clone(),
            hooks,
            config: self.host.config.clone(),
            owner: owner.clone(),
            identity: WorkspaceIdentity::capture(&root).map_err(|_| Failure::Runtime)?,
            root,
            lost: watch::channel(false).0,
            active: Arc::downgrade(&self.active),
        });
        self.active
            .lock()
            .await
            .insert(request.run_id.clone(), attempt.clone());
        Ok(attempt)
    }
}

fn checkout_token<'a>(request: &'a CapsuleAllocationRequest<'_>) -> Option<&'a str> {
    request
        .preparation
        .environment
        .github_checkout_token
        .as_deref()
        .or(request.github_token)
}

fn prepare_directories(
    root: &Path,
    paths: &CapsuleBuildPaths,
    continuing: bool,
) -> std::io::Result<()> {
    if continuing {
        crate::execution::platform::open_directory(root)?;
        crate::execution::platform::open_directory(&paths.workspace)?;
    } else {
        std::fs::create_dir(root)?;
    }
    for directory in [root, &paths.workspace, &paths.runtime_home] {
        crate::execution::platform::private_directory(directory)?;
    }
    Ok(())
}

// Recovery sidecars and the two-party atomic rename belong to the shared allocator.
// The registered process retains its original UID, even when that user is not root.
fn park(
    root: &Path,
    path: &Path,
    mut document: HostedRecoveryDocument,
    run: &RunId,
) -> Result<(), CapsuleCleanupUnavailable> {
    let workspace = root.join("workspace");
    for folder in [root, workspace.as_path()] {
        crate::execution::platform::open_directory(folder)
            .map_err(|_| CapsuleCleanupUnavailable)?;
        crate::execution::platform::private_directory(folder)
            .map_err(|_| CapsuleCleanupUnavailable)?;
    }
    remove_run_directory(&root.join("runtime"))?;
    document.run_id = Some(run.clone());
    document.delivery_run_id.get_or_insert_with(|| run.clone());
    document.recoverable = true;
    write_recovery(path, &document)
}

fn settle(
    config: &ProductionHostingConfig,
    run: &RunId,
    exit: RunRuntimeExit,
) -> Result<(), CapsuleCleanupUnavailable> {
    let root = run_directory(&config.storage_root, run);
    let path = recovery_path(&config.storage_root, run);
    let mut document = read_recovery(&path).unwrap_or_default();
    if document.successor_run_id.is_some() {
        // A late cleanup of an ancestor cannot release the active successor's inputs.
        return Ok(());
    }
    if exit == RunRuntimeExit::Suspended {
        return park(&root, &path, document, run);
    }
    if let Some(files) = &config.workspace_files {
        let owner = document.delivery_run_id.as_ref().unwrap_or(run);
        crate::native_v2_files::registered::clear_staging(files, Some(owner))
            .map_err(|_| CapsuleCleanupUnavailable)?;
        files
            .release(owner)
            .map_err(|_| CapsuleCleanupUnavailable)?;
        files
            .release_file_inputs(owner)
            .map_err(|_| CapsuleCleanupUnavailable)?;
    }
    remove_run_directory(&root)?;
    if document.recoverable {
        document.recoverable = false;
        write_recovery(&path, &document)?;
    }
    Ok(())
}

#[async_trait]
impl CapsuleCleanup for NativeAttempt {
    async fn destroy_or_confirm_absent(
        &self,
        exit: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        if let Some(hooks) = &self.hooks {
            hooks.cleanup().await?;
        }
        let active = self.active.upgrade().ok_or(CapsuleCleanupUnavailable)?;
        let mut guard = active.lock().await;
        if guard.contains_key(&self.run_id) {
            if !self.identity.is_current(&self.root) {
                return Err(CapsuleCleanupUnavailable);
            }
            settle(&self.config, &self.run_id, exit)?;
            guard.remove(&self.run_id);
        }
        crate::native_v2_hosting::remote_proxy::finish(&self.run_id);
        Ok(CapsuleDestroyed::confirmed())
    }
}

#[async_trait]
impl CapsuleAllocator for NativeAllocator {
    fn supports_environment_teardown(&self) -> bool {
        cfg!(any(target_os = "linux", target_os = "macos"))
    }

    async fn claim_controller(
        &self,
        run_id: &RunId,
    ) -> Result<Arc<dyn ExclusiveControllerClaim>, ControllerClaimUnavailable> {
        self.host.claim_controller(run_id).await
    }

    fn suspension_policy(&self) -> Option<crate::native_v2_wait::WaitPolicy> {
        self.host.suspension_policy()
    }

    fn retains_suspended_ledger(&self) -> bool {
        true
    }

    fn preflight_resume_mcp(
        &self,
        successor: &RunId,
        admitted: &AdmittedRun,
    ) -> Result<(), String> {
        self.host.preflight_resume_mcp(successor, admitted)
    }

    async fn allocate(
        &self,
        request: CapsuleAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, Failure> {
        let run = request.run_id;
        let _turn = self.host.allocation_turns.lock(run).await;
        if !self.host.allocated.lock().await.insert(run.clone()) {
            return Err(Failure::Runtime);
        }
        self.build(request, run, None).await
    }

    async fn reserve_retained_workspace(
        &self,
        request: crate::native_v2_platform::RetainedWorkspaceReservation<'_>,
    ) -> Result<(), RetainedAllocationUnavailable> {
        check_continuation(request.selection, request.restore_workspace)?;
        self.host.reserve_retained_workspace(request).await
    }

    async fn allocate_from_retained(
        &self,
        request: RetainedAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, RetainedAllocationUnavailable> {
        check_continuation(&request.selection, request.restore_workspace)?;
        let run = request.run_id;
        let source = request.source_run_id;
        self.host
            .validate_retained_selection(source, (&request.selection, false))?;
        self.host
            .validate_pending_restore(run, (&request.selection, false))?;
        let paths = RetainedAllocationPaths::new(&self.host.config.storage_root, source, run);
        let (owner, _turn) = self
            .host
            .begin_retained_allocation(source, run, &paths)
            .await?;
        self.host.allocated.lock().await.insert(run.clone());
        let next = CapsuleAllocationRequest {
            run_id: run,
            admitted: request.admitted,
            github_token: request.github_token,
            git_credentials: request.git_credentials,
            commit_identity: request.commit_identity,
            commit_co_author: request.commit_co_author,
            preparation: request.preparation,
        };
        match self.build(next, &owner, Some(source)).await {
            Ok(capsule) => Ok(capsule),
            Err(error) => {
                self.destroy_native(run, RunRuntimeExit::Suspended)
                    .await
                    .map_err(RetainedAllocationUnavailable::CleanupUnconfirmed)?;
                Err(RetainedAllocationUnavailable::Settled(error))
            }
        }
    }

    async fn workspace_recovery(
        &self,
        run_id: &RunId,
    ) -> openengine_cluster_protocol::WorkspaceRecovery {
        self.host.workspace_recovery(run_id).await
    }

    async fn committed_recovery(
        &self,
        run_id: &RunId,
    ) -> openengine_cluster_protocol::WorkspaceRecovery {
        self.host.committed_recovery(run_id).await
    }

    async fn discard_workspace(&self, run_id: &RunId) -> Result<bool, CapsuleCleanupUnavailable> {
        self.host.discard_workspace(run_id).await
    }

    async fn retain_delivery_state(
        &self,
        run_id: &RunId,
        state: &crate::native_v2_contract::DeliveryCheckpoint,
    ) -> Result<(), CheckpointError> {
        self.host.retain_delivery_state(run_id, state).await
    }

    async fn recover_parked_checkpoints(
        &self,
        stored: &crate::v2_run_ledger::StoredRun,
    ) -> Result<Option<crate::native_v2_platform::RecoveredBranchCheckpoints>, Failure> {
        let run = &stored.snapshot.run_id;
        self.destroy_or_confirm_absent(run, RunRuntimeExit::Suspended)
            .await
            .map_err(|_| Failure::Runtime)?;
        let owner = read_recovery(&recovery_path(&self.host.config.storage_root, run))
            .and_then(|document| document.delivery_run_id)
            .ok_or(Failure::Runtime)?;
        let checkpoints = self.store((run, &stored.admitted), (&owner, None), Vec::new())?;
        Ok(Some(
            crate::native_v2_platform::RecoveredBranchCheckpoints {
                checkpoints,
                workspace_claim: None,
            },
        ))
    }

    async fn destroy_or_confirm_absent(
        &self,
        run_id: &RunId,
        exit: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        let _turn = self.host.allocation_turns.lock(run_id).await;
        self.destroy_native(run_id, exit).await
    }

    async fn checkpoints(
        &self,
        params: RunCheckpointsParams,
    ) -> Result<RunCheckpointsResult, CheckpointError> {
        self.host.checkpoints(params).await
    }

    async fn surviving_checkpoints(
        &self,
        timeline: &crate::native_v2_observability::history::timeline::RunHistoryTimeline,
        params: RunCheckpointsParams,
    ) -> Result<RunCheckpointsResult, CheckpointError> {
        self.host.surviving_checkpoints(timeline, params).await
    }
}

fn check_continuation(
    selection: &CheckpointRestoreSelection,
    restore_workspace: bool,
) -> Result<(), Failure> {
    if restore_workspace || !matches!(selection, CheckpointRestoreSelection::Continue) {
        return Err(Failure::Runtime);
    }
    Ok(())
}

impl NativeAllocator {
    async fn destroy_native(
        &self,
        run_id: &RunId,
        exit: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        let attempt = self.active.lock().await.get(run_id).cloned();
        if let Some(attempt) = attempt {
            return attempt.destroy_or_confirm_absent(exit).await;
        }
        settle(&self.host.config, run_id, exit)?;
        crate::native_v2_hosting::remote_proxy::finish(run_id);
        Ok(CapsuleDestroyed::confirmed())
    }

    async fn build(
        &self,
        request: CapsuleAllocationRequest<'_>,
        owner: &RunId,
        predecessor: Option<&RunId>,
    ) -> Result<AllocatedCapsule, Failure> {
        let root = &self.host.config.storage_root;
        let paths = CapsuleBuildPaths::new(root, request.run_id);
        let invoking = std::env::current_dir().map_err(|_| Failure::Runtime)?;
        let mut environment =
            local::capture_local_native_environment(&invoking).map_err(|_| Failure::Runtime)?;
        environment.extend(crate::native_v2_hosting::remote_proxy::environment(
            request.run_id,
        ));
        let attempt = self.begin(&request, (&paths, &environment), owner).await?;
        local::check_lane_versions(
            &request.admitted.runtime,
            &environment,
            &paths.workspace,
            None,
        )
        .await
        .map_err(|_| Failure::Runtime)?;
        if predecessor.is_none() {
            self.checkout(&request, &paths, &environment).await?;
        }
        let loss = attempt.lost.subscribe();
        if let Some(hooks) = &attempt.hooks {
            hooks.prepare(&request, loss.clone()).await?;
        }
        let runner = self
            .runner(&request, &attempt, (&paths, &environment))
            .await?;
        let mut capsule = AllocatedCapsule::new(runner, loss, attempt.clone());
        self.bind_launches(&request, (&paths, &attempt, environment), &mut capsule)?;
        capsule.checkpoints = Some(
            self.checkpoints_for(&request, &attempt.owner, predecessor)
                .await?,
        );
        Ok(capsule)
    }

    async fn runner(
        &self,
        request: &CapsuleAllocationRequest<'_>,
        attempt: &NativeAttempt,
        (paths, environment): (&CapsuleBuildPaths, &BTreeMap<String, String>),
    ) -> Result<Arc<dyn crate::native_v2_runner::NodeRunner>, Failure> {
        let runner = local::build_attributed_process_candidate(
            LocalProcessCandidateRequest {
                admitted: request.admitted,
                delivery_run_id: attempt.owner.clone(),
                delivery_receipt: None,
                adopt_existing_delivery: attempt.owner != attempt.run_id,
                workspace: &paths.workspace,
                local_branch: None,
                storage: &attempt.root,
                memory_storage: self.host.config.memory_storage.as_deref(),
                github_token: request.github_token.map(str::to_owned),
                github_token_file: None,
                delivery_validator: None,
                git_credentials: request.git_credentials.cloned(),
                native_environment: environment,
            },
            local::DeliveryContext {
                handoff_return: self
                    .host
                    .handoff_return(request.run_id, request.admitted, &attempt.root)
                    .await?,
                author: request.commit_identity.cloned(),
                co_author: request.commit_co_author.cloned(),
            },
            Some(self.host.mcp_inventory(request.run_id, request.admitted)?),
        )
        .map_err(|_| Failure::Runtime)?;
        if let Some(files) = &self.host.config.workspace_files {
            runner.replace_file_inputs(
                files
                    .file_input_authority_roots(&attempt.owner)
                    .map_err(|_| Failure::Runtime)?,
            );
        }
        Ok(runner)
    }

    fn bind_launches(
        &self,
        request: &CapsuleAllocationRequest<'_>,
        (paths, attempt, environment): (
            &CapsuleBuildPaths,
            &NativeAttempt,
            BTreeMap<String, String>,
        ),
        capsule: &mut AllocatedCapsule,
    ) -> Result<(), Failure> {
        let public = request
            .admitted
            .public_run_id
            .as_ref()
            .unwrap_or(request.run_id);

        if let Some(mut inner) = self.host.launch_controller(public) {
            use crate::native_v2_files::launch::{LaunchFiles, RegisteredPublisher};
            use crate::native_v2_request::handoff::{hosted::GitController, publishing_node};
            if publishing_node(&request.admitted.graph.root, false).is_some() {
                inner = Arc::new(GitController {
                    attempt: request.run_id.clone(),
                    inner,
                    port: self.host.git_port(public).ok_or(Failure::Runtime)?,
                    admitted: request.admitted.clone(),
                    environment: request.preparation.environment.clone(),
                    workspace: paths.workspace.clone(),
                    storage: attempt.root.join("handoffs"),
                    git: local::local_delivery_git(&environment, &paths.workspace)
                        .map_err(|_| Failure::Runtime)?,
                    network: environment,
                    token: request.github_token.map(str::to_owned),
                    credentials: request.git_credentials.cloned(),
                    validator: None,
                    containment: None,
                });
            }
            let Some(files) = self.host.config.workspace_files.clone() else {
                capsule.launch_controller = Some(inner);
                return Ok(());
            };
            if let Some(publisher) = self.host.config.file_publisher(&paths.workspace) {
                capsule.file_publisher = Some(Arc::new(RegisteredPublisher {
                    publisher,
                    controller: inner.clone(),
                    files: files.clone(),
                }));
            }
            let owner = attempt.owner.clone();
            capsule.launch_controller = Some(Arc::new(LaunchFiles {
                inner,
                files: files.clone(),
                workspace: paths.workspace.clone(),
                owner: owner.clone(),
                run: public.clone(),
                schemas: crate::native_v2_files::launch::schemas(&request.admitted.graph.root),
                runner: capsule.runner.clone(),
                materialize: Box::new(move || {
                    let roots = files.materialize_file_inputs(&owner, false)?;
                    WorkspaceFiles::canonical_input_roots(roots)
                }),
            }));
        }
        Ok(())
    }

    async fn checkpoints_for(
        &self,
        request: &CapsuleAllocationRequest<'_>,
        owner: &RunId,
        predecessor: Option<&RunId>,
    ) -> Result<Arc<dyn RunCheckpointStore>, Failure> {
        let secrets = workspace::checkpoint_redactions(
            &request.preparation,
            checkout_token(request),
            request.git_credentials,
        );
        let store = self.store(
            (request.run_id, request.admitted),
            (owner, predecessor),
            secrets,
        )?;
        if predecessor.is_none() && request.admitted.runtime.workspace_checkpoints {
            store
                .prepared_root(request.admitted)
                .await
                .map_err(|_| Failure::Runtime)?;
        }
        Ok(store)
    }

    fn store(
        &self,
        (run, admitted): (&RunId, &AdmittedRun),
        (owner, predecessor): (&RunId, Option<&RunId>),
        redactions: Vec<String>,
    ) -> Result<Arc<dyn RunCheckpointStore>, Failure> {
        let root = &self.host.config.storage_root;
        let directory = checkpoint_directory(root, run);
        let fallback = checkpoint_directory(root, predecessor.unwrap_or(run));
        let inputs = self
            .host
            .config
            .workspace_files
            .as_ref()
            .map(|files| {
                files.checkpoint_input_roots(
                    owner,
                    crate::native_v2_request::needs_live_file_inputs(&admitted.graph.root, false),
                )
            })
            .transpose()
            .map_err(|_| Failure::Runtime)?
            .unwrap_or_default();
        let conversations = predecessor
            .map(|_| {
                checkpoints::successor_conversations(
                    CheckpointRestore {
                        restore_workspace: false,
                        directory: fallback.clone(),
                        selection: CheckpointRestoreSelection::Continue,
                    },
                    &directory,
                )
            })
            .transpose()
            .map_err(|_| Failure::Runtime)?;
        super::local_checkpoint_store(
            admitted.runtime.workspace_checkpoints,
            checkpoints::ResticCheckpointStoreRequest {
                directory,
                repository: checkpoint_repository(root, owner),
                workspace: CapsuleBuildPaths::new(root, run).workspace,
                writers: crate::native_v2_admission::writer_nodes(admitted),
            },
            &fallback,
            |store| {
                store
                    .with_file_inputs(inputs)
                    .with_redactions(redactions)
                    .with_conversation_restore(conversations)
            },
        )
    }
}
