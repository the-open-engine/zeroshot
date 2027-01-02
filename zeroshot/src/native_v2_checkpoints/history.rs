//! Resolve only snapshots in the retained run's existing checkpoint repository.
use super::*;

/// Recovery data that this run never recorded. Earlier releases saved checkpoints without an
/// exact history boundary and kept no prepared root. Such points stay listed and retained as
/// before, but the missing data is never inferred: these refusals name the restart at the
/// original graph entry, which needs neither.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
enum Unrecorded {
    #[error(
        "checkpoint was saved by an earlier Zeroshot version, which recorded no exact history boundary; restart the run with --restart"
    )]
    HistoryBoundary,
    #[error(
        "the run has no saved copy of its original prepared files; restart it with --restart alone to keep the current files"
    )]
    PreparedRoot,
}

impl From<Unrecorded> for CheckpointError {
    fn from(missing: Unrecorded) -> Self {
        std::io::Error::new(std::io::ErrorKind::InvalidData, missing).into()
    }
}

impl CheckpointError {
    fn unrecorded(&self) -> Option<Unrecorded> {
        self.0.get_ref()?.downcast_ref().copied()
    }

    /// The selected point has no exact history boundary, so no run can continue from it.
    pub(crate) fn lacks_history_boundary(&self) -> bool {
        self.unrecorded() == Some(Unrecorded::HistoryBoundary)
    }

    /// No catalog in the lineage holds the prepared root that a file discard at the graph
    /// entry installs.
    pub(crate) fn lacks_prepared_root(&self) -> bool {
        self.unrecorded() == Some(Unrecorded::PreparedRoot)
    }
}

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
    restore.directory = found.ok_or_else(|| match restore.selection {
        CheckpointRestoreSelection::Root => Unrecorded::PreparedRoot.into(),
        _ => catalog::invalid("checkpoint is unavailable"),
    })?;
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
        .ok_or_else(|| Unrecorded::HistoryBoundary.into())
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
            let through = if crate::native_v2_hosting::kubernetes_coordinator() {
                catalog::read(&catalog::point_path(&directory, &entry.checkpoint_id))?
            } else {
                catalog::point(&directory, &entry.checkpoint_id)?.history_through
            };
            if !checkpoint_survives(timeline, range, through.as_ref()) {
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
        .stored_position(through)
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
