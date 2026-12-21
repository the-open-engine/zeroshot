//! Browser history is grouped by confirmed workspace handoffs. Target archives remain per part.
use super::*;
mod catalog;
use axum::response::{IntoResponse, Response};
use openengine_cluster_protocol::{TokenUsage, WorkspaceRecovery};
use std::collections::{HashMap, HashSet};
use crate::native_v2_observability::lineage::{LineageError, RunLineage, UnrecordedCut};
use crate::v2_run_ledger::merge_usage;
use crate::native_v2_observability::history::parts::{grouped_summary, RunPartsPage};

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(in crate::profile_ui) struct BrowserQuery {
    pub(super) after: Option<String>,
    pub(super) at: Option<String>,
}

struct BrowserFamily {
    timeline: crate::native_v2_observability::history::timeline::RunHistoryTimeline,
    chain: RunLineage,
}

pub(super) type BrowserParams =
    Result<Query<BrowserQuery>, axum::extract::rejection::QueryRejection>;

async fn selection(
    source: &NativeRunHistory,
    id: String,
    query: BrowserParams,
) -> Result<(RunId, BrowserQuery, BrowserFamily), ApiError> {
    let query = query.map_err(|_| invalid_cursor())?.0;
    let id = parse_id(id)?;
    let family = source.family(&id).await?;
    if &id != family.chain.root() {
        return Err(not_found());
    }
    Ok((id, query, family))
}

impl LocalRunHistory {
    async fn timeline(
        &self,
        chain: &RunLineage,
    ) -> Result<crate::native_v2_observability::history::timeline::RunHistoryTimeline, ApiError>
    {
        match &self.status {
            Some(RuntimeStatusReader::Target(observer)) => observer
                .history_timeline(chain, UnrecordedCut::Refuse)
                .await
                .map_err(ledger_error),
            _ => crate::native_v2_cli::local::LocalCliBackend::new(
                self.root.clone(),
                PathBuf::new(),
                PathBuf::new(),
                PathBuf::new(),
            )
            .history_timeline(chain, UnrecordedCut::Refuse)
            .await
            .map_err(|_| unavailable()),
        }
    }

    async fn part_recovery(&self, id: RunId) -> Result<Option<WorkspaceRecovery>, ApiError> {
        match self.layout {
            LedgerLayout::Local => crate::native_v2_cli::local::LocalCliBackend::new(
                self.root.clone(),
                PathBuf::new(),
                PathBuf::new(),
                PathBuf::new(),
            )
            .part_recovery(id)
            .await
            .map_err(|_| unavailable()),
            LedgerLayout::Target => match &self.status {
                Some(RuntimeStatusReader::Target(observer)) => observer
                    .recovery_for_part(id)
                    .await
                    .map_err(|_| unavailable()),
                _ => Ok(None),
            },
        }
    }
}

impl NativeRunHistory {
    async fn public_root(&self, id: &RunId) -> Result<(), ApiError> {
        let NativeRunHistorySource::Local(local) = &self.0 else {
            return Err(incompatible());
        };
        let ledger = local.open(id).await?;
        let stored = ledger
            .get(id)
            .await
            .map_err(ledger_error)?
            .ok_or_else(not_found)?;
        crate::native_v2_observability::lineage::verify_public_root(&ledger, &stored)
            .await
            .map_err(ledger_error)
    }

    async fn recovery(&self, id: RunId) -> Result<Option<WorkspaceRecovery>, ApiError> {
        if !is_canonical_uuid_v7(&id) {
            return Err(incompatible());
        }
        match &self.0 {
            NativeRunHistorySource::Remote(_) => Err(incompatible()),
            NativeRunHistorySource::Local(local) => local.part_recovery(id).await,
        }
    }

    async fn family(&self, id: &RunId) -> Result<BrowserFamily, ApiError> {
        let NativeRunHistorySource::Local(local) = &self.0 else {
            return Err(incompatible());
        };
        let chain = RunLineage::resolve(id, |part| self.recovery(part))
            .await
            .map_err(lineage_error)?;
        self.public_root(chain.root()).await?;
        let timeline = local.timeline(&chain).await?;
        Ok(BrowserFamily { timeline, chain })
    }

    async fn browser_list(&self, after: Option<RunId>) -> Result<Value, ApiError> {
        let mut page_after = after;
        let mut runs = Vec::new();
        let mut families = catalog::MenuFamilies::default();
        loop {
            let page = self.physical_list(page_after.clone()).await?;
            for entry in page.runs {
                let id = entry.run_id.clone();
                let Some((current, count)) = families.head(self, &entry).await? else {
                    continue;
                };
                if runs.len() == RUN_HISTORY_LIST_PAGE_SIZE {
                    let next = runs.last().and_then(|row: &Value| row.get("runId"));
                    return Ok(json!({"runs":runs,"nextCursor":next}));
                }
                let entry = if current == id {
                    entry
                } else {
                    self.part_summary(&current).await?
                };
                let history_available = entry.history_available;
                let mut value = grouped_summary(&id, count, entry);
                if history_available && matches!(&self.0, NativeRunHistorySource::Local(_)) {
                    match self.family(&id).await {
                        Ok(family) => {
                            family.timeline.stamp(&mut value).ok_or_else(unavailable)?;
                        }
                        Err(_) => {
                            value["historyAvailable"] = json!(false);
                        }
                    }
                }
                runs.push(value);
            }
            let Some(cursor) = page.next_cursor else {
                break;
            };
            page_after = Some(cursor);
        }
        Ok(json!({"runs":runs, "nextCursor":null}))
    }

    fn needs_lineage_lookup(&self, entry: &RunHistorySummary) -> bool {
        // Local archive status may be unavailable after the controller exits; ownership is
        // still retained separately and should not depend on probing a controller socket.
        (entry.history_available && matches!(&self.0, NativeRunHistorySource::Local(_)))
            || catalog::has_links(entry.workspace_recovery.as_ref())
    }

    async fn part_summary(&self, id: &RunId) -> Result<RunHistorySummary, ApiError> {
        match &self.0 {
            NativeRunHistorySource::Local(local) => {
                let stored = local.stored(id).await?;
                let failure = status::runtime_observation(local.status.as_ref(), &stored.snapshot)
                    .await
                    .ok()
                    .flatten();
                let mut summary = summary(&stored.snapshot, failure);
                summary.workspace_recovery = local.part_recovery(id.clone()).await?;
                Ok(summary)
            }
            NativeRunHistorySource::Remote(_) => Err(incompatible()),
        }
    }

    async fn usage(&self, id: &RunId) -> Result<Option<TokenUsage>, ApiError> {
        match &self.0 {
            NativeRunHistorySource::Local(local) => {
                Ok(local.stored(id).await?.snapshot.token_usage)
            }
            NativeRunHistorySource::Remote(_) => Err(incompatible()),
        }
    }

    async fn browser_detail(&self, browser: &BrowserFamily) -> Result<Value, ApiError> {
        let family = &browser.chain;
        let head = family.current();
        let mut detail = self.physical_detail(head).await?;
        let mut total = None;
        for id in family.parts() {
            if id == head {
                break;
            }
            merge_usage(&mut total, self.usage(id).await?.as_ref()).map_err(ledger_error)?;
        }
        merge_usage(&mut total, detail.metadata.token_usage.as_ref()).map_err(ledger_error)?;
        detail.metadata.token_usage = total;
        browser
            .timeline
            .definition(family.root(), head, json!(detail))
            .ok_or_else(unavailable)
    }

    async fn browser_page(
        &self,
        family: &BrowserFamily,
        offset: (&RunId, Cursor),
        known_head: Option<RunHistorySummary>,
    ) -> Result<RunPartsPage, ApiError> {
        let (part, cursor) = offset;
        let chain = &family.chain;
        let position = chain
            .parts()
            .iter()
            .position(|id| id == part)
            .ok_or_else(invalid_cursor)?;
        let mut page = self.physical_page(part, Some(cursor.clone())).await?;
        if let Some(previous) = position.checked_sub(1).and_then(|at| chain.parts().get(at)) {
            self.describe_continuation(&mut page, previous, part)
                .await?;
        }
        let current = self
            .page_head(
                family,
                part == chain.current() && !page.finished,
                known_head,
            )
            .await?;
        let mut timeline = family.timeline.clone();
        // The current tail can grow between family discovery and the physical page read.
        // Earlier ranges retain their exact accepted cuts.
        if part == chain.current() {
            let tail = timeline.ranges.last_mut().ok_or_else(unavailable)?;
            tail.through_cursor = page.head_cursor.clone();
        }
        let offset = timeline
            .position(
                chain.root(),
                Some(crate::native_v2_observability::lineage::run_position(
                    chain.root(),
                    part,
                    &cursor,
                )),
            )
            .ok_or_else(invalid_cursor)?;
        timeline
            .projected_page(
                crate::native_v2_observability::history::timeline::TimelinePageRequest {
                    run_id: chain.root(),
                    current_part: chain.current(),
                    offset,
                    head: current.as_ref(),
                },
                page,
            )
            .ok_or_else(invalid_cursor)
    }

    async fn page_head(
        &self,
        family: &BrowserFamily,
        active_head: bool,
        known: Option<RunHistorySummary>,
    ) -> Result<Option<RunHistorySummary>, ApiError> {
        if active_head {
            return Ok(None);
        }
        if let Some(head) = known {
            return Ok(Some(head));
        }
        self.part_summary(family.chain.current()).await.map(Some)
    }

    async fn describe_continuation(
        &self,
        page: &mut HistoryPage,
        previous: &RunId,
        part: &RunId,
    ) -> Result<(), ApiError> {
        let Some(envelope) = page.events.iter_mut().find(|envelope| {
            let vector = &envelope["event"]["vector"];
            vector["kind"] == "continuation"
                && vector["runId"] == part.as_str()
                && vector["resumedFrom"] == previous.as_str()
        }) else {
            return Ok(());
        };
        let vector = &envelope["event"]["vector"];
        let reason = if vector.get("checkpointId").and_then(Value::as_str).is_some() {
            "checkpoint"
        } else {
            let previous = self.part_summary(previous).await?;
            match previous.suspension {
                Some(openengine_cluster_protocol::RunSuspension::Wait { .. }) => "wait",
                Some(openengine_cluster_protocol::RunSuspension::Inbox { .. }) => "inbox",
                Some(openengine_cluster_protocol::RunSuspension::Request { .. }) => "request",
                Some(openengine_cluster_protocol::RunSuspension::Command { .. }) => "command",
                None if previous.phase == RunHistoryPhase::Finished => "retry",
                None => return Ok(()),
            }
        };
        envelope["resumeReason"] = json!(reason);
        Ok(())
    }
}

fn lineage_error(error: LineageError<ApiError>) -> ApiError {
    match error {
        LineageError::Read(error) => error,
        LineageError::Cycle => unavailable(),
    }
}

fn browser_position(
    requested: &RunId,
    family: &BrowserFamily,
    after: Option<String>,
) -> Result<(RunId, Cursor), ApiError> {
    let timeline = &family.timeline;
    let (index, cursor) = timeline
        .position(requested, after.map(Cursor::new))
        .ok_or_else(invalid_cursor)?;
    Ok((timeline.ranges[index].part_id.clone(), cursor))
}

pub(in crate::profile_ui) async fn list(
    State(state): State<UiState>,
    query: Result<Query<PageQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    if let Some(remote) = state.runs.canonical_remote().await? {
        return canonical::list(remote, query).await.map(Json);
    }
    let after = query
        .map_err(|_| invalid_cursor())?
        .after
        .clone()
        .map(parse_id)
        .transpose()?;
    state.runs.browser_list(after).await.map(Json)
}

pub(in crate::profile_ui) async fn show(
    State(state): State<UiState>,
    Path(id): Path<String>,
    query: BrowserParams,
) -> Result<Json<Value>, ApiError> {
    if let Some(remote) = state.runs.canonical_remote().await? {
        return canonical::show(remote, id, query).await.map(Json);
    }
    let (id, query, family) = selection(&state.runs, id, query).await?;
    if query.after.is_some() {
        return Err(invalid_cursor());
    }
    if let Some(at) = query.at {
        let (index, _) = family
            .timeline
            .position(&id, Some(Cursor::new(at)))
            .ok_or_else(invalid_cursor)?;
        let owner = &family.timeline.ranges[index].part_id;
        let mut value = state.runs.detail(owner).await?;
        value["runId"] = json!(id);
        family.timeline.stamp(&mut value).ok_or_else(unavailable)?;
        crate::native_v2_observability::history::public::definition(&id, owner, &mut value);
        return Ok(Json(value));
    }
    Ok(Json(state.runs.browser_detail(&family).await?))
}

pub(in crate::profile_ui) async fn history(
    State(state): State<UiState>,
    Path(id): Path<String>,
    query: BrowserParams,
) -> Result<Json<Value>, ApiError> {
    if let Some(remote) = state.runs.canonical_remote().await? {
        return canonical::page(remote, id, query).await.map(Json);
    }
    let (id, query, family) = selection(&state.runs, id, query).await?;
    if query.at.is_some() {
        return Err(invalid_cursor());
    }
    let (part, cursor) = browser_position(&id, &family, query.after)?;
    let page = state
        .runs
        .browser_page(&family, (&part, cursor), None)
        .await?;
    Ok(Json(page.value()))
}

pub(in crate::profile_ui) async fn events(
    State(state): State<UiState>,
    Path(id): Path<String>,
    query: BrowserParams,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    if let Some(remote) = state.runs.canonical_remote().await? {
        return canonical::events(remote.clone(), (id, query, headers), state.shutdown.clone())
            .await;
    }
    let (id, query, family) = selection(&state.runs, id, query).await?;
    if query.at.is_some() {
        return Err(invalid_cursor());
    }
    let after = cursor_header_or_query(query.after, &headers)?;
    let (part, cursor) = browser_position(&id, &family, after)?;
    let first = state
        .runs
        .browser_page(&family, (&part, cursor), None)
        .await?;
    let shutdown = state.shutdown.clone();
    let follow = BrowserFollow {
        source: state.runs,
        family,
        first: Some(first),
        part,
        cursor: initial_cursor(),
        last: None,
        at_head: false,
        finished: false,
        unavailable: false,
        interval: LIVE_POLL_INTERVAL,
    };
    let stream = stream::unfold(follow, |mut follow| async move {
        follow.next().await.map(|item| (item, follow))
    })
    .take_until(async move { shutdown.cancelled().await });
    Ok(Sse::new(stream.map(|result| {
        Ok::<_, Infallible>(match result {
            Ok(page) => history_event(&page.history().next_cursor, &page.value()),
            Err(error) => history_error_event(error),
        })
    }))
    .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
    .into_response())
}

struct BrowserFollow {
    source: NativeRunHistory,
    family: BrowserFamily,
    first: Option<RunPartsPage>,
    part: RunId,
    cursor: Cursor,
    last: Option<(Cursor, LivePageState)>,
    at_head: bool,
    finished: bool,
    unavailable: bool,
    interval: Duration,
}

impl BrowserFollow {
    fn replace_family(&mut self, current: BrowserFamily) -> Result<(), ApiError> {
        let before = self.family.timeline.revision;
        let after = current.timeline.revision;
        self.family = current;
        if before != after {
            return Err(ApiError {
                status: StatusCode::CONFLICT,
                code: "history_revision",
                message: after.get().to_string(),
                diagnostics: Vec::new(),
            });
        }
        Ok(())
    }

    async fn next(&mut self) -> Option<Result<RunPartsPage, ApiError>> {
        if self.finished {
            return None;
        }
        if self.unavailable {
            self.finished = true;
            return Some(Err(runtime_unavailable()));
        }
        loop {
            let page = match self.poll().await {
                Ok(page) => page,
                Err(error) => {
                    self.finished = true;
                    return Some(Err(error));
                }
            };
            let history = page.history();
            self.observe_lifecycle(history);
            let state = (
                history.next_cursor.clone(),
                LivePageState::from_page(history),
            );
            if history.events.is_empty()
                && self.last.as_ref() == Some(&state)
                && state.1.can_remain_idle()
            {
                continue;
            }
            self.interval = LIVE_POLL_INTERVAL;
            self.last = Some(state);
            (self.part, self.cursor) = crate::native_v2_observability::lineage::resolve_position(
                self.family.chain.root(),
                self.family.chain.parts(),
                &history.next_cursor,
            )?;
            return Some(Ok(page));
        }
    }

    fn observe_lifecycle(&mut self, page: &HistoryPage) {
        self.at_head = page.complete;
        self.finished =
            self.at_head && page.finished && page.observation.state == ObservationState::Complete;
        self.unavailable = self.at_head && page.observation.state == ObservationState::Incomplete;
    }

    async fn poll(&mut self) -> Result<RunPartsPage, ApiError> {
        if let Some(first) = self.first.take() {
            return Ok(first);
        }
        let known_head = self.refresh_head().await?;
        self.refresh_local_family().await?;
        let page = self
            .source
            .browser_page(&self.family, (&self.part, self.cursor.clone()), known_head)
            .await?;
        if page.history().complete && page.history().finished {
            // A failed part may already have a confirmed retry by the time a slow reader
            // drains its last page. Recheck ownership before closing that stream.
            let current = self.source.family(&self.part).await?;
            if current.chain.current() != self.family.chain.current() {
                self.replace_family(current)?;
                return self
                    .source
                    .browser_page(&self.family, (&self.part, self.cursor.clone()), None)
                    .await;
            }
        }
        Ok(page)
    }
    async fn refresh_local_family(&mut self) -> Result<(), ApiError> {
        if matches!(self.source.0, NativeRunHistorySource::Local(_)) {
            let current = self.source.family(self.family.chain.root()).await?;
            self.replace_family(current)?;
        }
        Ok(())
    }

    async fn refresh_head(&mut self) -> Result<Option<RunHistorySummary>, ApiError> {
        if !self.at_head {
            return Ok(None);
        }
        tokio::time::sleep(self.interval).await;
        if !self
            .last
            .as_ref()
            .is_some_and(|(_, state)| state.observation == ObservationState::Collecting)
        {
            return Ok(None);
        }
        // A suspension may last days. Only re-read ancestry after its owner reports a handoff.
        let head = self.source.part_summary(&self.part).await?;
        if head
            .workspace_recovery
            .as_ref()
            .is_some_and(|r| r.successor_run_id.is_some())
        {
            self.replace_family(self.source.family(&self.part).await?)?;
        }
        Ok((self.family.chain.current() == &self.part).then_some(head))
    }
}
