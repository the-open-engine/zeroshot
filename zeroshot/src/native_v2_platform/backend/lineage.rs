use std::collections::{BTreeMap, BTreeSet};

use crate::native_v2_observability::lineage::{LineageError, RunLineage, run_position};
use super::*;

impl NativeV2PlatformController {
    pub(super) async fn cached_public_failure(
        &self,
        root: &RunId,
    ) -> Result<Option<RunStatusResult>, NativeV2PlatformError> {
        let failures = self.observability.public_runtime_failures(root);
        if failures.is_empty() {
            return Ok(None);
        }
        // Admission verified the public identity before storage failed. Consult only committed
        // workspace links here: opening even an ancestor ledger can stall this status read.
        let family = RunLineage::resolve(root, |id| async move {
            Ok::<_, RunLedgerError>(Some(self.allocator.committed_recovery(&id).await))
        })
        .await
        .map_err(|_| RunLedgerError::Corrupt)?;
        let Some((mut failure, admission)) = failures
            .into_iter()
            .find(|(failure, _)| family.root() == root && &failure.run_id == family.current())
        else {
            return Ok(None);
        };
        failure.workspace_recovery = self.allocator.committed_recovery(family.current()).await;
        if self.hosted_workspace_checkpoint_opt_out.is_some() && !admission.workspace_checkpoints {
            failure.workspace_recovery.recoverable = false;
        }
        if failure.workspace_recovery.recoverable {
            failure.workspace_recovery.connection_requirements = admission.connection_requirements;
        }
        failure.at_cursor = run_position(root, family.current(), &failure.at_cursor);
        crate::native_v2_observability::lineage::scope_diagnostic_cursors(
            root,
            family.current(),
            &mut failure.status,
        );
        if family.current() != root
            && let RunStatus::Finished { metadata, .. } = &mut failure.status
            && let Some(usage) = &mut metadata.token_usage
        {
            // The current worker's observed usage cannot certify an unreadable ancestor's total.
            usage.complete = false;
        }
        self.project_status_result(&family, failure, false)
            .await
            .map(Some)
    }

    pub async fn public_file_owners(&self, root: &RunId) -> Result<Vec<RunId>, BackendError> {
        let (family, _) = self.read_target(root, None).await?;
        Ok(family.parts().to_vec())
    }

    pub(crate) async fn run_lineage(
        &self,
        run_id: &RunId,
    ) -> Result<RunLineage, NativeV2PlatformError> {
        RunLineage::resolve(run_id, |part| self.observability.recovery_for_part(part))
            .await
            .map_err(|error| match error {
                LineageError::Read(error) => NativeV2PlatformError::Observation(error),
                LineageError::Cycle => RunLedgerError::Corrupt.into(),
            })
    }

    pub(in crate::native_v2_platform) async fn run_families(
        &self,
    ) -> Result<Vec<RunLineage>, NativeV2PlatformError> {
        let mut included = BTreeSet::new();
        let inventory = self.list().await?;
        let mut families = BTreeMap::new();
        for entry in &inventory {
            if included.contains(&entry.run_id) {
                continue;
            }
            let family = self.run_lineage(&entry.run_id).await?;
            included.extend(family.parts().iter().cloned());
            let Some(root) = self.ledger.get(family.root()).await? else {
                continue;
            };
            if crate::native_v2_observability::lineage::verify_public_root(
                self.ledger.as_ref(),
                &root,
            )
            .await
            .is_err()
            {
                continue;
            }
            // A handoff may commit between two inventory reads.
            for child in family.parts().iter().skip(1) {
                families.remove(child);
            }
            families.insert(family.root().clone(), family);
        }
        Ok(inventory
            .iter()
            .filter_map(|entry| families.remove(&entry.run_id))
            .collect())
    }

    pub(super) async fn projected_status(
        &self,
        family: &RunLineage,
        part_id: Option<&RunId>,
    ) -> Result<RunStatusResult, NativeV2PlatformError> {
        let selected = selected_part(family, part_id)?;
        let result = self.status(RunStatusParams::new(selected.clone())).await?;
        self.project_status_result(family, result, part_id.is_none())
            .await
    }

    pub(super) async fn project_status_result(
        &self,
        family: &RunLineage,
        mut result: RunStatusResult,
        aggregate: bool,
    ) -> Result<RunStatusResult, NativeV2PlatformError> {
        result.run_id = family.root().clone();
        result.current_part_id = family.current().clone();
        family.project_recovery(&result.part_id, &mut result.workspace_recovery);
        if aggregate {
            self.aggregate_status(family, &mut result.status, &mut result.at_cursor)
                .await?;
        }
        crate::native_v2_observability::lineage::scope_publications(
            family.root(),
            &mut result.status,
        );
        result
            .fit_published_steering()
            .map_err(|_| RunLedgerError::Corrupt)?;
        Ok(result)
    }

    pub(super) async fn aggregate_status(
        &self,
        family: &RunLineage,
        status: &mut RunStatus,
        cursor: &mut openengine_cluster_protocol::Cursor,
    ) -> Result<(), NativeV2PlatformError> {
        *cursor = run_position(family.root(), family.current(), cursor);
        crate::native_v2_observability::lineage::scope_diagnostic_cursors(
            family.root(),
            family.current(),
            status,
        );
        if let RunStatus::Finished { metadata, .. } | RunStatus::Suspended { metadata, .. } = status
        {
            for id in family.parts().iter().take(family.parts().len() - 1) {
                let stored = self
                    .ledger
                    .get(id)
                    .await?
                    .ok_or(RunLedgerError::RunNotFound)?;
                crate::v2_run_ledger::merge_usage(
                    &mut metadata.token_usage,
                    stored.snapshot.token_usage.as_ref(),
                )?;
            }
        }
        Ok(())
    }

    pub(in crate::native_v2_platform) async fn ensure_current_part(
        &self,
        expected: Option<&RunId>,
    ) -> Result<(), NativeV2PlatformError> {
        let Some(expected) = expected else {
            return Ok(());
        };
        let family = self.run_lineage(expected).await?;
        if family.current() != expected {
            return Err(NativeV2PlatformError::StalePart(family.current().clone()));
        }
        Ok(())
    }

    /// Serialize a guarded mutation with the physical source's workspace reservation.
    pub(in crate::native_v2_platform) async fn lock_observed_part(
        &self,
        run: &RunId,
        expected: Option<&RunId>,
    ) -> Result<Option<tokio::sync::OwnedMutexGuard<()>>, NativeV2PlatformError> {
        let guard = self.lock_run_control(run).await;
        self.ensure_current_part(Some(expected.unwrap_or(run)))
            .await?;
        Ok(Some(guard))
    }

    pub(super) async fn read_target(
        &self,
        run: &RunId,
        selected: Option<&RunId>,
    ) -> Result<(RunLineage, RunId), BackendError> {
        if selected.is_some() {
            return Err(platform_backend_error(
                NativeV2PlatformError::InvalidRequest(
                    "Private execution selectors are unsupported; address the original run".into(),
                ),
            ));
        }
        let family = self
            .run_lineage(run)
            .await
            .map_err(platform_backend_error)?;
        let stored = self
            .ledger
            .get(run)
            .await
            .map_err(|e| platform_backend_error(e.into()))?
            .ok_or_else(|| platform_backend_error(RunLedgerError::RunNotFound.into()))?;
        if run != family.root() {
            return Err(platform_backend_error(RunLedgerError::RunNotFound.into()));
        }
        crate::native_v2_observability::lineage::verify_public_root(self.ledger.as_ref(), &stored)
            .await
            .map_err(|error| platform_backend_error(error.into()))?;
        let part = selected_part(&family, selected)
            .map_err(platform_backend_error)?
            .clone();
        Ok((family, part))
    }

    pub(crate) async fn read_history_target(
        &self,
        run: &RunId,
        selected: Option<&RunId>,
        unrecorded: crate::native_v2_observability::lineage::UnrecordedCut,
    ) -> Result<
        (
            RunLineage,
            RunId,
            Option<crate::native_v2_observability::history::timeline::RunHistoryTimeline>,
        ),
        BackendError,
    > {
        let (family, part) = self.read_target(run, selected).await?;
        let timeline = if selected.is_none() {
            Some(
                self.observability
                    .history_timeline(&family, unrecorded)
                    .await
                    .map_err(|error| platform_backend_error(error.into()))?,
            )
        } else {
            None
        };
        Ok((family, part, timeline))
    }

    /// Validate an external runner wake against the latest public position before
    /// resolving any credentials. Resume checks the position again under the control lock.
    pub(crate) async fn handoff_source(
        &self,
        run: &RunId,
        revision: Option<&openengine_cluster_protocol::Cursor>,
    ) -> Result<(RunId, crate::native_v2_contract::AdmittedRun), NativeV2PlatformError> {
        let family = self.run_lineage(run).await?;
        let current = self.projected_status(&family, None).await?;
        if family.root() != run
            || Some(&current.at_cursor) != revision
            || !matches!(
                current.status,
                openengine_cluster_protocol::RunStatus::Suspended {
                    suspension: openengine_cluster_protocol::RunSuspension::Handoff { .. },
                    ..
                }
            )
        {
            return Err(NativeV2PlatformError::StalePart(family.current().clone()));
        }
        let source = self.recoverable_resume_source(family.current()).await?;
        Ok((family.current().clone(), source.admitted))
    }

    pub(super) async fn current_target(
        &self,
        run: &RunId,
        expected: Option<&RunId>,
    ) -> Result<(RunLineage, RunId), BackendError> {
        let family = self
            .run_lineage(run)
            .await
            .map_err(platform_backend_error)?;
        let stored = self
            .ledger
            .get(run)
            .await
            .map_err(|e| platform_backend_error(e.into()))?
            .ok_or_else(|| platform_backend_error(RunLedgerError::RunNotFound.into()))?;
        if run != family.root() {
            return Err(platform_backend_error(RunLedgerError::RunNotFound.into()));
        }
        crate::native_v2_observability::lineage::verify_public_root(self.ledger.as_ref(), &stored)
            .await
            .map_err(|error| platform_backend_error(error.into()))?;
        if expected.is_some_and(|expected| expected != family.current()) {
            return Err(platform_backend_error(NativeV2PlatformError::StalePart(
                family.current().clone(),
            )));
        }
        let current = family.current().clone();
        Ok((family, current))
    }
}

pub(super) fn selected_part<'f>(
    family: &'f RunLineage,
    part_id: Option<&'f RunId>,
) -> Result<&'f RunId, NativeV2PlatformError> {
    let part = part_id.unwrap_or_else(|| family.current());
    if family.contains(part) {
        Ok(part)
    } else {
        Err(NativeV2PlatformError::InvalidRequest(
            "partId does not belong to the requested run".into(),
        ))
    }
}
