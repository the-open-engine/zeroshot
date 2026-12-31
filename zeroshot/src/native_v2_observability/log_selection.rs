//! Bounded source-side selection shared by local inspectors and target subscriptions.
use super::*;
use super::history::timeline::{RunHistoryTimeline, SurvivingLedgerRange};

impl NativeV2Observability {
    /// Private credentials address one physical task, never its recovery lineage.
    pub(crate) async fn logs_single_ledger(
        &self,
        mut params: RunLogsParams,
    ) -> Result<(RunLogsResult, RunLogsSubscription), NativeV2ObservationError> {
        if params.selects_history() {
            // Host-only public routing must not redirect selection away from this task.
            params.part_id = None;
            let selected = select::<NativeV2ObservationError, _>(&params, None, false, |_| {
                Ok(self.ledger.clone())
            })
            .await?;
            params.tail = None;
            params.from_cursor = Some(selected.at_cursor);
            params.through_cursor = selected.through_cursor;
        }
        self.logs_part(params, None).await
    }
}

pub(crate) async fn select<E, F>(
    params: &RunLogsParams,
    timeline: Option<&RunHistoryTimeline>,
    qualified: bool,
    ledger: F,
) -> Result<RunLogsResult, E>
where
    E: From<NativeV2ObservationError> + From<RunLedgerError>,
    F: Fn(&RunId) -> Result<Arc<dyn RunLedger>, E>,
{
    params
        .validate()
        .map_err(|_| E::from(NativeV2ObservationError::InvalidLogSelection))?;
    let addressed = params.part_id.as_ref().unwrap_or(&params.run_id);
    let mut ranges = if let Some(timeline) = timeline {
        timeline.ranges.clone()
    } else {
        let stored = ledger(addressed)?
            .get(addressed)
            .await?
            .ok_or(NativeV2ObservationError::RunNotFound)?;
        vec![SurvivingLedgerRange {
            part_id: addressed.clone(),
            after_cursor: initial_cursor(),
            through_cursor: stored.snapshot.cursor,
        }]
    };
    let position = |cursor: Option<Cursor>| -> Result<(usize, Cursor), E> {
        if !qualified {
            let cursor = cursor.unwrap_or_else(initial_cursor);
            let cursor = match lineage::split_cursor(&cursor) {
                Some((owner, local)) if &owner == addressed => local,
                Some(_) => return Err(RunLedgerError::InvalidCursor.into()),
                None => cursor,
            };
            let at = cursor_sequence(&cursor)?;
            if crate::v2_run_ledger::cursor_for(at) != cursor {
                return Err(RunLedgerError::InvalidCursor.into());
            }
            if at > cursor_sequence(&ranges[0].through_cursor)? {
                return Err(RunLedgerError::CursorAhead.into());
            }
            return Ok((0, cursor));
        }
        let timeline = RunHistoryTimeline {
            revision: openengine_cluster_protocol::PositiveInteger::new(1)
                .map_err(|_| NativeV2ObservationError::InvalidState)?,
            ranges: ranges.clone(),
        };
        timeline
            .position(if qualified { &params.run_id } else { addressed }, cursor)
            .ok_or_else(|| RunLedgerError::InvalidCursor.into())
    };
    let (mut first, mut after) = position(params.from_cursor.clone())?;
    if let Some(through) = &params.through_cursor {
        let (last, cursor) = position(Some(through.clone()))?;
        if first > last || (first == last && cursor_sequence(&after)? > cursor_sequence(&cursor)?) {
            return Err(RunLedgerError::InvalidCursor.into());
        }
        ranges[last].through_cursor = cursor;
        ranges.truncate(last + 1);
    }
    // An execution belongs to exactly one retained part. Apply it before counting the tail.
    if let Some(execution) = &params.execution {
        let mut owner = None;
        for (index, range) in ranges.iter().enumerate() {
            let stored = ledger(&range.part_id)?
                .get(&range.part_id)
                .await?
                .ok_or(NativeV2ObservationError::RunNotFound)?;
            if resolve_public_execution(&stored.snapshot, execution).is_ok() {
                owner = Some(index);
                break;
            }
        }
        let owner = owner.ok_or(NativeV2ObservationError::ExecutionNotFound)?;
        if first < owner {
            after = ranges[owner].after_cursor.clone();
        }
        if first > owner {
            after = ranges[owner].through_cursor.clone();
        }
        first = owner;
        ranges.truncate(owner + 1);
    }
    ranges.drain(..first);
    let start_part = ranges
        .first()
        .ok_or(NativeV2ObservationError::InvalidState)?
        .part_id
        .clone();
    let end = ranges
        .last()
        .ok_or(NativeV2ObservationError::InvalidState)?;
    let end_position = (end.part_id.clone(), end.through_cursor.clone());
    let mut start = (start_part, after.clone());
    if params.tail.is_some() {
        start = tail_start(params, &ranges, start, &ledger)
            .await?
            .unwrap_or_else(|| end_position.clone());
    }
    let publish = |(part, cursor): (RunId, Cursor)| {
        if qualified {
            lineage::run_position(&params.run_id, &part, &cursor)
        } else {
            cursor
        }
    };
    Ok(RunLogsResult {
        subscription_id: SubscriptionId::new("selection"),
        run_id: params.run_id.clone(),
        at_cursor: publish(start),
        through_cursor: params.no_follow.then(|| publish(end_position)),
    })
}

type LogPosition = (RunId, Cursor);

async fn tail_start<E, F>(
    params: &RunLogsParams,
    ranges: &[SurvivingLedgerRange],
    start: LogPosition,
    ledger: &F,
) -> Result<Option<LogPosition>, E>
where
    E: From<NativeV2ObservationError> + From<RunLedgerError>,
    F: Fn(&RunId) -> Result<Arc<dyn RunLedger>, E>,
{
    let mut matches = VecDeque::new();
    for range in ranges {
        let source = ledger(&range.part_id)?;
        let after = if range.part_id == start.0 {
            &start.1
        } else {
            &range.after_cursor
        };
        scan_range(source.as_ref(), (range, after), params, &mut matches).await?;
    }
    Ok(matches.pop_front())
}

async fn scan_range(
    source: &dyn RunLedger,
    (range, after): (&SurvivingLedgerRange, &Cursor),
    params: &RunLogsParams,
    matches: &mut VecDeque<LogPosition>,
) -> Result<(), NativeV2ObservationError> {
    let mut cursor = after.clone();
    let upper = cursor_sequence(&range.through_cursor)?;
    let count = params
        .tail
        .ok_or(NativeV2ObservationError::InvalidLogSelection)? as usize;
    while cursor_sequence(&cursor)? < upper {
        let page = source
            .snapshot_and_tail(&range.part_id, Some(&cursor))
            .await?;
        let before = cursor.clone();
        for stored in &page.events {
            if cursor_sequence(&stored.cursor)? > upper {
                break;
            }
            if matches_log(params.execution.as_ref(), &page.snapshot, stored)? {
                if matches.len() == count {
                    matches.pop_front();
                }
                matches.push_back((range.part_id.clone(), cursor.clone()));
            }
            cursor = stored.cursor.clone();
        }
        if cursor == before {
            return Err(NativeV2ObservationError::HistoryReset);
        }
    }
    Ok(())
}

fn matches_log(
    filter: Option<&PublicExecutionRef>,
    snapshot: &RunSnapshot,
    stored: &StoredRunEvent,
) -> Result<bool, NativeV2ObservationError> {
    let RunEvent::SafeLog { execution, .. } = &stored.event else {
        return Ok(false);
    };
    match (filter, execution) {
        (None, _) => Ok(true),
        (Some(expected), Some(id)) => Ok(snapshot
            .executions
            .get(id)
            .map(|node| opaque_execution(&node.reference))
            .transpose()?
            .as_ref()
            == Some(expected)),
        _ => Ok(false),
    }
}
