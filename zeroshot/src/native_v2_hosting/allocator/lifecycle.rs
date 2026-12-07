//! Allocation, cancellation cleanup and retained handoffs serialize only their own runs.
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Weak};

use openengine_cluster_protocol::RunId;
use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::native_v2_platform::{CapsuleAllocationUnavailable, RetainedAllocationUnavailable};
use crate::native_v2_platform::{CapsuleCleanupUnavailable, CapsuleDestroyed};
use crate::native_v2_supervisor::RunRuntimeExit;
use super::{
    CleanupRunRequest, checkpoint_directory, checkpoint_repository, cleanup_run_directory,
    cleanup_state, confirmed_retained_workspace, run_directory, ProductionCapsuleAllocator,
    RetainedAllocationPaths, read_recovery, retained_claim_failure, failed_run_directory_state,
    FailedRunDirectoryState, HostedRecoveryDocument, RetainedAllocationClaim, recovery_path,
    write_recovery,
};

const MAX_RECOVERY_LINEAGE_DEPTH: usize = 64;

#[derive(Default)]
pub(super) struct AllocationTurns {
    runs: Mutex<BTreeMap<RunId, Weak<Mutex<()>>>>,
}

impl AllocationTurns {
    pub async fn lock(&self, run_id: &RunId) -> OwnedMutexGuard<()> {
        let turn = {
            let mut runs = self.runs.lock().await;
            runs.retain(|_, turn| turn.strong_count() > 0);
            if let Some(turn) = runs.get(run_id).and_then(Weak::upgrade) {
                turn
            } else {
                let turn = Arc::new(Mutex::new(()));
                runs.insert(run_id.clone(), Arc::downgrade(&turn));
                turn
            }
        };
        turn.lock_owned().await
    }

    pub async fn lock_retained(
        &self,
        source: &RunId,
        successor: &RunId,
    ) -> Result<(OwnedMutexGuard<()>, OwnedMutexGuard<()>), CapsuleAllocationUnavailable> {
        // Stable ordering also protects against opposing handoffs without a global queue.
        match source.cmp(successor) {
            std::cmp::Ordering::Less => {
                let source_turn = self.lock(source).await;
                Ok((source_turn, self.lock(successor).await))
            }
            std::cmp::Ordering::Greater => {
                let successor_turn = self.lock(successor).await;
                Ok((self.lock(source).await, successor_turn))
            }
            std::cmp::Ordering::Equal => Err(CapsuleAllocationUnavailable::Runtime),
        }
    }
}

impl ProductionCapsuleAllocator {
    pub(super) async fn begin_retained_allocation(
        &self,
        source: &RunId,
        successor: &RunId,
        paths: &RetainedAllocationPaths,
    ) -> Result<(RunId, OwnedMutexGuard<()>), RetainedAllocationUnavailable> {
        let (source_turn, successor_turn) = self
            .allocation_turns
            .lock_retained(source, successor)
            .await?;
        if self.active.lock().await.contains_key(successor)
            || self.allocated.lock().await.contains(successor)
        {
            return Err(CapsuleAllocationUnavailable::Runtime.into());
        }
        // Resume reserves and moves the workspace before asynchronous preparation. Reuse only
        // that exact durable handoff; never claim another source or a different successor.
        if let Some(document) = read_recovery(&paths.source_recovery)
            && document.successor_run_id.as_ref() == Some(successor)
        {
            let next =
                read_recovery(&paths.run_recovery).ok_or(CapsuleAllocationUnavailable::Runtime)?;
            let delivery_run_id = document
                .delivery_run_id
                .clone()
                .ok_or(CapsuleAllocationUnavailable::Runtime)?;
            if document.recoverable
                || document.run_id.as_ref() != Some(source)
                || next.recoverable
                || next.run_id.as_ref() != Some(successor)
                || next.resumed_from.as_ref() != Some(source)
                || next.delivery_run_id.as_ref() != Some(&delivery_run_id)
                || next.successor_run_id.is_some()
                || paths.source_root.exists()
                || !matches!(
                    failed_run_directory_state(&paths.run_root)?,
                    FailedRunDirectoryState::Retained
                )
            {
                return Err(CapsuleAllocationUnavailable::Runtime.into());
            }
            return Ok((delivery_run_id, successor_turn));
        }
        let claim = self.claim_retained_allocation(source, successor, paths)?;
        if std::fs::rename(&paths.source_root, &paths.run_root).is_err() {
            return Err(retained_claim_failure(paths, &claim.original_source));
        }
        // The source is durably claimed. Only the successor owns the moved workspace now.
        drop(source_turn);
        Ok((claim.delivery_run_id, successor_turn))
    }

    pub(super) fn claim_retained_allocation(
        &self,
        source_run_id: &RunId,
        run_id: &RunId,
        paths: &RetainedAllocationPaths,
    ) -> Result<RetainedAllocationClaim, RetainedAllocationUnavailable> {
        let mut source =
            read_recovery(&paths.source_recovery).ok_or(CapsuleAllocationUnavailable::Runtime)?;
        if !source.recoverable || source.successor_run_id.is_some() || paths.run_root.exists() {
            return Err(CapsuleAllocationUnavailable::Runtime.into());
        }
        let delivery_run_id =
            retained_delivery_run_id(&self.config.storage_root, source_run_id, &source)
                .ok_or(CapsuleAllocationUnavailable::Runtime)?;
        let original_source = HostedRecoveryDocument {
            recoverable: true,
            run_id: Some(source_run_id.clone()),
            delivery_run_id: Some(delivery_run_id.clone()),
            resumed_from: source.resumed_from.clone(),
            pending_restore: source.pending_restore.clone(),
            successor_run_id: None,
        };
        source.recoverable = false;
        source.run_id = Some(source_run_id.clone());
        source.delivery_run_id = Some(delivery_run_id.clone());
        source.successor_run_id = Some(run_id.clone());
        let successor = HostedRecoveryDocument {
            recoverable: false,
            run_id: Some(run_id.clone()),
            delivery_run_id: Some(delivery_run_id.clone()),
            resumed_from: Some(source_run_id.clone()),
            pending_restore: source.pending_restore.clone(),
            successor_run_id: None,
        };
        if write_recovery(&paths.source_recovery, &source)
            .and_then(|()| write_recovery(&paths.run_recovery, &successor))
            .is_err()
        {
            return Err(retained_claim_failure(paths, &original_source));
        }
        Ok(RetainedAllocationClaim {
            delivery_run_id,
            original_source,
        })
    }
}

pub(super) fn retained_delivery_run_id(
    root: &Path,
    run_id: &RunId,
    document: &HostedRecoveryDocument,
) -> Option<RunId> {
    let mut lineage_run_id = run_id.clone();
    let mut lineage = document.clone();
    for _ in 0..MAX_RECOVERY_LINEAGE_DEPTH {
        if let Some(delivery_run_id) = lineage.delivery_run_id {
            return Some(delivery_run_id);
        }
        let Some(predecessor) = lineage.resumed_from else {
            return Some(lineage_run_id);
        };
        lineage_run_id = predecessor;
        let Some(predecessor_document) = read_recovery(&recovery_path(root, &lineage_run_id))
        else {
            return Some(lineage_run_id);
        };
        lineage = predecessor_document;
    }
    None
}

pub(super) fn transfer_workspace_ownership(path: &Path, uid: u32, gid: u32) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        if unsafe { libc::geteuid() } != 0 {
            return Ok(());
        }
        transfer_entry_ownership(path, uid, gid)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (path, uid, gid);
        Err(std::io::Error::other(
            "hosted workspace ownership transfer requires Linux",
        ))
    }
}

#[cfg(target_os = "linux")]
fn transfer_entry_ownership(path: &Path, uid: u32, gid: u32) -> std::io::Result<()> {
    let metadata = std::fs::symlink_metadata(path)?;
    if metadata.is_dir() && !metadata.file_type().is_symlink() {
        for entry in std::fs::read_dir(path)? {
            transfer_entry_ownership(&entry?.path(), uid, gid)?;
        }
    }
    std::os::unix::fs::lchown(path, Some(uid), Some(gid))
}

/// A recovered barrier still needs to publish the workspace. A completed suspension can dispose
/// the local copy once external storage has acknowledged its private checkpoint.
#[derive(Clone, Copy)]
pub(super) enum CapsuleShutdown {
    ReopenCheckpoint,
    Exit(RunRuntimeExit),
}

impl From<RunRuntimeExit> for CapsuleShutdown {
    fn from(exit: RunRuntimeExit) -> Self {
        Self::Exit(exit)
    }
}

impl CapsuleShutdown {
    pub(super) fn exit(self) -> RunRuntimeExit {
        match self {
            Self::ReopenCheckpoint => RunRuntimeExit::Suspended,
            Self::Exit(exit) => exit,
        }
    }

    pub(super) fn dispose_hosted_workspace(self) -> bool {
        matches!(self, Self::Exit(RunRuntimeExit::Suspended))
    }
}

impl ProductionCapsuleAllocator {
    pub(super) async fn destroy_capsule(
        &self,
        run_id: &RunId,
        shutdown: CapsuleShutdown,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        let _turn = self.allocation_turns.lock(run_id).await;
        let origin = read_recovery(&recovery_path(&self.config.storage_root, run_id))
            .and_then(|document| document.delivery_run_id)
            .unwrap_or_else(|| run_id.clone());
        let state = self.active.lock().await.get(run_id).cloned();
        if let Some(state) = state {
            cleanup_state(run_id, &state, &self.active, shutdown).await?;
        } else {
            self.cleanup_inactive_capsule(run_id, &origin, shutdown)
                .await?;
        }
        self.release_disposed_inputs(run_id, &origin, shutdown.exit())
            .await?;
        Ok(CapsuleDestroyed::confirmed())
    }

    async fn cleanup_inactive_capsule(
        &self,
        run_id: &RunId,
        origin: &RunId,
        shutdown: CapsuleShutdown,
    ) -> Result<(), CapsuleCleanupUnavailable> {
        let root = &self.config.storage_root;
        let path = run_directory(root, run_id);
        let recovery = recovery_path(root, run_id);
        let allocated = self.allocated.lock().await.contains(run_id);
        // A failed allocation cannot delete a pre-existing directory. Reconstructed runs
        // use the owning part's durable recovery metadata.
        if allocated
            && !matches!(std::fs::symlink_metadata(&path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
            && !confirmed_retained_workspace(&path, &recovery, run_id)?
        {
            return Err(CapsuleCleanupUnavailable);
        }
        let dispose_hosted =
            shutdown.dispose_hosted_workspace() && self.config.workspace_storage.is_some();
        if !allocated || shutdown.exit() == RunRuntimeExit::ForceStopped || dispose_hosted {
            cleanup_run_directory(CleanupRunRequest {
                run_root: &path,
                checkpoint_directory: &checkpoint_directory(root, run_id),
                checkpoint_repository: &checkpoint_repository(root, origin),
                recovery_path: &recovery,
                run_id,
                delivery_run_id: origin,
                recovery_eligible: !dispose_hosted,
                defer_completed_checkpoint_gc: false,
                exit: shutdown.exit(),
            })?;
        }
        Ok(())
    }
}
