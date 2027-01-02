//! A trusted, single-user runner uses the local process adapter in a fresh managed
//! workspace. Controller claims, status, checkpoint lookup and restart recovery
//! use the same durable ledger and paths as a contained target.
use super::super::*;
use crate::native_v2_files::{WorkspaceFiles, inputs, publication::FilePublication};
use crate::native_v2_local::{self as local, LocalProcessCandidateRequest};
use crate::native_v2_portable_controller::{ControllerLease, EnvironmentHooks};
#[cfg(target_os = "linux")]
use crate::execution::process::tree_supervisor::WorkspaceLease;

type Failure = CapsuleAllocationUnavailable;

pub(in crate::native_v2_hosting) struct NativeAllocator {
    host: ProductionCapsuleAllocator,
    active: Arc<Mutex<BTreeMap<RunId, Arc<NativeAttempt>>>>,
}

struct NativeAttempt {
    run_id: RunId,
    owner: RunId,
    storage: PathBuf,
    workspace_lease: Arc<ControllerLease>,
    #[cfg(target_os = "linux")]
    processes: ProcessLease,
    hooks: Option<Arc<EnvironmentHooks>>,
    files: Option<WorkspaceFiles>,
    input_roots: Vec<PathBuf>,
    root: PathBuf,
    identity: WorkspaceIdentity,
    lost: watch::Sender<bool>,
    active: Weak<Mutex<BTreeMap<RunId, Arc<Self>>>>,
}

// A controller lease is explicitly unlocked on drop, including any inherited
// copies. This second lock closes only with the last supervisor. It also lets
// an active controller confirm cancellation before deleting a checkout.
#[cfg(target_os = "linux")]
struct ProcessLease {
    registration: Mutex<Option<WorkspaceLease>>,
    path: PathBuf,
    identity: crate::execution::platform::FileIdentity,
}

#[cfg(target_os = "linux")]
impl ProcessLease {
    fn retain(paths: &CapsuleBuildPaths) -> std::io::Result<Self> {
        use crate::execution::platform::{FileAccess, file_identity, private_file};
        let path = paths.runtime_home.join("processes.lock");
        let file = private_file(&path, FileAccess::ReadWrite)?;
        file.try_lock_exclusive()?;
        Ok(Self {
            registration: Mutex::new(Some(WorkspaceLease::retain(&file, &paths.workspace)?)),
            path,
            identity: file_identity(&file)?,
        })
    }

    async fn wait_for_cleanup(&self) -> Result<(), CapsuleCleanupUnavailable> {
        use crate::native_v2_portable_controller::ControllerLeaseError;
        self.registration.lock().await.take();
        let deadline = tokio::time::Instant::now()
            + crate::execution::process::CONTAINED_PROCESS_CLEANUP_BUDGET;
        loop {
            match ControllerLease::acquire_existing(&self.path, self.identity) {
                Ok(_) => return Ok(()),
                Err(ControllerLeaseError::Held) if tokio::time::Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(_) => return Err(CapsuleCleanupUnavailable),
            }
        }
    }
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

    async fn begin(
        &self,
        request: &CapsuleAllocationRequest<'_>,
        paths: &CapsuleBuildPaths,
        (environment, owner): (&BTreeMap<String, String>, &RunId),
    ) -> Result<Arc<NativeAttempt>, Failure> {
        let root = run_directory(&self.host.config.storage_root, request.run_id);
        let fresh = owner == request.run_id;
        if fresh {
            std::fs::create_dir(&root).map_err(|_| Failure::Runtime)?;
        }
        for directory in [&root, &paths.workspace, &paths.runtime_home] {
            crate::execution::platform::private_directory(directory)
                .map_err(|_| Failure::Runtime)?;
        }
        // Every native subprocess, including a hook-free script or checkout, must hold
        // the same lease until the process tree has stopped. Keep the pre-existing path
        // so a replacement runner also observes a lease held by an older hook process.
        let workspace_lease = Arc::new(
            ControllerLease::acquire_workspace_for_run(
                &paths.runtime_home.join("environment.lock"),
                &paths.workspace,
                request.run_id,
            )
            .map_err(|_| Failure::Runtime)?,
        );
        #[cfg(target_os = "linux")]
        let processes = ProcessLease::retain(paths).map_err(|_| Failure::Runtime)?;
        let files = self.host.config.workspace_files.as_ref();
        let mut input_roots = Vec::new();
        let mut inputs = None;
        if let Some(files) = files {
            if fresh && request.admitted.workspace.is_some() {
                files
                    .materialize(request.run_id, &paths.workspace)
                    .map_err(|_| Failure::Runtime)?;
            }
            input_roots = files
                .materialize_file_inputs(owner, false)
                .map_err(|_| Failure::Runtime)?;
            if !input_roots.is_empty() {
                inputs = Some(files.input_location(owner).map_err(|_| Failure::Runtime)?);
            }
        }
        let hooks = if request.admitted.environment.is_some() {
            Some(EnvironmentHooks::registered(
                (
                    &paths.workspace,
                    &paths.runtime_home,
                    workspace_lease.clone(),
                ),
                environment,
                request,
                inputs.as_deref(),
            )?)
        } else {
            None
        };
        let attempt = Arc::new(NativeAttempt {
            run_id: request.run_id.clone(),
            owner: owner.clone(),
            storage: self.host.config.storage_root.clone(),
            workspace_lease,
            #[cfg(target_os = "linux")]
            processes,
            hooks,
            files: files.cloned(),
            input_roots,
            identity: WorkspaceIdentity::capture(&root).map_err(|_| Failure::Runtime)?,
            root,
            lost: watch::channel(false).0,
            active: Arc::downgrade(&self.active),
        });
        let mut active = self.active.lock().await;
        let std::collections::btree_map::Entry::Vacant(entry) =
            active.entry(request.run_id.clone())
        else {
            return Err(Failure::Runtime);
        };
        entry.insert(attempt.clone());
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

// File inputs belong to the entire retained lineage, including all its answer pins.
fn release_files(
    files: Option<&WorkspaceFiles>,
    run: &RunId,
) -> Result<(), CapsuleCleanupUnavailable> {
    if let Some(files) = files {
        crate::native_v2_files::registered::clear_staging(files, Some(run))
            .map_err(|_| CapsuleCleanupUnavailable)?;
        files.release(run).map_err(|_| CapsuleCleanupUnavailable)?;
        files
            .release_file_inputs(run)
            .map_err(|_| CapsuleCleanupUnavailable)?;
    }
    Ok(())
}

fn park_workspace(
    storage: &Path,
    run: &RunId,
    owner: &RunId,
) -> Result<(), CapsuleCleanupUnavailable> {
    // Preserve only the workspace and its pinned inputs. The next attempt gets fresh
    // credentials and an independent runtime home.
    remove_run_directory(&run_directory(storage, run).join("runtime"))?;
    let path = recovery_path(storage, run);
    let mut document = read_recovery(&path).unwrap_or_default();
    document.run_id = Some(run.clone());
    document.delivery_run_id = Some(owner.clone());
    document.recoverable = true;
    write_recovery(&path, &document)
}

/// A restarted controller has no in-memory attempt. Fence any prior process tree before
/// deleting or transferring the workspace and the lineage's input pins.
fn reclaim_lease(root: &Path) -> Result<Option<ControllerLease>, CapsuleCleanupUnavailable> {
    for path in [root.to_owned(), root.join("runtime")] {
        match std::fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_dir() => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            _ => return Err(CapsuleCleanupUnavailable),
        }
    }
    let owner = ControllerLease::acquire(root.join("runtime/environment.lock"))
        .map_err(|_| CapsuleCleanupUnavailable)?;
    #[cfg(target_os = "linux")]
    ControllerLease::acquire(root.join("runtime/processes.lock"))
        .map_err(|_| CapsuleCleanupUnavailable)?;
    Ok(Some(owner))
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
        #[cfg(target_os = "linux")]
        if active.lock().await.contains_key(&self.run_id) {
            // A stopped helper in one slot must never block the other slots' map.
            self.processes.wait_for_cleanup().await?;
        }
        let mut guard = active.lock().await;
        if let Some(current) = guard.get(&self.run_id) {
            if !std::ptr::eq(current.as_ref(), self)
                || !self.identity.is_current(&self.root)
                || !self.workspace_lease.is_intact()
            {
                return Err(CapsuleCleanupUnavailable);
            }
            if exit == RunRuntimeExit::Suspended {
                park_workspace(&self.storage, &self.run_id, &self.owner)?;
            } else {
                release_files(self.files.as_ref(), &self.owner)?;
                remove_run_directory(&self.root)?;
            }
            guard.remove(&self.run_id);
        }
        crate::native_v2_hosting::remote_proxy::finish(&self.run_id);
        Ok(CapsuleDestroyed::confirmed())
    }
}

#[async_trait]
impl CapsuleAllocator for NativeAllocator {
    async fn recover_file_publication(
        &self,
        stored: &crate::v2_run_ledger::StoredRun,
        request: &FilePublication,
    ) -> Result<Option<crate::native_v2_platform::RecoveredFilePublication>, Failure> {
        self.host
            .recover_committed_file_publication(stored, request)
            .await
    }

    async fn accept_answer_files(
        &self,
        request: inputs::InputAdmission<'_>,
    ) -> Result<inputs::FrozenFileInputs, String> {
        self.host.accept_request_files(request)
    }

    async fn materialize_answer_files(&self, run_id: &RunId) -> Result<Vec<PathBuf>, String> {
        let active = self.active.lock().await;
        let attempt = active.get(run_id).ok_or("run is no longer active")?;
        let files = attempt
            .files
            .as_ref()
            .ok_or("host does not enable file inputs")?;
        files
            .materialize_file_inputs(&attempt.owner, false)
            .map_err(|e| e.to_string())
    }

    async fn release_unadmitted_answer(&self, claim: &inputs::FileInputClaim) {
        self.host.release_refused_answer(claim);
    }

    fn supports_environment_teardown(&self) -> bool {
        cfg!(any(target_os = "linux", target_os = "macos"))
    }

    async fn claim_controller(
        &self,
        run_id: &RunId,
    ) -> Result<Arc<dyn ExclusiveControllerClaim>, ControllerClaimUnavailable> {
        self.host.claim_controller(run_id).await
    }

    fn registered_workflows(&self) -> bool {
        true
    }
    fn supports_request_ask(&self) -> bool {
        true
    }
    fn retains_suspended_ledger(&self) -> bool {
        true
    }

    fn suspension_policy(&self) -> Option<crate::native_v2_wait::WaitPolicy> {
        self.host.suspension_policy()
    }

    async fn allocate(
        &self,
        request: CapsuleAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, Failure> {
        self.allocate_native(request, None).await
    }

    async fn reserve_retained_workspace(
        &self,
        request: crate::native_v2_platform::RetainedWorkspaceReservation<'_>,
    ) -> Result<(), RetainedAllocationUnavailable> {
        if !matches!(request.selection, CheckpointRestoreSelection::Continue)
            || request.restore_workspace
        {
            return Err(Failure::Runtime.into());
        }
        self.host.reserve_retained_workspace(request).await
    }

    async fn allocate_from_retained(
        &self,
        request: RetainedAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, RetainedAllocationUnavailable> {
        let RetainedAllocationRequest {
            source_run_id,
            run_id,
            admitted,
            github_token,
            git_credentials,
            commit_identity,
            commit_co_author,
            preparation,
            ..
        } = request;
        let paths =
            RetainedAllocationPaths::new(&self.host.config.storage_root, source_run_id, run_id);
        let (owner, _turn) = self
            .host
            .begin_retained_allocation(source_run_id, run_id, &paths)
            .await?;
        self.allocate_native(
            CapsuleAllocationRequest {
                run_id,
                admitted,
                github_token,
                git_credentials,
                commit_identity,
                commit_co_author,
                preparation,
            },
            Some((source_run_id, &owner)),
        )
        .await
        .map_err(Into::into)
    }

    async fn workspace_recovery(
        &self,
        id: &RunId,
    ) -> openengine_cluster_protocol::WorkspaceRecovery {
        self.host.workspace_recovery(id).await
    }

    async fn committed_recovery(
        &self,
        id: &RunId,
    ) -> openengine_cluster_protocol::WorkspaceRecovery {
        self.host.committed_recovery(id).await
    }

    async fn retain_delivery_state(
        &self,
        id: &RunId,
        state: &crate::native_v2_contract::DeliveryCheckpoint,
    ) -> Result<(), CheckpointError> {
        self.host.retain_delivery_state(id, state).await
    }

    async fn discard_workspace(&self, id: &RunId) -> Result<bool, CapsuleCleanupUnavailable> {
        self.host.discard_workspace(id).await
    }
    async fn destroy_or_confirm_absent(
        &self,
        run_id: &RunId,
        exit: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        let attempt = self.active.lock().await.get(run_id).cloned();
        if let Some(attempt) = attempt {
            return attempt.destroy_or_confirm_absent(exit).await;
        }
        let storage = &self.host.config.storage_root;
        let root = run_directory(storage, run_id);
        let _lease = reclaim_lease(&root)?;
        let owner = read_recovery(&recovery_path(storage, run_id))
            .filter(|doc| doc.run_id.as_ref() == Some(run_id) && doc.successor_run_id.is_none())
            .and_then(|doc| doc.delivery_run_id)
            .unwrap_or_else(|| run_id.clone());
        if exit == RunRuntimeExit::Suspended {
            park_workspace(storage, run_id, &owner)?;
        } else {
            remove_run_directory(&root)?;
            release_files(self.host.config.workspace_files.as_ref(), &owner)?;
        }
        crate::native_v2_hosting::remote_proxy::finish(run_id);
        Ok(CapsuleDestroyed::confirmed())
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

impl NativeAllocator {
    async fn allocate_native(
        &self,
        request: CapsuleAllocationRequest<'_>,
        lineage: Option<(&RunId, &RunId)>,
    ) -> Result<AllocatedCapsule, Failure> {
        let root = &self.host.config.storage_root;
        let paths = CapsuleBuildPaths::new(root, request.run_id);
        let invoking = std::env::current_dir().map_err(|_| Failure::Runtime)?;
        let mut environment =
            local::capture_local_native_environment(&invoking).map_err(|_| Failure::Runtime)?;
        environment.extend(crate::native_v2_hosting::remote_proxy::environment(
            request.run_id,
        ));
        let owner = lineage.map_or(request.run_id, |(_, owner)| owner);
        let attempt = self.begin(&request, &paths, (&environment, owner)).await?;
        local::check_lane_versions(
            &request.admitted.runtime,
            &environment,
            &paths.workspace,
            None,
        )
        .await
        .map_err(|_| Failure::Runtime)?;
        if lineage.is_none() {
            self.checkout(&request, &paths, &environment).await?;
        }
        let loss = attempt.lost.subscribe();
        if let Some(hooks) = &attempt.hooks {
            hooks.prepare(&request, loss.clone()).await?;
        }
        let runner = local::build_attributed_process_candidate(
            LocalProcessCandidateRequest {
                admitted: request.admitted,
                delivery_run_id: owner.clone(),
                delivery_receipt: None,
                adopt_existing_delivery: lineage.is_some(),
                workspace: &paths.workspace,
                local_branch: None,
                storage: &attempt.root,
                memory_storage: self.host.config.memory_storage.as_deref(),
                github_token: request.github_token.map(str::to_owned),
                github_token_file: None,
                delivery_validator: None,
                git_credentials: request.git_credentials.cloned(),
                native_environment: &environment,
            },
            local::DeliveryAttribution {
                author: request.commit_identity.cloned(),
                co_author: request.commit_co_author.cloned(),
            },
            Some(self.host.mcp_inventory(request.run_id, request.admitted)?),
        )
        .map_err(|_| Failure::Runtime)?;
        let mut capsule = AllocatedCapsule::new(runner, loss, attempt.clone());
        capsule.file_publisher = self.host.config.file_publisher(&paths.workspace);
        if request.admitted.runtime.workspace_checkpoints {
            let fallback = lineage.map(|(source, _)| checkpoint_directory(root, source));
            let store = ResticCheckpointStore::new_with_fallback(
                checkpoints::ResticCheckpointStoreRequest {
                    directory: checkpoint_directory(root, request.run_id),
                    repository: checkpoint_repository(root, owner),
                    workspace: paths.workspace,
                    writers: crate::native_v2_admission::writer_nodes(request.admitted),
                },
                fallback.as_deref(),
            )
            .map_err(|_| Failure::Runtime)?
            .with_file_inputs(if let Some(files) = &attempt.files {
                files
                    .checkpoint_input_roots(
                        owner,
                        crate::native_v2_request::needs_live_file_inputs(
                            &request.admitted.graph.root,
                            true,
                        ),
                    )
                    .map_err(|_| Failure::Runtime)?
            } else {
                attempt.input_roots.clone()
            })
            .with_redactions(workspace::checkpoint_redactions(
                &request.preparation,
                checkout_token(&request),
                request.git_credentials,
            ));
            if lineage.is_none() {
                store
                    .prepared_root(request.admitted)
                    .await
                    .map_err(|_| Failure::Runtime)?;
            }
            capsule.checkpoints = Some(Arc::new(store));
        }
        Ok(capsule)
    }
}

#[cfg(test)]
#[path = "registered_tests.rs"]
mod tests;
