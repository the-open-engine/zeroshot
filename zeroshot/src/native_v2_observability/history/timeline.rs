//! Authenticated host selections for one surviving graph history. V1 part chains alone cannot
//! establish rewind boundaries. Hosts persist these exact ranges atomically with recovery receipts.
use std::collections::HashSet;
use openengine_cluster_protocol::{Cursor, PositiveInteger, RunId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use super::{HistoryPage, RunHistoryPhase, RunHistorySummary, ObservationState, parts::RunPartsPage};
use crate::v2_run_ledger::{cursor_sequence, initial_cursor};

/// Private ledger identity and exclusive/inclusive native positions. Discarded graph state is
/// excluded here; operational logs, usage and delivery receipts can have separate retention.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SurvivingLedgerRange {
    pub part_id: RunId,
    pub after_cursor: Cursor,
    pub through_cursor: Cursor,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunHistoryTimeline {
    /// Monotonic per logical run. Rewind increments it before the next execution is admitted.
    pub revision: PositiveInteger,
    pub ranges: Vec<SurvivingLedgerRange>,
}

/// One page of a host-frozen timeline under its permanent public identity.
pub struct TimelinePageRequest<'a> {
    pub run_id: &'a RunId,
    pub current_part: &'a RunId,
    pub offset: (usize, Cursor),
    pub head: Option<&'a RunHistorySummary>,
}

impl SurvivingLedgerRange {
    fn contains(&self, cursor: &Cursor) -> Option<()> {
        let at = cursor_sequence(cursor).ok()?;
        if crate::v2_run_ledger::cursor_for(at) != *cursor {
            return None;
        }
        let bounds = cursor_sequence(&self.after_cursor).ok()?
            ..=cursor_sequence(&self.through_cursor).ok()?;
        bounds.contains(&at).then_some(())
    }
}

impl RunHistoryTimeline {
    pub(crate) fn append(
        &mut self,
        part: RunId,
        head: Cursor,
        through: Option<&Cursor>,
    ) -> Option<()> {
        if let Some(through) = through {
            let (owner, cursor) = super::parts::split_cursor(through)?;
            let at = self
                .ranges
                .iter()
                .position(|range| range.part_id == owner)?;
            let range = &mut self.ranges[at];
            range.contains(&cursor)?;
            range.through_cursor = cursor;
            self.ranges.truncate(at + 1);
            self.revision = PositiveInteger::new(self.revision.get().checked_add(1)?).ok()?;
        }
        self.ranges.push(SurvivingLedgerRange {
            part_id: part,
            after_cursor: initial_cursor(),
            through_cursor: head,
        });
        Some(())
    }

    pub(crate) fn position(
        &self,
        addressed: &RunId,
        after: Option<Cursor>,
    ) -> Option<(usize, Cursor)> {
        let (part, cursor) = match after {
            Some(cursor) => super::super::lineage::resolve_position(
                addressed,
                &self
                    .ranges
                    .iter()
                    .map(|r| r.part_id.clone())
                    .collect::<Vec<_>>(),
                &cursor,
            )?,
            None => (
                self.ranges.first()?.part_id.clone(),
                self.ranges.first()?.after_cursor.clone(),
            ),
        };
        let index = self.ranges.iter().position(|range| range.part_id == part)?;
        let range = &self.ranges[index];
        range.contains(&cursor)?;
        Some((index, cursor))
    }

    /// Private checkpoint positions retain the persisted owner-qualified storage grammar.
    pub(crate) fn stored_position(&self, through: &Cursor) -> Option<(usize, Cursor)> {
        let (owner, cursor) = super::parts::split_cursor(through)?;
        let index = self
            .ranges
            .iter()
            .position(|range| range.part_id == owner)?;
        self.ranges[index].contains(&cursor)?;
        Some((index, cursor))
    }

    /// A queued execution has one readable empty position before its ledger exists. Keep this
    /// implicit final range shared by page projection and the service that follows its cursors.
    pub(super) fn range_at(
        &self,
        request: &TimelinePageRequest<'_>,
    ) -> Option<SurvivingLedgerRange> {
        if let Some(range) = self.ranges.get(request.offset.0) {
            return Some(range.clone());
        }
        if request.offset.0 != self.ranges.len()
            || self
                .ranges
                .iter()
                .any(|range| &range.part_id == request.current_part)
            || request.head.is_some_and(|head| {
                head.phase != RunHistoryPhase::Queued
                    || head
                        .cursor
                        .as_ref()
                        .is_some_and(|cursor| cursor != &initial_cursor())
            })
        {
            return None;
        }
        Some(SurvivingLedgerRange {
            part_id: request.current_part.clone(),
            after_cursor: initial_cursor(),
            through_cursor: initial_cursor(),
        })
    }

    pub fn validate(&self) -> bool {
        let mut seen = HashSet::new();
        !self.ranges.is_empty() && self.ranges.len() <= 65_536 && self.ranges.iter().all(|range| {
            seen.insert(&range.part_id)
                && matches!(
                    (cursor_sequence(&range.after_cursor), cursor_sequence(&range.through_cursor)),
                    (Ok(a), Ok(b)) if a <= b
                )
        })
    }

    /// Stamp list/detail/page even while the successor is queued. Readers invalidate immediately
    /// on revision change, then load the surviving ranges again using the same public run URL.
    pub fn stamp(&self, value: &mut Value) -> Option<()> {
        if !self.validate() {
            return None;
        }
        value["historyRevision"] = json!(self.revision);

        Some(())
    }

    /// Project the head definition under the permanent identity and canonical initial position.
    /// `body` is the authenticated current definition, which may describe queued execution.
    pub fn definition(&self, run_id: &RunId, current_part: &RunId, body: Value) -> Option<Value> {
        if !self.validate() {
            return None;
        }
        let cursor = Cursor::new(body["cursor"].as_str()?);
        let timeline = self.with_current_head(current_part, &cursor)?;
        let mut parts = timeline
            .ranges
            .iter()
            .map(|range| range.part_id.clone())
            .collect::<Vec<_>>();
        if parts.last()? != current_part {
            parts.push(current_part.clone());
        }
        let mut value = super::parts::grouped_definition(&parts, body)?;
        value["runId"] = json!(run_id);
        value["createdAt"] = json!(super::created_at(run_id));
        value["history"]["initialCursor"] = json!(super::parts::part_cursor(
            &timeline.ranges[0].part_id,
            &timeline.ranges[0].after_cursor
        ));
        timeline.stamp(&mut value)?;
        super::public::definition(run_id, current_part, &mut value);
        Some(value)
    }

    // Discovery and observation are separate reads. Only the uncut current tail can move;
    // accepted predecessor boundaries remain frozen in the response.
    fn with_current_head(&self, current: &RunId, cursor: &Cursor) -> Option<Self> {
        let at = cursor_sequence(cursor).ok()?;
        if crate::v2_run_ledger::cursor_for(at) != *cursor {
            return None;
        }
        let mut timeline = self.clone();
        if let Some(range) = timeline
            .ranges
            .last_mut()
            .filter(|range| &range.part_id == current)
        {
            range.through_cursor = cursor.clone();
        } else if at != 0 {
            timeline.ranges.push(SurvivingLedgerRange {
                part_id: current.clone(),
                after_cursor: initial_cursor(),
                through_cursor: cursor.clone(),
            });
        }
        timeline.validate().then_some(timeline)
    }

    #[cfg(feature = "ui")]
    pub(crate) fn projected_page(
        &self,
        request: TimelinePageRequest<'_>,
        page: HistoryPage,
    ) -> Option<RunPartsPage> {
        let parts = self
            .ranges
            .iter()
            .map(|r| r.part_id.clone())
            .collect::<Vec<_>>();
        let base =
            RunPartsPage::from_part(&parts, request.offset.clone(), page.clone(), request.head)?;
        let value = self.page(request, page)?;
        base.with_projection(value)
    }

    /// Project a validated physical page, clipping it to the selected exact boundary. No nearest
    /// point or latest-part fallback is permitted. Authorization remains the caller's responsibility.
    pub fn page(&self, request: TimelinePageRequest<'_>, mut page: HistoryPage) -> Option<Value> {
        if !self.validate() {
            return None;
        }
        let range = self.range_at(&request)?;
        let TimelinePageRequest {
            run_id,
            current_part,
            offset: (index, after),
            head,
        } = request;
        let lower = cursor_sequence(&range.after_cursor).ok()?;
        let from = cursor_sequence(&after).ok()?;
        let upper = cursor_sequence(&range.through_cursor).ok()?;
        if from < lower || from > upper {
            return None;
        }
        let next = cursor_sequence(&page.next_cursor).ok()?.min(upper);
        if next < from || cursor_sequence(&page.head_cursor).ok()? < upper {
            return None;
        }
        // A selected prefix cannot inherit the discarded execution's final availability or failure.
        if upper < cursor_sequence(&page.head_cursor).ok()? || &range.part_id != current_part {
            page.finished = false;
            page.runtime_failure = None;
            page.observation.state = ObservationState::Collecting;
            page.observation.code = None;
        }
        if !page.finished && page.observation.state == ObservationState::Complete {
            page.observation.state = ObservationState::Collecting;
        }
        page.events.retain(|event| {
            event["cursor"]
                .as_str()
                .and_then(|s| cursor_sequence(&Cursor::new(s)).ok())
                .is_some_and(|at| at > from && at <= next)
        });
        page.control.retain(|record| {
            cursor_sequence(&record.cursor).is_ok_and(|at| at > from && at <= next)
        });
        page.next_cursor = Cursor::new(format!("v2:{next}"));
        page.head_cursor = range.through_cursor.clone();
        page.complete = next == upper;
        let mut parts = self
            .ranges
            .iter()
            .map(|r| r.part_id.clone())
            .collect::<Vec<_>>();
        if parts.last()? != current_part {
            parts.push(current_part.clone());
        }
        let mut value =
            RunPartsPage::from_part(&parts, (index, after.clone()), page, head)?.value();
        value["runId"] = json!(run_id);
        value["currentPartId"] = json!(current_part);
        if let Some(next_range) = self.ranges.get(index + 1).filter(|_| next == upper) {
            value["nextCursor"] = json!(super::parts::part_cursor(
                &next_range.part_id,
                &next_range.after_cursor
            ));
        }
        let head_cursor = if &range.part_id == current_part {
            range.through_cursor.clone()
        } else {
            head.and_then(|summary| summary.cursor.clone())
                .or_else(|| {
                    self.ranges
                        .iter()
                        .find(|range| &range.part_id == current_part)
                        .map(|range| range.through_cursor.clone())
                })
                .unwrap_or_else(initial_cursor)
        };
        let timeline = self.with_current_head(current_part, &head_cursor)?;
        value["headCursor"] = json!(super::parts::part_cursor(current_part, &head_cursor));
        timeline.stamp(&mut value)?;
        super::public::page(run_id, &range.part_id, &after, &mut value);
        Some(value)
    }
}

#[cfg(test)]
#[path = "timeline_tests.rs"]
mod tests;
