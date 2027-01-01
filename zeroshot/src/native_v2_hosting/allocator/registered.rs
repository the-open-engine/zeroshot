//! A trusted, single-user runner uses the local process adapter in a fresh managed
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
    files: Option<WorkspaceFiles>,
    input_roots: Vec<PathBuf>,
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

    async fn begin(
        &self,
        request: &CapsuleAllocationRequest<'_>,
        paths: &CapsuleBuildPaths,
        environment: &BTreeMap<String, String>,
    ) -> Result<Arc<NativeAttempt>, Failure> {
        let root = run_directory(&self.host.config.storage_root, request.run_id);
        std::fs::create_dir(&root).map_err(|_| Failure::Runtime)?;
        for directory in [&root, &paths.workspace, &paths.runtime_home] {
            crate::execution::platform::private_directory(directory)
                .map_err(|_| Failure::Runtime)?;
        }
        let files = self.host.config.workspace_files.as_ref();
        let mut input_roots = Vec::new();
        let mut inputs = None;
        if let Some(files) = files {
            if request.admitted.workspace.is_some() {
                files
                    .materialize(request.run_id, &paths.workspace)
                    .map_err(|_| Failure::Runtime)?;
            }
            input_roots = files
                .materialize_file_inputs(request.run_id, false)
                .map_err(|_| Failure::Runtime)?;
            if !input_roots.is_empty() {
                inputs = Some(
                    files
                        .input_location(request.run_id)
                        .map_err(|_| Failure::Runtime)?,
                );
            }
        }
        let hooks = if request.admitted.environment.is_some() {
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
            files: files.cloned(),
            input_roots,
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

// A registered runner owns just this attempt. Its snapshots contain their own
// file roots, so the live input pins can be released after teardown on any exit.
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

#[async_trait]
impl CapsuleCleanup for NativeAttempt {
    async fn destroy_or_confirm_absent(
        &self,
        _exit: RunRuntimeExit,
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
            release_files(self.files.as_ref(), &self.run_id)?;
            remove_run_directory(&self.root)?;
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

    async fn allocate(
        &self,
        request: CapsuleAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, Failure> {
        let root = &self.host.config.storage_root;
        let paths = CapsuleBuildPaths::new(root, request.run_id);
        let invoking = std::env::current_dir().map_err(|_| Failure::Runtime)?;
        let mut environment = local::capture_registered_native_environment(&invoking)
            .map_err(|_| Failure::Runtime)?;
        environment.extend(crate::native_v2_hosting::remote_proxy::environment(
            request.run_id,
        ));
        let attempt = self.begin(&request, &paths, &environment).await?;
        local::check_lane_versions(
            &request.admitted.runtime,
            &environment,
            &paths.workspace,
            None,
        )
        .await
        .map_err(|_| Failure::Runtime)?;
        self.checkout(&request, &paths, &environment).await?;
        let loss = attempt.lost.subscribe();
        if let Some(hooks) = &attempt.hooks {
            hooks.prepare(&request, loss.clone()).await?;
        }
        let runner = local::build_attributed_process_candidate(
            LocalProcessCandidateRequest {
                admitted: request.admitted,
                delivery_run_id: request.run_id.clone(),
                delivery_receipt: None,
                adopt_existing_delivery: false,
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
        if request.admitted.runtime.workspace_checkpoints {
            let store = ResticCheckpointStore::new(
                checkpoint_directory(root, request.run_id),
                checkpoint_repository(root, request.run_id),
                paths.workspace,
                crate::native_v2_admission::writer_nodes(request.admitted),
            )
            .map_err(|_| Failure::Runtime)?
            .with_file_inputs(attempt.input_roots.clone())
            .with_redactions(workspace::checkpoint_redactions(
                &request.preparation,
                checkout_token(&request),
                request.git_credentials,
            ));
            store
                .prepared_root(request.admitted)
                .await
                .map_err(|_| Failure::Runtime)?;
            capsule.checkpoints = Some(Arc::new(store));
        }
        Ok(capsule)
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
        remove_run_directory(&run_directory(&self.host.config.storage_root, run_id))?;
        release_files(self.host.config.workspace_files.as_ref(), run_id)?;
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
