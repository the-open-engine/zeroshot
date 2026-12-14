use super::run_traces::commit_folders;
use super::{
    cache::directory as cache_dir,
    records::{array, cut, display_or_empty, extend, first, string, truth},
};
use crate::{
    feeds::{self, FactorySpec},
    traces::timestamps::{parse_ms, parse_time},
};
use serde_json::{Map, Value, json};
use std::path::Path;

pub fn is_valid_ledger_row(config: &FactorySpec, row: &Value) -> bool {
    parse_time(row["timestamp"].as_str()).is_some()
        && (config.ignore_key.is_empty() || row.get(&config.ignore_key).is_none())
}

pub fn format_ledger_row(config: &FactorySpec, row: &Value, summary_limit: usize) -> Value {
    let status = string(&row["status"]);
    let cat = row
        .as_object()
        .and_then(|m| feeds::category(m, Some(config)));
    let summary = first(&[&row["summary"], &row["cause"]]);
    json!({
        "at": row["timestamp"],
        "status": row["status"],
        "kind": cat,
        "category": cat,
        "title": first(&[&row["title"], &row["runId"]]),
        "delivered": config.delivered.contains(status),
        "bad": config.bad.contains(status),
        "summary": cut(&display_or_empty(summary), summary_limit),
        "link": first(&[&row["prUrl"], &row["issueUrl"], &row["url"]]),
    })
}

fn claim_start(row: &Value, claims: &[Value]) -> Value {
    let explicit = first(&[&row["launchedAt"], &row["submittedAt"]]);
    if truth(explicit) {
        return explicit.clone();
    }
    let title = string(&row["title"]).trim().to_lowercase();
    let Some(at) = parse_ms(&row["timestamp"]).filter(|_| !title.is_empty()) else {
        return Value::Null;
    };
    claims
        .iter()
        .rev()
        .find(|c| {
            parse_ms(&c["at"]).is_some_and(|t| t <= at && at.saturating_sub(t) <= 6 * 3600 * 1000)
                && string(&c["title"]).trim().to_lowercase() == title
        })
        .map_or(Value::Null, |c| c["at"].clone())
}

fn folders(row: &Value, root: Option<&str>, names: &[String], cache: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for path in array(&row["committedPaths"])
        .iter()
        .filter_map(Value::as_str)
    {
        let top = path
            .trim()
            .trim_start_matches(['.', '/'])
            .split('/')
            .next()
            .unwrap_or_default();
        if names.iter().any(|s| s == top) && !out.iter().any(|s| s == top) {
            out.push(top.to_owned())
        }
    }
    if out.is_empty() {
        commit_folders(
            root,
            first(&[&row["mergeCommit"], &row["commit"]]),
            names,
            cache,
        )
    } else {
        out
    }
}

pub struct LedgerSource<'a> {
    pub root: Option<&'a str>,
    pub folder_names: &'a [String],
    pub cache_dir: &'a Path,
}

pub fn ledger_with(
    config: &FactorySpec,
    src: LedgerSource<'_>,
    read_rows: &dyn Fn(&Path) -> Vec<Value>,
) -> Vec<Value> {
    let rows = read_rows(&config.ledger);
    let claims = read_rows(&config.claims_file);
    let mut out: Vec<_> = rows
        .iter()
        .filter(|r| is_valid_ledger_row(config, r))
        .map(|r| {
            let mut item = format_ledger_row(config, r, 400);
            extend(
                &mut item,
                json!({
                    "started": claim_start(r, &claims),
                    "runId": first(&[&r["zeroshotRunId"], &r["runId"]]),
                    "issueNumber": r["issueNumber"],
                    "folders": folders(r, src.root, src.folder_names, src.cache_dir),
                }),
            );
            item
        })
        .collect();
    out.sort_by_cached_key(|r| parse_ms(&r["at"]).unwrap_or_default());
    out
}

pub(super) fn read(path: &Path) -> Vec<Value> {
    feeds::read_jsonl(path)
        .into_iter()
        .map(Value::Object)
        .collect()
}

pub fn ledger_timeline(
    config: &FactorySpec,
    root: Option<&str>,
    folder_names: &[String],
) -> Vec<Value> {
    ledger_with(
        config,
        LedgerSource {
            root,
            folder_names,
            cache_dir: &cache_dir(),
        },
        &read,
    )
}

pub fn change_with(config: &FactorySpec, read_rows: &dyn Fn(&Path) -> Vec<Value>) -> Vec<Value> {
    let mut grouped = Map::new();
    for row in read_rows(&config.applied_file) {
        let Some(name) = row["proposal"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let item = grouped.entry(name).or_insert_with(|| {
            json!({
                "proposal": name,
                "appliedAt": null,
                "resolvedAt": null,
                "status": "pending",
                "reason": null,
            })
        });
        let stamp = first(&[&row["appliedAt"], &row["at"], &row["watchdogCheck"]["at"]]);
        if !truth(&item["appliedAt"]) {
            item["appliedAt"] = stamp.clone()
        }
        if truth(&row["status"]) {
            item["status"] = row["status"].clone()
        }
        if matches!(
            string(&row["status"]),
            "kept" | "rolled_back" | "reverted" | "superseded" | "rejected"
        ) && truth(stamp)
        {
            item["resolvedAt"] = first(&[&row["at"], &row["judgedAt"], stamp]).clone()
        }
        let note = first(&[&row["reason"], &row["note"]]);
        if truth(note) {
            item["reason"] = json!(cut(&display_or_empty(note), 300))
        }
    }
    let mut out: Vec<_> = grouped
        .into_iter()
        .map(|(_, v)| v)
        .filter(|v| truth(&v["appliedAt"]))
        .collect();
    out.sort_by_cached_key(|v| parse_ms(&v["appliedAt"]).unwrap_or_default());
    out
}

pub fn change_timeline(config: &FactorySpec) -> Vec<Value> {
    change_with(config, &read)
}
