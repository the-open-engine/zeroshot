//! Prepare and recover host-owned or local workspace checkpoint authority.

use super::*;

#[path = "registered.rs"]
mod registered;
pub(in crate::native_v2_hosting) use registered::NativeAllocator;
use crate::native_v2_admission::writer_nodes;
use crate::native_v2_hosting::HostedWorkspaceRequest;

/// Workspace replacement may have started; only this immutable restore can make it usable.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(in crate::native_v2_hosting) struct HostedPendingRestore {
    pub(in crate::native_v2_hosting) selection: CheckpointRestoreSelection,
    pub(in crate::native_v2_hosting) snapshot: checkpoints::filesystem::SnapshotId,
}

impl CapsuleBuildRequest<'_> {
    pub(super) fn continuing(&self, registered: bool) -> bool {
        registered
            && matches!(
                &self.retained_restore,
                Some((_, CheckpointRestoreSelection::Continue))
            )
    }

    pub(super) fn checkpoint_redactions(&self) -> Vec<String> {
        checkpoint_redactions(
            &self.preparation,
            self.checkout_token(),
            self.git_credentials,
        )
    }
}

pub(super) fn checkpoint_redactions(
    preparation: &CapsulePreparation,
    token: Option<&str>,
    credentials: Option<&GitTransportCredentials>,
) -> Vec<String> {
    let connections = preparation.environment.bootstrap_values();
    let git_secret = credentials.map(|credentials| match credentials {
        GitTransportCredentials::Https { password, .. } => password.as_str(),
        GitTransportCredentials::Ssh { private_key, .. } => private_key.as_str(),
    });
    crate::native_v2_capsule::provider_process::redaction_values(
        connections
            .values()
            .flat_map(|values| values.as_map().values().map(String::as_str))
            .chain(token)
            .chain(git_secret),
    )
}

pub(super) struct CapsuleBuildPaths {
    pub(super) workspace: PathBuf,
    pub(super) runtime_home: PathBuf,
}

impl CapsuleBuildPaths {
    pub(super) fn new(storage_root: &Path, run_id: &RunId) -> Self {
        let run_root = run_directory(storage_root, run_id);
        Self {
            workspace: run_root.join("workspace"),
            runtime_home: run_root.join("runtime"),
        }
    }
}

pub(super) struct PreparedCapsule {
    pub(super) request_continuation: Option<super::super::HostedRequestContinuation>,
    pub(super) filesystem: CapsuleFilesystem,
    pub(super) hosted_workspace: HostedWorkspace,
    pub(super) paths: CapsuleBuildPaths,
}

pub(super) struct WorkspacePreparation<'a> {
    pub(super) run_id: &'a RunId,
    pub(super) checkpoint_source: Option<&'a RunId>,
    pub(super) delivery_run_id: &'a RunId,
    pub(super) workspace: &'a Path,
    pub(super) admitted: &'a AdmittedRun,
    pub(super) state: &'a ProductionCapsuleState,
    pub(super) process_pool: HostedProcessPool,
    pub(super) redactions: &'a [String],
}

pub(super) struct FileInputPreparation {
    pub(super) process_pool: HostedProcessPool,
    pub(super) restored: bool,
}

impl ProductionCapsuleAllocator {
    // External storage prepares file bindings for each physical capsule. A locally retained
    // workspace keeps the original lineage's file authority through every successor.
    pub(super) fn file_input_owner<'a>(
        &self,
        run_id: &'a RunId,
        lineage: Option<&'a RunId>,
    ) -> &'a RunId {
        if self.config.workspace_storage.is_some() {
            run_id
        } else {
            lineage.unwrap_or(run_id)
        }
    }

    pub(super) fn accept_request_files(
        &self,
        request: crate::native_v2_files::inputs::InputAdmission<'_>,
    ) -> Result<crate::native_v2_files::inputs::FrozenFileInputs, String> {
        let Some(files) = &self.config.workspace_files else {
            let mut value = request.value.clone();
            crate::native_v2_files::inputs::visit(request.schema, &mut value, "", &mut |_, _| {
                Err("host does not enable file inputs".to_owned())
            })?;
            return Ok(crate::native_v2_files::inputs::FrozenFileInputs {
                run_id: request.run_id.clone(),
                value,
                claim: None,
            });
        };
        let recovery = read_recovery(&recovery_path(&self.config.storage_root, request.owner));
        let owner = self.file_input_owner(
            request.owner,
            recovery
                .as_ref()
                .and_then(|doc| doc.delivery_run_id.as_ref()),
        );
        let staging = if self.registered || crate::native_v2_hosting::kubernetes_worker() {
            crate::native_v2_files::registered::answer_sources(&request)?
        } else {
            Vec::new()
        };
        let frozen = files
            .freeze_answer_inputs(crate::native_v2_files::inputs::InputAdmission {
                owner,
                ..request
            })
            .map_err(|error| error.to_string())?;
        crate::native_v2_files::registered::release_answers(files, staging);
        Ok(frozen)
    }

    pub(super) fn release_refused_answer(
        &self,
        claim: &crate::native_v2_files::inputs::FileInputClaim,
    ) {
        if let Some(files) = &self.config.workspace_files {
            let _ = files.release_file_input_claim(claim);
        }
    }

    pub(super) fn release_request_uploads(
        &self,
        schema: &openengine_cluster_protocol::PayloadType,
        value: &serde_json::Value,
    ) {
        if let Some(files) = &self.config.workspace_files {
            let _ = files.release_staged_inputs(schema, value);
        }
    }

    pub(super) async fn release_disposed_inputs(
        &self,
        run_id: &RunId,
        origin: &RunId,
        exit: RunRuntimeExit,
    ) -> Result<(), CapsuleCleanupUnavailable> {
        if matches!(
            exit,
            RunRuntimeExit::Completed | RunRuntimeExit::ForceStopped
        ) && let Some(files) = &self.config.workspace_files
        {
            let owner = self.file_input_owner(run_id, Some(origin));
            files
                .release(owner)
                .map_err(|_| CapsuleCleanupUnavailable)?;
            files
                .release_file_inputs(owner)
                .map_err(|_| CapsuleCleanupUnavailable)?;
        }
        // Reopening external checkpoint storage after a park still needs this capsule's bindings.
        if !(exit == RunRuntimeExit::Suspended && self.config.workspace_storage.is_some())
            && !self.workspace_recovery(run_id).await.recoverable
        {
            if let Some(files) = &self.config.workspace_files {
                files
                    .release_file_input_part(run_id)
                    .map_err(|_| CapsuleCleanupUnavailable)?;
            }
        }
        Ok(())
    }

    pub(super) async fn discard_retained_workspace(
        &self,
        run_id: &RunId,
    ) -> Result<bool, CapsuleCleanupUnavailable> {
        let _turn = self.allocation_turns.lock(run_id).await;
        let root = run_directory(&self.config.storage_root, run_id);
        let metadata_path = recovery_path(&self.config.storage_root, run_id);
        let Some(mut document) = read_recovery(&metadata_path) else {
            return Ok(false);
        };
        if !document.recoverable {
            return Ok(false);
        }
        let delivery_run_id = document.delivery_run_id.as_ref().unwrap_or(run_id);
        checkpoints::discard_lineage(
            &checkpoint_directory(&self.config.storage_root, run_id),
            &checkpoint_repository(&self.config.storage_root, delivery_run_id),
        )
        .map_err(|_| CapsuleCleanupUnavailable)?;
        remove_run_directory(&root)?;
        if let Some(files) = &self.config.workspace_files {
            let owner = self.file_input_owner(run_id, Some(delivery_run_id));
            files
                .release(owner)
                .map_err(|_| CapsuleCleanupUnavailable)?;
            files
                .release_file_inputs(owner)
                .map_err(|_| CapsuleCleanupUnavailable)?;
        }
        document.recoverable = false;
        write_recovery(&metadata_path, &document)?;
        Ok(true)
    }

    pub(super) fn prepare_capsule_workspace(
        &self,
        pending: &PendingCapsule<'_>,
        request: &CapsuleBuildRequest<'_>,
        paths: &CapsuleBuildPaths,
    ) -> Result<CapsuleFilesystem, CapsuleAllocationUnavailable> {
        if request.install_source {
            pending.state.create_run_directory()?;
        } else {
            pending.state.capture_run_directory()?;
        }
        if request.transfer_retained_workspace {
            transfer_retained_workspace_to_writer(&paths.workspace, pending.process_pool)?;
        }
        let filesystem =
            (self.prepare_filesystem)(&paths.workspace, &paths.runtime_home, pending.process_pool)?;
        let identity = pending
            .process_pool
            .identity(HostedProcessScope::Environment)
            .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        #[cfg(test)]
        let owner = (!self.portable_test_processes()).then_some(identity);
        #[cfg(not(test))]
        let owner = Some(identity);
        environment::prepare_tools(&pending.state.run_root, owner)?;
        Ok(filesystem)
    }

    pub(super) fn prepare_file_inputs(
        &self,
        _request: &CapsuleBuildRequest<'_>,
        state: &ProductionCapsuleState,
        preparation: FileInputPreparation,
    ) -> Result<(), CapsuleAllocationUnavailable> {
        if let Some(files) = &self.config.workspace_files {
            let restart = false;
            state.materialize_inputs(files, restart, preparation)?;
        }
        Ok(())
    }

    pub(super) async fn prepare_live_file_inputs(
        &self,
        run_id: &RunId,
    ) -> Result<Vec<PathBuf>, String> {
        let state = self
            .active
            .lock()
            .await
            .get(run_id)
            .cloned()
            .ok_or("run is no longer active")?;
        let cleaned = state.cleanup_turn.lock().await;
        if *cleaned {
            return Err("run is no longer active".into());
        }
        let pool = state
            .process_pool
            .lock()
            .await
            .as_ref()
            .ok_or("run is no longer active")?
            .process_pool();
        let files = self
            .config
            .workspace_files
            .as_ref()
            .ok_or("host does not enable file inputs")?;
        let roots = state
            .materialize_inputs(
                files,
                false,
                FileInputPreparation {
                    process_pool: pool,
                    restored: false,
                },
            )
            .map_err(|_| "could not prepare accepted file inputs")?;
        crate::native_v2_files::WorkspaceFiles::canonical_input_roots(roots)
            .map_err(|error| error.to_string())
    }

    fn checkpoint_inputs(
        &self,
        owner: &RunId,
        admitted: &AdmittedRun,
    ) -> Result<Vec<PathBuf>, CapsuleAllocationUnavailable> {
        let Some(files) = &self.config.workspace_files else {
            return Ok(Vec::new());
        };
        let live = crate::native_v2_request::needs_live_file_inputs(
            &admitted.graph.root,
            self.registered || !self.request_grace().is_zero(),
        );
        files
            .checkpoint_input_roots(owner, live)
            .map_err(|_| CapsuleAllocationUnavailable::Runtime)
    }

    pub(super) async fn prepare_hosted_workspace(
        &self,
        request: WorkspacePreparation<'_>,
    ) -> Result<
        (
            HostedWorkspace,
            Option<super::super::HostedRequestContinuation>,
        ),
        CapsuleAllocationUnavailable,
    > {
        let directory = checkpoint_directory(&self.config.storage_root, request.run_id);
        let writers = writer_nodes(request.admitted);
        let inputs = self.checkpoint_inputs(&request.state.file_input_owner, request.admitted)?;
        if let Some(storage) = &self.config.workspace_storage {
            let storage_request = HostedWorkspaceRequest {
                run_id: request.run_id,
                workspace: request.workspace,
                checkpoint_directory: &directory,
                file_inputs: &inputs,
                workspace_checkpoints: request.admitted.runtime.workspace_checkpoints,
                writers,
            };
            let mut prepared = if request.checkpoint_source.is_some() {
                storage.reopen(storage_request).await
            } else {
                storage.prepare(storage_request).await
            }
            .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
            if prepared.request_continuation.is_some() && !self.config.request_ask {
                return Err(CapsuleAllocationUnavailable::Runtime);
            }
            if let Some(continuation) = &prepared.request_continuation {
                let openengine_cluster_protocol::RunSuspension::Request {
                    node,
                    request: question,
                    ..
                } = &continuation.suspension
                else {
                    return Err(CapsuleAllocationUnavailable::Runtime);
                };
                let verifier = crate::native_v2_request::find(&request.admitted.graph.root, node)
                    .ok_or(CapsuleAllocationUnavailable::Runtime)?;
                if verifier.worker.as_str() != crate::native_v2_request::ASK_WORKER_REF
                    || verifier.signals != question.signals
                    || verifier.output != question.output
                {
                    return Err(CapsuleAllocationUnavailable::Runtime);
                }
            }
            let continuation = prepared.request_continuation.clone();
            prepared
                .settle_request(request.run_id)
                .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
            transfer_retained_workspace_to_writer(request.workspace, request.process_pool)?;
            if let Some(id) = &prepared.delivery_run_id {
                request
                    .state
                    .restored_delivery_run_id
                    .set(id.clone())
                    .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
            }
            return Ok((prepared, continuation));
        }
        Ok((
            HostedWorkspace {
                history_through: None,
                workspace_prepared: false,
                resumed_from: None,
                comment_publications: None,
                checkpoints: local_checkpoint_store(
                    request.admitted.runtime.workspace_checkpoints,
                    checkpoints::ResticCheckpointStoreRequest {
                        directory,
                        repository: checkpoint_repository(
                            &self.config.storage_root,
                            request.delivery_run_id,
                        ),
                        workspace: request.workspace.to_owned(),
                        writers,
                    },
                    &checkpoint_directory(
                        &self.config.storage_root,
                        request.checkpoint_source.unwrap_or(request.run_id),
                    ),
                    |store| {
                        store
                            .with_file_inputs(inputs)
                            .with_redactions(request.redactions.to_vec())
                            .with_conversation_restore(
                                request.state.conversation_restore.get().cloned(),
                            )
                    },
                )?,
                execution_seed: Vec::new(),
                request_continuation: None,
                vector_seed: Vec::new(),
                delivery_run_id: None,
            },
            None,
        ))
    }
}

impl ProductionCapsuleState {
    // Materialization may fill missing roots. Never recreate a path still leased to this
    // writer: cleanup must first account for the directory originally handed to it.
    fn owned_input_roots(&self) -> std::io::Result<std::sync::MutexGuard<'_, BTreeSet<PathBuf>>> {
        let owned = self
            .file_inputs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for root in owned.iter() {
            crate::execution::platform::open_directory(root)?;
        }
        Ok(owned)
    }

    fn materialize_inputs(
        &self,
        files: &crate::native_v2_files::WorkspaceFiles,
        restart: bool,
        preparation: FileInputPreparation,
    ) -> Result<Vec<PathBuf>, CapsuleAllocationUnavailable> {
        let mut owned = self
            .owned_input_roots()
            .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        let owner = &self.file_input_owner;
        let roots = if preparation.restored {
            // Restored bytes are authoritative. Refuse missing roots instead of filling them from
            // original admission pins, and still acquire ownership/cleanup responsibility.
            let roots = files
                .file_input_roots(owner)
                .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
            for root in &roots {
                crate::execution::platform::open_directory(root)
                    .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
            }
            roots
        } else {
            files
                .materialize_file_inputs(owner, restart)
                .map_err(|_| CapsuleAllocationUnavailable::Runtime)?
        };
        if roots.is_empty() {
            return Ok(roots);
        }
        super::super::set_traversable_directory(&files.input_data_directory())
            .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let location = files
                .input_location(owner)
                .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
            std::fs::set_permissions(location, std::fs::Permissions::from_mode(0o755))
                .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        }
        for root in &roots {
            // Take cleanup responsibility before changing any ownership.
            if owned.insert(root.clone()) {
                transfer_retained_workspace_to_writer(root, preparation.process_pool)?;
            }
        }
        Ok(roots)
    }

    pub(super) fn reclaim_file_inputs(&self) -> Result<(), CapsuleCleanupUnavailable> {
        // This runs after process cleanup and before releasing the numeric identity lease,
        // including when allocation failed after transferring only some of the roots.
        let owned = self
            .owned_input_roots()
            .map_err(|_| CapsuleCleanupUnavailable)?;
        for root in owned.iter() {
            transfer_workspace_ownership(root, 0, 0).map_err(|_| CapsuleCleanupUnavailable)?;
            crate::execution::platform::private_directory(root)
                .map_err(|_| CapsuleCleanupUnavailable)?;
        }
        Ok(())
    }
}

impl ProductionCapsuleAllocator {
    pub(super) async fn recover_committed_file_publication(
        &self,
        stored: &crate::v2_run_ledger::StoredRun,
        request: &crate::native_v2_files::publication::FilePublication,
    ) -> Result<
        Option<crate::native_v2_platform::RecoveredFilePublication>,
        CapsuleAllocationUnavailable,
    > {
        let Some((store, identity)) = &self.config.file_store else {
            return Ok(None);
        };
        let files = {
            let store = store.clone();
            let identity = identity.clone();
            let request = request.clone();
            tokio::task::spawn_blocking(move || store.committed_receipt(&identity, &request))
                .await
                .map_err(|_| CapsuleAllocationUnavailable::Runtime)?
                .map_err(|_| CapsuleAllocationUnavailable::Runtime)?
        };
        let Some(files) = files else {
            return Ok(None);
        };
        let recovered = self.reopen_branch_checkpoints(stored).await?;
        Ok(Some(crate::native_v2_platform::RecoveredFilePublication {
            files,
            checkpoints: recovered.checkpoints,
        }))
    }

    pub(super) async fn reopen_branch_checkpoints(
        &self,
        stored: &crate::v2_run_ledger::StoredRun,
    ) -> Result<crate::native_v2_platform::RecoveredBranchCheckpoints, CapsuleAllocationUnavailable>
    {
        let run_id = &stored.snapshot.run_id;
        // Quiesce the original allocation before reusing its checkpoint authority. Suspension
        // cleanup retains the workspace; the replayed breakpoint owns its final disposition.
        self.destroy_capsule(run_id, super::CapsuleShutdown::ReopenCheckpoint)
            .await
            .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        let workspace = CapsuleBuildPaths::new(&self.config.storage_root, run_id).workspace;
        let directory = checkpoint_directory(&self.config.storage_root, run_id);
        let recovery = read_recovery(&recovery_path(&self.config.storage_root, run_id));
        let lineage = recovery
            .as_ref()
            .and_then(|doc| doc.delivery_run_id.as_ref());
        let owner = self.file_input_owner(run_id, lineage);
        let inputs = self.checkpoint_inputs(owner, &stored.admitted)?;
        let checkpoints = if let Some(storage) = &self.config.workspace_storage {
            storage
                .reopen(HostedWorkspaceRequest {
                    run_id,
                    workspace: &workspace,
                    checkpoint_directory: &directory,
                    file_inputs: &inputs,
                    workspace_checkpoints: stored.admitted.runtime.workspace_checkpoints,
                    writers: crate::native_v2_admission::writer_nodes(&stored.admitted),
                })
                .await
                .map_err(|_| CapsuleAllocationUnavailable::Runtime)?
                .checkpoints
        } else {
            local_checkpoint_store(
                stored.admitted.runtime.workspace_checkpoints,
                checkpoints::ResticCheckpointStoreRequest {
                    directory: directory.clone(),
                    repository: checkpoint_repository(&self.config.storage_root, owner),
                    workspace,
                    writers: crate::native_v2_admission::writer_nodes(&stored.admitted),
                },
                &directory,
                |store| store.with_file_inputs(inputs),
            )?
        };
        Ok(crate::native_v2_platform::RecoveredBranchCheckpoints {
            checkpoints,
            workspace_claim: None,
        })
    }
}

// When snapshots are off, only the delivery receipts survive. Neither fresh
// allocation nor re-opening a committed publication needs a Restic executable.
fn local_checkpoint_store(
    enabled: bool,
    request: checkpoints::ResticCheckpointStoreRequest,
    fallback: &Path,
    configure: impl FnOnce(ResticCheckpointStore) -> ResticCheckpointStore,
) -> Result<Arc<dyn RunCheckpointStore>, CapsuleAllocationUnavailable> {
    if !enabled {
        return Ok(Arc::new(checkpoints::DeliveryCheckpointStore::new(
            request.repository,
        )));
    }
    let store = ResticCheckpointStore::new_with_fallback(request, Some(fallback))
        .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
    Ok(Arc::new(configure(store)))
}

pub(super) fn transfer_retained_workspace_to_writer(
    workspace: &Path,
    process_pool: HostedProcessPool,
) -> Result<(), CapsuleAllocationUnavailable> {
    let writer = process_pool
        .identity(HostedProcessScope::Writer)
        .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
    if transfer_workspace_ownership(workspace, writer.uid(), writer.gid()).is_err() {
        let _ = transfer_workspace_ownership(workspace, 0, 0);
        return Err(CapsuleAllocationUnavailable::Runtime);
    }
    Ok(())
}

impl ProductionCapsuleAllocator {
    pub(super) fn resolve_retained_restore(
        &self,
        run_id: &RunId,
        restore_workspace: bool,
        selection: CheckpointRestoreSelection,
    ) -> Result<CheckpointRestore, CheckpointError> {
        let recovery = read_recovery(&recovery_path(&self.config.storage_root, run_id));
        let owner = recovery
            .as_ref()
            .and_then(|doc| doc.delivery_run_id.as_ref())
            .unwrap_or(run_id);
        let repository = checkpoint_repository(&self.config.storage_root, owner);
        checkpoints::resolve_restore(
            CheckpointRestore {
                restore_workspace,
                directory: checkpoint_directory(&self.config.storage_root, run_id),
                selection,
            },
            &repository,
        )
    }

    fn validate_retained_checkpoint(
        &self,
        source_run_id: &RunId,
        selection: CheckpointRestoreSelection,
    ) -> Result<(), CapsuleAllocationUnavailable> {
        self.resolve_retained_restore(source_run_id, false, selection)
            .and_then(|restore| checkpoints::validate_selection(&restore))
            .map_err(|_| CapsuleAllocationUnavailable::Runtime)
    }

    pub(super) fn validate_retained_selection(
        &self,
        source_run_id: &RunId,
        (selection, restore_workspace): (&CheckpointRestoreSelection, bool),
    ) -> Result<(), CapsuleAllocationUnavailable> {
        self.validate_pending_restore(source_run_id, (selection, restore_workspace))?;
        let selection = match selection {
            CheckpointRestoreSelection::Continue => return Ok(()),
            // Keeping the current files installs nothing. A file discard at the graph entry
            // installs the prepared root, which a run without that snapshot cannot provide.
            CheckpointRestoreSelection::Latest if !restore_workspace => return Ok(()),
            CheckpointRestoreSelection::Latest => CheckpointRestoreSelection::Root,
            selection => selection.clone(),
        };
        self.validate_retained_checkpoint(source_run_id, selection)
    }

    pub(super) fn validate_pending_restore(
        &self,
        run_id: &RunId,
        (selection, restore_workspace): (&CheckpointRestoreSelection, bool),
    ) -> Result<(), CapsuleAllocationUnavailable> {
        let recovery = read_recovery(&recovery_path(&self.config.storage_root, run_id));
        let Some(pending) = recovery.and_then(|doc| doc.pending_restore) else {
            return Ok(());
        };
        let selection = match selection {
            CheckpointRestoreSelection::Latest => CheckpointRestoreSelection::Root,
            selection => selection.clone(),
        };
        if !restore_workspace || selection != pending.selection {
            return Err(CapsuleAllocationUnavailable::Runtime);
        }
        let snapshot = self
            .resolve_retained_restore(run_id, true, selection)
            .and_then(|restore| checkpoints::pin(&restore))
            .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        if snapshot != pending.snapshot {
            return Err(CapsuleAllocationUnavailable::Runtime);
        }
        Ok(())
    }

    pub(super) async fn restore_retained_workspace(
        &self,
        (source_run_id, run_id, selection, restore_workspace): (
            &RunId,
            &RunId,
            CheckpointRestoreSelection,
            bool,
        ),
        workspace: &Path,
        redactions: &[String],
    ) -> Result<Vec<crate::full_v1_reducer::DurableExecution>, CapsuleAllocationUnavailable> {
        if selection == CheckpointRestoreSelection::Continue {
            return Ok(Vec::new());
        }
        if selection == CheckpointRestoreSelection::Latest && !restore_workspace {
            return Ok(Vec::new());
        }
        let selection = if selection == CheckpointRestoreSelection::Latest {
            CheckpointRestoreSelection::Root
        } else {
            selection
        };
        let restore = self
            .resolve_retained_restore(source_run_id, restore_workspace, selection)
            .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        let pending = self.record_pending_restore(run_id, &restore)?;
        let seed = checkpoints::restore_with(
            &restore,
            workspace,
            checkpoints::RestoreOptions {
                redactions,
                ..Default::default()
            },
        )
        .await
        .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        if let Some((path, mut recovery)) = pending {
            recovery.pending_restore = None;
            write_recovery(&path, &recovery).map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        }
        Ok(seed)
    }
    fn record_pending_restore(
        &self,
        run_id: &RunId,
        restore: &CheckpointRestore,
    ) -> Result<Option<(PathBuf, HostedRecoveryDocument)>, CapsuleAllocationUnavailable> {
        if !restore.restore_workspace {
            return Ok(None);
        }
        self.validate_pending_restore(run_id, (&restore.selection, true))?;
        let path = recovery_path(&self.config.storage_root, run_id);
        let mut recovery = read_recovery(&path).ok_or(CapsuleAllocationUnavailable::Runtime)?;
        recovery.pending_restore = Some(HostedPendingRestore {
            selection: restore.selection.clone(),
            snapshot: checkpoints::pin(restore)
                .map_err(|_| CapsuleAllocationUnavailable::Runtime)?,
        });
        write_recovery(&path, &recovery).map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        Ok(Some((path, recovery)))
    }
}

pub(super) fn storage_key(domain: &str, run_id: &RunId) -> String {
    let data = format!("zeroshot/native-v2/{domain}/v1\0{}", run_id.as_str());
    format!("{:x}", Sha256::digest(data))
}

pub(super) fn run_directory(root: &Path, run_id: &RunId) -> PathBuf {
    root.join("runs").join(storage_key("workspace", run_id))
}

pub(in crate::native_v2_hosting) fn checkpoint_directory(root: &Path, run_id: &RunId) -> PathBuf {
    root.join("checkpoints")
        .join(storage_key("workspace-checkpoints", run_id))
}

pub(in crate::native_v2_hosting) fn checkpoint_repository(
    root: &Path,
    delivery_run_id: &RunId,
) -> PathBuf {
    let key = storage_key("workspace-checkpoint-repository", delivery_run_id);
    root.join("checkpoint-repositories").join(key)
}

pub(super) fn controller_lock_path(root: &Path, run_id: &RunId) -> PathBuf {
    let key = storage_key("controller-lease", run_id);
    root.join(format!("controller-{key}.lock"))
}

pub(super) fn remove_run_directory(path: &Path) -> Result<(), CapsuleCleanupUnavailable> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(CapsuleCleanupUnavailable),
    };
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(CapsuleCleanupUnavailable);
    }
    std::fs::remove_dir_all(path).map_err(|_| CapsuleCleanupUnavailable)
}
