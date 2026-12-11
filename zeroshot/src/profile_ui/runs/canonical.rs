//! Authenticated canonical history must retain its host-owned cuts and revisions end to end.
use super::*;
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use super::lineage::{BrowserParams, BrowserQuery};
use crate::native_v2_observability::history::{
    validate_canonical_timeline, validate_canonical_definition, validate_canonical_page,
};

fn validate(value: &Value) -> Result<(), ApiError> {
    validate_canonical_timeline(value)
        .map(|_| ())
        .map_err(|_| incompatible())
}
fn query(query: BrowserParams) -> Result<BrowserQuery, ApiError> {
    let query = query.map_err(|_| invalid_cursor())?.0;
    Ok(query)
}
pub(super) async fn list(
    remote: &RemoteRunHistory,
    query: Result<Query<PageQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Value, ApiError> {
    let after = query
        .map_err(|_| invalid_cursor())?
        .after
        .clone()
        .map(parse_id)
        .transpose()?;
    let value: Value = remote.get(RunHistoryRequest::list(after)).await?;
    let rows = value["runs"]
        .as_array()
        .filter(|rows| rows.len() <= RUN_HISTORY_LIST_PAGE_SIZE)
        .ok_or_else(incompatible)?;
    for row in rows {
        if row["historyAvailable"] != false {
            validate(row)?;
        }
    }
    Ok(value)
}
pub(super) async fn show(
    remote: &RemoteRunHistory,
    id: String,
    params: BrowserParams,
) -> Result<Value, ApiError> {
    let query = query(params)?;
    if query.after.is_some() {
        return Err(invalid_cursor());
    }
    let id = parse_id(id)?;
    let mut value = read_definition(remote, &id).await?;
    value["requestedRunId"] = json!(id);
    if let Some(part) = query.part_id {
        return part_definition(remote, &value, part).await;
    }
    Ok(value)
}
async fn part_definition(
    remote: &RemoteRunHistory,
    value: &Value,
    part: String,
) -> Result<Value, ApiError> {
    let part = parse_id(part)?;
    let surviving = value["ledgerRanges"]
        .as_array()
        .is_some_and(|ranges| ranges.iter().any(|range| range["partId"] == part.as_str()));
    if !surviving {
        return Err(not_found());
    }
    let definition: RunDefinition = remote
        .get(RunHistoryRequest::PartDetail { id: part.clone() })
        .await?;
    validate_run_definition(&definition, &part).map_err(|_| incompatible())?;
    let mut exact = json!(definition);
    for key in ["runId", "currentPartId", "parts"] {
        exact[key] = value[key].clone();
    }
    exact["partId"] = json!(part);
    exact["partView"] = json!(true);
    Ok(exact)
}

pub(super) async fn page(
    remote: &RemoteRunHistory,
    id: String,
    params: BrowserParams,
) -> Result<Value, ApiError> {
    let query = query(params)?;
    if query.part_id.is_some() {
        return Err(invalid_cursor());
    }
    read_page(remote, parse_id(id)?, query.after.map(Cursor::new)).await
}
pub(super) async fn read_definition(
    remote: &RemoteRunHistory,
    id: &RunId,
) -> Result<Value, ApiError> {
    let mut value = remote.get(RunHistoryRequest::detail(id.clone())).await?;
    validate_canonical_definition(&value).map_err(|_| incompatible())?;
    value
        .as_object_mut()
        .ok_or_else(incompatible)?
        .remove("snapshot");
    Ok(value)
}
pub(super) async fn read_page(
    remote: &RemoteRunHistory,
    id: RunId,
    after: Option<Cursor>,
) -> Result<Value, ApiError> {
    let value = remote
        .get(RunHistoryRequest::TimelinePage {
            id: id.clone(),
            after: after.clone(),
        })
        .await?;
    validate_canonical_page(&value, (&id, after.as_ref())).map_err(|_| incompatible())?;
    Ok(value)
}
pub(super) async fn events(
    remote: RemoteRunHistory,
    request: (String, BrowserParams, HeaderMap),
    shutdown: crate::profile_ui::server::Shutdown,
) -> Result<Response, ApiError> {
    let (id, params, headers) = request;
    let id = parse_id(id)?;
    let query = query(params)?;
    if query.part_id.is_some() {
        return Err(invalid_cursor());
    }
    let after = cursor_header_or_query(query.after, &headers)?.map(Cursor::new);
    let first = read_page(&remote, id.clone(), after).await?;
    let revision = first["historyRevision"].clone();
    let feed = stream::unfold(
        (Some(first), remote, id, None, None, false),
        move |(first, remote, id, after, mut sent, done)| {
            let revision = revision.clone();
            async move {
                if done {
                    return None;
                }
                let result = if let Some(first) = first {
                    Ok(first)
                } else {
                    next_change(&remote, (&id, after), &mut sent, &revision).await
                };
                let (event, next, done) = feed_event(result);
                let state = (None, remote, id, next, sent, done);
                Some((Ok::<_, Infallible>(event), state))
            }
        },
    )
    .take_until(async move { shutdown.cancelled().await });
    Ok(Sse::new(feed)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response())
}

fn feed_event(result: Result<Value, ApiError>) -> (Event, Option<Cursor>, bool) {
    let event = result.and_then(|value| {
        let cursor = Cursor::new(value["nextCursor"].as_str().ok_or_else(incompatible)?);
        let done = value["finished"] == true
            && value["complete"] == true
            && value["observation"]["state"] == "complete";
        Ok((history_event(&cursor, &value), Some(cursor), done))
    });
    event.unwrap_or_else(|error| (history_error_event(error), None, true))
}

/// Polls until the run differs from what the browser was last sent. A definition and a page
/// that both equal the last ones sent hold nothing new at this position, so they are not sent
/// again and the wait before the next poll doubles, as for other remote runs.
async fn next_change(
    remote: &RemoteRunHistory,
    position: (&RunId, Option<Cursor>),
    sent: &mut Option<(Value, Value)>,
    revision: &Value,
) -> Result<Value, ApiError> {
    let (id, after) = position;
    let mut wait = LIVE_POLL_INTERVAL;
    loop {
        tokio::time::sleep(wait).await;
        let polled = next_page(remote, id, after.clone(), revision).await?;
        if sent.as_ref() != Some(&polled) {
            let page = polled.1.clone();
            *sent = Some(polled);
            return Ok(page);
        }
        wait = wait.saturating_mul(2).min(REMOTE_LIVE_POLL_MAX_INTERVAL);
    }
}

/// The run's definition and its page after `after`, both at the feed's history revision.
async fn next_page(
    remote: &RemoteRunHistory,
    id: &RunId,
    after: Option<Cursor>,
    revision: &Value,
) -> Result<(Value, Value), ApiError> {
    let detail = read_definition(remote, id).await?;
    require_revision(&detail, revision)?;
    match read_page(remote, id.clone(), after).await {
        Ok(value) => {
            require_revision(&value, revision)?;
            Ok((detail, value))
        }
        Err(error) => {
            // Rewind can commit between the detail read and cursor validation.
            let current = read_definition(remote, id).await?;
            require_revision(&current, revision)?;
            Err(error)
        }
    }
}

fn require_revision(value: &Value, revision: &Value) -> Result<(), ApiError> {
    validate(value)?;
    if value["historyRevision"] != *revision {
        return Err(ApiError {
            status: StatusCode::CONFLICT,
            code: "history_revision",
            message: value["historyRevision"].to_string(),
            diagnostics: Vec::new(),
        });
    }
    Ok(())
}
