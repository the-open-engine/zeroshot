//! Cross-run totals use the same measured execution durations as each individual summary.
use super::*;
use openengine_cluster_protocol::RunProfileName;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct AggregateNode {
    run_count: u64,
    #[serde(flatten)]
    timing: NodeTiming,
}

#[derive(Default)]
pub(crate) struct AggregateTimings {
    nodes: BTreeMap<String, AggregateNode>,
    runs: std::collections::HashSet<RunId>,
    timed_run_count: u64,
    total_run_wall_clock_ms: Option<u64>,
    unattributed_run_count: u64,
}

impl AggregateTimings {
    pub fn unattributed(&mut self) {
        self.unattributed_run_count += 1;
    }

    pub fn add(&mut self, summary: RunTimingSummary) -> Result<(), HistoryError> {
        if !self.runs.insert(summary.run_id) {
            return Ok(());
        }
        if let Some(duration) = summary.wall_clock_ms {
            self.timed_run_count += 1;
            add_duration(&mut self.total_run_wall_clock_ms, duration)?;
        }
        for row in summary.nodes {
            let node = self.nodes.entry(row.node).or_default();
            node.run_count += 1;
            node.timing.execution_count += row.execution_count;
            node.timing.timed_execution_count += row.timed_execution_count;
            if let Some(duration) = row.total_duration_ms {
                add_duration(&mut node.timing.total_duration_ms, duration)?;
            }
            node.timing.longest_duration_ms =
                node.timing.longest_duration_ms.max(row.longest_duration_ms);
        }
        Ok(())
    }

    pub fn finish(self, profile: &RunProfileName) -> Value {
        let mut nodes: Vec<_> = self
            .nodes
            .into_iter()
            .map(|(name, mut row)| {
                row.timing.node = name;
                row
            })
            .collect();
        nodes.sort_by(|a, b| a.timing.rank(&b.timing));
        serde_json::json!({
            "profileName": profile, "runCount": self.runs.len(), "timedRunCount": self.timed_run_count,
            "totalRunWallClockMs": self.total_run_wall_clock_ms, "unattributedRunCount": self.unattributed_run_count,
            "nodes": nodes,
        })
    }
}
