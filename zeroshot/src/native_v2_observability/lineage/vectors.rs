//! Logical vector views keep audit records in their physical ledgers while hiding discarded graph records.
use std::{sync::Arc};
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
    for range in &timeline.ranges {
        let ledger = read(&range.part_id)?;
        let mut after = None;
        loop {
            let page = crate::v2_run_ledger::vectors::list_full(
                ledger.as_ref(),
                RunVectorsParams {
                    run_id: range.part_id.clone(),
                    part_id: None,
                    after,
                    limit: Some(100),
                },
            )
            .await?;
            for vector in page.vectors {
                if selected.push_owned(ledger.as_ref(), range, vector).await? {
                    return selected.finish(timeline, params.run_id, true);
                }
            }
            after = page.next_after;
            if after.is_none() {
                break;
            }
        }
    }
    selected.finish(timeline, params.run_id, false)
}

struct VectorPage {
    after: Option<openengine_cluster_protocol::VectorId>,
    found: bool,
    limit: usize,
    vectors: Vec<openengine_cluster_protocol::RunVectorSummary>,
}

impl VectorPage {
    fn new(params: &RunVectorsParams) -> Self {
        Self {
            after: params.after.clone(),
            found: params.after.is_none(),
            limit: params.limit.unwrap_or(50) as usize,
            vectors: Vec::new(),
        }
    }

    async fn push_owned(
        &mut self,
        ledger: &dyn RunLedger,
        range: &SurvivingLedgerRange,
        vector: RunVector,
    ) -> Result<bool, RunLedgerError> {
        if !owned(ledger, range, &vector).await? {
            return Ok(false);
        }
        Ok(self.push(vector))
    }

    /// Returns true only after observing a further surviving vector beyond this full page.
    fn push(&mut self, vector: RunVector) -> bool {
        if !self.found {
            self.found = self.after.as_ref() == Some(&vector.id);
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
        if !self.found {
            return Err(RunLedgerError::VectorNotFound.into());
        }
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

async fn owned(
    ledger: &dyn RunLedger,
    range: &SurvivingLedgerRange,
    vector: &RunVector,
) -> Result<bool, RunLedgerError> {
    if vector.run_id != range.part_id {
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
            Ok(vector) if owned(ledger.as_ref(), range, &vector).await? => return Ok(vector),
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
        true,
    )
    .into_iter()
    .filter_map(|entry| entry.request_id)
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
