//! Logical vector views keep audit records in their physical ledgers while hiding discarded graph records.
use std::{collections::HashSet, sync::Arc};
use openengine_cluster_protocol::{
    RunId, RunVector, RunVectorsParams, RunVectorsResult, RunVectorParams,
};
use crate::v2_run_ledger::{RunLedger, RunLedgerError};
use crate::native_v2_observability::history::timeline::{RunHistoryTimeline, SurvivingLedgerRange};

pub(crate) async fn list<E, F>(
    timeline: &RunHistoryTimeline,
    params: RunVectorsParams,
    read: F,
) -> Result<RunVectorsResult, E>
where
    E: From<RunLedgerError>,
    F: Fn(&RunId) -> Result<Arc<dyn RunLedger>, E>,
{
    params
        .validate()
        .map_err(|_| RunLedgerError::InvalidEvent("invalid vector page"))?;
    let mut selected = VectorPage::new(&params);
    let (start, after) = indexed_start(timeline, &params, &read).await?;
    if let Some(cursor) = &after {
        for (index, range) in timeline.ranges.iter().enumerate().take(start + 1) {
            let ledger = read(&range.part_id)?;
            let through = if index == start {
                cursor
            } else {
                &range.through_cursor
            };
            selected
                .remember_steers(ledger.as_ref(), range, through)
                .await?;
        }
    }
    for (index, range) in timeline.ranges.iter().enumerate().skip(start) {
        let ledger = read(&range.part_id)?;
        let cursor = after
            .as_ref()
            .filter(|_| index == start)
            .unwrap_or(&range.after_cursor)
            .clone();
        if selected.scan_range(ledger.as_ref(), range, cursor).await? {
            return selected.finish(timeline, params.run_id, true);
        }
    }
    selected.finish(timeline, params.run_id, false)
}

async fn indexed_start<E, F>(
    timeline: &RunHistoryTimeline,
    params: &RunVectorsParams,
    read: F,
) -> Result<(usize, Option<openengine_cluster_protocol::Cursor>), E>
where
    E: From<RunLedgerError>,
    F: Fn(&RunId) -> Result<Arc<dyn RunLedger>, E>,
{
    let Some(id) = params.after.as_ref() else {
        return Ok((0, None));
    };
    let vector = show(
        timeline,
        RunVectorParams {
            run_id: params.run_id.clone(),
            part_id: None,
            id: id.clone(),
        },
        &read,
    )
    .await?;
    let index = timeline
        .ranges
        .iter()
        .position(|r| r.part_id == vector.run_id)
        .ok_or(RunLedgerError::VectorNotFound)?;
    let cursor = read(&vector.run_id)?
        .vector_cursor(&vector.run_id, id)
        .await?;
    Ok((index, Some(cursor)))
}

struct VectorPage {
    limit: usize,
    vectors: Vec<openengine_cluster_protocol::RunVectorSummary>,
    seen_steers: HashSet<openengine_cluster_protocol::VectorId>,
}

impl VectorPage {
    fn new(params: &RunVectorsParams) -> Self {
        Self {
            limit: params.limit.unwrap_or(50) as usize,
            vectors: Vec::new(),
            seen_steers: HashSet::new(),
        }
    }

    async fn remember_steers(
        &mut self,
        ledger: &dyn RunLedger,
        range: &SurvivingLedgerRange,
        through: &openengine_cluster_protocol::Cursor,
    ) -> Result<(), RunLedgerError> {
        let upper = crate::v2_run_ledger::cursor_sequence(through)?;
        let mut after = range.after_cursor.clone();
        loop {
            let events = ledger.steering_events(&range.part_id, Some(&after)).await?;
            if events.is_empty() {
                return Ok(());
            }
            for stored in events {
                if crate::v2_run_ledger::cursor_sequence(&stored.cursor)? > upper {
                    return Ok(());
                }
                if let crate::v2_run_ledger::RunEvent::Vector { vector } = stored.event
                    && is_steer(&vector)
                {
                    self.seen_steers.insert(vector.id);
                }
                after = stored.cursor;
            }
        }
    }

    async fn scan_range(
        &mut self,
        ledger: &dyn RunLedger,
        range: &SurvivingLedgerRange,
        mut cursor: openengine_cluster_protocol::Cursor,
    ) -> Result<bool, RunLedgerError> {
        let upper = crate::v2_run_ledger::cursor_sequence(&range.through_cursor)?;
        let mut scanned = crate::v2_run_ledger::cursor_sequence(&cursor)?;
        while scanned < upper {
            let tail = ledger
                .snapshot_and_tail(&range.part_id, Some(&cursor))
                .await?;
            let before = scanned;
            for stored in tail.events {
                let at = crate::v2_run_ledger::cursor_sequence(&stored.cursor)?;
                if at > upper {
                    break;
                }
                cursor = stored.cursor;
                scanned = at;
                if self.push_event(&range.part_id, stored.event) {
                    return Ok(true);
                }
            }
            if scanned == before {
                return Err(RunLedgerError::Corrupt);
            }
        }
        Ok(false)
    }

    fn push_event(&mut self, part: &RunId, event: crate::v2_run_ledger::RunEvent) -> bool {
        match event {
            crate::v2_run_ledger::RunEvent::Vector { vector }
                if &vector.run_id == part || is_steer(&vector) =>
            {
                self.push(vector)
            }
            _ => false,
        }
    }

    /// Observe one further surviving vector before advertising another page.
    fn push(&mut self, vector: RunVector) -> bool {
        if matches!(
            vector.content,
            openengine_cluster_protocol::RunVectorContent::Continuation { .. }
        ) {
            return false;
        }
        // Standing guidance is carried past a graph cut independently of execution prerequisites.
        // Its inherited copies keep one action identity and never repeat on a later page.
        if is_steer(&vector) && !self.seen_steers.insert(vector.id.clone()) {
            return false;
        }
        if self.vectors.len() == self.limit {
            return true;
        }
        self.vectors.push(vector.into());
        false
    }

    fn finish<E: From<RunLedgerError>>(
        mut self,
        timeline: &RunHistoryTimeline,
        run_id: RunId,
        more: bool,
    ) -> Result<RunVectorsResult, E> {
        let next_after = more
            .then(|| self.vectors.last().map(|v| v.id.clone()))
            .flatten();
        for vector in &mut self.vectors {
            vector.run_id = run_id.clone();
        }
        Ok(RunVectorsResult {
            run_id,
            part_id: timeline
                .ranges
                .last()
                .ok_or(RunLedgerError::Corrupt)?
                .part_id
                .clone(),
            vectors: self.vectors,
            next_after,
        })
    }
}

fn is_steer(vector: &RunVector) -> bool {
    matches!(
        vector.content,
        openengine_cluster_protocol::RunVectorContent::Steer { .. }
    )
}

async fn owned(
    ledger: &dyn RunLedger,
    range: &SurvivingLedgerRange,
    vector: &RunVector,
) -> Result<bool, RunLedgerError> {
    if (vector.run_id != range.part_id && !is_steer(vector))
        || matches!(
            vector.content,
            openengine_cluster_protocol::RunVectorContent::Continuation { .. }
        )
    {
        return Ok(false);
    }
    let cursor = ledger.vector_cursor(&range.part_id, &vector.id).await?;
    let at = crate::v2_run_ledger::cursor_sequence(&cursor)?;
    Ok(
        at > crate::v2_run_ledger::cursor_sequence(&range.after_cursor)?
            && at <= crate::v2_run_ledger::cursor_sequence(&range.through_cursor)?,
    )
}

pub(crate) async fn show<E, F>(
    timeline: &RunHistoryTimeline,
    params: RunVectorParams,
    read: F,
) -> Result<RunVector, E>
where
    E: From<RunLedgerError>,
    F: Fn(&RunId) -> Result<Arc<dyn RunLedger>, E>,
{
    for range in &timeline.ranges {
        let ledger = read(&range.part_id)?;
        let vector = crate::v2_run_ledger::vectors::show(
            ledger.as_ref(),
            RunVectorParams {
                run_id: range.part_id.clone(),
                part_id: None,
                id: params.id.clone(),
            },
        )
        .await;
        match vector {
            Ok(mut vector) if owned(ledger.as_ref(), range, &vector).await? => {
                vector.run_id = range.part_id.clone();
                return Ok(vector);
            }
            Ok(_) | Err(RunLedgerError::VectorNotFound) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Err(RunLedgerError::VectorNotFound.into())
}

/// Select only surviving questions; open parallel questions still require an explicit ID.
pub(crate) async fn select_request<E, F>(
    timeline: &RunHistoryTimeline,
    selected: Option<openengine_cluster_protocol::VectorId>,
    read: F,
) -> Result<(RunId, openengine_cluster_protocol::VectorId), E>
where
    E: From<RunLedgerError>,
    F: Fn(&RunId) -> Result<Arc<dyn RunLedger>, E>,
{
    use openengine_cluster_protocol::RunVectorContent;
    let current = &timeline
        .ranges
        .last()
        .ok_or(RunLedgerError::Corrupt)?
        .part_id;
    if let Some(id) = selected {
        let vector = show(
            timeline,
            RunVectorParams {
                run_id: current.clone(),
                part_id: None,
                id: id.clone(),
            },
            &read,
        )
        .await?;
        return if matches!(vector.content, RunVectorContent::Request { .. }) {
            Ok((vector.run_id, id))
        } else {
            Err(RunLedgerError::VectorNotFound.into())
        };
    }
    let ledger = read(current)?;
    let stored = ledger
        .get(current)
        .await?
        .ok_or(RunLedgerError::RunNotFound)?;
    let pending: std::collections::HashSet<_> = crate::v2_run_ledger::inbox::entries(
        &stored.snapshot,
        current,
        crate::native_v2_runner::current_timestamp(),
    )
    .into_iter()
    .map(|entry| entry.request_id)
    .collect();
    latest_request(timeline, current, &pending, read).await
}

async fn latest_request<E, F>(
    timeline: &RunHistoryTimeline,
    current: &RunId,
    pending: &std::collections::HashSet<openengine_cluster_protocol::VectorId>,
    read: F,
) -> Result<(RunId, openengine_cluster_protocol::VectorId), E>
where
    E: From<RunLedgerError>,
    F: Fn(&RunId) -> Result<Arc<dyn RunLedger>, E>,
{
    use openengine_cluster_protocol::RunVectorSummaryContent;
    let mut open = None;
    let mut latest = None;
    let mut after = None;
    loop {
        let page = list(
            timeline,
            RunVectorsParams {
                run_id: current.clone(),
                part_id: None,
                after,
                limit: Some(100),
            },
            &read,
        )
        .await?;
        for vector in page.vectors {
            if matches!(vector.content, RunVectorSummaryContent::Request { .. }) {
                if pending.contains(&vector.id)
                    && open
                        .replace((vector.part_id.clone(), vector.id.clone()))
                        .is_some()
                {
                    return Err(RunLedgerError::InvalidEvent(
                        "several requests are pending; select a request ID",
                    )
                    .into());
                }
                latest = Some((vector.part_id, vector.id));
            }
        }
        after = page.next_after;
        if after.is_none() {
            break;
        }
    }
    open.or(latest)
        .ok_or_else(|| RunLedgerError::VectorNotFound.into())
}

/// Named receipts outlive a replay cut. Only the current owner's active question can be pending.
pub(crate) async fn retained_request<E, F>(
    family: &super::RunLineage,
    id: &openengine_cluster_protocol::VectorId,
    now: openengine_cluster_protocol::UnixTimestampMillis,
    read: F,
) -> Result<openengine_cluster_protocol::InboxShowResult, E>
where
    E: From<RunLedgerError>,
    F: Fn(&RunId) -> Result<Arc<dyn RunLedger>, E>,
{
    use openengine_cluster_protocol::RequestState;
    let mut retained: Option<openengine_cluster_protocol::InboxShowResult> = None;
    for owner in family.parts() {
        let ledger = read(owner)?;
        match crate::v2_run_ledger::inbox::show_selected(ledger.as_ref(), owner, now, Some(id))
            .await
        {
            Ok(mut detail) => {
                detail.run_id = family.root().clone();
                crate::native_v2_files::publication::public_files(
                    family.root(),
                    &mut detail.request.artifacts,
                );
                if owner != family.current() && detail.state == RequestState::Pending {
                    detail.state = RequestState::Stopped;
                }
                if retained
                    .as_ref()
                    .is_none_or(|prior| prior.state != RequestState::Answered)
                {
                    retained = Some(detail);
                }
            }
            Err(RunLedgerError::VectorNotFound) => {}
            Err(error) => return Err(error.into()),
        }
    }
    retained.ok_or_else(|| RunLedgerError::VectorNotFound.into())
}
