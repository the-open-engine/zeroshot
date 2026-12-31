//! Follow the surviving history strictly after the last delivered position.
use super::*;
use super::lineage::{run_position, LineageError, RunLineage, StreamSelection, UnrecordedCut};
use openengine_cluster_protocol::WorkspaceRecovery;

#[derive(Clone)]
pub(crate) struct RunFollow {
    timeline: Option<history::timeline::RunHistoryTimeline>,
    delivered: Option<Cursor>,
    pub(super) root: RunId,
    observer: NativeV2Observability,
    through_parts: bool,
    pub(super) qualify: bool,
    wait_at_suspension: bool,
    stop: Option<(RunId, Cursor)>,
}

fn lineage_error(error: LineageError<NativeV2ObservationError>) -> NativeV2ObservationError {
    match error {
        LineageError::Read(error) => error,
        LineageError::Cycle => NativeV2ObservationError::InvalidState,
    }
}

impl NativeV2Observability {
    pub(crate) async fn recovery_for_part(
        &self,
        part: RunId,
    ) -> Result<Option<WorkspaceRecovery>, NativeV2ObservationError> {
        let Some(host) = &self.recovery else {
            return Ok(None);
        };
        if self.runtime.failure(&part).is_none() && self.ledger.get(&part).await?.is_none() {
            return Ok(None);
        }
        Ok(Some(host.committed_recovery(&part).await))
    }

    async fn stream_start(
        &self,
        id: &RunId,
        selected: StreamSelection<'_>,
        cursor: Option<Cursor>,
    ) -> Result<(RunId, Option<Cursor>, Option<RunFollow>), NativeV2ObservationError> {
        if self.recovery.is_none() {
            return Ok((id.clone(), cursor, None));
        }
        let chain = RunLineage::resolve(id, |part| self.recovery_for_part(part))
            .await
            .map_err(lineage_error)?;
        if id != chain.root() {
            return Err(NativeV2ObservationError::RunNotFound);
        }
        let timeline = if !matches!(selected, StreamSelection::Part(_)) {
            Some(self.history_timeline(&chain, UnrecordedCut::Refuse).await?)
        } else {
            None
        };
        let (part, local) = if let Some(timeline) = &timeline {
            let (at, cursor) = timeline
                .position(id, cursor)
                .ok_or(RunLedgerError::InvalidCursor)?;
            (timeline.ranges[at].part_id.clone(), Some(cursor))
        } else {
            chain.stream_position(id, selected, cursor)?
        };
        let follow = RunFollow {
            stop: None,
            delivered: local
                .as_ref()
                .filter(|_| timeline.is_some())
                .map(|cursor| run_position(chain.root(), &part, cursor)),
            timeline,
            root: chain.root().clone(),
            observer: self.clone(),
            qualify: !matches!(selected, StreamSelection::Part(_)),
            through_parts: !matches!(selected, StreamSelection::Part(_)),
            wait_at_suspension: !matches!(selected, StreamSelection::Part(_)),
        };
        Ok((part, local, Some(follow)))
    }

    pub async fn watch(
        &self,
        mut params: RunWatchParams,
    ) -> Result<(RunWatchResult, RunWatchSubscription), NativeV2ObservationError> {
        let (part, cursor, follow) = self
            .stream_start(
                &params.run_id,
                StreamSelection::new(params.part_id.as_ref(), false),
                params.from_cursor.take(),
            )
            .await?;
        params.run_id = part.clone();
        params.from_cursor = cursor;
        let previous_usage = if follow
            .as_ref()
            .is_some_and(|scope| scope.through_parts && scope.root != part)
        {
            self.usage_before(&part).await?
        } else {
            None
        };
        let (mut receipt, mut stream) = self
            .watch_part(params, previous_usage, follow.clone())
            .await?;
        if let Some(scope) = &follow {
            receipt.run_id = scope.root.clone();
            if scope.qualify {
                receipt.at_cursor = run_position(&scope.root, &part, &receipt.at_cursor);
            }
        }
        stream.follow = follow;
        Ok((receipt, stream))
    }

    async fn usage_before(
        &self,
        part: &RunId,
    ) -> Result<Option<openengine_cluster_protocol::TokenUsage>, NativeV2ObservationError> {
        let mut previous_usage = None;
        let family = RunLineage::resolve(part, |id| self.recovery_for_part(id))
            .await
            .map_err(lineage_error)?;
        for id in family.parts().iter().take_while(|id| *id != part) {
            let previous = self
                .ledger
                .get(id)
                .await?
                .ok_or(NativeV2ObservationError::RunNotFound)?;
            crate::v2_run_ledger::merge_usage(
                &mut previous_usage,
                previous.snapshot.token_usage.as_ref(),
            )?;
        }
        Ok(previous_usage)
    }

    pub async fn logs(
        &self,
        mut params: RunLogsParams,
    ) -> Result<(RunLogsResult, RunLogsSubscription), NativeV2ObservationError> {
        let selection = if params.selects_history() {
            let timeline = if self.recovery.is_some() && params.part_id.is_none() {
                let chain =
                    RunLineage::resolve(&params.run_id, |part| self.recovery_for_part(part))
                        .await
                        .map_err(lineage_error)?;
                Some(self.history_timeline(&chain, UnrecordedCut::Refuse).await?)
            } else {
                None
            };
            let selected = log_selection::select::<NativeV2ObservationError, _>(
                &params,
                timeline.as_ref(),
                timeline.is_some(),
                |_| Ok(self.ledger.clone()),
            )
            .await?;
            params.tail = None;
            params.from_cursor = Some(selected.at_cursor.clone());
            params.through_cursor = selected.through_cursor.clone();
            Some(selected)
        } else {
            None
        };
        let stop = params.through_cursor.clone();
        let (part, cursor, mut follow) = self
            .stream_start(
                &params.run_id,
                StreamSelection::new(params.part_id.as_ref(), params.execution.is_some()),
                params.from_cursor.take(),
            )
            .await?;
        let (part, cursor) =
            if let (Some(execution), Some(scope)) = (&params.execution, &mut follow) {
                let timeline = scope
                    .timeline
                    .as_ref()
                    .ok_or(NativeV2ObservationError::InvalidState)?;
                let owner = super::lineage::execution_range::<NativeV2ObservationError, _>(
                    timeline,
                    execution,
                    |_| Ok(self.ledger.clone()),
                )
                .await?;
                let current = timeline
                    .ranges
                    .iter()
                    .position(|range| range.part_id == part)
                    .ok_or(RunLedgerError::InvalidCursor)?;
                let range = &timeline.ranges[owner];
                let cursor = if current < owner {
                    Some(range.after_cursor.clone())
                } else if current > owner {
                    Some(range.through_cursor.clone())
                } else {
                    cursor
                };
                scope.through_parts = false;
                scope.wait_at_suspension = false;
                (range.part_id.clone(), cursor)
            } else {
                (part, cursor)
            };
        params.run_id = part.clone();
        params.from_cursor = cursor;
        if let (Some(through), Some(scope)) = (&stop, &mut follow)
            && scope.timeline.is_some()
        {
            let timeline = scope
                .timeline
                .as_ref()
                .ok_or(NativeV2ObservationError::InvalidState)?;
            let (at, local) = timeline
                .position(&scope.root, Some(through.clone()))
                .ok_or(RunLedgerError::InvalidCursor)?;
            scope.stop = Some((timeline.ranges[at].part_id.clone(), local));
            params.through_cursor = scope.through(&part).cloned();
        }
        if let Some(scope) = &mut follow {
            scope.delivered(
                &part,
                params.from_cursor.as_ref().unwrap_or(&initial_cursor()),
            );
        }
        let (mut receipt, mut stream) = self.logs_part(params, follow.clone()).await?;
        if let Some(scope) = &mut follow {
            scope.wait_at_suspension = false;
        }
        if let Some(scope) = &follow {
            receipt.run_id = scope.root.clone();
            if scope.qualify {
                receipt.at_cursor = run_position(&scope.root, &part, &receipt.at_cursor);
            }
        }
        stream.follow = follow;
        if let Some(selection) = selection {
            receipt.at_cursor = selection.at_cursor;
            receipt.through_cursor = selection.through_cursor;
        }
        Ok((receipt, stream))
    }
}

impl RunFollow {
    /// A current suspension may be continued days later. Terminal failure ends
    /// a live watch, but an already accepted retry is part of retained replay.
    pub(super) async fn refresh(
        &mut self,
    ) -> Result<Option<(RunId, Cursor)>, NativeV2ObservationError> {
        if self.timeline.is_none() {
            return Ok(None);
        }
        let family = RunLineage::resolve(&self.root, |id| self.observer.recovery_for_part(id))
            .await
            .map_err(lineage_error)?;
        let current = self
            .observer
            .history_timeline(&family, UnrecordedCut::Refuse)
            .await?;
        let changed = self
            .timeline
            .as_ref()
            .is_some_and(|prior| prior.revision != current.revision);
        let restart = if changed {
            let (index, cursor) = current
                .position(&self.root, self.delivered.clone())
                .ok_or(NativeV2ObservationError::HistoryReset)?;
            Some((current.ranges[index].part_id.clone(), cursor))
        } else {
            None
        };
        if let Some((part, cursor)) = &self.stop
            && current
                .position(&self.root, Some(run_position(&self.root, part, cursor)))
                .is_none()
        {
            return Err(NativeV2ObservationError::HistoryReset);
        }
        self.timeline = Some(current);
        Ok(restart)
    }

    pub(super) fn delivered(&mut self, part: &RunId, cursor: &Cursor) {
        if self.timeline.is_some() {
            self.delivered = Some(run_position(&self.root, part, cursor));
        }
    }

    pub(super) fn advance(&self, part: &RunId) -> Result<Option<RunId>, NativeV2ObservationError> {
        if self.stop.as_ref().is_some_and(|(stop, _)| stop == part) || !self.through_parts {
            return Ok(None);
        }
        let Some(timeline) = &self.timeline else {
            return Ok(None);
        };
        let index = timeline
            .ranges
            .iter()
            .position(|range| &range.part_id == part)
            .ok_or(RunLedgerError::InvalidCursor)?;
        Ok(timeline
            .ranges
            .get(index + 1)
            .map(|range| range.part_id.clone()))
    }
    pub(super) fn through(&self, part: &RunId) -> Option<&Cursor> {
        if let Some((stop, cursor)) = &self.stop
            && stop == part
        {
            return Some(cursor);
        }
        let timeline = self.timeline.as_ref()?;
        timeline
            .ranges
            .iter()
            .find(|range| {
                &range.part_id == part
                    && timeline
                        .ranges
                        .last()
                        .is_some_and(|head| &head.part_id != part)
            })
            .map(|range| &range.through_cursor)
    }
    pub(super) fn follows_suspensions(&self) -> bool {
        self.wait_at_suspension
    }
}

impl RunWatchSubscription {
    pub(super) async fn restart_after(
        &mut self,
        part: RunId,
        cursor: Cursor,
    ) -> Result<(), NativeV2ObservationError> {
        self.pending.clear();
        self.enter_part(part).await?;
        self.after = cursor_sequence(&cursor)?;
        Ok(())
    }

    pub(super) async fn enter_part(&mut self, part: RunId) -> Result<(), NativeV2ObservationError> {
        let projection = self
            .ledger
            .get(&part)
            .await?
            .ok_or(NativeV2ObservationError::RunNotFound)?
            .snapshot
            .replay_seed();
        if let Some(scope) = &self.follow {
            self.previous_usage = scope.observer.usage_before(&part).await?;
        }
        self.after = 0;
        self.scanned_through = initial_cursor();
        self.run_id = part;
        self.projection = projection;
        Ok(())
    }
}

impl RunLogsSubscription {
    pub(super) async fn restart_after(
        &mut self,
        part: RunId,
        cursor: Cursor,
    ) -> Result<(), NativeV2ObservationError> {
        self.pending.clear();
        self.enter_part(part).await?;
        self.scanned_through = cursor;
        Ok(())
    }

    pub(super) async fn enter_part(&mut self, part: RunId) -> Result<(), NativeV2ObservationError> {
        self.through = None;
        self.scanned_through = initial_cursor();
        self.run_id = part;
        Ok(())
    }
}
