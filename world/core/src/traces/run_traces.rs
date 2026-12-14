use super::{
    cache,
    records::{array, first, string, truth},
};
use crate::{
    cache_io::iso_ms,
    feeds,
    host::{Host, default_host, is_active, phase, run_start, run_strings, terminal},
};
use parking_lot::Mutex;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub(super) fn start_ms(run: &Value) -> i64 {
    (run_start(string(&run["runId"])).unix_timestamp_nanos() / 1_000_000) as i64
}

fn millis(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_f64().map(|n| n as i64))
}

fn executions(row: &Value) -> &[Value] {
    array(&row["status"]["activeExecutions"])
}

#[derive(Default)]
struct Watch {
    open: BTreeMap<String, (String, i64)>,
    steps: Vec<(String, i64, Option<i64>)>,
    first: Option<i64>,
    last: Option<i64>,
}

fn exec_key(item: &Value) -> String {
    if let Some(key) = item["execution"].as_str().filter(|s| !s.is_empty()) {
        return key.into();
    }
    let at = item
        .get("startedAt")
        .filter(|v| !v.is_null())
        .map_or_else(|| "None".into(), Value::to_string);
    format!("{}:{at}", string(&item["node"]))
}

impl Watch {
    fn apply(&mut self, row: &Value) {
        let stamp = millis(&row["recordedAt"]);
        if let Some(t) = stamp {
            self.first = Some(t.min(self.first.unwrap_or(t)));
            self.last = Some(t.max(self.last.unwrap_or(t)));
        }
        let mut active = BTreeSet::new();
        for item in executions(row).iter().filter(|e| truth(&e["node"])) {
            let key = exec_key(item);
            active.insert(key.clone());
            let start = millis(&item["startedAt"])
                .filter(|n| *n != 0)
                .or(stamp)
                .or(self.first);
            if let Some(t) = start {
                self.open
                    .entry(key)
                    .or_insert_with(|| (string(&item["node"]).into(), t));
            }
        }
        self.open.retain(|k, (node, start)| {
            if active.contains(k) {
                return true;
            }
            self.steps.push((
                node.clone(),
                *start,
                Some((*start).max(stamp.unwrap_or(*start))),
            ));
            false
        });
    }
    fn finish(&mut self, finished: bool) {
        for (_, (node, start)) in std::mem::take(&mut self.open) {
            let end = self.last.filter(|_| finished).map(|t| t.max(start));
            self.steps.push((node, start, end))
        }
        self.steps.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
    }
}

fn cursor(run: &Value) -> &str {
    string(&run["atCursor"])
}

fn trace(run: &Value, host: &dyn Host) -> Value {
    let finished = phase(run) == Some("finished");
    let rid = string(&run["runId"]);
    let part = first(&[&run["partId"], &run["runId"]]);
    let cmd = run_strings(&[
        "zeroshot",
        "watch",
        rid,
        "--after",
        &format!("{}@v2:0", string(part)),
    ]);
    let mut watch = Watch::default();
    for event in host
        .stream_lines(&cmd, if finished { 4000 } else { 750 }, false)
        .iter()
        .filter_map(|s| serde_json::from_str(s).ok())
        .filter(Value::is_object)
    {
        watch.apply(&event)
    }
    watch.finish(finished);
    let base = start_ms(run);
    if watch.steps.is_empty() && !finished {
        for e in executions(run).iter().filter(|e| truth(&e["node"])) {
            watch.steps.push((
                string(&e["node"]).into(),
                millis(&e["startedAt"]).filter(|n| *n != 0).unwrap_or(base),
                None,
            ))
        }
    }
    let start = base.min(watch.first.unwrap_or(base));
    let end = finished.then(|| watch.last.unwrap_or(start));
    json!({
        "cursor": cursor(run),
        "startedMs": start,
        "endedMs": end,
        "started": iso_ms(Some(start)),
        "ended": iso_ms(end),
        "phase": phase(run),
        "outcome": terminal(run).0.filter(|s| !s.is_empty()).or(phase(run)),
        "steps": watch.steps,
    })
}

fn activity_ms(trace: &Value) -> i64 {
    millis(&trace["endedMs"])
        .or_else(|| millis(&trace["startedMs"]))
        .unwrap_or_default()
}

/// Finished runs kept for the timeline, on top of every live one.
const HISTORY_RUNS: usize = 500;

/// Which runs stay in the history: `prefixes` are titles kept whatever their age, and `place` names where
/// a run shows on the map, so the places are shared between destinations.
pub struct Retention<'a> {
    pub prefixes: &'a [&'a str],
    pub place: &'a dyn Fn(&Value) -> String,
}

fn selected<'a>(
    runs: &'a [Value],
    keep: &Retention<'_>,
    traces: &Map<String, Value>,
    now: f64,
) -> Vec<&'a Value> {
    let now = (now * 1000.0) as i64;
    let cutoff = now - 30 * 86400 * 1000;
    let mut out: Vec<_> = runs
        .iter()
        .filter(|r| {
            let Some(trace) = traces.get(string(&r["runId"])) else {
                return false;
            };
            let activity = activity_ms(trace);
            is_active(r)
                || (cutoff..=now).contains(&activity)
                || keep
                    .prefixes
                    .iter()
                    .any(|p| string(&r["title"]).starts_with(p))
        })
        .collect();
    out.sort_by_key(|r| {
        (
            !is_active(r),
            std::cmp::Reverse(activity_ms(&traces[string(&r["runId"])])),
        )
    });
    // Keep every live run. Completed history is bounded by activity, not creation order, and shared
    // between places: a job that runs every few minutes would otherwise push every other run out.
    let live = out.iter().take_while(|r| is_active(r)).count();
    let done = out.split_off(live);
    out.extend(super::rounds::in_rounds(
        done,
        |r| (keep.place)(r),
        HISTORY_RUNS,
    ));
    out
}

fn fetch(jobs: Vec<&Value>, host: &dyn Host) -> Vec<(String, Value)> {
    let workers = jobs.len().min(8);
    let queue = Mutex::new(jobs.into_iter());
    std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(|| {
                    let mut rows = Vec::new();
                    loop {
                        let Some(run) = queue.lock().next() else {
                            break;
                        };
                        rows.push((string(&run["runId"]).into(), trace(run, host)));
                    }
                    rows
                })
            })
            .collect();
        handles
            .into_iter()
            .filter_map(|t| t.join().ok())
            .flatten()
            .collect()
    })
}

pub fn trace_runs(
    runs: &[Value],
    prefixes: &[&str],
    cache_dir: &Path,
    host: &dyn Host,
) -> Map<String, Value> {
    let keep = Retention {
        prefixes,
        place: &|_| String::new(),
    };
    trace_runs_shared(runs, &keep, cache_dir, host)
}

pub fn trace_runs_shared(
    runs: &[Value],
    keep: &Retention<'_>,
    cache_dir: &Path,
    host: &dyn Host,
) -> Map<String, Value> {
    let mut traces = Map::new();
    if runs.is_empty() {
        return traces;
    }
    let path = cache_dir.join("run-traces.json");
    let cache = cache::read(&path);
    let mut jobs = Vec::new();
    // List metadata has no reliable completion time. Inspect unknown cursors before
    // deciding recency; finished traces (including expired ones) are cached once.
    for r in runs.iter().filter(|r| truth(&r["runId"])) {
        let id = string(&r["runId"]);
        if let Some(v) = cache
            .get(id)
            .filter(|v| phase(r) == Some("finished") && v["cursor"] == cursor(r))
        {
            traces.insert(id.into(), v.clone());
        } else {
            jobs.push(r)
        }
    }
    let fetched = fetch(jobs, host);
    let finished = fetched
        .iter()
        .filter(|(_, v)| v["phase"] == "finished")
        .cloned()
        .collect();
    cache::merge(&path, finished);
    traces.extend(fetched);
    let retained: BTreeSet<_> = selected(runs, keep, &traces, host.time())
        .iter()
        .map(|r| string(&r["runId"]).to_owned())
        .collect();
    traces.retain(|id, _| retained.contains(id));
    traces
}

pub(super) fn commit_folders(
    root: Option<&str>,
    sha: &Value,
    names: &[String],
    cache: &Path,
) -> Vec<String> {
    let Some((root, sha)) = root
        .zip(sha.as_str())
        .filter(|(r, s)| !r.is_empty() && !s.is_empty() && !names.is_empty())
    else {
        return vec![];
    };
    let key = format!("{root}:{sha}");
    let path = cache.join("commit-folders.json");
    let cached = cache::read(&path);
    let tops = if let Some(tops) = cached.get(&key) {
        tops.clone()
    } else {
        let cmd = run_strings(&[
            "git",
            "-C",
            root,
            "diff-tree",
            "--no-commit-id",
            "--name-only",
            "-r",
            sha,
        ]);
        let result = default_host().run(&cmd, None, 5, None);
        let tops: BTreeSet<_> = result
            .out
            .lines()
            .filter(|_| result.ok())
            .filter_map(|s| s.split_once('/').map(|(top, _)| top))
            .collect();
        let value = json!(tops);
        cache::merge(&path, Map::from_iter([(key, value.clone())]));
        value
    };
    array(&tops)
        .iter()
        .filter_map(Value::as_str)
        .filter(|s| names.iter().any(|n| n == s))
        .map(str::to_owned)
        .collect()
}

/// Tool actions for replay clients that explicitly request a run's log at a cursor.
pub fn run_actions(run_id: &str, cursor: &str) -> Vec<Value> {
    feeds::stream_logs(run_id, cursor)
        .iter()
        .filter_map(feeds::action_from_record)
        .collect()
}
