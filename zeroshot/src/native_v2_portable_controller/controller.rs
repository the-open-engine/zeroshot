#[path = "controller/backend.rs"]
mod backend;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use openengine_cluster_protocol::{
    NOT_FOUND, RunId, RunStatus, RunStatusParams, RunSubmitParams, TerminalResult,
};
use openengine_cluster_server::BackendError;
use tokio::sync::{Mutex, watch};

use crate::native_v2_admission::NativeV2Admission;
use crate::native_v2_platform::{
    AllocatedCapsule, CapsuleAllocationUnavailable, CapsuleAllocator, CapsuleCleanup,
    CapsuleCleanupUnavailable, CapsuleDestroyed, ControllerClaimUnavailable,
    ExclusiveControllerClaim, NativeV2PlatformController,
};
use crate::native_v2_contract::AdmittedRun;
use crate::native_v2_supervisor::checkpoints::{CheckpointRestore, CheckpointRestoreSelection};
use crate::native_v2_supervisor::{RunEnvironment, RunRuntimeExit};
use crate::v2_run_ledger::RunLedger;
use crate::v2_run_ledger::sqlite::SqliteRunLedger;

use super::engine::PortableRuntime;
use super::environment_hooks::{EnvironmentHooks, HookCleanup};
use super::process::PortableControllerServer;
use super::process::{
    clear_stale_endpoint, require_absolute, validate_existing_ledger_path,
    validate_existing_storage, validate_ledger_path,
};
use super::{
    ControllerLease, PortableControllerBootstrap, PortableControllerError, PortableControllerPaths,
    RuntimePreparation,
};

const WORKSPACE_MONITOR_INTERVAL: Duration = Duration::from_millis(100);
/// Covers SQLite's 5 s busy timeout for both the failure append's snapshot read and its write.
/// A hung ledger cannot keep the controller alive; explicit recovery then owns the run.
const RUNTIME_FAILURE_SETTLEMENT_LIMIT: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub struct PortableRunController {
    run_id: RunId,
    pub(super) inner: Arc<NativeV2PlatformController>,
    paths: PortableControllerPaths,
    _lease: Arc<ControllerLease>,
    _workspace_lease: Option<Arc<ControllerLease>>,
}

struct PreparedRuntime {
    runtime: Option<PortableRuntime>,
    workspace_identity: Option<WorkspaceIdentity>,
    workspace_lease: Option<Arc<ControllerLease>>,
}

struct WorkspaceMonitor {
    workspace: PathBuf,
    identity: WorkspaceIdentity,
    controller_lease: std::sync::Weak<ControllerLease>,
    workspace_lease: std::sync::Weak<ControllerLease>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WorkspaceMonitorAction {
    Continue,
    Stop,
    Lost,
}

struct PreparedControllerStart {
    stopping: Option<watch::Receiver<bool>>,
    admitted: AdmittedRun,
    environment: RunEnvironment,
    paths: PortableControllerPaths,
    lease: Arc<ControllerLease>,
    ledger: Arc<SqliteRunLedger>,
    existing: bool,
}

impl PortableRunController {
    /// Acquires a dead controller's lease and recovers its durable one-run ledger.
    /// Any interrupted active run is finalized as `runtime_lost`; suspended attempts remain ended.
    /// No runtime factory is consulted and no node can be dispatched. The returned backend may be bound to the ordinary local socket.
    pub async fn open_observer(
        paths: PortableControllerPaths,
        run_id: RunId,
    ) -> Result<Self, PortableControllerError> {
        Self::open_recovered(paths, run_id, None).await
    }

    /// Explicit local controls confirm the original lease and absent process before writing.
    pub(crate) async fn confirm_loss(
        paths: PortableControllerPaths,
        run_id: RunId,
    ) -> Result<Self, PortableControllerError> {
        let ready = super::read_ready(&paths)?;
        if ready.run_id != run_id {
            return Err(PortableControllerError::DurableIdentity);
        }
        Self::open_recovered(paths, run_id, Some(ready)).await
    }

    async fn open_recovered(
        paths: PortableControllerPaths,
        run_id: RunId,
        expected: Option<super::PortableControllerReady>,
    ) -> Result<Self, PortableControllerError> {
        let (lease, ledger) = open_observer_storage(&paths, expected.as_ref())?;
        let existing = validate_existing_run(ledger.as_ref(), &run_id)
            .await?
            .ok_or(PortableControllerError::DurableIdentity)?;
        let mut allocator = SingleRunAllocator::new(
            run_id.clone(),
            None,
            lease.clone(),
            paths.storage().join("checkpoints"),
        );
        allocator.managed_workspace = existing
            .workspace
            .as_ref()
            .filter(|workspace| !workspace.is_in_place())
            .and_then(|workspace| workspace.local_directory.as_ref())
            .map(PathBuf::from);
        let allocator = Arc::new(allocator);
        let inner = Arc::new(
            NativeV2PlatformController::new(ledger, allocator)
                .await?
                .with_harness_registry(crate::harnesses::HarnessRegistry::local()),
        );
        // Keep the original lease evidence until reconciliation is durable, including across
        // failed writes or cancellation. A later explicit control must still be able to retry.
        clear_stale_endpoint(&paths)?;
        Ok(Self {
            run_id,
            inner,
            paths,
            _lease: lease,
            _workspace_lease: None,
        })
    }

    pub async fn start<F, E>(
        bootstrap: PortableControllerBootstrap,
        runtime_factory: F,
    ) -> Result<Self, PortableControllerError>
    where
        F: FnOnce(&AdmittedRun) -> Result<PortableRuntime, E>,
        E: std::error::Error + Send + Sync + 'static,
    {
        Self::start_with_shutdown(
            bootstrap,
            async |admitted, _| runtime_factory(admitted),
            None,
        )
        .await
    }

    pub(super) async fn start_with_shutdown<F, E>(
        bootstrap: PortableControllerBootstrap,
        runtime_factory: F,
        stopping: Option<watch::Receiver<bool>>,
    ) -> Result<Self, PortableControllerError>
    where
        F: AsyncFnOnce(&AdmittedRun, RuntimePreparation) -> Result<PortableRuntime, E>,
        E: std::error::Error + Send + Sync + 'static,
    {
        let preparation_deadline = tokio::time::Instant::now() + bootstrap.preparation_timeout;
        let mut prepared = prepare_controller_start(&bootstrap).await?;
        prepared.stopping = stopping;
        let prepared_runtime =
            prepare_runtime(&prepared, &bootstrap, runtime_factory, preparation_deadline).await?;
        let mut allocator = SingleRunAllocator::new(
            bootstrap.run_id.clone(),
            prepared_runtime.runtime,
            prepared.lease.clone(),
            prepared.paths.storage().join("checkpoints"),
        );
        allocator.input_owner = bootstrap.delivery_run_id.clone();
        allocator.wait_in_place_threshold = bootstrap.wait_in_place_threshold;
        allocator.stopping = prepared.stopping.clone();
        allocator.workspace_lease = prepared_runtime.workspace_lease.clone();
        allocator.managed_workspace = prepared
            .admitted
            .workspace
            .as_ref()
            .filter(|workspace| !workspace.is_in_place())
            .map(|_| bootstrap.workspace.clone());
        allocator.hooks = EnvironmentHooks::for_run(
            &bootstrap,
            prepared_runtime.workspace_identity.as_ref(),
            prepared_runtime.workspace_lease.as_ref(),
        );
        let allocator = Arc::new(allocator);
        let inner = Arc::new(
            NativeV2PlatformController::new_with_delivery_policy(
                prepared.ledger.clone(),
                allocator.clone(),
                bootstrap.delivery_policy,
            )
            .await?
            .with_local_runtime_failure_report(Arc::new(
                super::process::LocalRuntimeFailureReport::new(
                    prepared.paths.clone(),
                    super::process::startup_redactions(&bootstrap),
                ),
            ))
            .with_harness_registry(crate::harnesses::HarnessRegistry::local())
            .with_checkpointless_requests(bootstrap.predecessor.is_some())
            .with_run_sizes(crate::native_v2_hosting::host_run_sizes()),
        );
        require_preparing(&prepared, preparation_deadline)?;
        let receipt = inner
            .submit_with_exact_environment_until(
                (
                    RunSubmitParams {
                        run_id: bootstrap.run_id.clone(),
                        submission: bootstrap.submission,
                    },
                    Some(crate::native_v2_platform::RunAdmissionOrigin {
                        run_id: prepared
                            .admitted
                            .public_run_id
                            .clone()
                            .ok_or(PortableControllerError::DurableIdentity)?,
                        original_input: prepared.admitted.original_input.clone(),
                    }),
                ),
                prepared.environment,
                preparation_deadline,
            )
            .await
            .map_err(|error| match error {
                crate::native_v2_platform::NativeV2PlatformError::PreparationTimeout => {
                    PortableControllerError::PreparationTimeout(None)
                }
                error => error.into(),
            })?;
        if receipt.run_id != bootstrap.run_id {
            return Err(PortableControllerError::DurableIdentity);
        }
        if !prepared.existing {
            monitor_workspace_and_lease(
                WorkspaceMonitor {
                    workspace: bootstrap.workspace,
                    identity: prepared_runtime
                        .workspace_identity
                        .ok_or(PortableControllerError::Workspace)?,
                    controller_lease: Arc::downgrade(&prepared.lease),
                    workspace_lease: Arc::downgrade(
                        prepared_runtime
                            .workspace_lease
                            .as_ref()
                            .ok_or(PortableControllerError::Workspace)?,
                    ),
                },
                allocator.loss_sender(),
            );
        }
        Ok(Self {
            run_id: bootstrap.run_id,
            inner,
            paths: prepared.paths,
            _lease: prepared.lease,
            _workspace_lease: prepared_runtime.workspace_lease,
        })
    }

    /// Reopens a durable one-run controller after its owning process exited. No runtime is
    /// reconstructed: an interrupted active row is reconciled to `runtime_lost`, while finished
    /// and suspended attempts are served unchanged.
    pub async fn reopen(
        bootstrap: PortableControllerBootstrap,
    ) -> Result<Self, PortableControllerError> {
        Self::start(bootstrap, |_| {
            Err(io::Error::other(
                "reopen cannot construct a replacement runtime",
            ))
        })
        .await
    }

    #[must_use]
    pub fn run_id(&self) -> &RunId {
        &self.run_id
    }

    /// Version-gated private socket stop; its frame may queue while this process is stalled.
    pub(super) async fn queued_force(
        &self,
        params: openengine_cluster_protocol::RunForceParams,
    ) -> Result<openengine_cluster_protocol::RunForceResult, openengine_cluster_server::BackendError>
    {
        self.require_run(&params.run_id)?;
        self.inner
            .force(params)
            .await
            .map_err(crate::native_v2_platform::platform_backend_error)
    }

    #[must_use]
    pub fn paths(&self) -> &PortableControllerPaths {
        &self.paths
    }

    pub(super) fn lease_identity(&self) -> crate::execution::platform::FileIdentity {
        self._lease.identity()
    }

    /// Returns once the attempt has finished or suspended. A published runtime failure gets a
    /// bounded chance to become durable before the controller exits.
    pub(super) async fn wait_terminal(&self) -> Result<(), PortableControllerError> {
        loop {
            let status = self
                .inner
                .status(RunStatusParams::new(self.run_id.clone()))
                .await?;
            if matches!(status.status, RunStatus::Suspended { .. }) {
                self.inner.wait_runtime_settled(&self.run_id).await;
                return Ok(());
            }
            if let RunStatus::Finished {
                terminal_result, ..
            } = status.status
            {
                // Only a runtime failure is observable before it is durable; success never is.
                if matches!(terminal_result, TerminalResult::Failed { .. }) {
                    let _ = tokio::time::timeout(
                        RUNTIME_FAILURE_SETTLEMENT_LIMIT,
                        self.inner.wait_runtime_settled(&self.run_id),
                    )
                    .await;
                } else {
                    // Success is durable before checkpoint GC. Keep the process alive until its
                    // runtime finishes deleting the lineage's private conversation files.
                    self.inner.wait_runtime_settled(&self.run_id).await;
                }
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    /// Reuses force-stop's cancellation and durable terminal semantics. The process request also
    /// tells local checkpoint cleanup to retain recovery data, unlike explicit force-stop.
    pub(super) async fn stop_for_shutdown(&self) -> Result<(), PortableControllerError> {
        // A suspended attempt has no work left to stop, and forcing it would discard what it
        // retains.
        if self.inner.holds_suspension(&self.run_id).await {
            self.inner.wait_runtime_settled(&self.run_id).await;
            return Ok(());
        }
        let result = self
            .inner
            .force(openengine_cluster_protocol::RunForceParams::new(
                self.run_id.clone(),
            ))
            .await;
        // A failed request must not discard an in-flight runtime failure's terminal append.
        self.inner.wait_runtime_settled(&self.run_id).await;
        result.map(|_| ()).map_err(PortableControllerError::from)
    }

    pub async fn bind(
        self: Arc<Self>,
    ) -> Result<PortableControllerServer, PortableControllerError> {
        PortableControllerServer::bind(self).await
    }

    fn require_run(&self, run_id: &RunId) -> Result<(), BackendError> {
        if run_id == &self.run_id {
            Ok(())
        } else {
            Err(BackendError::application(
                NOT_FOUND,
                "run was not found",
                None,
            ))
        }
    }
}

fn open_observer_storage(
    paths: &PortableControllerPaths,
    expected: Option<&super::PortableControllerReady>,
) -> Result<(Arc<ControllerLease>, Arc<SqliteRunLedger>), PortableControllerError> {
    require_absolute(paths.storage())?;
    validate_existing_storage(paths.storage())?;
    validate_existing_ledger_path(&paths.ledger())?;
    let lease = Arc::new(match expected {
        Some(ready) => ControllerLease::acquire_existing(
            &paths.lease(),
            ready
                .lease_identity
                .ok_or(PortableControllerError::Readiness)?,
        )?,
        None => ControllerLease::acquire(paths.lease())?,
    });
    if let Some(ready) = expected {
        if ready.lease_identity != Some(lease.identity())
            || !lease.is_intact()
            || !crate::execution::platform::process_exists(ready.pid).is_ok_and(|exists| !exists)
            || !super::read_ready(paths).is_ok_and(|current| current == *ready)
        {
            return Err(PortableControllerError::Readiness);
        }
    }
    // Staging is disposable scratch. Its deletion must not block durable status recovery.
    let _ = remove_directory_if_present(&paths.storage().join("checkpoints/staging"));
    let ledger = Arc::new(SqliteRunLedger::open(paths.ledger())?);
    Ok((lease, ledger))
}

async fn prepare_controller_start(
    bootstrap: &PortableControllerBootstrap,
) -> Result<PreparedControllerStart, PortableControllerError> {
    require_absolute(&bootstrap.workspace)?;
    crate::native_v2_local::validate_local_environment(bootstrap.submission.environment.as_ref())
        .map_err(|error| PortableControllerError::RuntimeComposition(Box::new(error)))?;
    let harnesses = crate::harnesses::HarnessRegistry::local();
    let sizes = crate::native_v2_hosting::host_run_sizes();
    let mut admission = crate::native_v2_admission::NativeV2AdmissionContext::new(
        &harnesses,
        bootstrap.delivery_policy,
    )
    .with_run_sizes(&sizes);
    admission.checkpointless_requests = bootstrap.predecessor.is_some();
    let mut admitted = NativeV2Admission
        .admit_with_context(bootstrap.submission.clone(), admission)
        .await?;
    admitted.public_run_id = Some(original_run_id(bootstrap).await?);
    admitted.original_input = bootstrap.original_input.clone();
    let environment = bootstrap
        .environment
        .for_runtime(&admitted.runtime, admitted.environment.as_ref())?;
    let (paths, lease, ledger) = open_controller_storage(&bootstrap.storage)?;
    let existing = validate_existing_run(ledger.as_ref(), &bootstrap.run_id)
        .await?
        .is_some();
    Ok(PreparedControllerStart {
        stopping: None,
        admitted,
        environment,
        paths,
        lease,
        ledger,
        existing,
    })
}

async fn original_run_id(
    bootstrap: &PortableControllerBootstrap,
) -> Result<RunId, PortableControllerError> {
    if let Some(id) = &bootstrap.public_run_id {
        return Ok(id.clone());
    }
    let Some(predecessor) = &bootstrap.predecessor else {
        return Ok(bootstrap.run_id.clone());
    };
    let root = bootstrap
        .storage
        .parent()
        .ok_or(PortableControllerError::Bootstrap)?;
    let source =
        SqliteRunLedger::open_read_only(root.join(predecessor.as_str()).join("runs.sqlite3"))?;
    let stored = source
        .get(predecessor)
        .await?
        .ok_or(PortableControllerError::DurableIdentity)?;
    if let Some(id) = stored.admitted.public_run_id {
        return Ok(id);
    }
    if source.owned_continuation(predecessor).await?.is_some() {
        return Err(PortableControllerError::DurableIdentity);
    }
    Ok(predecessor.clone())
}

fn open_controller_storage(
    storage: &Path,
) -> Result<
    (
        PortableControllerPaths,
        Arc<ControllerLease>,
        Arc<SqliteRunLedger>,
    ),
    PortableControllerError,
> {
    require_absolute(storage)?;
    let paths = PortableControllerPaths::new(storage);
    let lease = Arc::new(ControllerLease::acquire(paths.lease())?);
    clear_stale_endpoint(&paths)?;
    validate_ledger_path(&paths.ledger())?;
    let ledger = Arc::new(SqliteRunLedger::open(paths.ledger())?);
    Ok((paths, lease, ledger))
}

async fn prepare_runtime<F, E>(
    prepared: &PreparedControllerStart,
    bootstrap: &PortableControllerBootstrap,
    runtime_factory: F,
    preparation_deadline: tokio::time::Instant,
) -> Result<PreparedRuntime, PortableControllerError>
where
    F: AsyncFnOnce(&AdmittedRun, RuntimePreparation) -> Result<PortableRuntime, E>,
    E: std::error::Error + Send + Sync + 'static,
{
    if prepared.existing {
        return Ok(PreparedRuntime {
            runtime: None,
            workspace_identity: None,
            workspace_lease: None,
        });
    }
    let workspace_identity = WorkspaceIdentity::capture(&bootstrap.workspace)?;
    let workspace_lease = Arc::new(ControllerLease::acquire_workspace_for_run(
        &bootstrap.workspace_lease,
        &bootstrap.workspace,
        &bootstrap.run_id,
    )?);
    if !workspace_identity.is_current(&bootstrap.workspace) {
        return Err(PortableControllerError::Workspace);
    }
    require_preparing(prepared, preparation_deadline)?;
    let execution_seed =
        restore_execution_seed(bootstrap, preparation_deadline, prepared.stopping.clone()).await?;
    require_preparing(prepared, preparation_deadline)?;
    let (stop, stopping) = watch::channel(false);
    let mut shutdown = crate::execution::driver::DriverCancellation::new(
        prepared
            .stopping
            .clone()
            .unwrap_or_else(|| stopping.clone()),
    );
    let composition = async {
        crate::native_v2_local::check_restored_forge_access(bootstrap, Some(stopping.clone()))
            .await
            .map_err(|error| PortableControllerError::RuntimeComposition(Box::new(error)))?;
        require_preparing(prepared, preparation_deadline)?;
        crate::native_v2_review::prepare_local_checkout(
            &prepared.admitted,
            bootstrap,
            Some(stopping.clone()),
        )
        .await?;
        require_preparing(prepared, preparation_deadline)?;
        let mut runtime = runtime_factory(
            &prepared.admitted,
            RuntimePreparation {
                deadline: preparation_deadline,
                stopping: stopping.clone(),
            },
        )
        .await
        .map_err(|error| PortableControllerError::RuntimeComposition(Box::new(error)))?;
        require_preparing(prepared, preparation_deadline)?;
        runtime.execution_seed = execution_seed;
        let source =
            seed_predecessor_history(bootstrap, &mut runtime, prepared, preparation_deadline)
                .await?;
        if let Some(input_state) = bootstrap.storage.parent().and_then(Path::parent)
            && let Some(input_files) =
                crate::native_v2_cli::files::input_files_if_present(input_state)
                    .map_err(|_| PortableControllerError::Bootstrap)?
        {
            input_files
                .materialize_file_inputs(
                    &bootstrap.delivery_run_id,
                    bootstrap.predecessor.is_none() && bootstrap.checkpoint.is_none(),
                )
                .map_err(PortableControllerError::Io)?;
        }
        require_preparing(prepared, preparation_deadline)?;
        let runtime = configure_workspace_checkpoints(prepared, bootstrap, runtime)?;
        if let Some(source) = source {
            use crate::native_v2_supervisor::checkpoints;
            let own = prepared.paths.storage().join("checkpoints");
            let conversations = checkpoints::successor_conversations(source, &own)
                .map_err(|error| PortableControllerError::Io(error.0))?;
            let restored = checkpoints::restore_checkpoint_conversations(
                &conversations,
                Some(stopping.clone()),
                &super::process::startup_redactions(bootstrap),
            )
            .await;
            runtime
                .runner
                .restore_conversations(&runtime.execution_seed, restored)
                .await;
        }
        require_preparing(prepared, preparation_deadline)?;
        Ok(PreparedRuntime {
            runtime: Some(runtime),
            workspace_identity: Some(workspace_identity),
            workspace_lease: Some(workspace_lease),
        })
    };
    tokio::pin!(composition);
    tokio::select! {
        biased;
        result = &mut composition => {
            // A ready result may win the poll after its timer became due.
            if tokio::time::Instant::now() >= preparation_deadline {
                return Err(PortableControllerError::PreparationTimeout(result.err().map(Box::new)));
            }
            result
        }
        () = tokio::time::sleep_until(preparation_deadline) => {
            stop.send_replace(true);
            // Never drop preparation while it owns helpers or a workspace mutation.
            let cause = composition.await.err().map(Box::new);
            Err(PortableControllerError::PreparationTimeout(cause))
        }
        () = shutdown.cancelled() => {
            stop.send_replace(true);
            composition.await
        }
    }
}

async fn seed_predecessor_history(
    bootstrap: &PortableControllerBootstrap,
    runtime: &mut PortableRuntime,
    prepared: &PreparedControllerStart,
    deadline: tokio::time::Instant,
) -> Result<Option<CheckpointRestore>, PortableControllerError> {
    let Some(predecessor) = &bootstrap.predecessor else {
        return Ok(None);
    };
    let root = bootstrap
        .storage
        .parent()
        .ok_or(PortableControllerError::Bootstrap)?;
    let source =
        SqliteRunLedger::open_read_only(root.join(predecessor.as_str()).join("runs.sqlite3"))?;
    let stored = source
        .get(predecessor)
        .await?
        .ok_or(PortableControllerError::DurableIdentity)?;
    runtime.node_instance_floor = runtime
        .node_instance_floor
        .max(stored.snapshot.reserved_node_instance());
    let conversation_restore = if stored.snapshot.phase == crate::v2_run_ledger::RunPhase::Suspended
        && bootstrap.checkpoint.is_none()
    {
        runtime.execution_seed = match &bootstrap.request_resolution {
            Some(resolution) => {
                crate::native_v2_supervisor::request_history(&stored.snapshot, resolution)
            }
            None if matches!(
                stored.snapshot.suspension,
                Some(openengine_cluster_protocol::RunSuspension::Request { .. })
            ) =>
            {
                return Err(PortableControllerError::Bootstrap);
            }
            None => crate::native_v2_supervisor::continuation_history(&stored.snapshot),
        }
        .map_err(crate::native_v2_platform::NativeV2PlatformError::from)?;
        CheckpointRestore {
            restore_workspace: true,
            directory: root.join(predecessor.as_str()).join("checkpoints"),
            selection: CheckpointRestoreSelection::Continue,
        }
    } else {
        if !matches!(
            &bootstrap.checkpoint,
            Some(CheckpointRestore {
                selection: CheckpointRestoreSelection::Checkpoint { .. },
                ..
            })
        ) {
            runtime.execution_seed.clear();
        }
        bootstrap
            .checkpoint
            .clone()
            .unwrap_or_else(|| CheckpointRestore {
                restore_workspace: true,
                directory: root.join(predecessor.as_str()).join("checkpoints"),
                selection: CheckpointRestoreSelection::Latest,
            })
    };
    let mut after = None;
    loop {
        require_preparing(prepared, deadline)?;
        let page = crate::v2_run_ledger::vectors::list_full(
            &source,
            openengine_cluster_protocol::RunVectorsParams {
                part_id: None,
                run_id: predecessor.clone(),
                after,
                limit: Some(100),
            },
        )
        .await?;
        runtime.vector_seed.extend(page.vectors);
        after = page.next_after;
        if after.is_none() {
            break;
        }
    }
    if let (
        Some(resolution),
        Some(openengine_cluster_protocol::RunSuspension::Request { request, .. }),
    ) = (
        &bootstrap.request_resolution,
        bootstrap.request_resolution.as_ref().and_then(|r| {
            crate::native_v2_request::selected(&stored.snapshot, r.request_id()).ok()
        }),
    ) {
        if let crate::v2_run_ledger::RunEvent::Vector { vector } =
            crate::v2_run_ledger::vector_event(
                &bootstrap.run_id,
                crate::native_v2_request::resolution_vector(request, resolution),
            )?
        {
            runtime.vector_seed.push(vector);
        }
    }
    if let crate::v2_run_ledger::RunEvent::Vector { vector } = crate::v2_run_ledger::vector_event(
        &bootstrap.run_id,
        openengine_cluster_protocol::RunVectorContent::Continuation {
            history_through: if stored.snapshot.phase == crate::v2_run_ledger::RunPhase::Suspended
                && bootstrap.checkpoint.is_none()
            {
                None
            } else if let Some(restore) = bootstrap
                .checkpoint
                .as_ref()
                .filter(|restore| restore.selection.checkpoint_id().is_some())
            {
                Some(
                    crate::native_v2_supervisor::checkpoints::checkpoint_history_through(restore)
                        .map_err(|error| PortableControllerError::Restore(error.0))?,
                )
            } else {
                Some(crate::native_v2_observability::lineage::part_cursor(
                    prepared
                        .admitted
                        .public_run_id
                        .as_ref()
                        .ok_or(PortableControllerError::DurableIdentity)?,
                    &crate::v2_run_ledger::initial_cursor(),
                ))
            },
            checkpoint_id: bootstrap
                .checkpoint
                .as_ref()
                .and_then(|restore| restore.selection.checkpoint_id())
                .cloned(),
            resumed_from: predecessor.clone(),
        },
    )? {
        runtime.vector_seed.push(vector);
    }
    Ok(Some(conversation_restore))
}

fn require_not_stopping(prepared: &PreparedControllerStart) -> Result<(), PortableControllerError> {
    if prepared
        .stopping
        .as_ref()
        .is_some_and(|stopping| *stopping.borrow())
    {
        Err(PortableControllerError::Shutdown)
    } else {
        Ok(())
    }
}

fn require_preparing(
    prepared: &PreparedControllerStart,
    deadline: tokio::time::Instant,
) -> Result<(), PortableControllerError> {
    require_not_stopping(prepared)?;
    if tokio::time::Instant::now() >= deadline {
        return Err(PortableControllerError::PreparationTimeout(None));
    }
    Ok(())
}

fn configure_workspace_checkpoints(
    prepared: &PreparedControllerStart,
    bootstrap: &PortableControllerBootstrap,
    mut runtime: PortableRuntime,
) -> Result<PortableRuntime, PortableControllerError> {
    runtime.cleanup = Arc::new(PortableCheckpointCleanup {
        stopping: prepared.stopping.clone(),
        inner: runtime.cleanup,
        directory: prepared.paths.storage().join("checkpoints"),
        repository: bootstrap.checkpoint_repository.clone(),
        managed_workspace: prepared
            .admitted
            .workspace
            .as_ref()
            .filter(|workspace| !workspace.is_in_place())
            .map(|_| bootstrap.workspace.clone()),
    });
    if prepared.admitted.runtime.workspace_checkpoints
        && !prepared
            .admitted
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.is_in_place())
    {
        use crate::native_v2_supervisor::checkpoints::{
            ResticCheckpointStore, ResticCheckpointStoreRequest,
        };

        let predecessor = match &bootstrap.predecessor {
            Some(predecessor) => Some(
                bootstrap
                    .storage
                    .parent()
                    .ok_or(PortableControllerError::DurableIdentity)?
                    .join(predecessor.as_str()),
            ),
            None => None,
        };
        let fallback = predecessor.as_ref().map(|part| part.join("checkpoints"));
        // The first part to save the root captures it: the first part of the run, or a
        // successor of parts that all ended before they saved one, so before any node ran.
        let capture_root = crate::native_v2_supervisor::checkpoints::owe_prepared_root(
            prepared.paths.storage(),
            predecessor.as_deref(),
            &bootstrap.checkpoint_repository,
        )
        .map_err(|error| PortableControllerError::Io(error.0))?;
        runtime.checkpoints = Some(Arc::new(
            ResticCheckpointStore::new_with_fallback(
                ResticCheckpointStoreRequest {
                    directory: prepared.paths.storage().join("checkpoints"),
                    repository: bootstrap.checkpoint_repository.clone(),
                    workspace: bootstrap.workspace.clone(),
                    writers: crate::native_v2_admission::writer_nodes(&prepared.admitted),
                },
                fallback.as_deref(),
            )
            .map_err(|error| PortableControllerError::Io(error.0))?
            .with_file_inputs({
                if let Some(state) = bootstrap.storage.parent().and_then(Path::parent) {
                    let live = crate::native_v2_request::has_live_file_answers(
                        &prepared.admitted.graph.root,
                    );
                    match crate::native_v2_cli::files::run_input_files(state, live)
                        .map_err(|_| PortableControllerError::Bootstrap)?
                    {
                        Some(files) => files
                            .checkpoint_input_roots(&bootstrap.delivery_run_id, live)
                            .map_err(PortableControllerError::Io)?,
                        None => Vec::new(),
                    }
                } else {
                    Vec::new()
                }
            })
            .with_root_capture_on_start(capture_root)
            // Composition extracts this successor's conversations itself, exactly once.
            .with_selected_entry(bootstrap.checkpoint.as_ref())
            .with_redactions(super::process::startup_redactions(bootstrap))
            .with_stop_request(prepared.stopping.clone()),
        ));
    } else {
        runtime.checkpoints = Some(Arc::new(
            crate::native_v2_supervisor::checkpoints::DeliveryCheckpointStore::new(
                bootstrap.checkpoint_repository.clone(),
            ),
        ));
    }
    Ok(runtime)
}

/// Restores under the workspace lease before any runtime exists. Extraction stops at the deadline;
/// replacement, once begun, completes. A failure removes the stage; one left by a hard stop is
/// named after this run, and the next local resume removes it.
async fn restore_execution_seed(
    bootstrap: &PortableControllerBootstrap,
    deadline: tokio::time::Instant,
    stopping: Option<watch::Receiver<bool>>,
) -> Result<Vec<crate::full_v1_reducer::DurableExecution>, PortableControllerError> {
    use crate::native_v2_supervisor::checkpoints::{RestoreAttempt, RestoreOptions, restore_with};
    match &bootstrap.checkpoint {
        Some(selection) => {
            if selection.restore_workspace
                && bootstrap
                    .submission
                    .workspace
                    .as_ref()
                    .is_some_and(|workspace| workspace.is_in_place())
            {
                return Err(PortableControllerError::Restore(std::io::Error::other(
                    "in-place workspaces cannot be restored; resume with the current folder contents",
                )));
            }
            // Selection was authorized against the predecessor's retained checkpoint. The
            // successor's policy controls future captures, not availability of that snapshot.
            restore_with(
                selection,
                &bootstrap.workspace,
                RestoreOptions {
                    attempt: Some(RestoreAttempt {
                        owner: &bootstrap.run_id,
                        deadline,
                    }),
                    stopping,
                    redactions: &super::process::startup_redactions(bootstrap),
                },
            )
            .await
            .map_err(|error| PortableControllerError::Restore(error.0))
        }
        None => Ok(Vec::new()),
    }
}

pub(super) struct PortableCheckpointCleanup {
    pub(super) stopping: Option<watch::Receiver<bool>>,
    pub(super) inner: Arc<dyn CapsuleCleanup>,
    pub(super) directory: PathBuf,
    pub(super) repository: PathBuf,
    pub(super) managed_workspace: Option<PathBuf>,
}

#[async_trait]
impl CapsuleCleanup for PortableCheckpointCleanup {
    async fn destroy_or_confirm_absent(
        &self,
        exit: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        let destroyed = self.inner.destroy_or_confirm_absent(exit).await?;
        let explicit_stop = explicit_force_stop(exit, self.stopping.as_ref());
        if matches!(exit, RunRuntimeExit::Completed) || explicit_stop {
            if let Some(workspace) = &self.managed_workspace {
                remove_directory_if_present(workspace).map_err(|_| CapsuleCleanupUnavailable)?;
            }
            crate::native_v2_cli::local::release_workspace_inputs(
                self.directory.parent().ok_or(CapsuleCleanupUnavailable)?,
            )
            .map_err(|_| CapsuleCleanupUnavailable)?;
        }
        // Provider cleanup is authoritative; checkpoint scratch collection is best effort.
        let _ = remove_directory_if_present(&self.directory.join("staging"));
        // Explicitly stopped runs have no durable terminal path that can perform post-terminal GC.
        // Stopping discards the whole lineage: every catalog naming the shared repository goes
        // before the repository, so no predecessor or successor lists deleted snapshots.
        if explicit_stop {
            crate::native_v2_supervisor::checkpoints::discard_lineage(
                &self.directory,
                &self.repository,
            )
            .map_err(|_| CapsuleCleanupUnavailable)?;
        }
        Ok(destroyed)
    }
}

fn remove_directory_if_present(path: &Path) -> io::Result<()> {
    crate::native_v2_supervisor::checkpoints::filesystem::remove_disposable_tree(path)
}

fn explicit_force_stop(exit: RunRuntimeExit, stopping: Option<&watch::Receiver<bool>>) -> bool {
    matches!(exit, RunRuntimeExit::ForceStopped)
        && !stopping.is_some_and(|stopping| *stopping.borrow())
}

struct SingleRunAllocator {
    wait_in_place_threshold: Option<Duration>,
    input_owner: RunId,
    checkpoint_directory: PathBuf,
    managed_workspace: Option<PathBuf>,
    workspace_lease: Option<Arc<ControllerLease>>,
    stopping: Option<watch::Receiver<bool>>,
    run_id: RunId,
    runtime: Mutex<Option<PortableRuntime>>,
    hooks: Option<Arc<EnvironmentHooks>>,
    lease: Arc<ControllerLease>,
    loss_sender: watch::Sender<bool>,
    loss_receiver: watch::Receiver<bool>,
}

impl SingleRunAllocator {
    fn new(
        run_id: RunId,
        runtime: Option<PortableRuntime>,
        lease: Arc<ControllerLease>,
        checkpoint_directory: PathBuf,
    ) -> Self {
        let (loss_sender, loss_receiver) = watch::channel(false);
        Self {
            wait_in_place_threshold: None,
            input_owner: run_id.clone(),
            checkpoint_directory,
            managed_workspace: None,
            workspace_lease: None,
            stopping: None,
            run_id,
            runtime: Mutex::new(runtime),
            hooks: None,
            lease,
            loss_sender,
            loss_receiver,
        }
    }

    fn answer_files(&self) -> Result<crate::native_v2_files::WorkspaceFiles, String> {
        let root = self
            .checkpoint_directory
            .ancestors()
            .nth(3)
            .ok_or("missing local storage root")?;
        crate::native_v2_cli::files::workspace_files(root).map_err(|e| e.to_string())
    }

    fn loss_sender(&self) -> watch::Sender<bool> {
        self.loss_sender.clone()
    }

    fn require_run(&self, run_id: &RunId) -> Result<(), CapsuleAllocationUnavailable> {
        (run_id == &self.run_id)
            .then_some(())
            .ok_or(CapsuleAllocationUnavailable::Runtime)
    }
}

#[async_trait]
impl CapsuleAllocator for SingleRunAllocator {
    async fn accept_answer_files(
        &self,
        request: crate::native_v2_files::inputs::InputAdmission<'_>,
    ) -> Result<crate::native_v2_files::inputs::FrozenFileInputs, String> {
        if !crate::native_v2_files::inputs::has_file_inputs(request.schema, request.value) {
            return Ok(crate::native_v2_files::inputs::FrozenFileInputs {
                run_id: request.run_id.clone(),
                value: request.value.clone(),
                claim: None,
            });
        }
        let files = self.answer_files()?;
        files
            .freeze_answer_inputs(crate::native_v2_files::inputs::InputAdmission {
                owner: &self.input_owner,
                local_root: Some(std::path::Path::new("/")),
                ..request
            })
            .map_err(|e| e.to_string())
    }
    async fn materialize_answer_files(&self, _run_id: &RunId) -> Result<Vec<PathBuf>, String> {
        self.answer_files()?
            .materialize_file_inputs(&self.input_owner, false)
            .and_then(crate::native_v2_files::WorkspaceFiles::canonical_input_roots)
            .map_err(|e| e.to_string())
    }
    async fn release_unadmitted_answer(
        &self,
        claim: &crate::native_v2_files::inputs::FileInputClaim,
    ) {
        if let Ok(files) = self.answer_files() {
            let _ = files.release_file_input_claim(claim);
        }
    }

    async fn recover_parked_checkpoints(
        &self,
        stored: &crate::v2_run_ledger::StoredRun,
    ) -> Result<
        Option<crate::native_v2_platform::RecoveredBranchCheckpoints>,
        CapsuleAllocationUnavailable,
    > {
        use crate::native_v2_supervisor::checkpoints::{DeliveryCheckpointStore, ResticCheckpointStore};
        use crate::native_v2_platform::RecoveredBranchCheckpoints;
        self.require_run(&stored.snapshot.run_id)?;
        if !stored.admitted.runtime.workspace_checkpoints
            || stored
                .admitted
                .workspace
                .as_ref()
                .is_some_and(|ws| ws.is_in_place())
        {
            // This mode's forward continuation is entirely in the durable ledger and current workspace.
            return Ok(Some(RecoveredBranchCheckpoints {
                checkpoints: Arc::new(DeliveryCheckpointStore::new(
                    self.checkpoint_directory.clone(),
                )),
                workspace_claim: None,
            }));
        }
        let storage = self
            .checkpoint_directory
            .parent()
            .ok_or(CapsuleAllocationUnavailable::Runtime)?;
        let state = storage
            .parent()
            .and_then(Path::parent)
            .ok_or(CapsuleAllocationUnavailable::Runtime)?;
        let workspace = crate::native_v2_cli::local::recorded_workspace(storage)
            .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        let path = crate::native_v2_cli::local::local_workspace_lease_path(state, &workspace)
            .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        let lease = ControllerLease::acquire_workspace(&path, &workspace)
            .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        let store = ResticCheckpointStore::reopen(
            &self.checkpoint_directory,
            workspace,
            crate::native_v2_admission::writer_nodes(&stored.admitted),
        )
        .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        Ok(Some(RecoveredBranchCheckpoints {
            checkpoints: Arc::new(store),
            workspace_claim: Some(Box::new(PortableControllerClaim(Arc::new(lease)))),
        }))
    }

    fn retains_suspended_ledger(&self) -> bool {
        true
    }

    fn supports_environment_teardown(&self) -> bool {
        true
    }

    fn supports_request_ask(&self) -> bool {
        true
    }

    fn suspension_policy(&self) -> Option<crate::native_v2_wait::WaitPolicy> {
        Some(crate::native_v2_wait::WaitPolicy {
            in_place_threshold: self.wait_in_place_threshold,
            ..Default::default()
        })
    }
    async fn claim_controller(
        &self,
        run_id: &RunId,
    ) -> Result<Arc<dyn ExclusiveControllerClaim>, ControllerClaimUnavailable> {
        if run_id != &self.run_id || !self.lease.is_intact() {
            return Err(ControllerClaimUnavailable);
        }
        Ok(Arc::new(PortableControllerClaim(self.lease.clone())))
    }

    async fn allocate(
        &self,
        request: crate::native_v2_platform::CapsuleAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, CapsuleAllocationUnavailable> {
        self.require_run(request.run_id)?;
        if let Some(hooks) = &self.hooks {
            hooks.prepare(&request, self.loss_receiver.clone()).await?;
        }
        let runtime = self
            .runtime
            .lock()
            .await
            .take()
            .ok_or(CapsuleAllocationUnavailable::Runtime)?;
        let cleanup = match &self.hooks {
            Some(hooks) => Arc::new(HookCleanup {
                hooks: hooks.clone(),
                inner: runtime.cleanup,
            }),
            None => runtime.cleanup,
        };
        Ok(AllocatedCapsule {
            launch_controller: runtime.launch_controller,
            request_continuation: None,
            file_publisher: runtime.file_publisher,
            node_instance_floor: runtime.node_instance_floor,
            checkpoints: runtime.checkpoints,
            execution_seed: runtime.execution_seed,
            vector_seed: runtime.vector_seed,
            runner: runtime.runner,
            loss: self.loss_receiver.clone(),
            cleanup,
        })
    }

    async fn checkpoints(
        &self,
        params: openengine_cluster_protocol::RunCheckpointsParams,
    ) -> Result<
        openengine_cluster_protocol::RunCheckpointsResult,
        crate::native_v2_supervisor::checkpoints::CheckpointError,
    > {
        crate::native_v2_supervisor::checkpoints::list(&self.checkpoint_directory, params)
    }

    async fn destroy_or_confirm_absent(
        &self,
        run_id: &RunId,
        exit: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        if run_id != &self.run_id {
            return Err(CapsuleCleanupUnavailable);
        }
        if let Some(hooks) = &self.hooks {
            hooks.cleanup().await?;
        }
        if let Some(runtime) = self.runtime.lock().await.take() {
            runtime.cleanup.destroy_or_confirm_absent(exit).await?;
        } else if explicit_force_stop(exit, self.stopping.as_ref()) {
            if let Some(workspace) = &self.managed_workspace {
                // A reconstructed controller must exclude another folder owner too.
                let _lease = if self.workspace_lease.is_none() && workspace.exists() {
                    let state = self
                        .checkpoint_directory
                        .parent()
                        .and_then(Path::parent)
                        .and_then(Path::parent)
                        .ok_or(CapsuleCleanupUnavailable)?;
                    let path =
                        crate::native_v2_cli::local::local_workspace_lease_path(state, workspace)
                            .map_err(|_| CapsuleCleanupUnavailable)?;
                    Some(
                        ControllerLease::acquire_workspace(&path, workspace)
                            .map_err(|_| CapsuleCleanupUnavailable)?,
                    )
                } else {
                    None
                };
                remove_directory_if_present(workspace).map_err(|_| CapsuleCleanupUnavailable)?;
            }
            crate::native_v2_cli::local::release_workspace_inputs(
                self.checkpoint_directory
                    .parent()
                    .ok_or(CapsuleCleanupUnavailable)?,
            )
            .map_err(|_| CapsuleCleanupUnavailable)?;
            crate::native_v2_supervisor::checkpoints::discard_recorded_lineage(
                &self.checkpoint_directory,
            )
            .map_err(|_| CapsuleCleanupUnavailable)?;
        }
        Ok(CapsuleDestroyed::confirmed())
    }
}

struct PortableControllerClaim(Arc<ControllerLease>);

impl ExclusiveControllerClaim for PortableControllerClaim {}

impl Drop for PortableControllerClaim {
    fn drop(&mut self) {
        let _ = self.0.is_intact();
    }
}

fn monitor_workspace_and_lease(monitor: WorkspaceMonitor, loss: watch::Sender<bool>) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(WORKSPACE_MONITOR_INTERVAL).await;
            match workspace_monitor_action(&monitor) {
                WorkspaceMonitorAction::Continue => {}
                WorkspaceMonitorAction::Stop => return,
                WorkspaceMonitorAction::Lost => {
                    loss.send_replace(true);
                    return;
                }
            }
        }
    });
}

fn workspace_monitor_action(monitor: &WorkspaceMonitor) -> WorkspaceMonitorAction {
    let Some((controller_lease, workspace_lease)) = active_monitor_leases(monitor) else {
        return WorkspaceMonitorAction::Stop;
    };
    if workspace_is_lost(
        monitor.identity.is_current(&monitor.workspace),
        workspace_lease.is_intact(),
        controller_lease.is_intact(),
    ) {
        WorkspaceMonitorAction::Lost
    } else {
        WorkspaceMonitorAction::Continue
    }
}

fn active_monitor_leases(
    monitor: &WorkspaceMonitor,
) -> Option<(Arc<ControllerLease>, Arc<ControllerLease>)> {
    Some((
        monitor.controller_lease.upgrade()?,
        monitor.workspace_lease.upgrade()?,
    ))
}

fn workspace_is_lost(
    identity_is_current: bool,
    workspace_lease_is_intact: bool,
    controller_lease_is_intact: bool,
) -> bool {
    !identity_is_current || !workspace_lease_is_intact || !controller_lease_is_intact
}

async fn validate_existing_run(
    ledger: &dyn RunLedger,
    run_id: &RunId,
) -> Result<Option<crate::v2_run_ledger::RunSummary>, PortableControllerError> {
    let runs = ledger.list().await?;
    if runs.len() > 1 || runs.first().is_some_and(|run| &run.run_id != run_id) {
        return Err(PortableControllerError::DurableIdentity);
    }
    Ok(runs.into_iter().next())
}

#[derive(Clone, Debug)]
pub(crate) struct WorkspaceIdentity {
    _handle: Arc<std::fs::File>,
    identity: crate::execution::platform::FileIdentity,
}

impl WorkspaceIdentity {
    pub(crate) fn capture(path: &Path) -> Result<Self, PortableControllerError> {
        let file = crate::execution::platform::open_directory(path)
            .map_err(|_| PortableControllerError::Workspace)?;
        if !file.metadata().is_ok_and(|metadata| metadata.is_dir()) {
            return Err(PortableControllerError::Workspace);
        }
        let identity = crate::execution::platform::file_identity(&file)
            .map_err(|_| PortableControllerError::Workspace)?;
        Ok(Self {
            _handle: Arc::new(file),
            identity,
        })
    }

    pub(crate) fn is_current(&self, path: &Path) -> bool {
        crate::execution::platform::open_directory(path)
            .and_then(|file| crate::execution::platform::file_identity(&file))
            .is_ok_and(|identity| identity == self.identity)
    }
}

#[cfg(test)]
#[path = "controller/tests.rs"]
mod tests;
