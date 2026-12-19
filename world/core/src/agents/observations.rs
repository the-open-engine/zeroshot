use super::{
    files,
    values::{array, cut, first, string, truth},
};
use crate::{cache_io::iso_ms, traces::timestamps::parse_ms};
use parking_lot::Mutex;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

pub(super) const GAP: i64 = 240_000;
pub(super) const MIN: i64 = 45_000;
pub(super) fn bursts(mut times: Vec<i64>) -> Vec<[i64; 2]> {
    times.sort_unstable();
    let mut spans: Vec<[i64; 2]> = Vec::new();
    for t in times {
        if let Some(span) = spans.last_mut().filter(|s| t.saturating_sub(s[1]) <= GAP) {
            span[1] = t
        } else {
            spans.push([t, t])
        }
    }
    let skip = spans.len().saturating_sub(48);
    spans
        .into_iter()
        .skip(skip)
        .map(|[s, e]| [s, e.max(s.saturating_add(MIN))])
        .collect()
}

type Heartbeats = HashMap<(PathBuf, String), (f64, Value)>;
static HEARTBEATS: LazyLock<Mutex<Heartbeats>> = LazyLock::new(Default::default);

pub fn record_live_observations(agents: &[Value], cache: &Path, now: f64) {
    if agents.is_empty() {
        return;
    }
    let mut prev = HEARTBEATS.lock();
    let mut pending = Vec::new();
    let mut bytes = Vec::new();
    for a in agents {
        let Some(id) = a["id"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let sig = json!([
            a["state"],
            a["attachedTo"],
            a["repoId"],
            a["folder"],
            a["file"],
            a["action"],
            a["harnessStyle"]
        ]);
        let key = (cache.to_owned(), id.into());
        if prev
            .get(&key)
            .is_some_and(|(ts, s)| now - ts < 120.0 && *s == sig)
        {
            continue;
        }
        let mut row = json!({"at":(now*1000.0) as i64,"id":id});
        for k in [
            "harness",
            "harnessStyle",
            "label",
            "sessionId",
            "state",
            "attachedTo",
            "repoId",
            "folder",
            "file",
            "title",
            "action",
            "cwd",
            "repoRoot",
            "model",
        ] {
            row[k] = a[k].clone()
        }
        if serde_json::to_writer(&mut bytes, &row).is_ok() {
            bytes.push(b'\n');
            pending.push((key, (now, sig)))
        }
    }
    if bytes.is_empty() {
        return;
    }
    let write = fs::create_dir_all(cache)
        .and_then(|_| {
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(cache.join("agent-observations.jsonl"))
        })
        .and_then(|mut f| f.write_all(&bytes));
    if write.is_ok() {
        prev.extend(pending)
    }
}

fn initial(row: &Value, at: i64) -> Value {
    let fallback = json!("agent");
    let h = first(&[&row["harness"], &fallback]);
    json!({
        "id": row["id"],
        "harness": h,
        "harnessStyle": row["harnessStyle"],
        "harnessStyleTrail": [],
        "label": first(&[&row["label"], h]),
        "title": first(&[&row["title"], &json!("Coding agent")]),
        "cwd": row["cwd"],
        "model": row["model"],
        "sessionId": row["sessionId"],
        "attachedTo": row["attachedTo"],
        "repoId": row["repoId"],
        "folder": row["folder"],
        "action": row["action"],
        "startedMs": at,
        "endedMs": at,
        "fileTrail": [],
        "_work_ts": [],
        "_paths": [],
    })
}

fn fold(grouped: &mut Map<String, Value>, row: Value, cutoff: i64) {
    let Some(at) = row["at"]
        .as_f64()
        .filter(|n| *n >= cutoff as f64)
        .map(|n| n as i64)
    else {
        return;
    };
    let id = string(&row["id"]);
    if id.is_empty() {
        return;
    }
    let bucket = grouped.entry(id).or_insert_with(|| initial(&row, at));
    bucket["startedMs"] = json!(at.min(bucket["startedMs"].as_i64().unwrap_or(at)));
    bucket["endedMs"] = json!(at.max(bucket["endedMs"].as_i64().unwrap_or(at)));
    record_style(bucket, &row, at);
    if row["state"] == "working" {
        append(&mut bucket["_work_ts"], json!(at));
    }
    update_file_trail(bucket, &row, at);
    merge_fields(bucket, &row);
}

fn update_file_trail(bucket: &mut Value, row: &Value, at: i64) {
    // Files are named inside the town the agent works in: one that moves town starts a new trail there.
    // Rows recorded before `repoId` was kept carry none, which is no move.
    let moved_repo =
        truth(&row["repoId"]) && truth(&bucket["repoId"]) && row["repoId"] != bucket["repoId"];
    if (truth(&row["attachedTo"]) && row["attachedTo"] != bucket["attachedTo"]) || moved_repo {
        bucket["fileTrail"] = json!([])
    }
    if row["file"].is_string() {
        extend_trail(&mut bucket["fileTrail"], at, &row["file"]);
    }
}

fn merge_fields(bucket: &mut Value, row: &Value) {
    for k in [
        "title",
        "sessionId",
        "attachedTo",
        "repoId",
        "folder",
        "action",
        "cwd",
        "model",
    ] {
        if truth(&row[k]) {
            bucket[k] = row[k].clone()
        }
    }
}

fn record_style(bucket: &mut Value, row: &Value, at: i64) {
    if !row["harnessStyle"].is_object() {
        return;
    }
    extend_trail(&mut bucket["harnessStyleTrail"], at, &row["harnessStyle"]);
}

/// Appends `[at, value]` unless the trail already ends on `value`.
fn extend_trail(trail: &mut Value, at: i64, value: &Value) {
    if trail
        .as_array()
        .is_none_or(|t| t.last().is_none_or(|v| v[1] != *value))
    {
        append(trail, json!([at, value]));
    }
}

fn append(list: &mut Value, item: Value) {
    if let Some(list) = list.as_array_mut() {
        list.push(item);
    }
}

fn finish(mut row: Value) -> Value {
    let ts = row
        .as_object_mut()
        .and_then(|r| r.remove("_work_ts"))
        .unwrap_or_default();
    let times = array(&ts)
        .iter()
        .filter_map(Value::as_i64)
        .collect::<Vec<_>>();
    let start = row["startedMs"].as_i64().unwrap_or_default();
    let end = row["endedMs"].as_i64().unwrap_or(start);
    row["spans"] = if times.is_empty() {
        json!([[start, end.max(start.saturating_add(MIN))]])
    } else {
        json!(bursts(times))
    };
    row
}

pub(super) fn read(cache: &Path, cutoff: i64) -> Vec<Value> {
    let Ok(file) = File::open(cache.join("agent-observations.jsonl")) else {
        return vec![];
    };
    let mut lines = VecDeque::new();
    for line in BufReader::new(file).split(b'\n').map_while(Result::ok) {
        if lines.len() == 4000 {
            lines.pop_front();
        }
        lines.push_back(line)
    }
    let mut grouped = Map::new();
    for row in lines
        .iter()
        .filter_map(|s| files::json_line(&String::from_utf8_lossy(s)))
    {
        fold(&mut grouped, row, cutoff)
    }
    grouped.into_iter().map(|(_, r)| finish(r)).collect()
}

/// The id the history gives the transcript of the session a process ran.
fn session_record(row: &Value, rows: &Map<String, Value>) -> Option<String> {
    let session = row["sessionId"].as_str().filter(|s| !s.is_empty())?;
    let harness = row["harness"].as_str().filter(|s| !s.is_empty())?;
    let full = format!("{harness}:{session}");
    // File-backed descriptors retain the complete key. Older recordings and indexed stores
    // may still carry the previous shortened key.
    Some(if rows.contains_key(&full) {
        full
    } else {
        format!("{harness}:{}", cut(session, 16))
    })
}

/// Spans in either list, overlapping ones as one.
pub(super) fn union(a: &[Value], b: &[Value]) -> Vec<Value> {
    let mut all: Vec<[i64; 2]> = a
        .iter()
        .chain(b)
        .filter_map(|s| Some([s[0].as_i64()?, s[1].as_i64()?]))
        .collect();
    all.sort_unstable();
    let mut out: Vec<[i64; 2]> = vec![];
    for [s, e] in all {
        match out.last_mut() {
            Some(last) if s <= last[1] => last[1] = last[1].max(e),
            _ => out.push([s, e]),
        }
    }
    out.into_iter().map(|s| json!(s)).collect()
}

/// `row`, a process seen live, with the history of the session it ran: what the process record knows stays.
fn absorb(row: &mut Value, session: Value) {
    let spans = union(array(&row["spans"]), array(&session["spans"]));
    let times = |k: &str| {
        [parse_ms(&row[k]), parse_ms(&session[k])]
            .into_iter()
            .flatten()
            .filter(|t| *t != 0)
    };
    let start = times("startedAt").min();
    let end = times("endedAt").max();
    let live = row["live"] == true;
    if let (Some(mine), Value::Object(theirs)) = (row.as_object_mut(), session) {
        for (k, v) in theirs {
            if !mine.get(&k).is_some_and(truth) {
                mine.insert(k, v);
            }
        }
    }
    row["spans"] = json!(spans);
    row["startedAt"] = json!(iso_ms(start));
    row["endedAt"] = if live {
        Value::Null
    } else {
        json!(iso_ms(end))
    };
}

/// One agent, one record. A process seen live and the transcript of the session it ran are the same agent: when one
/// process ran a session, its record takes the transcript's history; when several did, as when one conversation is
/// resumed in several terminals, those processes stand for it. Either way the agent is never in two places at once.
pub(super) fn join_sessions(rows: &mut Map<String, Value>) {
    let mut claims: HashMap<String, Vec<String>> = HashMap::new();
    for (id, row) in rows.iter() {
        if let Some(session) = session_record(row, rows).filter(|s| s != id && rows.contains_key(s))
        {
            claims.entry(session).or_default().push(id.clone())
        }
    }
    for (session, ids) in claims {
        let Some(history) = rows.remove(&session) else {
            continue;
        };
        if let [id] = ids.as_slice()
            && let Some(row) = rows.get_mut(id)
        {
            absorb(row, history)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_that_moves_town_keeps_only_the_files_of_the_town_it_is_in() {
        let mut grouped = Map::new();
        for (at, town, file) in [
            (1, "alpha", "src/a.rs"),
            (2, "alpha", "src/b.rs"),
            (3, "beta", "web/c.ts"),
        ] {
            fold(
                &mut grouped,
                json!({"at":at,"id":"x","attachedTo":town,"file":file}),
                0,
            )
        }
        assert_eq!(grouped["x"]["attachedTo"], "beta");
        assert_eq!(grouped["x"]["fileTrail"], json!([[3, "web/c.ts"]]));

        // Two towns may share a display name; the repository identity still tells them apart.
        let mut grouped = Map::new();
        for (at, repo, file) in [
            (1, "github.com/a/app", "src/a.rs"),
            (2, "github.com/b/app", "web/c.ts"),
        ] {
            fold(
                &mut grouped,
                json!({"at":at,"id":"y","attachedTo":"app","repoId":repo,"file":file}),
                0,
            )
        }
        assert_eq!(grouped["y"]["repoId"], "github.com/b/app");
        assert_eq!(grouped["y"]["fileTrail"], json!([[2, "web/c.ts"]]));
    }

    #[test]
    fn a_process_and_the_transcript_of_its_session_are_one_agent() {
        let at = |s: i64| iso_ms(Some(s * 1000));
        let mut rows = Map::new();
        rows.insert("claude:42".into(), json!({"id":"claude:42","harness":"claude","sessionId":"abcdef0123456789xyz",
            "live":true,"startedAt":at(500),"endedAt":null,"spans":[[500_000, 600_000]],"title":"Live title"}));
        rows.insert("claude:abcdef0123456789".into(), json!({"id":"claude:abcdef0123456789","harness":"claude",
            "live":false,"startedAt":at(100),"endedAt":at(550),"spans":[[100_000, 200_000], [540_000, 550_000]],
            "title":"Transcript title","workTrail":[[100_000, "web/src"]]}));
        join_sessions(&mut rows);
        assert_eq!(rows.len(), 1, "the transcript is not a second agent");
        let agent = &rows["claude:42"];
        assert_eq!(
            agent["spans"],
            json!([[100_000, 200_000], [500_000, 600_000]])
        );
        assert_eq!(
            (agent["startedAt"].clone(), agent["endedAt"].clone()),
            (json!(at(100)), Value::Null)
        );
        assert_eq!(
            (agent["title"].clone(), agent["workTrail"].clone()),
            (json!("Live title"), json!([[100_000, "web/src"]]))
        );
    }

    #[test]
    fn processes_sharing_one_transcript_stand_for_it() {
        let mut rows = Map::new();
        for id in ["claude:1", "claude:2"] {
            rows.insert(
                id.into(),
                json!({"id":id,"harness":"claude","sessionId":"shared-session-0001","spans":[]}),
            );
        }
        rows.insert(
            "claude:shared-session-0".into(),
            json!({"id":"claude:shared-session-0","spans":[[1, 2]]}),
        );
        rows.insert(
            "codex:other".into(),
            json!({"id":"codex:other","harness":"codex","sessionId":"elsewhere"}),
        );
        join_sessions(&mut rows);
        assert_eq!(
            rows.keys().collect::<Vec<_>>(),
            ["claude:1", "claude:2", "codex:other"]
        );
    }
}
