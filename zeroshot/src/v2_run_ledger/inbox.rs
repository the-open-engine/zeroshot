//! Project open questions from the durable execution frontier and dispositions from vectors.
use super::*;
use openengine_cluster_protocol::{
    InboxEntry, InboxListParams, InboxListResult, InboxShowResult, RequestState, RunRequest,
    RunSuspension, RunVector, RunVectorContent, RunVectorsParams, UnixTimestampMillis, VectorId,
};

/// A suspended snapshot retains its own request vector's bounded inbox fields.
pub fn entry(
    run_id: RunId,
    suspension: &openengine_cluster_protocol::RunSuspension,
    now: UnixTimestampMillis,
) -> Option<InboxEntry> {
    let openengine_cluster_protocol::RunSuspension::Request {
        node,
        created_at,
        request,
    } = suspension
    else {
        return None;
    };
    Some(InboxEntry {
        request_id: request.id.clone(),
        part_id: run_id.clone(),
        run_id,
        node: node.clone(),
        created_at: *created_at,
        expires_at: request.expires_at,
        state: if now >= request.expires_at {
            RequestState::Expired
        } else {
            RequestState::Pending
        },
    })
}

/// File references identify their owning physical part even when the request is inherited.
pub(crate) fn protect_artifacts(
    snapshot: &RunSnapshot,
    protected: &mut std::collections::BTreeSet<RunId>,
) {
    for hold in branch_holds(snapshot) {
        if let openengine_cluster_protocol::RunSuspension::Request { request, .. } = hold {
            for file in request.artifacts.values() {
                if let openengine_cluster_protocol::PublishedFile::Managed { address, .. } = file
                    && let openengine_cluster_protocol::FileScope::Run { run_id } = &address.scope
                {
                    protected.insert(run_id.clone());
                }
            }
        }
    }
}

pub(crate) fn branch_holds(
    snapshot: &RunSnapshot,
) -> impl Iterator<Item = &openengine_cluster_protocol::RunSuspension> {
    let active = snapshot.branches.values().map(Box::as_ref);
    let seeds = (snapshot.phase == RunPhase::Admitted)
        .then_some(snapshot.execution_seed.as_slice())
        .into_iter()
        .flatten()
        .filter_map(|prior| prior.branch.as_deref());
    active.chain(seeds).filter_map(|b| b.suspension.as_ref())
}

fn open_holds(snapshot: &RunSnapshot) -> impl Iterator<Item = &RunSuspension> {
    let mut branches = branch_holds(snapshot).peekable();
    let serial = if branches.peek().is_none() {
        snapshot.suspension.as_ref()
    } else {
        None
    };
    let open = matches!(
        snapshot.phase,
        RunPhase::Admitted | RunPhase::Running | RunPhase::Suspended
    );
    branches
        .chain(serial)
        .filter(move |hold| open && matches!(hold, RunSuspension::Request { .. }))
}

pub fn entries(snapshot: &RunSnapshot, root: &RunId, now: UnixTimestampMillis) -> Vec<InboxEntry> {
    unsettled_entries(snapshot, root, now)
        .filter(|row| row.state == RequestState::Pending)
        .collect()
}

/// The task host must see unresolved deadlines even if its first scan was late.
pub(crate) fn unsettled_entries<'a>(
    snapshot: &'a RunSnapshot,
    root: &'a RunId,
    now: UnixTimestampMillis,
) -> impl Iterator<Item = InboxEntry> + 'a {
    open_holds(snapshot).filter_map(move |hold| {
        let mut row = entry(snapshot.run_id.clone(), hold, now)?;
        row.run_id = root.clone();
        Some(row)
    })
}

#[cfg(test)]
pub async fn show(
    ledger: &dyn RunLedger,
    run_id: &RunId,
    now: UnixTimestampMillis,
) -> Result<InboxShowResult, RunLedgerError> {
    show_selected(ledger, run_id, now, None).await
}

pub async fn show_selected(
    ledger: &dyn RunLedger,
    run_id: &RunId,
    now: UnixTimestampMillis,
    selected: Option<&VectorId>,
) -> Result<InboxShowResult, RunLedgerError> {
    let stored = ledger
        .get(run_id)
        .await?
        .ok_or(RunLedgerError::RunNotFound)?;
    show_snapshot(ledger, &stored.snapshot, now, selected).await
}

async fn show_snapshot(
    ledger: &dyn RunLedger,
    snapshot: &RunSnapshot,
    now: UnixTimestampMillis,
    selected: Option<&VectorId>,
) -> Result<InboxShowResult, RunLedgerError> {
    let run_id = &snapshot.run_id;
    let mut pending = open_holds(snapshot).filter_map(|hold| {
        let RunSuspension::Request {
            node,
            created_at,
            request,
        } = hold
        else {
            return None;
        };
        selected
            .is_none_or(|id| id == &request.id)
            .then_some((node, created_at, request))
    });
    if let Some((node, created_at, request)) = pending.next() {
        if pending.next().is_some() {
            return Err(RunLedgerError::InvalidEvent(
                "several requests are pending; select a request ID",
            ));
        }
        return Ok(InboxShowResult {
            answer_subject: None,
            run_id: run_id.clone(),
            part_id: run_id.clone(),
            node: node.clone(),
            created_at: *created_at,
            request: (**request).clone(),
            state: if now >= request.expires_at {
                RequestState::Expired
            } else {
                RequestState::Pending
            },
            successor_run_id: None,
            answer: None,
            answer_unavailable: false,
            answered_by: None,
            answered_at: None,
        });
    }
    let mut detail = historical_request(ledger, run_id, selected).await?;
    detail.answer_subject = snapshot.answer_subjects.get(&detail.request.id).cloned();
    Ok(detail)
}

fn recorded_question(vector: RunVector, part: &RunId) -> Option<InboxShowResult> {
    let RunVectorContent::Request {
        artifacts,
        node,
        text,
        values,
        signals,
        output,
        expires_at,
    } = vector.content
    else {
        return None;
    };
    Some(InboxShowResult {
        answer_subject: None,
        part_id: part.clone(),
        run_id: part.clone(),
        node,
        created_at: vector.created_at,
        request: RunRequest {
            artifacts,
            id: vector.id,
            text,
            values,
            signals,
            output,
            expires_at,
        },
        state: RequestState::Stopped,
        successor_run_id: None,
        answer: None,
        answer_unavailable: false,
        answered_by: None,
        answered_at: None,
    })
}

fn apply_resolution(question: &mut InboxShowResult, mut content: RunVectorContent) {
    super::vectors::project_answer(&mut content, Some(&question.request.output));
    match content {
        RunVectorContent::Answer {
            request_id,
            answer,
            answer_unavailable,
            answered_by,
            answered_at,
        } if request_id == question.request.id => {
            question.state = RequestState::Answered;
            question.answer = answer;
            question.answer_unavailable = answer_unavailable;
            question.answered_by =
                Some(answered_by.unwrap_or_else(openengine_cluster_protocol::AnsweredBy::unknown));
            question.answered_at = answered_at;
        }
        RunVectorContent::Expiry { request_id } if request_id == question.request.id => {
            question.state = RequestState::Expired;
        }
        _ => {}
    }
}

async fn historical_request(
    ledger: &dyn RunLedger,
    part: &RunId,
    selected: Option<&VectorId>,
) -> Result<InboxShowResult, RunLedgerError> {
    let request = match selected {
        Some(id) => Some(
            recorded_question(super::vectors::by_id(ledger, part, id).await?, part)
                .ok_or(RunLedgerError::VectorNotFound)?,
        ),
        None => None,
    };
    read_history(ledger, part, request, selected.cloned()).await
}

async fn read_history(
    ledger: &dyn RunLedger,
    part: &RunId,
    mut request: Option<InboxShowResult>,
    mut after: Option<VectorId>,
) -> Result<InboxShowResult, RunLedgerError> {
    let latest_owned = request.is_none();
    loop {
        let page = super::vectors::list_full(
            ledger,
            RunVectorsParams {
                part_id: None,
                run_id: part.clone(),
                after,
                limit: Some(100),
            },
        )
        .await?;
        for vector in page.vectors {
            if latest_owned
                && vector.run_id == *part
                && matches!(&vector.content, RunVectorContent::Request { .. })
            {
                request = recorded_question(vector, part);
            } else if let Some(question) = request.as_mut() {
                apply_resolution(question, vector.content);
            }
        }
        after = page.next_after;
        if after.is_none() {
            return request.ok_or(RunLedgerError::VectorNotFound);
        }
    }
}

/// Keep the selected part and its direct handoff, while later parts decide the question's disposition.
pub async fn with_successor(
    ledger: &dyn RunLedger,
    mut request: InboxShowResult,
    lineage: (&RunId, &RunId),
    now: UnixTimestampMillis,
) -> Result<InboxShowResult, RunLedgerError> {
    let (successor, latest) = lineage;
    request.successor_run_id = Some(successor.clone());
    let Some(stored) = ledger.get(latest).await? else {
        return Ok(request);
    };
    match show_snapshot(ledger, &stored.snapshot, now, Some(&request.request.id)).await {
        // During preparation the child may have inherited the question vector before its
        // execution or resolution. The selected part still supplies the last known state.
        Ok(latest)
            if latest.state != RequestState::Stopped
                || stored.snapshot.phase != RunPhase::Admitted =>
        {
            request.state = latest.state;
            request.answer_subject = latest.answer_subject;
            request.answer = latest.answer;
            request.answer_unavailable = latest.answer_unavailable;
            request.answered_by = latest.answered_by;
            request.answered_at = latest.answered_at;
        }
        Ok(_) => {}
        Err(RunLedgerError::VectorNotFound) => {
            // Older/partially populated successor ledgers may record the answer before
            // importing the original question. Its identity is already known from the source.
            request = read_history(ledger, latest, Some(request), None).await?;
        }
        Err(error) => return Err(error),
    }
    Ok(request)
}

pub(crate) async fn answer_schema(
    ledger: &dyn RunLedger,
    run_id: &RunId,
    id: Option<&openengine_cluster_protocol::VectorId>,
) -> Option<openengine_cluster_protocol::PayloadType> {
    let stored = ledger.get(run_id).await.ok()??;
    if let Ok(openengine_cluster_protocol::RunSuspension::Request { request, .. }) =
        crate::native_v2_request::selected(&stored.snapshot, id)
    {
        return Some(request.output.clone());
    }
    let id = id?;
    match super::vectors::by_id(ledger, run_id, id)
        .await
        .ok()?
        .content
    {
        RunVectorContent::Request { output, .. } => Some(output),
        _ => None,
    }
}

pub(crate) fn cursor_parts(cursor: &RunId) -> (&str, Option<&str>) {
    cursor
        .as_str()
        .split_once('/')
        .map_or((cursor.as_str(), None), |(run, id)| (run, Some(id)))
}

pub(crate) fn includes_run(params: &InboxListParams, root: &RunId) -> bool {
    params.after.as_ref().is_none_or(|cursor| {
        let (run, id) = cursor_parts(cursor);
        root.as_str() > run || (root.as_str() == run && id.is_some())
    })
}

/// Callers visit logical runs in order. Stop after one lookahead row, including within a map.
pub(crate) fn append_page(
    requests: &mut Vec<InboxEntry>,
    mut rows: Vec<InboxEntry>,
    params: &InboxListParams,
) -> bool {
    let limit = params.limit.unwrap_or(50) as usize;
    rows.sort_by(|a, b| (&a.run_id, &a.request_id).cmp(&(&b.run_id, &b.request_id)));
    let after = params.after.as_ref().map(cursor_parts);
    let eligible = rows.into_iter().filter(|row| {
        after.is_none_or(|(run, id)| {
            row.run_id.as_str() > run
                || (row.run_id.as_str() == run && id.is_some_and(|id| row.request_id.as_str() > id))
        })
    });
    requests.extend(eligible.take((limit + 1).saturating_sub(requests.len())));
    requests.len() > limit
}

pub fn page(
    mut requests: Vec<InboxEntry>,
    params: InboxListParams,
) -> Result<InboxListResult, RunLedgerError> {
    params
        .validate()
        .map_err(|_| RunLedgerError::InvalidEvent("inbox limit must be 1 through 100"))?;
    let rows = std::mem::take(&mut requests);
    append_page(&mut requests, rows, &params);
    let limit = params.limit.unwrap_or(50) as usize;
    let next_after = requests.get(limit).map(|next| {
        let last = &requests[limit - 1];
        if last.run_id == next.run_id {
            RunId::new(format!(
                "{}/{}",
                last.run_id.as_str(),
                last.request_id.as_str()
            ))
        } else {
            last.run_id.clone()
        }
    });
    requests.truncate(limit);
    Ok(InboxListResult {
        requests,
        next_after,
    })
}
