use super::*;
use crate::native_v2_observability::history::{
    timing::{AggregateTimings, RunTimingSummary, TimingPage, summarize, whole_part},
    validate_canonical_timeline,
};

pub(in crate::profile_ui) async fn timing_summary(
    State(state): State<UiState>,
    Path(id): Path<String>,
    query: BrowserParams,
) -> Result<Json<Value>, ApiError> {
    let query = query.map_err(|_| invalid_cursor())?.0;
    if query.after.is_some() {
        return Err(invalid_cursor());
    }
    let id = parse_id(id)?;
    let part = query.part_id.map(parse_id).transpose()?;
    state
        .runs
        .timing_summary(&id, part.as_ref())
        .await
        .map(|value| Json(json!(value)))
}

pub(in crate::profile_ui) async fn profile_timing_summary(
    State(state): State<UiState>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let name = openengine_cluster_protocol::RunProfileName::new(name)
        .map_err(|error| ApiError::invalid(error.to_string()))?;
    state.runs.profile_timings(&name).await.map(Json)
}

impl NativeRunHistory {
    pub(in crate::profile_ui) async fn profile_timings(
        &self,
        name: &openengine_cluster_protocol::RunProfileName,
    ) -> Result<Value, ApiError> {
        if let NativeRunHistorySource::Local(local) = &self.0
            && matches!(local.layout, LedgerLayout::Local)
        {
            return crate::native_v2_cli::local::LocalCliBackend::new(
                local.root.clone(),
                PathBuf::new(),
                PathBuf::new(),
                PathBuf::new(),
            )
            .profile_timings(name)
            .await
            .map_err(|_| unavailable());
        }
        let remote = self.canonical_remote().await?;
        let mut after: Option<RunId> = None;
        let mut aggregate = AggregateTimings::default();
        loop {
            let menu = match remote {
                Some(remote) => {
                    canonical::list(
                        remote,
                        Ok(Query(PageQuery {
                            after: after.as_ref().map(|id| id.as_str().to_owned()),
                        })),
                    )
                    .await?
                }
                None => self.browser_list(after.clone()).await?,
            };
            for row in menu["runs"].as_array().ok_or_else(incompatible)? {
                if row["historyAvailable"] == false {
                    aggregate.unattributed();
                    continue;
                }
                let id: RunId =
                    serde_json::from_value(row["runId"].clone()).map_err(|_| incompatible())?;
                if let Some(remote) = remote {
                    collect_canonical_profile_run(remote, &id, name, &mut aggregate).await?;
                    continue;
                }
                let current: RunId = serde_json::from_value(row["currentPartId"].clone())
                    .map_err(|_| incompatible())?;
                let profile = match &self.0 {
                    NativeRunHistorySource::Local(local) => {
                        local.stored(&current).await?.admitted.profile_name
                    }
                    NativeRunHistorySource::Remote(remote) => {
                        remote.detail(&current).await?.profile_name
                    }
                };
                match profile {
                    Some(profile) if profile.as_str() == name.as_str() => {
                        aggregate.add(self.timing_summary(&id, None).await?)?;
                    }
                    None => aggregate.unattributed(),
                    _ => {}
                }
            }
            let Some(next) = menu["nextCursor"].as_str() else {
                break;
            };
            let next = parse_id(next.to_owned())?;
            if after
                .as_ref()
                .is_some_and(|previous| previous.as_str() <= next.as_str())
            {
                return Err(incompatible());
            }
            after = Some(next);
        }
        Ok(aggregate.finish(name))
    }

    pub(in crate::profile_ui) async fn timing_summary(
        &self,
        id: &RunId,
        part: Option<&RunId>,
    ) -> Result<RunTimingSummary, ApiError> {
        if let Some(remote) = self.canonical_remote().await? {
            return canonical_summary(remote, id, part).await;
        }
        let family = self.family(id).await?;
        let ranges = if let Some(part) = part {
            if !family.chain.contains(part) {
                return Err(not_found());
            }
            vec![whole_part(
                part.clone(),
                self.part_summary(part)
                    .await?
                    .cursor
                    .ok_or_else(unavailable)?,
            )]
        } else {
            family.timeline.ranges
        };
        let summary = summarize(family.chain.root(), part, &ranges, |id, after| async move {
            match &self.0 {
                NativeRunHistorySource::Local(local) => {
                    let ledger = local.open(&id).await?;
                    Ok::<_, ApiError>(TimingPage::from_ledger(&ledger, &id, &after).await?)
                }
                NativeRunHistorySource::Remote(remote) => {
                    let page = remote.page(&id, Some(after)).await?;
                    Ok(TimingPage {
                        events: page.events,
                        next: page.next_cursor,
                    })
                }
            }
        })
        .await?;
        Ok(summary)
    }
}

async fn collect_canonical_profile_run(
    remote: &RemoteRunHistory,
    id: &RunId,
    name: &openengine_cluster_protocol::RunProfileName,
    aggregate: &mut AggregateTimings,
) -> Result<(), ApiError> {
    let detail = canonical::read_definition(remote, id).await?;
    match detail["profileName"].as_str() {
        Some(profile) if profile == name.as_str() => {
            aggregate.add(canonical_definition_timings(remote, &detail).await?)?;
        }
        None => aggregate.unattributed(),
        _ => {}
    }
    Ok(())
}

async fn canonical_summary(
    remote: &RemoteRunHistory,
    id: &RunId,
    part: Option<&RunId>,
) -> Result<RunTimingSummary, ApiError> {
    // Canonical targets expose the surviving timeline. A rewind can remove part of a ledger,
    // so that timeline cannot serve an exact physical-part request.
    if part.is_some() {
        return Err(invalid_cursor());
    }
    let definition = canonical::read_definition(remote, id).await?;
    canonical_definition_timings(remote, &definition).await
}

async fn canonical_definition_timings(
    remote: &RemoteRunHistory,
    definition: &Value,
) -> Result<RunTimingSummary, ApiError> {
    let root: RunId =
        serde_json::from_value(definition["runId"].clone()).map_err(|_| incompatible())?;
    let timeline = validate_canonical_timeline(definition).map_err(|_| incompatible())?;
    let logical = &root;
    let revision = timeline.revision.get();
    let summary = summarize(&root, None, &timeline.ranges, |owner, after| async move {
        let cursor = crate::native_v2_observability::lineage::part_cursor(&owner, &after);
        let mut page = canonical::read_page(remote, logical.clone(), Some(cursor)).await?;
        if page["runId"] != logical.as_str()
            || page["historyRevision"] != revision
            || page["partId"] != owner.as_str()
        {
            return Err(incompatible());
        }
        let events = page["events"].as_array_mut().ok_or_else(incompatible)?;
        let events = std::mem::take(events);
        let next = Cursor::new(page["partNextCursor"].as_str().ok_or_else(incompatible)?);
        Ok(TimingPage { events, next })
    })
    .await?;
    Ok(summary)
}
