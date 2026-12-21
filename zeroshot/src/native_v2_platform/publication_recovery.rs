//! Reconcile committed breakpoint receipts before generic interrupted-runtime settlement.
use super::*;
use crate::native_v2_files::publication::{FilePublication, RunFilePublisher};
use crate::native_v2_supervisor::{NativeV2Supervisor, RunRuntimeCleanup};

impl NativeV2PlatformController {
    pub(super) async fn recover_file_publication(
        &self,
        stored: &StoredRun,
    ) -> Result<bool, NativeV2PlatformError> {
        let Some(request) = crate::native_v2_supervisor::pending_file_publication(stored)? else {
            return Ok(false);
        };
        let Some(recovered) = self
            .allocator
            .recover_file_publication(stored, &request)
            .await?
        else {
            return Ok(false);
        };
        let supervisor = self
            .recovery_supervisor(stored, recovered.checkpoints)
            .with_file_publisher(Some(Arc::new(CommittedReceipt {
                request,
                files: recovered.files,
            })));
        if stored
            .snapshot
            .pending_request
            .as_ref()
            .is_some_and(|pending| pending.branch.is_some())
        {
            self.recover_published_branch(&supervisor, stored).await?;
            return Ok(true);
        }
        match supervisor.drive().await {
            Ok(_) | Err(NativeV2SupervisorError::Suspended) => Ok(true),
            Err(error) => Err(error.into()),
        }
    }

    async fn recover_published_branch(
        &self,
        supervisor: &NativeV2Supervisor,
        stored: &StoredRun,
    ) -> Result<(), NativeV2PlatformError> {
        if !supervisor.recover_branch_publication(stored).await? {
            let updated = self
                .ledger
                .get(&stored.snapshot.run_id)
                .await?
                .ok_or(RunLedgerError::RunNotFound)?;
            self.finish_lost_runtime(&updated).await?;
        }
        Ok(())
    }

    pub(super) async fn recover_parked_run(
        &self,
        stored: &StoredRun,
    ) -> Result<bool, NativeV2PlatformError> {
        let Some(hold) = NativeV2Supervisor::parked_frontier(&stored.admitted, &stored.snapshot)?
        else {
            return Ok(false);
        };
        let Some(recovered) = self.allocator.recover_parked_checkpoints(stored).await? else {
            return Ok(false);
        };
        self.recovery_supervisor(stored, recovered.checkpoints)
            .suspend_recovered_branch(hold)
            .await
            .map_err(Into::into)
    }

    fn recovery_supervisor(
        &self,
        stored: &StoredRun,
        checkpoints: Arc<dyn crate::native_v2_supervisor::checkpoints::RunCheckpointStore>,
    ) -> NativeV2Supervisor {
        let run_id = &stored.snapshot.run_id;
        NativeV2Supervisor::new(
            run_id.clone(),
            self.ledger.clone(),
            Arc::new(ReceiptReplayOnly),
            Arc::new(RunEnvironment::without_credentials()),
        )
        .with_checkpoints(Some(checkpoints))
        .with_delivery_policy(self.delivery_policy)
        .with_runtime_cleanup(Arc::new(RecoveredRuntimeCleanup {
            allocator: self.allocator.clone(),
            run_id: run_id.clone(),
        }))
    }
}

struct CommittedReceipt {
    request: FilePublication,
    files: openengine_cluster_protocol::PublishedFiles,
}

#[async_trait]
impl RunFilePublisher for CommittedReceipt {
    async fn publish(
        &self,
        request: FilePublication,
    ) -> std::io::Result<openengine_cluster_protocol::PublishedFiles> {
        if request.owner != self.request.owner || request.paths != self.request.paths {
            return Err(std::io::Error::other(
                "committed publication does not match breakpoint",
            ));
        }
        (request.preflight)(&self.files)?;
        Ok(self.files.clone())
    }
}

struct ReceiptReplayOnly;

#[async_trait]
impl NodeRunner for ReceiptReplayOnly {
    async fn start(
        &self,
        _: crate::native_v2_runner::NodeRunRequest,
    ) -> Result<crate::native_v2_runner::NodeHandle, crate::native_v2_runner::NodeRunnerError> {
        Err(crate::native_v2_runner::NodeRunnerError::InvalidRole)
    }
    async fn close_run(&self, _: &RunId) {}
}

struct RecoveredRuntimeCleanup {
    allocator: Arc<dyn CapsuleAllocator>,
    run_id: RunId,
}

#[async_trait]
impl RunRuntimeCleanup for RecoveredRuntimeCleanup {
    async fn cleanup(&self, exit: RunRuntimeExit) -> Result<(), RuntimeCleanupUnavailable> {
        self.allocator
            .destroy_or_confirm_absent(&self.run_id, exit)
            .await
            .map(|_| ())
            .map_err(|_| RuntimeCleanupUnavailable)
    }
}
