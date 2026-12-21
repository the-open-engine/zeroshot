//! Vector pages replay ledger events without changing durable state.
use super::*;
use openengine_cluster_protocol::{RunVector, RunVectorParams, RunVectorsParams, RunVectorsResult};

#[derive(Debug, PartialEq)]
pub struct FullVectorPage {
    pub run_id: RunId,
    pub vectors: Vec<RunVector>,
    pub next_after: Option<openengine_cluster_protocol::VectorId>,
}

pub async fn list(
    ledger: &dyn RunLedger,
    params: RunVectorsParams,
) -> Result<RunVectorsResult, RunLedgerError> {
    let page = list_full(ledger, params).await?;
    Ok(RunVectorsResult {
        part_id: page.run_id.clone(),
        run_id: page.run_id,
        vectors: page.vectors.into_iter().map(Into::into).collect(),
        next_after: page.next_after,
    })
}

pub async fn list_full(
    ledger: &dyn RunLedger,
    params: RunVectorsParams,
) -> Result<FullVectorPage, RunLedgerError> {
    params
        .validate()
        .map_err(|_| RunLedgerError::InvalidEvent("vector limit must be 1 through 100"))?;
    let mut after = match params.after.as_ref() {
        Some(id) => Some(ledger.vector_cursor(&params.run_id, id).await?),
        None => None,
    };
    let mut vectors = Vec::new();
    let limit = params.limit.unwrap_or(50) as usize;
    loop {
        let tail = ledger
            .snapshot_and_tail(&params.run_id, after.as_ref())
            .await?;
        for stored in tail.events {
            after = Some(stored.cursor);
            if let RunEvent::Vector { vector } = stored.event {
                if vectors.len() == limit {
                    let next_after = vectors.last().map(|v: &RunVector| v.id.clone());
                    return Ok(FullVectorPage {
                        run_id: params.run_id,
                        vectors,
                        next_after,
                    });
                }
                vectors.push(vector);
            }
        }
        if after.as_ref() == Some(&tail.snapshot.cursor)
            || tail.snapshot.cursor.as_str() == INITIAL_CURSOR
        {
            break;
        }
    }
    Ok(FullVectorPage {
        run_id: params.run_id,
        vectors,
        next_after: None,
    })
}

pub async fn show(
    ledger: &dyn RunLedger,
    params: RunVectorParams,
) -> Result<RunVector, RunLedgerError> {
    let mut vector = by_id(ledger, &params.run_id, &params.id).await?;
    if let openengine_cluster_protocol::RunVectorContent::Request { artifacts, .. } =
        &mut vector.content
    {
        artifacts.clear();
    }
    project_public_answer(ledger, &params.run_id, &mut vector).await;
    Ok(vector)
}

/// Old writers stored hydrated file paths, not the author's selection. Do not advertise those
/// paths as exact public answers. Keep the durable vector untouched for private recovery.
pub(crate) fn project_answer(
    content: &mut openengine_cluster_protocol::RunVectorContent,
    schema: Option<&openengine_cluster_protocol::PayloadType>,
) {
    if let openengine_cluster_protocol::RunVectorContent::Answer {
        answer,
        answer_unavailable,
        answered_by,
        ..
    } = content
    {
        if answered_by.is_none()
            && answer.as_ref().is_some_and(|answer| {
                schema.is_none_or(|schema| {
                    crate::native_v2_files::inputs::has_file_inputs(schema, &answer.output)
                })
            })
        {
            *answer = None;
            *answer_unavailable = true;
        }
        answered_by.get_or_insert_with(openengine_cluster_protocol::AnsweredBy::unknown);
    }
}

pub(crate) async fn project_public_answer(
    ledger: &dyn RunLedger,
    run: &RunId,
    vector: &mut RunVector,
) {
    if let openengine_cluster_protocol::RunVectorContent::Answer {
        request_id,
        answered_by: None,
        ..
    } = &vector.content
    {
        let schema = super::inbox::answer_schema(ledger, run, Some(request_id)).await;
        project_answer(&mut vector.content, schema.as_ref());
    }
}

pub(super) async fn by_id(
    ledger: &dyn RunLedger,
    run_id: &RunId,
    id: &openengine_cluster_protocol::VectorId,
) -> Result<RunVector, RunLedgerError> {
    let cursor = ledger.vector_cursor(run_id, id).await?;
    let before = cursor_sequence(&cursor)?
        .checked_sub(1)
        .ok_or(RunLedgerError::Corrupt)?;
    let tail = ledger
        .snapshot_and_tail(run_id, Some(&cursor_for(before)))
        .await?;
    match tail.events.into_iter().next().map(|record| record.event) {
        Some(RunEvent::Vector { vector }) if vector.id == *id => Ok(vector),
        _ => Err(RunLedgerError::Corrupt),
    }
}

pub(super) fn owned_continuation<'a>(event: &'a RunEvent, run: &RunId) -> Option<&'a RunVector> {
    match event {
        RunEvent::Vector { vector }
            if &vector.run_id == run
                && matches!(
                    vector.content,
                    openengine_cluster_protocol::RunVectorContent::Continuation { .. }
                ) =>
        {
            Some(vector)
        }
        _ => None,
    }
}

// Other ledger implementations retain bounded replay; durable adapters override with an index.
pub(super) async fn read_owned_continuation<L: RunLedger + ?Sized>(
    ledger: &L,
    run: &RunId,
) -> Result<Option<RunVector>, RunLedgerError> {
    let mut after = super::initial_cursor();
    loop {
        let tail = ledger.snapshot_and_tail(run, Some(&after)).await?;
        let before = after.clone();
        for stored in tail.events {
            if let Some(vector) = owned_continuation(&stored.event, run) {
                return Ok(Some(vector.clone()));
            }
            after = stored.cursor;
        }
        if after == tail.snapshot.cursor {
            return Ok(None);
        }
        if after == before {
            return Err(RunLedgerError::Corrupt);
        }
    }
}

/// Copies the predecessor's entries verbatim and appends the successor's continuation.
pub async fn inherit(
    source: &dyn RunLedger,
    destination: &dyn RunLedger,
    parts: (&RunId, &RunId),
    selection: (
        Option<openengine_cluster_protocol::CheckpointId>,
        Option<openengine_cluster_protocol::Cursor>,
    ),
) -> Result<(), RunLedgerError> {
    let (predecessor, successor) = parts;
    let mut after = None;
    loop {
        let page = list_full(
            source,
            RunVectorsParams {
                part_id: None,
                run_id: predecessor.clone(),
                after,
                limit: Some(100),
            },
        )
        .await?;
        after = page.next_after;
        if !page.vectors.is_empty() {
            destination
                .append(
                    successor,
                    page.vectors
                        .into_iter()
                        .map(|vector| RunEvent::Vector { vector })
                        .collect(),
                )
                .await?;
        }
        if after.is_none() {
            break;
        }
    }
    destination
        .append(
            successor,
            vec![vector_event(
                successor,
                openengine_cluster_protocol::RunVectorContent::Continuation {
                    checkpoint_id: selection.0,
                    history_through: selection.1,
                    resumed_from: predecessor.clone(),
                },
            )?],
        )
        .await?;
    Ok(())
}
