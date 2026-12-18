use crate::host::{Host, run_strings};
use crate::repo::cache::Cache;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::LazyLock;

static SUMMARIES: LazyLock<Cache<String, (f64, Value)>> = LazyLock::new(Cache::new);

fn iterations(item: &Value) -> impl Iterator<Item = i64> + '_ {
    item["loopIterations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
}

fn summary(items: &[Value]) -> Value {
    let max = items.iter().flat_map(iterations).max().unwrap_or(0).max(0);
    let latest: Vec<_> = items.last().into_iter().flat_map(iterations).collect();
    let mut seen = HashSet::new();
    let visited: Vec<_> = items
        .iter()
        .filter_map(|i| i["node"].as_str())
        .filter(|n| !n.is_empty() && seen.insert(*n))
        .collect();
    json!({"count": items.len(), "loopIteration": max, "loopIterations": latest, "visited": visited})
}

pub fn checkpoint_summary(run_id: &str, host: &dyn Host) -> Value {
    if run_id.is_empty() {
        return summary(&[]);
    }
    let key = run_id.to_owned();
    let now = host.time();
    if let Some((at, value)) = SUMMARIES.get(&key)
        && (0.0..15.0).contains(&(now - at))
    {
        return value;
    }
    let cmd = run_strings(&["zeroshot", "checkpoints", run_id]);
    let result = host.run(&cmd, None, 10, None);
    let payload: Value = result
        .ok()
        .then(|| serde_json::from_str(&result.out).ok())
        .flatten()
        .unwrap_or(Value::Null);
    let value = checkpoint_summary_payload(&payload);
    SUMMARIES.put(key, (now, value.clone()));
    value
}

/// The existing vector API carries one Python-compatible summary, including for an empty run.
pub fn run_checkpoints(run_id: &str, host: &dyn Host) -> Vec<Value> {
    vec![checkpoint_summary(run_id, host)]
}

pub fn checkpoint_summary_payload(payload: &Value) -> Value {
    let items = payload["checkpoints"]
        .as_array()
        .filter(|rows| !rows.is_empty())
        .or_else(|| payload["items"].as_array());
    summary(items.map(Vec::as_slice).unwrap_or_default())
}
