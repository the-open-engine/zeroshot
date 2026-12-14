//! Recent sessions for harnesses without a global thread index in the original scanner.
//! Read known metadata locations only; never walk local repositories.
use super::{files, history::SessionCache, observations::bursts, values::string};
use crate::agents::harnesses::{Descriptor, Format};
use crate::traces::timestamps::parse_ms;
use serde_json::{Value, json};
use std::path::Path;

fn jsonl(path: &Path, harness: &str) -> Option<Value> {
    let mut cwd = None;
    let mut times = Vec::new();
    let mut title = None;
    let mut session = None;
    files::each_line(path, |row| {
        times.extend(parse_ms(&row["timestamp"]));
        if let Some(id) = super::transcript::session_identity(&row) {
            session = Some(id.to_owned());
        }
        if cwd.is_none() {
            cwd = row["cwd"]
                .as_str()
                .or(row["data"]["context"]["cwd"].as_str())
                .map(str::to_owned);
        }
        if title.is_none() {
            title = row["data"]["content"]
                .as_str()
                .map(|s| super::values::cut(s, 160));
        }
    });
    Some(json!({
        "_sessionId": session,
        "harness": harness, "label": harness, "title": title,
        "cwd": cwd?, "startedMs": times.iter().min()?, "endedMs": times.iter().max()?,
        "spans": bursts(times), "_paths": [],
    }))
}

fn db_sessions(path: &Path, harness: &str, query: &str) -> Vec<Value> {
    super::thread_store::select(path, query)
        .unwrap_or_default()
        .into_iter()
        .map(|mut row| {
            row["id"] = json!(format!("{harness}:{}", string(&row["id"])));
            row["harness"] = json!(harness);
            row["label"] = json!(harness);
            row["spans"] = json!([[row["startedMs"], row["endedMs"]]]);
            row
        })
        .collect()
}

pub(super) fn collect(
    d: &Descriptor,
    home: &Path,
    cutoff: f64,
    cache: &mut SessionCache,
) -> Vec<Value> {
    let paths = files::latest(d.transcript.scoped_paths(home, |_| true), cutoff, 160);
    match d.format {
        Format::BranchMessages | Format::Events => paths.iter().filter_map(|p|
            cache.parse_session(p, d.format, |p| jsonl(p, d.format.as_str()))).collect(),
        Format::Parts => paths.iter().flat_map(|p| db_sessions(&p.path, &d.id,
            "SELECT id, directory AS cwd, title, time_created AS startedMs, time_updated AS endedMs FROM session ORDER BY time_updated DESC LIMIT 160")).collect(),
        Format::FunctionCalls => paths.iter().flat_map(|p| db_sessions(&p.path, &d.id,
            "SELECT id, cwd, title, model, CAST(started_at*1000 AS INTEGER) AS startedMs, CAST(COALESCE((SELECT MAX(timestamp) FROM messages WHERE session_id=sessions.id),ended_at,started_at)*1000 AS INTEGER) AS endedMs FROM sessions ORDER BY endedMs DESC LIMIT 160")).collect(),
        _ => vec![],
    }
}
