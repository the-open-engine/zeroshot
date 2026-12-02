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

impl RunHistoryTimeline {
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
        value["ledgerRanges"] = json!(self.ranges);
        Some(())
    }

    /// Project the head definition under the permanent identity and canonical initial position.
    /// `body` is the authenticated current definition, which may describe queued execution.
    pub fn definition(&self, run_id: &RunId, current_part: &RunId, body: Value) -> Option<Value> {
        if !self.validate() {
            return None;
        }
        let mut parts = self
            .ranges
            .iter()
            .map(|range| range.part_id.clone())
            .collect::<Vec<_>>();
        if parts.last()? != current_part {
            parts.push(current_part.clone());
        }
        let mut value = super::parts::grouped_definition(&parts, body)?;
        value["runId"] = json!(run_id);
        value["history"]["initialCursor"] = json!(super::parts::part_cursor(
            &self.ranges[0].part_id,
            &self.ranges[0].after_cursor
        ));
        self.stamp(&mut value)?;
        Some(value)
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
        let mut value = RunPartsPage::from_part(&parts, (index, after), page, head)?.value();
        value["runId"] = json!(run_id);
        value["currentPartId"] = json!(current_part);
        if let Some(next_range) = self.ranges.get(index + 1).filter(|_| next == upper) {
            value["nextCursor"] = json!(super::parts::part_cursor(
                &next_range.part_id,
                &next_range.after_cursor
            ));
        }
        value["headCursor"] = json!(super::parts::part_cursor(
            current_part,
            &head
                .and_then(|summary| summary.cursor.clone())
                .or_else(|| self
                    .ranges
                    .iter()
                    .find(|range| &range.part_id == current_part)
                    .map(|range| range.through_cursor.clone()))
                .unwrap_or_else(|| Cursor::new("v2:0"))
        ));
        self.stamp(&mut value)?;
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use openengine_cluster_protocol::{IdempotencyKey, Sha256Digest, UnixTimestampMillis};
    use crate::v2_run_ledger::{
        CreateRun, RunEvent, RunLedger, SafeLogLine, SafeLogStream, fake::FakeRunLedger,
    };
    use super::*;

    async fn start_ledger_run(ledger: &FakeRunLedger, id: &RunId) {
        ledger
            .create_or_get(CreateRun {
                run_id: id.clone(),
                submission_key: IdempotencyKey::new(id.as_str()).unwrap(),
                submission_digest: Sha256Digest::new("a".repeat(64)).unwrap(),
                admitted: crate::native_v2_runner::test_support::admitted(),
            })
            .await
            .unwrap();
        ledger.append(id, vec![RunEvent::RunStarted]).await.unwrap();
    }

    #[tokio::test]
    async fn emitted_queued_cursor_is_readable_before_ledger_creation_and_after_admission() {
        let root = RunId::new("0199f33f-3b44-7d21-9000-000000000011");
        let queued = RunId::new("0199f33f-3b44-7d21-9000-000000000033");
        let ledger = Arc::new(FakeRunLedger::new());
        start_ledger_run(&ledger, &root).await;
        ledger
            .append(
                &root,
                ["retained", "discarded"]
                    .into_iter()
                    .map(|line| RunEvent::SafeLog {
                        execution: None,
                        timestamp: UnixTimestampMillis::new(1).unwrap(),
                        stream: SafeLogStream::Output,
                        line: SafeLogLine::new(line).unwrap(),
                        diagnostic: None,
                    })
                    .collect(),
            )
            .await
            .unwrap();
        let service = super::super::RunHistoryService::with_sources(
            ledger.clone(),
            super::super::ControlCache::default(),
            None,
        );
        let mut timeline = RunHistoryTimeline {
            revision: PositiveInteger::new(2).unwrap(),
            ranges: vec![SurvivingLedgerRange {
                part_id: root.clone(),
                after_cursor: initial_cursor(),
                through_cursor: Cursor::new("v2:2"),
            }],
        };
        let head: RunHistorySummary = serde_json::from_value(json!({
            "runId":queued, "title":"Queued", "phase":"queued", "cursor":null,
            "terminal":null,"source":null,"createdAt":null,"historyAvailable":true,
        }))
        .unwrap();
        let request = |offset, include_head: bool| TimelinePageRequest {
            run_id: &root,
            current_part: &queued,
            offset,
            head: include_head.then_some(&head),
        };
        let first = service
            .timeline_page(&timeline, request((0, initial_cursor()), true))
            .await
            .unwrap();
        assert_eq!(first["events"].as_array().unwrap().len(), 2);
        assert_eq!(first["events"][1]["event"]["line"], "retained");
        assert_eq!(first["complete"], false);
        let (part, after) =
            super::super::parts::split_cursor(&Cursor::new(first["nextCursor"].as_str().unwrap()))
                .unwrap();
        assert_eq!(part, queued);
        assert!(ledger.get(&queued).await.unwrap().is_none());

        // Follow the producer's actual cursor, including reconnecting with no head summary.
        for include_head in [true, false] {
            let empty = service
                .timeline_page(
                    &timeline,
                    request((timeline.ranges.len(), after.clone()), include_head),
                )
                .await
                .unwrap();
            assert_eq!(empty["events"], json!([]));
            assert_eq!(empty["complete"], true);
            assert_eq!(empty["finished"], false);
            assert_eq!(empty["observation"]["state"], "collecting");
            assert_eq!(empty["runId"], root.as_str());
            assert_eq!(empty["nextCursor"], first["nextCursor"]);
            assert_eq!(empty["headCursor"], first["nextCursor"]);
            assert_eq!(empty["historyRevision"], first["historyRevision"]);
            assert_eq!(empty["ledgerRanges"], first["ledgerRanges"]);
        }
        for offset in [(1, Cursor::new("v2:1")), (2, initial_cursor())] {
            assert!(
                service
                    .timeline_page(&timeline, request(offset, false))
                    .await
                    .is_err()
            );
        }
        let mut started = head.clone();
        started.phase = RunHistoryPhase::Running;
        let mut invalid = request((1, after.clone()), false);
        invalid.head = Some(&started);
        assert!(service.timeline_page(&timeline, invalid).await.is_err());

        // An explicitly recorded range must still read its ledger, even at the initial cursor.
        timeline.ranges.push(SurvivingLedgerRange {
            part_id: queued.clone(),
            after_cursor: initial_cursor(),
            through_cursor: initial_cursor(),
        });
        assert!(
            service
                .timeline_page(&timeline, request((1, after.clone()), false))
                .await
                .is_err()
        );
        start_ledger_run(&ledger, &queued).await;
        timeline.ranges[1].through_cursor = Cursor::new("v2:1");
        let admitted = service
            .timeline_page(&timeline, request((1, after), false))
            .await
            .unwrap();
        assert_eq!(admitted["events"].as_array().unwrap().len(), 1);
        assert_eq!(admitted["partNextCursor"], "v2:1");
    }
    #[test]
    fn surviving_ranges_clip_discarded_events_and_controls_with_a_queued_head() {
        let root = RunId::new("root");
        let current = RunId::new("queued");
        let timeline = RunHistoryTimeline {
            revision: PositiveInteger::new(2).unwrap(),
            ranges: vec![SurvivingLedgerRange {
                part_id: root.clone(),
                after_cursor: Cursor::new("v2:0"),
                through_cursor: Cursor::new("v2:2"),
            }],
        };
        let page: HistoryPage = serde_json::from_value(json!({
            "events":[{"cursor":"v2:1","event":{"kind":"safe_log","line":"retained"}},
                      {"cursor":"v2:2","event":{"kind":"safe_log","line":"also retained"}},
                      {"cursor":"v2:3","event":{"kind":"terminal","result":{"status":"succeeded","output":null}}}],
            "control":[{"cursor":"v2:3","visitId":"later","node":"later","mapIndices":[],"state":"entered"}],
            "nextCursor":"v2:3","headCursor":"v2:3","complete":true,"finished":true,
            "observation":{"state":"complete"}
        })).unwrap();
        let projected = timeline
            .page(
                TimelinePageRequest {
                    run_id: &root,
                    current_part: &current,
                    offset: (0, Cursor::new("v2:0")),
                    head: None,
                },
                page,
            )
            .unwrap();
        assert_eq!(projected["historyRevision"], 2);
        assert_eq!(projected["events"].as_array().unwrap().len(), 2);
        assert!(projected.get("control").is_none());
        assert_eq!(projected["partHeadCursor"], "v2:2");
        assert_eq!(projected["nextCursor"], "queued@v2:0");
        assert_eq!(projected["finished"], false);
        assert_eq!(projected["complete"], false);
        assert_eq!(projected["observation"]["state"], "collecting");
    }
    #[test]
    fn ranges_reject_removed_and_ambiguous_positions() {
        let mut timeline = RunHistoryTimeline {
            revision: PositiveInteger::new(1).unwrap(),
            ranges: vec![SurvivingLedgerRange {
                part_id: RunId::new("a"),
                after_cursor: Cursor::new("v2:2"),
                through_cursor: Cursor::new("v2:1"),
            }],
        };
        assert!(!timeline.validate());
        timeline.ranges[0].through_cursor = Cursor::new("v2:3");
        assert!(timeline.validate());
        timeline.ranges.push(timeline.ranges[0].clone());
        assert!(!timeline.validate());
    }
}
