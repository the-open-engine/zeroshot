//! Remote archives expose compact menu pages and separate full definitions. Join menu
//! entries on committed links without downloading every graph or loading an entire account.
use super::*;

pub(super) struct RemoteCatalog {
    source: RemoteRunHistory,
    linked: HashMap<RunId, RunHistorySummary>,
    after: Option<RunId>,
    exhausted: bool,
}

impl RemoteCatalog {
    pub(super) fn new(source: RemoteRunHistory) -> Self {
        Self {
            source,
            linked: HashMap::new(),
            after: None,
            exhausted: false,
        }
    }

    pub(super) fn remember(&mut self, after: Option<&RunId>, page: &RunHistoryList) {
        for entry in &page.runs {
            if has_links(entry.workspace_recovery.as_ref()) {
                self.linked.insert(entry.run_id.clone(), entry.clone());
            }
        }
        if self.after.as_ref() == after {
            self.after = page.next_cursor.clone();
            self.exhausted = self.after.is_none();
        }
    }

    pub(super) fn into_head(mut self, id: &RunId) -> Option<RunHistorySummary> {
        self.linked.remove(id)
    }

    pub(super) async fn linked(
        &mut self,
        id: &RunId,
    ) -> Result<Option<&RunHistorySummary>, ApiError> {
        while !self.linked.contains_key(id)
            && !self.exhausted
            && self.after.as_ref().is_none_or(|last| id < last)
        {
            let after = self.after.clone();
            let page = self.source.list(after.as_ref()).await?;
            self.remember(after.as_ref(), &page);
        }
        Ok(self.linked.get(id))
    }
}

pub(super) fn has_links(recovery: Option<&WorkspaceRecovery>) -> bool {
    recovery
        .is_some_and(|record| record.resumed_from.is_some() || record.successor_run_id.is_some())
}

pub(super) type Catalog = tokio::sync::Mutex<RemoteCatalog>;

pub(super) async fn resolve(
    source: &NativeRunHistory,
    id: &RunId,
    origin: Option<WorkspaceRecovery>,
    catalog: Option<&Catalog>,
) -> Result<RunLineage, ApiError> {
    RunLineage::resolve(id, |part| {
        let origin = (id == &part).then(|| origin.clone()).flatten();
        async move {
            if origin.is_some() {
                return Ok(origin);
            }
            if let Some(remote) = catalog {
                Ok(remote
                    .lock()
                    .await
                    .linked(&part)
                    .await?
                    .and_then(|entry| entry.workspace_recovery.clone()))
            } else {
                source.recovery(part).await
            }
        }
    })
    .await
    .map_err(lineage_error)
}

pub(super) async fn head_summary(
    source: &NativeRunHistory,
    id: &RunId,
    catalog: Option<&Catalog>,
) -> Result<RunHistorySummary, ApiError> {
    if let Some(remote) = catalog
        && let Some(head) = remote.lock().await.linked(id).await?.cloned()
    {
        return Ok(head);
    }
    source.part_summary(id).await
}

/// The v1 archive has no single-row summary route. Remember the menu page immediately
/// above a suspended part and refresh that bounded page while waiting for a successor.
#[derive(Default)]
pub(super) struct HeadProbe {
    after: Option<RunId>,
}

impl HeadProbe {
    pub(super) async fn read(
        &mut self,
        source: &NativeRunHistory,
        id: &RunId,
    ) -> Result<RunHistorySummary, ApiError> {
        let NativeRunHistorySource::Remote(remote) = &source.0 else {
            return source.part_summary(id).await;
        };
        let mut after = self.after.clone().filter(|after| id < after);
        loop {
            let page = remote.list(after.as_ref()).await?;
            if let Some(entry) = page.runs.into_iter().find(|entry| &entry.run_id == id) {
                self.after = after;
                return Ok(entry);
            }
            match page.next_cursor {
                Some(next) if id < &next => after = Some(next),
                _ => return source.part_summary(id).await,
            }
        }
    }
}

/// During a physical listing the newest part appears before its original submission.
/// Defer that family until its root is reached, even across a physical page boundary.
#[derive(Default)]
pub(super) struct MenuFamilies {
    roots: HashMap<RunId, RunLineage>,
    members: HashSet<RunId>,
}

impl MenuFamilies {
    pub(super) async fn head(
        &mut self,
        source: &NativeRunHistory,
        entry: &RunHistorySummary,
        catalog: Option<&Catalog>,
    ) -> Result<Option<(RunId, usize)>, ApiError> {
        let id = &entry.run_id;
        if self.members.contains(id) {
            return Ok(None);
        }
        let family = match self.roots.remove(id) {
            Some(family) => family,
            None if source.needs_lineage_lookup(entry) => {
                let origin = catalog.and(entry.workspace_recovery.clone());
                resolve(source, id, origin, catalog).await?
            }
            None => return Ok(Some((id.clone(), 1))),
        };
        self.members.extend(family.parts().iter().skip(1).cloned());
        if family.root() == id {
            Ok(Some((family.current().clone(), family.parts().len())))
        } else {
            self.roots.insert(family.root().clone(), family);
            Ok(None)
        }
    }
}

/// Physical v1 transport still carries exact continuation vectors for new runs. Read those
/// receipts rather than inventing a cut from execution IDs or checkpoint labels.
pub(super) async fn timeline(
    source: &NativeRunHistory,
    chain: &RunLineage,
) -> Result<crate::native_v2_observability::history::timeline::RunHistoryTimeline, ApiError> {
    chain
        .timeline(|part| async move {
            let detail = source.physical_detail(&part).await?;
            let suspended = detail.phase == crate::v2_run_ledger::RunPhase::Suspended;
            let head = detail.cursor;
            let Some(previous) = chain
                .parts()
                .windows(2)
                .find(|pair| pair[1] == part)
                .map(|pair| &pair[0])
            else {
                return Ok((head, None, suspended));
            };
            let through = continuation_cut(source, &part).await?;
            if through.is_none() && source.part_summary(previous).await?.suspension.is_none() {
                // A legacy restart did not retain its selected prefix. Never expose its discarded
                // suffix as ordinary history when the authoritative host cannot supply the cut.
                return Err(incompatible());
            }
            Ok((head, through, suspended))
        })
        .await
        .map_err(lineage_error)
}

async fn continuation_cut(
    source: &NativeRunHistory,
    part: &RunId,
) -> Result<Option<Cursor>, ApiError> {
    let mut after = initial_cursor();
    loop {
        let page = source.physical_page(part, Some(after.clone())).await?;
        for envelope in page.events {
            let vector = &envelope["event"]["vector"];
            if vector["kind"] != "continuation" || vector["runId"] != part.as_str() {
                continue;
            }
            let through = vector
                .get("historyThrough")
                .and_then(Value::as_str)
                .map(Cursor::new);
            if through.is_none() && vector.get("checkpointId").and_then(Value::as_str).is_some() {
                return Err(incompatible());
            }
            return Ok(through);
        }
        if page.complete {
            return Ok(None);
        }
        if page.next_cursor == after {
            return Err(unavailable());
        }
        after = page.next_cursor;
    }
}
