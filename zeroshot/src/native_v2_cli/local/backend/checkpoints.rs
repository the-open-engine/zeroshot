use super::*;

/// Select graph state independently of file restoration, preserving interrupted-restore ownership.
pub(super) fn local_restore_selection(
    run_id: &RunId,
    from: Option<&RunResumeFrom>,
    recovery: &LocalRecoveryDocument,
    discard: bool,
) -> Result<Option<CheckpointRestoreSelection>, NativeV2CliError> {
    let needs_snapshot = discard || matches!(from, Some(RunResumeFrom::Checkpoint { .. }));
    if needs_snapshot {
        validate_snapshot_policy(recovery)?;
    }
    if let Some(pending) = &recovery.pending_restore {
        validate_interrupted_selection(run_id, from, pending, discard)?;
        return Ok(Some(pending.selection.clone()));
    }
    Ok(match from {
        Some(RunResumeFrom::Checkpoint { checkpoint_id }) => {
            Some(CheckpointRestoreSelection::Checkpoint {
                checkpoint_id: checkpoint_id.clone(),
            })
        }
        Some(RunResumeFrom::Restart {}) => Some(CheckpointRestoreSelection::Root),
        _ => discard.then_some(CheckpointRestoreSelection::Root),
    })
}

fn validate_interrupted_selection(
    run_id: &RunId,
    from: Option<&RunResumeFrom>,
    pending: &PendingRestore,
    discard: bool,
) -> Result<(), NativeV2CliError> {
    let matches = match (&pending.selection, from) {
        (CheckpointRestoreSelection::Latest, None | Some(RunResumeFrom::Restart {})) => true,
        (CheckpointRestoreSelection::Root, Some(RunResumeFrom::Restart {})) => true,
        (
            CheckpointRestoreSelection::Checkpoint {
                checkpoint_id: expected,
            },
            Some(RunResumeFrom::Checkpoint { checkpoint_id }),
        ) => expected == checkpoint_id,
        _ => false,
    };
    if discard && matches {
        return Ok(());
    }
    Err(local_message(format!(
        "an interrupted checkpoint restore may have left this workspace partially restored; complete it with `{}`",
        restore_command(run_id, &pending.selection)
    )))
}

fn validate_snapshot_policy(recovery: &LocalRecoveryDocument) -> Result<(), NativeV2CliError> {
    if recovery
        .submission
        .workspace
        .as_ref()
        .is_some_and(|workspace| workspace.is_in_place())
    {
        return Err(NativeV2CliError::Usage("in-place workspaces cannot restore snapshots; use --restart to keep the current folder contents after a failed run".into()));
    }
    if !recovery.workspace_checkpoints_enabled() {
        return Err(NativeV2CliError::Usage("run has no checkpoints (workspaceCheckpoints is false); use --restart to keep the current checkout".into()));
    }
    Ok(())
}

pub(super) fn restore_command(run_id: &RunId, selection: &CheckpointRestoreSelection) -> String {
    let selection = match selection {
        CheckpointRestoreSelection::Latest | CheckpointRestoreSelection::Root => {
            " --restart".to_owned()
        }
        CheckpointRestoreSelection::Continue => String::new(),
        CheckpointRestoreSelection::Checkpoint { checkpoint_id } => {
            format!(" --from-checkpoint {}", checkpoint_id.as_str())
        }
    };
    format!(
        "zeroshot resume {}{selection} --discard-workspace-changes",
        run_id.as_str()
    )
}

/// A point saved without an exact history boundary stays listed, but its cut is never inferred.
/// The refusal says why and names the recovery that needs no boundary. While an interrupted
/// restore of that point is pending, every other selection is fenced, so the only way on is the
/// version that started the restore; naming the restart there would send the reader in a circle.
fn earlier_version_refusal(
    run_id: &RunId,
    restore: &CheckpointRestore,
    error: crate::native_v2_supervisor::checkpoints::CheckpointError,
    interrupted: bool,
) -> NativeV2CliError {
    match restore.selection.checkpoint_id() {
        Some(checkpoint) if error.lacks_history_boundary() && interrupted => {
            NativeV2CliError::Usage(format!(
                "an interrupted file restore of checkpoint {0} is still pending, and that checkpoint was saved by an earlier Zeroshot version, which did not record where the run's history stood at that point. This version can neither continue from it nor set the restore aside; finish it with the version that started it (v17.6.2 or earlier: `zeroshot resume {1} --from-checkpoint {0}`)",
                checkpoint.as_str(),
                run_id.as_str()
            ))
        }
        Some(checkpoint) if error.lacks_history_boundary() => NativeV2CliError::Usage(format!(
            "checkpoint {} was saved by an earlier Zeroshot version, which did not record where the run's history stood at that point, so the run cannot continue from it; to restart at the original graph entry and keep the current files, run `zeroshot resume {} --restart`",
            checkpoint.as_str(),
            run_id.as_str()
        )),
        _ => local_error(error),
    }
}

/// A file discard at the graph entry installs the prepared root. Without one, only the restart
/// that keeps the current files remains.
fn unsaved_root_refusal(
    run_id: &RunId,
    error: crate::native_v2_supervisor::checkpoints::CheckpointError,
) -> NativeV2CliError {
    if !error.lacks_prepared_root() {
        return local_error(error);
    }
    NativeV2CliError::Usage(format!(
        "this run has no saved copy of its original prepared files, so --discard-workspace-changes has nothing to restore; runs started by an earlier Zeroshot version, or stopped before their first step, never saved one. To restart at the original graph entry and keep the current files, run `zeroshot resume {} --restart`",
        run_id.as_str()
    ))
}

impl LocalCliBackend {
    /// Selects the restore for a successor and pins the snapshot it installs. After an
    /// interrupted restore, the same selection must still resolve to its pinned snapshot.
    pub(super) fn checkpoint_selection(
        &self,
        params: &openengine_cluster_protocol::RunResumeParams,
        recovery: &LocalRecoveryDocument,
        discard_workspace_changes: bool,
    ) -> Result<Option<(CheckpointRestore, Option<PendingRestore>)>, NativeV2CliError> {
        let Some(selection) = local_restore_selection(
            &params.run_id,
            params.from.as_ref(),
            recovery,
            discard_workspace_changes,
        )?
        else {
            return Ok(None);
        };
        let restore = CheckpointRestore {
            restore_workspace: discard_workspace_changes,
            directory: self.paths(&params.run_id)?.storage().join("checkpoints"),
            selection,
        };
        if restore.selection == CheckpointRestoreSelection::Root && !restore.restore_workspace {
            return Ok(Some((restore, None)));
        }
        let restore = self
            .delivery_run_id(&params.run_id, recovery)
            .and_then(|id| self.checkpoint_repository(&id))
            .and_then(|repository| {
                crate::native_v2_supervisor::checkpoints::resolve_restore(restore, &repository)
                    .map_err(|error| unsaved_root_refusal(&params.run_id, error))
            })?;
        let snapshot =
            crate::native_v2_supervisor::checkpoints::pin(&restore).map_err(local_error)?;
        if recovery.pending_restore.as_ref().is_some_and(|pending| {
            pending.selection == restore.selection && pending.snapshot != snapshot
        }) {
            return Err(local_message(
                "the checkpoint of an interrupted restore no longer resolves to its pinned snapshot",
            ));
        }
        let pending = PendingRestore {
            selection: restore.selection.clone(),
            snapshot,
            attempt: params.successor_run_id.clone(),
        };
        let pending = restore.restore_workspace.then_some(pending);
        Ok(Some((restore, pending)))
    }

    pub(super) async fn validate_checkpoint_history(
        &self,
        id: &RunId,
        checkpoint: Option<&CheckpointRestore>,
        interrupted: bool,
    ) -> Result<(), NativeV2CliError> {
        if let Some(restore) =
            checkpoint.filter(|restore| restore.selection.checkpoint_id().is_some())
        {
            let family = self.lineage(id).await?;
            let timeline = self
                .history_timeline(&family, UnrecordedCut::Refuse)
                .await?;
            let through =
                crate::native_v2_supervisor::checkpoints::checkpoint_history_through(restore)
                    .map_err(|error| {
                        earlier_version_refusal(family.root(), restore, error, interrupted)
                    })?;
            timeline
                .position(family.root(), Some(through))
                .ok_or(crate::v2_run_ledger::RunLedgerError::InvalidCursor)?;
        }
        Ok(())
    }
}
