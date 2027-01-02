//! Public run identity follows the host's committed, reciprocal workspace handoffs.
//! A preparation row, copied continuation vector or proposed successor on its own
//! cannot move a waiting run to another part.
pub(crate) mod vectors;
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;

use openengine_cluster_protocol::{Cursor, RunId, RunStatus, TerminalResult, WorkspaceRecovery};
use thiserror::Error;
use crate::v2_run_ledger::RunLedgerError;

#[derive(Debug, Error)]
pub(crate) enum LineageError<E> {
    #[error("{0}")]
    Read(E),
    #[error("cycle in run recovery lineage")]
    Cycle,
}

/// An execution selector belongs to one ledger. Its scoped cursor can identify
/// that ledger after another part has started.
#[derive(Clone, Copy)]
pub(crate) enum StreamSelection<'a> {
    All,
    Execution,
    Part(&'a RunId),
}

impl<'a> StreamSelection<'a> {
    pub(crate) fn new(part: Option<&'a RunId>, execution: bool) -> Self {
        match (part, execution) {
            (Some(part), _) => Self::Part(part),
            (None, true) => Self::Execution,
            (None, false) => Self::All,
        }
    }
}

/// Versions up to 17.6.2 continued failed runs and rewinds without recording the accepted
/// history cut. Public history and recovery refuse to certify that ambiguous chronology.
/// Tests can retain append projection solely to exercise older stored evidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UnrecordedCut {
    Refuse,
    #[cfg(test)]
    Append,
}

#[derive(Debug)]
pub(crate) struct RunLineage {
    parts: Vec<RunId>,
}

impl RunLineage {
    pub(crate) async fn resolve<E, F, Fut>(id: &RunId, read: F) -> Result<Self, LineageError<E>>
    where
        F: Fn(RunId) -> Fut,
        Fut: Future<Output = Result<Option<WorkspaceRecovery>, E>>,
    {
        let origin = read(id.clone())
            .await
            .map_err(LineageError::Read)?
            .unwrap_or_default();
        let mut parts = VecDeque::from([id.clone()]);
        let mut seen = HashSet::from([id.clone()]);
        for backwards in [true, false] {
            let mut from = id.clone();
            let mut next = if backwards {
                origin.resumed_from.clone()
            } else {
                origin.successor_run_id.clone()
            };
            while let Some(candidate) = next {
                let Some(record) = read(candidate.clone()).await.map_err(LineageError::Read)?
                else {
                    break;
                };
                let (back, onward) = if backwards {
                    (record.successor_run_id, record.resumed_from)
                } else {
                    (record.resumed_from, record.successor_run_id)
                };
                if back.as_ref() != Some(&from) {
                    break;
                }
                if !seen.insert(candidate.clone()) {
                    return Err(LineageError::Cycle);
                }
                if backwards {
                    parts.push_front(candidate.clone());
                } else {
                    parts.push_back(candidate.clone());
                }
                from = candidate;
                next = onward;
            }
        }
        Ok(Self {
            parts: parts.into(),
        })
    }

    /// Opaque public positions resume their owning ledger. Without a position, both
    /// complete and execution-filtered reads start at the original run's history.
    pub(crate) fn stream_position(
        &self,
        _addressed: &RunId,
        selected: StreamSelection<'_>,
        cursor: Option<Cursor>,
    ) -> Result<(RunId, Option<Cursor>), RunLedgerError> {
        if let Some((part, local)) = cursor
            .as_ref()
            .and_then(|at| resolve_position(self.root(), &self.parts, at))
        {
            if !self.contains(&part) || matches!(selected, StreamSelection::Part(id) if id != &part)
            {
                return Err(RunLedgerError::InvalidCursor);
            }
            return Ok((part, Some(local)));
        }
        let part = match selected {
            StreamSelection::Part(part) => part,
            _ if cursor.is_some() => return Err(RunLedgerError::InvalidCursor),
            StreamSelection::Execution => self.root(),
            StreamSelection::All => self.root(),
        };
        if !self.contains(part) {
            return Err(RunLedgerError::InvalidCursor);
        }
        Ok((part.clone(), cursor))
    }

    pub(crate) async fn timeline<E, F, Fut>(
        &self,
        unrecorded: UnrecordedCut,
        read: F,
    ) -> Result<super::history::timeline::RunHistoryTimeline, LineageError<E>>
    where
        F: Fn(RunId) -> Fut,
        Fut: Future<Output = Result<(Cursor, Option<Cursor>, bool), E>>,
        E: From<RunLedgerError>,
    {
        use super::history::timeline::{RunHistoryTimeline, SurvivingLedgerRange};
        let (head, _, mut can_append) = read(self.root().clone())
            .await
            .map_err(LineageError::Read)?;
        let mut timeline = RunHistoryTimeline {
            revision: openengine_cluster_protocol::PositiveInteger::new(1)
                .expect("one is positive"),
            ranges: vec![SurvivingLedgerRange {
                part_id: self.root().clone(),
                after_cursor: crate::v2_run_ledger::initial_cursor(),
                through_cursor: head,
            }],
        };
        for part in self.parts.iter().skip(1) {
            let (head, through, suspended) =
                read(part.clone()).await.map_err(LineageError::Read)?;
            if through.is_none() && !can_append && unrecorded == UnrecordedCut::Refuse {
                return Err(LineageError::Read(
                    RunLedgerError::InvalidEvent("legacy recovery has no exact history boundary")
                        .into(),
                ));
            }
            can_append = suspended;
            timeline
                .append(part.clone(), head, through.as_ref())
                .ok_or_else(|| LineageError::Read(RunLedgerError::Corrupt.into()))?;
        }
        Ok(timeline)
    }

    pub(crate) fn parts(&self) -> &[RunId] {
        &self.parts
    }
    pub(crate) fn root(&self) -> &RunId {
        &self.parts[0]
    }
    pub(crate) fn current(&self) -> &RunId {
        &self.parts[self.parts.len() - 1]
    }
    pub(crate) fn successor(&self, part: &RunId) -> Option<&RunId> {
        self.parts
            .windows(2)
            .find(|pair| &pair[0] == part)
            .map(|pair| &pair[1])
    }

    /// Publish only the neighbors that selected this part. A later sidecar read can
    /// already include a newer claim, or a child whose ledger was never admitted.
    pub(crate) fn project_recovery(&self, part: &RunId, recovery: &mut WorkspaceRecovery) {
        recovery.successor_run_id = self.successor(part).cloned();
        recovery.resumed_from = self
            .parts
            .windows(2)
            .find(|pair| &pair[1] == part)
            .map(|pair| pair[0].clone());
    }

    pub(crate) fn contains(&self, id: &RunId) -> bool {
        self.parts.contains(id)
    }
}

/// A cleanup pass resolves each suspended family once. A handoff observed after the pass
/// starts can leave its old head protected until the next cleanup.
#[derive(Default)]
pub(crate) struct SupersededParts(HashMap<RunId, bool>);

impl SupersededParts {
    pub(crate) async fn contains<E>(
        &mut self,
        id: &RunId,
        resolve: impl Future<Output = Result<RunLineage, E>>,
    ) -> Result<bool, E> {
        if let Some(&known) = self.0.get(id) {
            return Ok(known);
        }
        let family = resolve.await?;
        let superseded = family.current() != id;
        for part in family.parts() {
            self.0.insert(part.clone(), part != family.current());
        }
        Ok(superseded)
    }
}

/// Ledger cursors contain no '@'. Splitting from the right also admits older non-UUID run IDs.
pub fn part_cursor(part: &RunId, cursor: &Cursor) -> Cursor {
    Cursor::new(format!("{}@{}", part.as_str(), cursor.as_str()))
}

/// Extract the part and its opaque local cursor. Hosts validate both against the selected run.
pub fn split_cursor(cursor: &Cursor) -> Option<(RunId, Cursor)> {
    let (id, local) = cursor.as_str().rsplit_once('@')?;
    Some((RunId::new(id), Cursor::new(local)))
}

/// A run-scoped evidence position. Its representation is opaque to public readers; the digest
/// binds even an empty position to its original ledger without publishing that ledger's identity.
pub fn run_position(root: &RunId, owner: &RunId, cursor: &Cursor) -> Cursor {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update(b"zeroshot.run-position/v5");
    for value in [root.as_str(), owner.as_str(), cursor.as_str()] {
        digest.update((value.len() as u64).to_be_bytes());
        digest.update(value.as_bytes());
    }
    let sequence = cursor.as_str().strip_prefix("v2:").unwrap_or_default();
    Cursor::new(format!("r5.{sequence}.{:x}", digest.finalize()))
}

/// Resolve only against the authenticated run's available owners. No legacy unqualified or
/// foreign position can be interpreted as a position in the current execution.
pub fn resolve_position(
    root: &RunId,
    owners: &[RunId],
    position: &Cursor,
) -> Option<(RunId, Cursor)> {
    let sequence = position.as_str().strip_prefix("r5.")?.split_once('.')?.0;
    let sequence: u64 = sequence.parse().ok()?;
    let cursor = crate::v2_run_ledger::cursor_for(sequence);
    owners
        .iter()
        .find(|owner| run_position(root, owner, &cursor) == *position)
        .map(|owner| (owner.clone(), cursor))
}

/// Match failure evidence to the same logical log cursor returned by replay.
pub fn scope_diagnostic_cursors(root: &RunId, part: &RunId, status: &mut RunStatus) {
    if let Some(context) = failure_context(status) {
        for cursor in diagnostic_cursors(context) {
            if crate::v2_run_ledger::cursor_sequence(cursor).is_ok() {
                *cursor = run_position(root, part, cursor);
            }
        }
    }
}

pub(crate) fn failure_context(
    status: &mut RunStatus,
) -> Option<&mut openengine_cluster_protocol::FailureContext> {
    let result = match status {
        RunStatus::Finished {
            terminal_result, ..
        } => Some(terminal_result),
        RunStatus::Running { graph_result, .. } | RunStatus::Stopping { graph_result, .. } => {
            graph_result.as_mut()
        }
        _ => None,
    };
    match result {
        Some(TerminalResult::Failed { context, .. }) => context.as_deref_mut(),
        _ => None,
    }
}

pub(crate) fn diagnostic_cursors(
    context: &mut openengine_cluster_protocol::FailureContext,
) -> impl Iterator<Item = &mut Cursor> {
    context
        .primary
        .iter_mut()
        .chain(&mut context.recorded)
        .chain(&mut context.verifiers)
        .filter_map(|diagnostic| diagnostic.cursor.as_mut())
}

#[cfg(test)]
#[path = "lineage_tests.rs"]
mod tests;

/// A missing sidecar must not promote an old continuation into an independent public run.
pub(crate) async fn verify_public_root(
    ledger: &dyn crate::v2_run_ledger::RunLedger,
    stored: &crate::v2_run_ledger::StoredRun,
) -> Result<(), RunLedgerError> {
    let id = &stored.snapshot.run_id;
    let original = match &stored.admitted.public_run_id {
        Some(root) => root == id,
        None => ledger.owned_continuation(id).await?.is_none(),
    };
    if original {
        Ok(())
    } else {
        Err(RunLedgerError::RunNotFound)
    }
}

/// Only the continuation authored by this part describes its accepted history cut.
pub(crate) async fn timeline_part(
    ledger: &dyn crate::v2_run_ledger::RunLedger,
    id: RunId,
    root: &RunId,
    unrecorded: UnrecordedCut,
) -> Result<(Cursor, Option<Cursor>, bool), RunLedgerError> {
    let stored = ledger.get(&id).await?.ok_or(RunLedgerError::RunNotFound)?;
    let suspended = stored.snapshot.phase == crate::v2_run_ledger::RunPhase::Suspended;
    let receipt = if &id == root {
        None
    } else {
        ledger.owned_continuation(&id).await?
    };
    let cut = match receipt.map(|vector| vector.content) {
        Some(openengine_cluster_protocol::RunVectorContent::Continuation {
            history_through,
            checkpoint_id,
            ..
        }) => exact_cut(history_through, checkpoint_id.is_some(), unrecorded)?,
        Some(_) => return Err(RunLedgerError::Corrupt),
        None => None,
    };
    Ok((stored.snapshot.cursor, cut, suspended))
}

fn exact_cut(
    through: Option<Cursor>,
    checkpoint: bool,
    unrecorded: UnrecordedCut,
) -> Result<Option<Cursor>, RunLedgerError> {
    if checkpoint && through.is_none() && unrecorded == UnrecordedCut::Refuse {
        return Err(RunLedgerError::InvalidEvent(
            "legacy rewind has no exact history boundary",
        ));
    }
    Ok(through)
}

/// Resolve an occurrence from surviving authored starts, never a copied prerequisite or current counter.
pub(crate) async fn execution_range<E, F>(
    timeline: &super::history::timeline::RunHistoryTimeline,
    execution: &openengine_cluster_protocol::ExecutionRef,
    ledger: F,
) -> Result<usize, E>
where
    E: From<RunLedgerError>,
    F: Fn(&RunId) -> Result<std::sync::Arc<dyn crate::v2_run_ledger::RunLedger>, E>,
{
    for (index, range) in timeline.ranges.iter().enumerate() {
        let ledger = ledger(&range.part_id)?;
        let mut after = range.after_cursor.clone();
        let through = crate::v2_run_ledger::cursor_sequence(&range.through_cursor)?;
        loop {
            let page = ledger
                .snapshot_and_tail(&range.part_id, Some(&after))
                .await?;
            let mut advanced = false;
            for record in page.events {
                if crate::v2_run_ledger::cursor_sequence(&record.cursor)? > through {
                    break;
                }
                after = record.cursor;
                advanced = true;
                if let crate::v2_run_ledger::RunEvent::NodeStarted { reference, .. } = record.event
                {
                    if reference.public_execution().ok().as_ref() == Some(execution) {
                        return Ok(index);
                    }
                }
            }
            if !advanced || crate::v2_run_ledger::cursor_sequence(&after)? >= through {
                break;
            }
        }
    }
    Err(RunLedgerError::InvalidEvent("execution is unavailable in surviving run history").into())
}

/// Only platform-owned retained file references are reissued; authored result JSON stays exact.
pub(crate) fn scope_publications(
    root: &RunId,
    status: &mut openengine_cluster_protocol::RunStatus,
) {
    use openengine_cluster_protocol::RunStatus;
    if let RunStatus::Finished { metadata, .. } | RunStatus::Suspended { metadata, .. } = status {
        crate::native_v2_files::publication::public_files(root, &mut metadata.artifacts);
    }
}

/// Validate opaque position framing without deriving order or execution identity from it.
pub fn valid_run_position(value: &str) -> bool {
    let Some((sequence, digest)) = value.strip_prefix("r5.").and_then(|s| s.split_once('.')) else {
        return false;
    };
    sequence.parse::<u64>().is_ok()
        && digest.len() == 64
        && digest
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
