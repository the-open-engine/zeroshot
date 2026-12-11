//! Read a fixed prefix of surviving history, retaining only node totals and open executions.
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use openengine_cluster_protocol::{Cursor, RunId};
use serde::Serialize;
use serde_json::Value;
use super::{HistoryError, history_gap, ledger_error, project_page, timeline::SurvivingLedgerRange};
use crate::v2_run_ledger::{RunLedger, cursor_sequence, initial_cursor};

mod aggregate;
pub(crate) use aggregate::AggregateTimings;

pub(crate) struct TimingPage {
    pub events: Vec<Value>,
    pub next: Cursor,
}

impl TimingPage {
    pub async fn from_ledger(
        ledger: &dyn RunLedger,
        id: &RunId,
        after: &Cursor,
    ) -> Result<Self, HistoryError> {
        let tail = ledger
            .snapshot_and_tail(id, Some(after))
            .await
            .map_err(ledger_error)?;
        let head = cursor_sequence(&tail.snapshot.cursor).map_err(ledger_error)?;
        let (events, next, _) = project_page(tail.events, after.clone(), head)?;
        Ok(Self { events, next })
    }
}

pub(crate) fn whole_part(part_id: RunId, through_cursor: Cursor) -> SurvivingLedgerRange {
    SurvivingLedgerRange {
        part_id,
        after_cursor: initial_cursor(),
        through_cursor,
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NodeTiming {
    node: String,
    execution_count: u64,
    timed_execution_count: u64,
    total_duration_ms: Option<u64>,
    longest_duration_ms: Option<u64>,
}

impl NodeTiming {
    fn rank(&self, other: &Self) -> std::cmp::Ordering {
        other
            .total_duration_ms
            .cmp(&self.total_duration_ms)
            .then_with(|| self.node.cmp(&other.node))
    }
}

fn add_duration(total: &mut Option<u64>, duration: u64) -> Result<(), HistoryError> {
    *total = Some(
        total
            .unwrap_or(0)
            .checked_add(duration)
            .ok_or_else(history_gap)?,
    );
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RunTimingSummary {
    pub run_id: RunId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part_id: Option<RunId>,
    wall_clock_ms: Option<u64>,
    nodes: Vec<NodeTiming>,
}

#[derive(Default)]
struct Timings {
    nodes: BTreeMap<String, NodeTiming>,
    open: HashMap<String, (String, Option<u64>)>,
    first_start: Option<Option<u64>>,
    last: Option<u64>,
}

// Older target archives used JSON integers for the same execution identities.
fn execution_key(value: &Value) -> Result<Cow<'_, str>, HistoryError> {
    match value {
        Value::String(id) => Ok(Cow::Borrowed(id)),
        _ => value
            .as_u64()
            .map(|id| Cow::Owned(id.to_string()))
            .ok_or_else(history_gap),
    }
}

impl Timings {
    fn record(&mut self, part: &RunId, record: &Value) -> Result<(), HistoryError> {
        let time = record["recordedAt"].as_u64();
        let event = &record["event"];
        if event["kind"] == "prior_execution"
            || (event["kind"] == "vector"
                && event["vector"]["runId"]
                    .as_str()
                    .is_some_and(|id| id != part.as_str()))
        {
            return Ok(());
        }
        self.last = time;
        let reference = &event["reference"];
        let execution = match event["kind"].as_str() {
            Some("run_started") => {
                self.first_start.get_or_insert(time);
                return Ok(());
            }
            Some("node_started") => {
                let node = reference["node"].as_str().ok_or_else(history_gap)?;
                let id = execution_key(&reference["execution"])?;
                self.open.insert(id.into_owned(), (node.to_owned(), time));
                self.nodes
                    .entry(node.to_owned())
                    .or_default()
                    .execution_count += 1;
                return Ok(());
            }
            Some("node_completed") => &event["completion"]["reference"]["execution"],
            Some("execution_voided" | "wait_deferred" | "request_deferred") => {
                &reference["execution"]
            }
            Some("branch_parked") => &event["execution"],
            _ => return Ok(()),
        };
        let id = execution_key(execution)?;
        // An imported execution or a previously deferred branch may settle in this part.
        if let Some((node, Some(start))) = self.open.remove(id.as_ref())
            && let Some(duration) = time.and_then(|end| end.checked_sub(start))
        {
            let row = self.nodes.get_mut(&node).ok_or_else(history_gap)?;
            row.timed_execution_count += 1;
            add_duration(&mut row.total_duration_ms, duration)?;
            row.longest_duration_ms = Some(row.longest_duration_ms.unwrap_or(0).max(duration));
        }
        Ok(())
    }

    fn finish(self, id: &RunId, part: Option<&RunId>) -> RunTimingSummary {
        let mut nodes: Vec<_> = self
            .nodes
            .into_iter()
            .map(|(node, row)| NodeTiming { node, ..row })
            .collect();
        nodes.sort_by(NodeTiming::rank);
        RunTimingSummary {
            run_id: id.clone(),
            part_id: part.cloned(),
            wall_clock_ms: self
                .first_start
                .flatten()
                .zip(self.last)
                .and_then(|(start, end)| end.checked_sub(start)),
            nodes,
        }
    }
}

pub(crate) async fn summarize<
    E: From<HistoryError>,
    F: Future<Output = Result<TimingPage, E>> + Send,
>(
    id: &RunId,
    part: Option<&RunId>,
    ranges: &[SurvivingLedgerRange],
    mut page: impl FnMut(RunId, Cursor) -> F,
) -> Result<RunTimingSummary, E> {
    let mut timings = Timings::default();
    for range in ranges {
        timings.open.clear();
        let end = cursor_sequence(&range.through_cursor).map_err(ledger_error)?;
        let mut after = range.after_cursor.clone();
        let mut position = cursor_sequence(&after).map_err(ledger_error)?;
        while position < end {
            let batch = page(range.part_id.clone(), after.clone()).await?;
            let next = cursor_sequence(&batch.next).map_err(ledger_error)?;
            if next <= position {
                return Err(history_gap().into());
            }
            for event in batch.events {
                let cursor = event["cursor"].as_str().ok_or_else(history_gap)?;
                if cursor_sequence(&Cursor::new(cursor)).map_err(ledger_error)? > end {
                    break;
                }
                timings.record(&range.part_id, &event)?;
            }
            position = next;
            after = batch.next;
        }
    }
    Ok(timings.finish(id, part))
}

#[cfg(test)]
mod tests;
