//! Resolve only snapshots in the retained run's existing checkpoint repository.
use super::*;

pub(crate) fn resolve_restore(
    mut restore: CheckpointRestore,
    repository: &Path,
) -> Result<CheckpointRestore, CheckpointError> {
    let repository = std::path::absolute(repository)?;
    let catalogs = lineage_catalogs(&restore.directory, &repository)?;
    let mut found = None;
    for directory in catalogs {
        let present = has_selection(&restore, &directory)?;
        if present {
            require_repository(&directory, &repository)?;
            if found.is_some() {
                return Err(catalog::invalid("ambiguous checkpoint owner"));
            }
            found = Some(directory);
        }
    }
    restore.directory = found.ok_or_else(|| catalog::invalid("checkpoint is unavailable"))?;
    Ok(restore)
}

fn require_repository(directory: &Path, repository: &Path) -> Result<(), CheckpointError> {
    let source = storage_configuration(directory)?;
    if std::path::absolute(source.repository)? != repository {
        return Err(catalog::invalid(
            "checkpoint repository does not match retained lineage",
        ));
    }
    Ok(())
}

pub(crate) fn checkpoint_history_through(
    restore: &CheckpointRestore,
) -> Result<openengine_cluster_protocol::Cursor, CheckpointError> {
    let CheckpointRestoreSelection::Checkpoint { checkpoint_id } = &restore.selection else {
        return Err(catalog::invalid("selected checkpoint required"));
    };
    catalog::point(&restore.directory, checkpoint_id)?
        .history_through
        .ok_or_else(|| catalog::invalid("checkpoint has no exact history boundary"))
}

pub(crate) fn surviving_checkpoints(
    params: RunCheckpointsParams,
    timeline: &crate::native_v2_observability::history::timeline::RunHistoryTimeline,
    directory: impl Fn(&RunId) -> Result<PathBuf, CheckpointError>,
) -> Result<RunCheckpointsResult, CheckpointError> {
    params
        .validate()
        .map_err(|_| catalog::invalid("invalid checkpoint page"))?;
    let mut entries = Vec::new();
    for range in &timeline.ranges {
        let directory = directory(&range.part_id)?;
        for mut entry in catalog::index(&directory)? {
            let point = catalog::point(&directory, &entry.checkpoint_id)?;
            if !checkpoint_survives(timeline, range, point.history_through.as_ref()) {
                continue;
            }
            if entries.len() == 65_536 {
                return Err(catalog::invalid("checkpoint inventory exceeds its bound"));
            }
            entry.sequence =
                openengine_cluster_protocol::PositiveInteger::new(entries.len() as u64 + 1)
                    .map_err(|_| catalog::invalid("checkpoint sequence exhausted"))?;
            entries.push(entry);
        }
    }
    checkpoint_page(params, timeline, entries)
}

fn checkpoint_survives(
    timeline: &crate::native_v2_observability::history::timeline::RunHistoryTimeline,
    range: &crate::native_v2_observability::history::timeline::SurvivingLedgerRange,
    through: Option<&openengine_cluster_protocol::Cursor>,
) -> bool {
    let Some(through) = through else {
        return timeline.revision.get() == 1;
    };
    timeline
        .position(&range.part_id, Some(through.clone()))
        .is_some_and(|(index, _)| timeline.ranges[index].part_id == range.part_id)
}

fn checkpoint_page(
    params: RunCheckpointsParams,
    timeline: &crate::native_v2_observability::history::timeline::RunHistoryTimeline,
    entries: Vec<RunCheckpoint>,
) -> Result<RunCheckpointsResult, CheckpointError> {
    let start = match &params.after {
        None => 0,
        Some(id) => {
            entries
                .iter()
                .position(|entry| &entry.checkpoint_id == id)
                .ok_or_else(|| {
                    catalog::invalid("checkpoint cursor is no longer in the surviving history")
                })?
                + 1
        }
    };
    let limit = params.page_limit() as usize;
    let more = entries.len() > start + limit;
    let checkpoints = entries
        .into_iter()
        .skip(start)
        .take(limit)
        .collect::<Vec<_>>();
    let next_after = more
        .then(|| checkpoints.last().map(|entry| entry.checkpoint_id.clone()))
        .flatten();
    Ok(RunCheckpointsResult {
        run_id: params.run_id,
        part_id: timeline
            .ranges
            .last()
            .ok_or_else(|| catalog::invalid("empty history"))?
            .part_id
            .clone(),
        controller: None,
        checkpoints,
        next_after,
    })
}

pub(super) fn entry_boundary(
    selection: Option<&CheckpointRestore>,
    repository: &Path,
) -> Option<ExecutionBoundary> {
    let selection = resolve_restore(selection?.clone(), repository).ok()?;
    let id = selection.selection.checkpoint_id()?;
    catalog::point(&selection.directory, id)
        .ok()?
        .entry_boundary
}

fn has_selection(restore: &CheckpointRestore, directory: &Path) -> Result<bool, CheckpointError> {
    Ok(match &restore.selection {
        CheckpointRestoreSelection::Checkpoint { checkpoint_id } => {
            catalog::point_path(directory, checkpoint_id).try_exists()?
        }
        CheckpointRestoreSelection::Root => directory.join("root.json").try_exists()?,
        _ => directory == restore.directory,
    })
}
