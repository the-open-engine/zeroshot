//! Engine-defined recovery boundaries with host-owned workspace storage.
//!
//! Snapshot bytes and execution prerequisites stay private. Public clients select an immutable
//! checkpoint ID; they never supply paths, execution histories, or provider session state.

#[path = "native_v2_checkpoints/catalog.rs"]
mod catalog;
#[path = "native_v2_checkpoints/history.rs"]
mod history;
pub(crate) use history::{resolve_restore, checkpoint_history_through, surviving_checkpoints};
#[path = "native_v2_checkpoints/prepared_root.rs"]
mod prepared_root;
pub(crate) use prepared_root::owe_prepared_root;
#[path = "native_v2_checkpoints/filesystem.rs"]
pub mod filesystem;
#[path = "native_v2_checkpoints/restic.rs"]
pub(crate) mod restic;
#[cfg(test)]
#[path = "native_v2_checkpoints/tests.rs"]
mod tests;

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use openengine_cluster_protocol::{
    CheckpointId, NodeName, RunCheckpoint, RunCheckpointsParams, RunCheckpointsResult, RunId,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::full_v1_reducer::{DurableExecution, DurableExecutionState, ExecutionBoundary};
use filesystem::SnapshotId;
use crate::native_v2_runner::conversations::ConversationFiles;

#[derive(Debug, Error)]
#[error("workspace checkpoint is unavailable: {0}")]
pub struct CheckpointError(#[from] pub std::io::Error);

#[derive(Debug, Error)]
#[error("controller is stopping")]
struct CheckpointStopped;

fn stopped() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Interrupted, CheckpointStopped)
}

impl CheckpointError {
    /// Only an explicit stop with confirmed native process cleanup carries this marker.
    pub(crate) fn was_stopped(&self) -> bool {
        self.0
            .get_ref()
            .is_some_and(|cause| cause.is::<CheckpointStopped>())
    }
}

/// Workspace operations run only at an engine-defined boundary with no live executions.
/// Delivery receipt retention is independent of workspace capture and graph history.
#[async_trait]
pub trait RunCheckpointStore: Send + Sync {
    /// Standalone runs capture the root under supervisor cleanup before the first dispatch.
    fn capture_root_on_start(&self) -> bool {
        false
    }

    /// C0: original admitted graph/input and fully prepared workspace/input bytes, after startup
    /// and before any node. Hosted v2 stores retain it for the run's entire recovery lifetime.
    /// Called only for fresh preparation with snapshots enabled. Restore must return these bytes
    /// as already prepared, so mutable-input materialization is not repeated. Startup runs again.
    async fn prepared_root(
        &self,
        _admitted: &crate::native_v2_contract::AdmittedRun,
    ) -> Result<(), CheckpointError> {
        Ok(())
    }

    /// Exact settled pre-node ledger prefix, including structural/control progress to `boundary`.
    /// No execution is live. Hosts retain `(run_id, through_cursor]` with the checkpoint's bytes
    /// and seed. A restored selection re-entering this same boundary without graph progress must
    /// reuse its checkpoint, even though a new physical ledger contains imported prerequisites.
    /// Forward snapshots of parked parallel/map branches remain private and are not rewind points.
    async fn enter_settled(&self, point: SettledCheckpoint<'_>) -> Result<(), CheckpointError> {
        self.enter(point.boundary, point.history).await
    }
    /// Attach the owning supervisor's existing run-log sink, when this store captures workspaces.
    fn set_run_log(&self, _run_id: RunId, _ledger: Arc<dyn crate::v2_run_ledger::RunLedger>) {}

    /// Optional private checkpoint payload. Save these files alongside the next workspace
    /// snapshot, outside the exported workspace tree. Older hosts may omit them.
    async fn retain_conversations(
        &self,
        _files: Option<ConversationFiles>,
    ) -> Result<(), CheckpointError> {
        Ok(())
    }

    /// Return the selected checkpoint's private payload, independently of workspace restoration.
    /// None preserves compatibility with checkpoints and hosts predating conversation capture.
    async fn restored_conversations(&self) -> Option<ConversationFiles> {
        None
    }

    /// Publish complete suspension history and the vector record before disposing allocation.
    /// A concurrent suspend request can require republishing; replace the previous full snapshot.
    async fn suspend(
        &self,
        _history: &[DurableExecution],
        _vectors: &[openengine_cluster_protocol::RunVector],
    ) -> Result<(), CheckpointError> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "workspace storage does not support suspension",
        )
        .into())
    }

    /// Reconcile acknowledged delivery facts before recovery, without capturing workspace bytes.
    /// Reject conflicting generations and never replace a newer retained generation.
    async fn retain_delivery_state(
        &self,
        state: &crate::native_v2_contract::DeliveryCheckpoint,
    ) -> Result<(), CheckpointError>;

    /// Latest owned delivery facts across the recovery lineage, independent of selected history.
    async fn delivery_state(
        &self,
    ) -> Result<Option<crate::native_v2_contract::DeliveryCheckpoint>, CheckpointError>;

    async fn enter(
        &self,
        boundary: &ExecutionBoundary,
        history: &[DurableExecution],
    ) -> Result<(), CheckpointError>;

    async fn finish(&self, history: &[DurableExecution]) -> Result<(), CheckpointError>;

    /// Best-effort post-terminal garbage collection. A failure must not change run truth.
    async fn discard(&self) -> Result<(), CheckpointError> {
        Ok(())
    }
}

/// Borrowed only for the quiescent checkpoint callback. The cursor identifies the complete
/// prefix; it is not inferred from the last worker completion (controls may follow it).
pub struct SettledCheckpoint<'a> {
    pub run_id: &'a RunId,
    pub through_cursor: &'a openengine_cluster_protocol::Cursor,
    pub boundary: &'a ExecutionBoundary,
    pub history: &'a [DurableExecution],
}

/// Recovery-lineage facts remain durable even when workspace snapshots are disabled.
/// This store never discovers Restic or reads/copies workspace contents.
pub(crate) struct DeliveryCheckpointStore {
    repository: PathBuf,
    lock: Mutex<()>,
}

impl DeliveryCheckpointStore {
    #[must_use]
    pub(crate) fn new(repository: PathBuf) -> Self {
        Self {
            repository,
            lock: Mutex::new(()),
        }
    }

    fn read(
        &self,
    ) -> Result<Option<crate::native_v2_contract::DeliveryCheckpoint>, CheckpointError> {
        match catalog::read(&self.repository.join("delivery-state.json")) {
            Ok(state) => Ok(Some(state)),
            Err(CheckpointError(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn retain(
        &self,
        checkpoints: impl IntoIterator<Item = crate::native_v2_contract::DeliveryCheckpoint>,
    ) -> Result<(), CheckpointError> {
        let mut retained = self.read()?;
        let original = retained.clone();
        for checkpoint in checkpoints {
            retained =
                crate::native_v2_contract::DeliveryCheckpoint::latest(retained, Some(checkpoint))
                    .map_err(catalog::invalid)?;
        }
        if retained != original
            && let Some(retained) = retained
        {
            crate::execution::platform::private_directory(&self.repository)?;
            catalog::write_atomic(&self.repository.join("delivery-state.json"), &retained)?;
        }
        Ok(())
    }
}

#[async_trait]
impl RunCheckpointStore for DeliveryCheckpointStore {
    async fn suspend(
        &self,
        _history: &[DurableExecution],
        _vectors: &[openengine_cluster_protocol::RunVector],
    ) -> Result<(), CheckpointError> {
        // Local continuation history and vectors are already durable in the run ledger.
        // Disabling snapshots must not prevent a later request from suspending there.
        Ok(())
    }

    async fn retain_delivery_state(
        &self,
        state: &crate::native_v2_contract::DeliveryCheckpoint,
    ) -> Result<(), CheckpointError> {
        let _guard = self.lock.lock().await;
        self.retain([state.clone()])
    }

    async fn delivery_state(
        &self,
    ) -> Result<Option<crate::native_v2_contract::DeliveryCheckpoint>, CheckpointError> {
        let _guard = self.lock.lock().await;
        self.read()
    }

    async fn enter(
        &self,
        _boundary: &ExecutionBoundary,
        history: &[DurableExecution],
    ) -> Result<(), CheckpointError> {
        self.finish(history).await
    }

    async fn finish(&self, history: &[DurableExecution]) -> Result<(), CheckpointError> {
        let _guard = self.lock.lock().await;
        self.retain(
            history
                .iter()
                .filter_map(|execution| execution.delivery_checkpoint().cloned()),
        )
    }

    async fn discard(&self) -> Result<(), CheckpointError> {
        let _guard = self.lock.lock().await;
        match std::fs::remove_file(self.repository.join("delivery-state.json")) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

/// Private bootstrap selection. The controller restores it after acquiring workspace ownership.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CheckpointRestore {
    pub directory: PathBuf,
    #[serde(default = "restore_workspace_default")]
    pub restore_workspace: bool,
    pub selection: CheckpointRestoreSelection,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase", tag = "kind")]
pub enum CheckpointRestoreSelection {
    Latest,
    Root,
    Continue,
    Checkpoint { checkpoint_id: CheckpointId },
}

fn restore_workspace_default() -> bool {
    true
}

impl CheckpointRestoreSelection {
    pub(crate) fn checkpoint_id(&self) -> Option<&CheckpointId> {
        match self {
            Self::Checkpoint { checkpoint_id } => Some(checkpoint_id),
            Self::Latest | Self::Root | Self::Continue => None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RecoveryPoint {
    version: u32,
    descriptor: RunCheckpoint,
    snapshot: SnapshotId,
    seed_format: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    history_through: Option<openengine_cluster_protocol::Cursor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    entry_boundary: Option<ExecutionBoundary>,
}

/// Restore stages are private siblings of the workspace so final replacement stays on one
/// filesystem.
const RESTORE_STAGE_PREFIX: &str = ".zeroshot-restore-";
const STORAGE_FORMAT: u32 = 1;
const RECOVERY_POINT_FORMAT: u32 = 1;
const CHECKPOINT_SEED_FORMAT: u32 = 1;

/// Versioned private reducer state used only by selected checkpoint continuation.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CheckpointSeed {
    format: u32,
    executions: Vec<DurableExecution>,
}

impl CheckpointSeed {
    #[must_use]
    pub fn new(executions: Vec<DurableExecution>) -> Self {
        Self {
            format: CHECKPOINT_SEED_FORMAT,
            executions,
        }
    }

    pub fn read(path: &Path) -> Result<Self, CheckpointError> {
        let seed: Self =
            serde_json::from_reader(BufReader::new(File::open(path)?)).map_err(|_| {
                catalog::invalid(
                    "checkpoint seed is incompatible; restart from the latest workspace",
                )
            })?;
        if seed.format != CHECKPOINT_SEED_FORMAT {
            return Err(catalog::invalid(
                "checkpoint seed is incompatible; restart from the latest workspace",
            ));
        }
        Ok(seed)
    }

    pub fn write_atomic(&self, path: &Path) -> Result<(), CheckpointError> {
        let parent = path
            .parent()
            .ok_or_else(|| catalog::invalid("checkpoint seed path has no parent"))?;
        crate::execution::platform::private_directory(parent)?;
        let temporary = parent.join(format!(".seed-{}.tmp", uuid::Uuid::now_v7()));
        let mut file = crate::execution::platform::private_file(
            &temporary,
            crate::execution::platform::FileAccess::CreateNew,
        )?;
        let result = (|| {
            serde_json::to_writer(&mut file, self)
                .map_err(|_| catalog::invalid("checkpoint seed cannot be encoded"))?;
            file.flush()?;
            file.sync_all()?;
            drop(file);
            crate::execution::platform::commit_file(&temporary, path, parent)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        result
    }

    #[must_use]
    pub fn into_executions(self) -> Vec<DurableExecution> {
        self.executions
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct StorageConfiguration {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    inputs: Vec<PathBuf>,
    format: u32,
    repository: PathBuf,
    program: restic::ResticProgram,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct StoredSnapshot {
    format: u32,
    restic_snapshot: String,
}

#[derive(Deserialize, Serialize)]
struct ForwardSnapshot {
    history_digest: String,
    snapshot: SnapshotId,
}

impl ForwardSnapshot {
    fn load(path: &Path, history_digest: &str) -> Result<Option<SnapshotId>, CheckpointError> {
        match catalog::read::<Self>(path) {
            Ok(record) if record.history_digest == history_digest => Ok(Some(record.snapshot)),
            Ok(_) => Err(catalog::invalid("parked checkpoint history changed")),
            Err(CheckpointError(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn history_digest(history: &[DurableExecution]) -> Result<String, CheckpointError> {
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        serde_json::to_writer(&mut digest, history)
            .map_err(|_| catalog::invalid("invalid checkpoint history"))?;
        Ok(format!("{:x}", digest.finalize()))
    }
}

#[derive(Default)]
struct CaptureState {
    boundary: Option<ExecutionBoundary>,
    snapshot: Option<SnapshotId>,
    restic_snapshot: Option<restic::SnapshotId>,
    last_writer: Option<u64>,
    file_answers: usize,
    initialized: bool,
}

/// Deduplicated local and direct-target storage backed by one Restic recovery-lineage repository.
pub struct ResticCheckpointStore {
    capture_root_on_start: bool,
    inputs: Vec<PathBuf>,
    run_log: OnceLock<(RunId, Arc<dyn crate::v2_run_ledger::RunLedger>)>,
    redactions: Vec<String>,
    #[cfg(test)]
    restic_deadline: Option<Instant>,
    stopping: Option<tokio::sync::watch::Receiver<bool>>,
    directory: PathBuf,
    repository: PathBuf,
    program: restic::ResticProgram,
    workspace: PathBuf,
    writers: BTreeSet<NodeName>,
    state: Arc<Mutex<CaptureState>>,
    delivery: DeliveryCheckpointStore,
    conversations: Mutex<Option<ConversationFiles>>,
    conversation_restore: Option<CheckpointRestore>,
}

pub(crate) struct ResticCheckpointStoreRequest {
    pub(crate) directory: PathBuf,
    pub(crate) repository: PathBuf,
    pub(crate) workspace: PathBuf,
    pub(crate) writers: BTreeSet<NodeName>,
}

#[cfg(test)]
pub(crate) struct ResticCheckpointStoreTestConfig {
    pub(crate) directory: PathBuf,
    pub(crate) repository: PathBuf,
    pub(crate) workspace: PathBuf,
    pub(crate) writers: BTreeSet<NodeName>,
    pub(crate) program: restic::ResticProgram,
}

fn copy_checkpoint_inputs(
    inputs: &[PathBuf],
    snapshot_root: &Path,
    operation: &filesystem::SnapshotOperation,
) -> std::io::Result<()> {
    if inputs.is_empty() {
        return Ok(());
    }
    let destination = snapshot_root.join("inputs");
    crate::execution::platform::private_directory(&destination)?;
    for (index, root) in inputs.iter().enumerate() {
        operation.copy(root, &destination.join(index.to_string()))?;
    }
    Ok(())
}

impl ResticCheckpointStore {
    pub fn new(
        directory: PathBuf,
        repository: PathBuf,
        workspace: PathBuf,
        writers: BTreeSet<NodeName>,
    ) -> Result<Self, CheckpointError> {
        Self::new_with_fallback(
            ResticCheckpointStoreRequest {
                directory,
                repository,
                workspace,
                writers,
            },
            None,
        )
    }

    /// A parked local group has already published its entry checkpoint and storage configuration.
    pub(crate) fn reopen(
        directory: &Path,
        workspace: PathBuf,
        writers: BTreeSet<NodeName>,
    ) -> Result<Self, CheckpointError> {
        let config = storage_configuration(directory)?;
        let request = ResticCheckpointStoreRequest {
            directory: directory.to_owned(),
            repository: config.repository,
            workspace,
            writers,
        };
        let mut store = Self::from_program(request, config.program.for_restore()?);
        store.inputs = config.inputs;
        // Entry capture already initialized this repository. Recovery can use a relocated
        // Restic binary without rewriting the original storage configuration.
        store.state = Arc::new(Mutex::new(CaptureState {
            initialized: true,
            ..Default::default()
        }));
        Ok(store)
    }

    pub(crate) fn new_with_fallback(
        request: ResticCheckpointStoreRequest,
        fallback: Option<&Path>,
    ) -> Result<Self, CheckpointError> {
        let program = restic::ResticProgram::discover().or_else(|error| {
            let Some(directory) = fallback else {
                return Err(error);
            };
            let configuration = match storage_configuration(directory) {
                Ok(configuration) => configuration,
                Err(CheckpointError(missing)) if missing.kind() == std::io::ErrorKind::NotFound => {
                    return Err(error);
                }
                Err(CheckpointError(error)) => return Err(error),
            };
            configuration.program.for_restore()
        });
        #[cfg(test)]
        let program = program.or_else(|_| {
            crate::execution::platform::private_directory(&request.repository)?;
            restic::ResticProgram::fake(&request.repository)
        });
        Ok(Self::from_program(request, program?))
    }

    fn from_program(request: ResticCheckpointStoreRequest, program: restic::ResticProgram) -> Self {
        let ResticCheckpointStoreRequest {
            directory,
            repository,
            workspace,
            writers,
        } = request;
        Self {
            capture_root_on_start: false,
            inputs: Vec::new(),
            run_log: OnceLock::new(),
            redactions: Vec::new(),
            #[cfg(test)]
            restic_deadline: None,
            conversations: Mutex::new(None),
            conversation_restore: None,
            stopping: None,
            delivery: DeliveryCheckpointStore::new(repository.clone()),
            directory,
            repository,
            program,
            workspace,
            writers,
            state: Arc::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_program(config: ResticCheckpointStoreTestConfig) -> Self {
        Self::from_program(
            ResticCheckpointStoreRequest {
                directory: config.directory,
                repository: config.repository,
                workspace: config.workspace,
                writers: config.writers,
            },
            config.program,
        )
    }

    #[must_use]
    pub fn with_file_inputs(mut self, inputs: Vec<PathBuf>) -> Self {
        self.inputs = inputs;
        self
    }

    pub(crate) fn with_root_capture_on_start(mut self, capture: bool) -> Self {
        self.capture_root_on_start = capture;
        self
    }

    /// A successor that starts at a selected checkpoint re-enters that entry without a second
    /// capture. Hosts that extract the selection's conversations themselves use only this.
    #[must_use]
    pub(crate) fn with_selected_entry(mut self, selection: Option<&CheckpointRestore>) -> Self {
        if let Some(state) = Arc::get_mut(&mut self.state) {
            state.get_mut().boundary = history::entry_boundary(selection, &self.repository);
        }
        self
    }

    /// The store extracts the selection's conversations when the supervisor initializes.
    #[must_use]
    pub fn with_conversation_restore(mut self, selection: Option<CheckpointRestore>) -> Self {
        self = self.with_selected_entry(selection.as_ref());
        self.conversation_restore = selection;
        self
    }

    /// The controller's environment may be cleared; credentials stay in its private bootstrap.
    pub(crate) fn with_redactions(mut self, redactions: Vec<String>) -> Self {
        self.redactions = redactions;
        self
    }

    pub(crate) fn with_stop_request(
        mut self,
        stopping: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Self {
        self.stopping = stopping;
        self
    }

    #[cfg(all(test, unix))]
    pub(crate) fn with_restic_deadline(mut self, deadline: Instant) -> Self {
        self.restic_deadline = Some(deadline);
        self
    }

    fn last_writer(&self, history: &[DurableExecution]) -> Result<Option<u64>, CheckpointError> {
        if history.iter().any(|execution| {
            matches!(execution.state, DurableExecutionState::Active)
                && execution
                    .branch
                    .as_ref()
                    .is_none_or(|branch| branch.suspension.is_none())
        }) {
            return Err(catalog::invalid("cannot snapshot active executions"));
        }
        Ok(history
            .iter()
            .filter(|execution| self.writers.contains(&execution.occurrence.node))
            .map(|execution| execution.execution.get())
            .max())
    }

    async fn capture_if_changed(
        &self,
        state: &mut CaptureState,
        history: &[DurableExecution],
    ) -> Result<SnapshotId, CheckpointError> {
        let last_writer = self.last_writer(history)?;
        let file_answers = history
            .iter()
            .filter(|e| e.branch.as_ref().is_some_and(|b| b.received_files))
            .count();
        if (state.last_writer, state.file_answers) == (last_writer, file_answers) {
            if let Some(snapshot) = &state.snapshot {
                return Ok(snapshot.clone());
            }
        }
        self.log_capture(false).await;
        if !state.initialized {
            self.prepare_storage().await?;
            state.initialized = true;
        }
        let directory = self.directory.clone();
        let workspace = self.workspace.clone();
        let operation = filesystem::SnapshotOperation::current(self.stopping.clone());
        let conversations = self.conversations.lock().await.clone();
        let inputs = self.inputs.clone();
        let operation_stop = self.stopping.clone();
        let (captured, skipped_sockets) = tokio::task::spawn_blocking(move || {
            let captured = (|| {
                let stages = directory.join("staging");
                crate::execution::platform::private_directory(&stages)?;
                let stage = filesystem::private_stage(&stages, ".capture-")?;
                // Windows canonicalization gives descendants an extended-length path. Accepted
                // input names can otherwise exceed MAX_PATH inside this nested snapshot stage.
                let stage_root = stage.path().canonicalize()?;
                let snapshot = filesystem::capture_with(
                    &workspace,
                    &stage_root.join("snapshots"),
                    &(),
                    &operation,
                )?;
                let snapshot_root = stage_root.join("snapshots").join(snapshot.as_str());
                copy_checkpoint_inputs(&inputs, &snapshot_root, &operation)?;
                if let Some(conversations) = conversations {
                    // This optional payload must never prevent workspace checkpoint publication.
                    let target = snapshot_root.join("conversations");
                    let request = operation_stop
                        .clone()
                        .unwrap_or_else(|| tokio::sync::watch::channel(false).1);
                    if crate::native_v2_capsule::provider_process::copy_workspace_entry_until_stopped(
                        conversations.directory(),
                        &target,
                        &crate::execution::driver::DriverCancellation::new(request),
                    )
                    .is_err()
                    {
                        let _ = std::fs::remove_dir_all(target);
                    }
                }
                Ok::<_, std::io::Error>((stage, snapshot))
            })();
            (captured, operation.into_skipped_sockets())
        })
        .await
        .map_err(|_| catalog::invalid("checkpoint capture task failed"))?;
        // Persistent log sinks may need the blocking pool, so release the copier before logging.
        for path in skipped_sockets {
            if let Some((run_id, ledger)) = self.run_log.get()
                && let Ok(event) = super::logging::checkpoint_skipped_socket_log(&path)
            {
                let _ = ledger.append(run_id, vec![event]).await;
            }
        }
        let (stage, snapshot) = captured?;
        let source = stage.path().join("snapshots").join(snapshot.as_str());
        let restic_snapshot = self
            .restic()
            .backup(&source, state.restic_snapshot.as_ref())
            .await?;
        let record = StoredSnapshot {
            format: STORAGE_FORMAT,
            restic_snapshot: restic_snapshot.as_str().to_owned(),
        };
        catalog::write_atomic(&snapshot_path(&self.directory, &snapshot), &record)?;
        state.snapshot = Some(snapshot.clone());
        state.restic_snapshot = Some(restic_snapshot);
        state.last_writer = last_writer;
        state.file_answers = file_answers;
        self.log_capture(true).await;
        Ok(snapshot)
    }

    /// The receipt can outlive an interrupted publication of the latest checkpoint pointer.
    async fn forward_snapshot(
        &self,
        history: &[DurableExecution],
    ) -> Result<SnapshotId, CheckpointError> {
        let history_digest = ForwardSnapshot::history_digest(history)?;
        let path = self.directory.join("forward.json");
        let mut state = self.state.lock().await;
        if let Some(snapshot) = ForwardSnapshot::load(&path, &history_digest)? {
            return Ok(snapshot);
        }
        self.delivery.finish(history).await?;
        let snapshot = self.capture_if_changed(&mut state, history).await?;
        catalog::write_atomic(
            &path,
            &ForwardSnapshot {
                history_digest,
                snapshot: snapshot.clone(),
            },
        )?;
        Ok(snapshot)
    }

    async fn log_capture(&self, completed: bool) {
        if let Some((run_id, ledger)) = self.run_log.get()
            && let Ok(event) = super::logging::checkpoint_capture_log(completed)
        {
            // Milestones have no authority over checkpoint publication or cancellation.
            let _ = ledger.append(run_id, vec![event]).await;
        }
    }

    async fn prepare_storage(&self) -> Result<(), CheckpointError> {
        crate::execution::platform::private_directory(&self.directory)?;
        let expected = StorageConfiguration {
            inputs: self.inputs.clone(),
            format: STORAGE_FORMAT,
            repository: std::path::absolute(&self.repository)?,
            program: self.program.clone(),
        };
        publish_storage_configuration(&self.directory, &expected)?;
        self.restic().initialize().await?;
        Ok(())
    }

    fn restic(&self) -> restic::Repository {
        let repository = restic::Repository::new(self.program.clone(), self.repository.clone())
            .with_redactions(self.redactions.clone())
            .with_stop_request(self.stopping.clone());
        #[cfg(test)]
        let repository = match self.restic_deadline {
            Some(deadline) => repository.with_deadline(deadline),
            None => repository,
        };
        repository
    }
}

fn publish_storage_configuration(
    directory: &Path,
    expected: &StorageConfiguration,
) -> Result<(), CheckpointError> {
    let path = directory.join("storage.json");
    match catalog::read::<StorageConfiguration>(&path) {
        Ok(existing) if &existing == expected => Ok(()),
        Ok(_) => Err(catalog::invalid("checkpoint storage configuration changed")),
        Err(CheckpointError(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            catalog::write_atomic(&path, expected)
        }
        Err(error) => Err(error),
    }
}

#[async_trait]
impl RunCheckpointStore for ResticCheckpointStore {
    fn capture_root_on_start(&self) -> bool {
        self.capture_root_on_start
    }

    async fn prepared_root(
        &self,
        _admitted: &crate::native_v2_contract::AdmittedRun,
    ) -> Result<(), CheckpointError> {
        let mut state = self.state.lock().await;
        let snapshot = self.capture_if_changed(&mut state, &[]).await?;
        catalog::write_atomic(&self.directory.join("root.json"), &snapshot)?;
        // Only a saved root ends the debt: a part that failed or stopped before this point
        // dispatched no node and leaves the capture to its successor.
        if let Some(storage) = self.directory.parent() {
            prepared_root::settle_prepared_root(storage)?;
        }
        // The first boundary can follow preparation-time mutations. C0 is immutable and must
        // not become the cached pre-node checkpoint solely because both have empty history.
        state.snapshot = None;
        Ok(())
    }

    async fn enter_settled(&self, point: SettledCheckpoint<'_>) -> Result<(), CheckpointError> {
        self.enter_at(
            point.boundary,
            point.history,
            Some(crate::native_v2_observability::lineage::part_cursor(
                point.run_id,
                point.through_cursor,
            )),
        )
        .await
    }

    fn set_run_log(&self, run_id: RunId, ledger: Arc<dyn crate::v2_run_ledger::RunLedger>) {
        let _ = self.run_log.set((run_id, ledger));
    }

    async fn retain_conversations(
        &self,
        files: Option<ConversationFiles>,
    ) -> Result<(), CheckpointError> {
        *self.conversations.lock().await = files;
        Ok(())
    }

    async fn restored_conversations(&self) -> Option<ConversationFiles> {
        let selection = self.conversation_restore.as_ref()?;
        restore_checkpoint_conversations(selection, self.stopping.clone(), &self.redactions).await
    }

    async fn suspend(
        &self,
        history: &[DurableExecution],
        _vectors: &[openengine_cluster_protocol::RunVector],
    ) -> Result<(), CheckpointError> {
        if !history.iter().any(|execution| {
            execution
                .branch
                .as_ref()
                .is_some_and(|branch| branch.suspension.is_some())
        }) {
            return Ok(());
        }
        let snapshot = self.forward_snapshot(history).await?;
        catalog::write_atomic(&self.directory.join("latest.json"), &snapshot)?;
        Ok(())
    }

    async fn retain_delivery_state(
        &self,
        state: &crate::native_v2_contract::DeliveryCheckpoint,
    ) -> Result<(), CheckpointError> {
        self.delivery.retain_delivery_state(state).await
    }

    async fn delivery_state(
        &self,
    ) -> Result<Option<crate::native_v2_contract::DeliveryCheckpoint>, CheckpointError> {
        self.delivery.delivery_state().await
    }

    async fn enter(
        &self,
        boundary: &ExecutionBoundary,
        history: &[DurableExecution],
    ) -> Result<(), CheckpointError> {
        self.enter_at(boundary, history, None).await
    }

    async fn finish(&self, history: &[DurableExecution]) -> Result<(), CheckpointError> {
        let mut state = self.state.lock().await;
        self.delivery.finish(history).await?;
        let snapshot = self.capture_if_changed(&mut state, history).await?;
        catalog::write_atomic(&self.directory.join("latest.json"), &snapshot)?;
        Ok(())
    }

    async fn discard(&self) -> Result<(), CheckpointError> {
        self.conversations.lock().await.take();
        discard_lineage(&self.directory, &self.repository)
    }
}

pub fn discard_lineage(directory: &Path, repository: &Path) -> Result<(), CheckpointError> {
    remove_lineage_catalogs(directory, repository)?;
    remove_if_present(repository)
}

/// Reject redirected repository roots before local discard changes recovery data.
pub(crate) fn open_workspace_repository(
    repository: &Path,
) -> Result<Option<std::fs::File>, CheckpointError> {
    match crate::execution::platform::open_directory(repository) {
        Ok(directory) => Ok(Some(directory)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Local explicit discard keeps delivery receipts needed by a later restart, including
/// receipts newer than the predecessor's last completed execution.
pub(crate) fn discard_workspace_lineage(
    directory: &Path,
    repository: &Path,
) -> Result<bool, CheckpointError> {
    // Validate before removing catalogs too: read_dir follows a symlink/reparse root and
    // would otherwise delete unrelated entries in its target.
    let _repository = open_workspace_repository(repository)?;
    let mut discarded = remove_lineage_catalogs(directory, repository)?;
    let entries = match std::fs::read_dir(repository) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(discarded),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_name() == "delivery-state.json" {
            continue;
        }
        if entry.file_type()?.is_dir() {
            remove_if_present(&entry.path())?;
        } else {
            std::fs::remove_file(entry.path())?;
        }
        discarded = true;
    }
    Ok(discarded)
}

pub(crate) fn discard_recorded_lineage(directory: &Path) -> Result<(), CheckpointError> {
    let configuration: StorageConfiguration = match catalog::read(&directory.join("storage.json")) {
        Ok(configuration) => configuration,
        Err(error) if error.0.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if configuration.format != STORAGE_FORMAT {
        return Err(catalog::invalid("unsupported checkpoint storage format"));
    }
    discard_lineage(directory, &configuration.repository)
}

#[must_use]
pub fn restore_selection(
    from: Option<&openengine_cluster_protocol::RunResumeFrom>,
) -> CheckpointRestoreSelection {
    match from {
        Some(openengine_cluster_protocol::RunResumeFrom::Checkpoint { checkpoint_id }) => {
            CheckpointRestoreSelection::Checkpoint {
                checkpoint_id: checkpoint_id.clone(),
            }
        }
        _ => CheckpointRestoreSelection::Latest,
    }
}

pub fn validate_selection(selection: &CheckpointRestore) -> Result<(), CheckpointError> {
    pin(selection).map(|_| ())
}

/// Resolves a selection to the immutable snapshot its restore installs and checks that the
/// snapshot's storage record and the selected execution seed are readable. No workspace changes.
pub fn pin(selection: &CheckpointRestore) -> Result<SnapshotId, CheckpointError> {
    let snapshot = selected_snapshot(selection)?;
    stored_snapshot(&selection.directory, &snapshot)?;
    selected_seed(selection)?;
    Ok(snapshot)
}

fn selected_snapshot(selection: &CheckpointRestore) -> Result<SnapshotId, CheckpointError> {
    match &selection.selection {
        CheckpointRestoreSelection::Root => catalog::read(&selection.directory.join("root.json")),
        CheckpointRestoreSelection::Latest | CheckpointRestoreSelection::Continue => {
            catalog::latest(&selection.directory)
        }
        CheckpointRestoreSelection::Checkpoint { checkpoint_id } => {
            Ok(catalog::point(&selection.directory, checkpoint_id)?.snapshot)
        }
    }
}

/// Restart imports no seed; a selected checkpoint continues from its settled prerequisites.
pub(crate) fn selected_seed(
    selection: &CheckpointRestore,
) -> Result<Vec<DurableExecution>, CheckpointError> {
    match &selection.selection {
        CheckpointRestoreSelection::Latest
        | CheckpointRestoreSelection::Root
        | CheckpointRestoreSelection::Continue => Ok(Vec::new()),
        CheckpointRestoreSelection::Checkpoint { checkpoint_id } => Ok(CheckpointSeed::read(
            &catalog::seed_path(&selection.directory, checkpoint_id),
        )?
        .into_executions()),
    }
}

pub fn list(
    directory: &Path,
    params: RunCheckpointsParams,
) -> Result<RunCheckpointsResult, CheckpointError> {
    catalog::list(directory, params)
}

/// One restore owned by a controller start. The owner names the private stage, so a later
/// attempt can remove exactly the stage an interrupted one left behind.
#[derive(Clone, Copy, Debug)]
pub struct RestoreAttempt<'a> {
    pub owner: &'a RunId,
    /// End of controller preparation. Restic stops, with its process tree confirmed gone, here.
    pub deadline: Instant,
}

#[derive(Default)]
pub(crate) struct RestoreOptions<'a> {
    pub(crate) attempt: Option<RestoreAttempt<'a>>,
    pub(crate) stopping: Option<tokio::sync::watch::Receiver<bool>>,
    pub(crate) redactions: &'a [String],
}

pub async fn restore(
    selection: &CheckpointRestore,
    workspace: &Path,
) -> Result<Vec<DurableExecution>, CheckpointError> {
    restore_with(selection, workspace, RestoreOptions::default()).await
}

/// Restores like [`restore`] within one bounded, owner-named attempt. Repeating the same pinned
/// selection after an interruption at any step installs the complete snapshot again.
pub async fn restore_attempt(
    selection: &CheckpointRestore,
    workspace: &Path,
    attempt: RestoreAttempt<'_>,
) -> Result<Vec<DurableExecution>, CheckpointError> {
    restore_with(
        selection,
        workspace,
        RestoreOptions {
            attempt: Some(attempt),
            ..Default::default()
        },
    )
    .await
}

/// Removes the stage an interrupted attempt by `owner` left beside `workspace`, if any.
/// The caller must first confirm that the attempt's controller has stopped.
pub fn remove_restore_stage(workspace: &Path, owner: &RunId) -> Result<(), CheckpointError> {
    Ok(filesystem::remove_disposable_tree(&restore_stage_path(
        workspace, owner,
    )?)?)
}

fn restore_stage_path(workspace: &Path, owner: &RunId) -> Result<PathBuf, CheckpointError> {
    let owner = uuid::Uuid::parse_str(owner.as_str())
        .map_err(|_| catalog::invalid("restore owner is not a run identity"))?;
    Ok(restore_parent(workspace)?.join(format!("{RESTORE_STAGE_PREFIX}{owner}")))
}

fn restore_parent(workspace: &Path) -> Result<&Path, CheckpointError> {
    workspace
        .parent()
        .ok_or_else(|| catalog::invalid("workspace has no parent directory"))
}

/// With a stop request, workspace replacement runs on the blocking pool and outlives a dropped
/// future. Await this restore to its end before cleaning up or releasing the workspace.
pub(crate) async fn restore_with(
    selection: &CheckpointRestore,
    workspace: &Path,
    options: RestoreOptions<'_>,
) -> Result<Vec<DurableExecution>, CheckpointError> {
    if !selection.restore_workspace {
        return selected_seed(selection);
    }
    let RestoreOptions {
        attempt,
        stopping,
        redactions,
    } = options;
    let progress = RestoreProgress {
        started: Instant::now(),
        deadline: attempt.map(|attempt| attempt.deadline),
    };
    let resolving = "resolving the checkpoint";
    let snapshot =
        selected_snapshot(selection).map_err(|error| progress.failed(resolving, error))?;
    let (configuration, restic_snapshot) = stored_snapshot(&selection.directory, &snapshot)
        .map_err(|error| progress.failed(resolving, error))?;
    // Read the prerequisites first: a damaged seed must fail before the workspace changes.
    let seed = selected_seed(selection)
        .map_err(|error| progress.failed("reading the execution seed", error))?;
    let program = configuration
        .program
        .for_restore()
        .map_err(|error| progress.failed("locating restic", error))?;
    let repository = restic::Repository::new(program, configuration.repository)
        .with_redactions(redactions.to_vec());
    let repository = match progress.deadline {
        Some(deadline) => repository.with_deadline(deadline),
        None => repository,
    };
    let repository = repository.with_stop_request(stopping.clone());
    repository
        .initialize()
        .await
        .map_err(|error| progress.failed("opening the checkpoint repository", error))?;
    let extracting = "extracting the snapshot";
    let stage = match attempt {
        Some(attempt) => restore_stage_path(workspace, attempt.owner)
            .and_then(|path| Ok(filesystem::owned_stage(&path)?)),
        None => restore_parent(workspace)
            .and_then(|parent| Ok(filesystem::private_stage(parent, RESTORE_STAGE_PREFIX)?)),
    }
    .map_err(|error| progress.failed(extracting, error))?;
    let snapshots = stage.path().join("snapshots");
    let restored = snapshots.join(snapshot.as_str());
    crate::execution::platform::private_directory(&snapshots)
        .and_then(|()| crate::execution::platform::private_directory(&restored))
        .map_err(|error| progress.failed(extracting, error))?;
    repository
        .restore(&restic_snapshot, &restored)
        .await
        .map_err(|error| progress.failed(extracting, error))?;
    // The complete stage is validated before the first workspace change. Replacement ignores the
    // deadline: stopping it halfway would itself leave a partial checkout. The CLI's stop grace
    // covers it; a hard stop from here on is repaired by repeating this restore completely.
    let replaced = match stopping {
        // Only the local controller passes a stop request, and it awaits this restore to its end.
        // The blocking pool lets replacement observe the request; nothing abandons that task.
        Some(stopping) => {
            let operation = filesystem::SnapshotOperation::current(Some(stopping));
            let workspace = workspace.to_owned();
            tokio::task::spawn_blocking(move || {
                // Retain the disposable stage until validation and replacement have both completed.
                let _stage = stage;
                restore_staged_checkpoint(&restored, &workspace, &configuration.inputs, &operation)
            })
            .await
            .map_err(|_| catalog::invalid("checkpoint replacement task failed"))?
        }
        // Hosted preparation drops this future on force-stop or at its timeout and then cleans up
        // the workspace. Replacement therefore stays inside one poll: no writer outlives the drop.
        None => restore_staged_checkpoint(
            &restored,
            workspace,
            &configuration.inputs,
            &filesystem::SnapshotOperation::uncancelled(),
        ),
    };
    replaced.map_err(|error| progress.failed("replacing the workspace", error))?;
    Ok(seed)
}

fn restore_staged_checkpoint(
    restored: &Path,
    workspace: &Path,
    inputs: &[PathBuf],
    operation: &filesystem::SnapshotOperation,
) -> std::io::Result<()> {
    let mut stages = Vec::new();
    for (index, root) in inputs.iter().enumerate() {
        let parent = root
            .parent()
            .ok_or_else(|| std::io::Error::other("input root has no parent"))?;
        let stage = filesystem::private_stage(parent, ".input-restore-")?;
        operation.copy(
            &restored.join("inputs").join(index.to_string()),
            &stage.path().join("tree"),
        )?;
        stages.push((stage, root));
    }
    filesystem::restore_staged_with(restored, workspace, operation)?;
    for (stage, root) in stages {
        crate::native_v2_files::inputs::remove_input_tree(root)?;
        std::fs::rename(stage.path().join("tree"), root)?;
    }
    Ok(())
}

struct RestoreProgress {
    started: Instant,
    deadline: Option<Instant>,
}

impl RestoreProgress {
    /// Names the step that failed and the elapsed restore time. Causes stay bounded and private.
    fn failed(&self, step: &str, error: impl Into<CheckpointError>) -> CheckpointError {
        let CheckpointError(error) = error.into();
        let elapsed = self.started.elapsed().as_secs_f64();
        let message = if error.kind() == std::io::ErrorKind::TimedOut
            && self
                .deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
        {
            format!("{step} reached the preparation deadline after {elapsed:.1} s ({error})")
        } else {
            format!("{step} failed after {elapsed:.1} s: {error}")
        };
        CheckpointError(std::io::Error::new(error.kind(), message))
    }
}

fn remove_if_present(path: &Path) -> Result<(), CheckpointError> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn remove_lineage_catalogs(directory: &Path, repository: &Path) -> Result<bool, CheckpointError> {
    let mut removed = false;
    for candidate in lineage_catalogs(directory, repository)? {
        removed |= candidate.try_exists()?;
        remove_if_present(&candidate)?;
    }
    Ok(removed)
}

/// Catalogs removed together with this repository. Local discard checks ownership of every
/// listed run before using the same deletion path as force-stop.
pub(crate) fn lineage_catalogs(
    directory: &Path,
    repository: &Path,
) -> Result<Vec<PathBuf>, CheckpointError> {
    let expected = std::path::absolute(repository)?;
    let mut candidates = vec![directory.to_owned()];

    if let Some(parent) = directory.parent()
        && let Ok(entries) = std::fs::read_dir(parent)
    {
        candidates.extend(entries.filter_map(Result::ok).filter_map(|entry| {
            entry
                .file_type()
                .ok()
                .filter(|kind| kind.is_dir() && !kind.is_symlink())
                .map(|_| entry.path())
        }));
    }
    if let Some(root) = repository.parent().and_then(Path::parent)
        && let Ok(entries) = std::fs::read_dir(root.join("runs"))
    {
        candidates.extend(entries.filter_map(Result::ok).filter_map(|entry| {
            entry
                .file_type()
                .ok()
                .filter(|kind| kind.is_dir() && !kind.is_symlink())
                .map(|_| entry.path().join("checkpoints"))
        }));
    }

    candidates.sort();
    candidates.dedup();
    let mut catalogs = Vec::new();
    for candidate in candidates {
        let matches = candidate == directory
            || catalog::read::<StorageConfiguration>(&candidate.join("storage.json"))
                .ok()
                .and_then(|configuration| std::path::absolute(configuration.repository).ok())
                .is_some_and(|configured| configured == expected);
        if matches {
            catalogs.push(candidate);
        }
    }
    Ok(catalogs)
}

fn stored_snapshot(
    directory: &Path,
    point: &SnapshotId,
) -> Result<(StorageConfiguration, restic::SnapshotId), CheckpointError> {
    let configuration = storage_configuration(directory)?;
    let record: StoredSnapshot = catalog::read(&snapshot_path(directory, point))?;
    if record.format != STORAGE_FORMAT {
        return Err(catalog::invalid("unsupported stored snapshot format"));
    }
    let snapshot = restic::SnapshotId::parse(record.restic_snapshot)?;
    Ok((configuration, snapshot))
}

fn storage_configuration(directory: &Path) -> Result<StorageConfiguration, CheckpointError> {
    let configuration: StorageConfiguration = catalog::read(&directory.join("storage.json"))?;
    if configuration.format != STORAGE_FORMAT {
        return Err(catalog::invalid("unsupported checkpoint storage format"));
    }
    Ok(configuration)
}

#[cfg(test)]
pub(crate) fn fake_checkpoint_store(
    root: &Path,
    directory: PathBuf,
    workspace: PathBuf,
    writers: BTreeSet<NodeName>,
) -> ResticCheckpointStore {
    ResticCheckpointStore::with_program(ResticCheckpointStoreTestConfig {
        directory,
        repository: root.join("repository"),
        workspace,
        writers,
        program: restic::ResticProgram::fake(root).expect("fake restic is available"),
    })
}

fn snapshot_path(directory: &Path, snapshot: &SnapshotId) -> PathBuf {
    directory
        .join("snapshots")
        .join(format!("{}.json", snapshot.as_str()))
}

async fn restore_conversations(
    selection: &CheckpointRestore,
    stopping: Option<tokio::sync::watch::Receiver<bool>>,
    redactions: &[String],
) -> Result<Option<ConversationFiles>, CheckpointError> {
    let snapshot = match selected_snapshot(selection) {
        // No pointer or catalog entry means no such checkpoint, so no conversation either.
        Err(CheckpointError(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        snapshot => snapshot?,
    };
    let (configuration, restic_snapshot) = stored_snapshot(&selection.directory, &snapshot)?;
    let repository = restic::Repository::new(
        configuration.program.for_restore()?,
        configuration.repository,
    )
    .with_redactions(redactions.to_vec())
    .with_stop_request(stopping);
    let stage = tempfile::Builder::new()
        .prefix("zeroshot-checkpoint-conversations-")
        .tempdir()?;
    repository.initialize().await?;
    repository
        .restore_conversations(&restic_snapshot, stage.path())
        .await?;
    let directory = stage.path().join("conversations");
    if !directory.is_dir() {
        return Ok(None);
    }
    // Drop the independently extracted workspace immediately; it is never installed.
    let workspace = stage.path().join("workspace");
    let _ = filesystem::remove_disposable_tree(&workspace);
    let retained = ConversationFiles::staged(stage);
    Ok(Some(ConversationFiles::nested(retained, directory)))
}

/// The conversations a successor starts with. `source` is its predecessor's checkpoint directory
/// with the successor's selection: a continuation or a selected checkpoint names them itself. A
/// restart starts with the ones its source started with, or with new ones when its source
/// recorded none. The choice is recorded in `own`, the successor's checkpoint directory.
pub(crate) fn successor_conversations(
    source: CheckpointRestore,
    own: &Path,
) -> Result<CheckpointRestore, CheckpointError> {
    const ORIGIN: &str = "conversation-origin.json";
    let origin = source;
    catalog::write_atomic(&own.join(ORIGIN), &origin)?;
    Ok(origin)
}

pub(crate) async fn restore_checkpoint_conversations(
    selection: &CheckpointRestore,
    stopping: Option<tokio::sync::watch::Receiver<bool>>,
    redactions: &[String],
) -> Option<ConversationFiles> {
    if matches!(
        selection.selection,
        CheckpointRestoreSelection::Latest | CheckpointRestoreSelection::Root
    ) {
        return None;
    }
    restore_conversations(selection, stopping, redactions)
        .await
        .unwrap_or_else(|_| Some(ConversationFiles::unrestorable()))
}

impl ResticCheckpointStore {
    async fn enter_at(
        &self,
        boundary: &ExecutionBoundary,
        history: &[DurableExecution],
        history_through: Option<openengine_cluster_protocol::Cursor>,
    ) -> Result<(), CheckpointError> {
        let mut state = self.state.lock().await;
        self.delivery.finish(history).await?;
        if state.boundary.as_ref() == Some(boundary) {
            if !state.initialized {
                self.prepare_storage().await?;
                state.initialized = true;
            }
            return Ok(());
        }
        let snapshot = self.capture_if_changed(&mut state, history).await?;
        let directory = self.directory.clone();
        let boundary = boundary.clone();
        let history = history.to_vec();
        let recorded_boundary = boundary.clone();
        tokio::task::spawn_blocking(move || {
            catalog::publish(&directory, boundary, snapshot, (history, history_through))
        })
        .await
        .map_err(|_| catalog::invalid("checkpoint publication task failed"))??;
        state.boundary = Some(recorded_boundary);
        Ok(())
    }
}

/// Only the catalog and history cut are observation data. Never transfer seeds, files or
/// the repository password to the coordinator.
#[cfg(feature = "kubernetes")]
#[derive(Serialize, Deserialize)]
pub(crate) struct CheckpointIndex {
    entries: Vec<RunCheckpoint>,
    cuts: Vec<Option<openengine_cluster_protocol::Cursor>>,
}

#[cfg(feature = "kubernetes")]
pub(crate) fn export_index(directory: &Path) -> Result<CheckpointIndex, CheckpointError> {
    let entries = catalog::index(directory)?;
    let cuts = entries
        .iter()
        .map(|entry| catalog::point(directory, &entry.checkpoint_id).map(|p| p.history_through))
        .collect::<Result<_, _>>()?;
    Ok(CheckpointIndex { entries, cuts })
}

#[cfg(feature = "kubernetes")]
impl CheckpointIndex {
    pub(crate) fn install(&self, directory: &Path) -> Result<(), CheckpointError> {
        if self.entries.len() != self.cuts.len() {
            return Err(catalog::invalid("invalid checkpoint inventory"));
        }
        for (entry, cut) in self.entries.iter().zip(&self.cuts) {
            let path = catalog::point_path(directory, &entry.checkpoint_id);
            if !path.try_exists()? {
                catalog::write_atomic(&path, cut)?;
            }
        }
        if catalog::index(directory)? != self.entries {
            catalog::write_atomic(&directory.join("index.json"), &self.entries)?;
        }
        Ok(())
    }
}
