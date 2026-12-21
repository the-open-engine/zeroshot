//! Operational evidence survives the short, shared display tail and stays execution-local.
use super::rows;
use crate::cache_io::iso_ms;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// `action` without the fields kept for routing only (`_paths`).
fn strip_private(action: &Value) -> Value {
    match action.as_object() {
        Some(obj) => Value::Object(
            obj.iter()
                .filter(|(k, _)| !k.starts_with('_'))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        ),
        None => action.clone(),
    }
}

/// Keep the last recovery boundary and at most three diagnostics of each kind.
pub fn compact(actions: &[Value]) -> Vec<Value> {
    let mut counts = BTreeMap::new();
    let mut kept = Vec::new();
    for action in actions.iter().rev() {
        if action["kind"] != "health" {
            kept.push(strip_private(action));
            break;
        }
        let count = counts
            .entry(action["healthKind"].as_str().unwrap_or_default())
            .or_insert(0);
        if *count < 3 {
            kept.push(strip_private(action));
            *count += 1;
        }
    }
    kept.reverse();
    kept
}

pub fn execution_activity(execs: &[Value], prior: &Value, actions: &[Value]) -> Vec<Value> {
    execs
        .iter()
        .map(|execution| {
            let started = json!(iso_ms(execution["startedAt"].as_i64()));
            let old = rows(prior)
                .iter()
                .find(|p| p["execution"] == execution["execution"] && p["started"] == started);
            let mut evidence = old
                .map(|p| rows(&p["healthEvidence"]).to_vec())
                .unwrap_or_default();
            let mut last = old
                .map(|p| p["lastOutputAt"].clone())
                .unwrap_or(Value::Null);
            for action in actions
                .iter()
                .filter(|a| a["execution"] == execution["execution"])
            {
                if !evidence.contains(action) {
                    evidence.push(action.clone());
                }
                last = action["at"].clone();
            }
            json!({"execution":execution["execution"],"step":execution["node"],"started":started,
            "lastOutputAt":last,"healthEvidence":compact(&evidence)})
        })
        .collect()
}
