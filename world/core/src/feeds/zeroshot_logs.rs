use super::items;
use crate::{
    cache_io::iso_ms,
    host::{Host, default_host, run_strings},
};
use serde_json::{Map, Value, json};

fn compact(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(200)
        .collect()
}

fn detail(raw: &str) -> String {
    let Ok(data) = serde_json::from_str::<Map<String, Value>>(raw) else {
        return compact(raw);
    };
    if let Some(s) = data.values().find_map(Value::as_str) {
        return compact(s);
    }
    for (key, v) in data {
        if v.is_null() {
            continue;
        }
        let s = match v.as_array() {
            Some(a) => format!("{} {key}", a.len()),
            None => format!(
                "{key}: {}",
                match v.as_bool() {
                    Some(true) => "True".into(),
                    Some(false) => "False".into(),
                    None => v.to_string(),
                }
            ),
        };
        return s.chars().take(200).collect();
    }
    String::new()
}

pub fn action_from_record(record: &Value) -> Option<Value> {
    let msg = record["record"]["message"].as_str()?;
    let (head, rest) = msg
        .split_once("\\n")
        .or_else(|| msg.split_once('\n'))
        .unwrap_or((msg, ""));
    let at = iso_ms(record["timestamp"].as_i64())?;
    if let Some(action) = crate::world::health::log_action(head, &json!(at)) {
        return Some(action);
    }
    if let Some(kind) = head
        .rsplit_once("tool call: ")
        .and_then(|(_, s)| s.split_whitespace().next())
    {
        return Some(
            json!({"at":at,"kind":kind,"text":detail(rest),"editPaths":crate::world::collisions::paths::edit_paths(kind, &json!(rest))}),
        );
    }
    if head.is_empty()
        || head.starts_with('{')
        || head.contains("tool completed")
        || head.to_lowercase().contains("checkpoint")
    {
        return None;
    }
    Some(json!({"at":at,"kind":"note","text":compact(head)}))
}

pub(super) fn query(host: &dyn Host, args: &[&str], timeout: u64) -> Option<Value> {
    let done = host.run(&run_strings(args), None, timeout, None);
    done.ok()
        .then(|| serde_json::from_str(&done.out).ok())
        .flatten()
}

pub(crate) fn run_status(id: &str, timeout: u64, host: &dyn Host) -> Option<Value> {
    query(host, &["zeroshot", "status", id], timeout).filter(Value::is_object)
}

pub(crate) struct LogReadError {
    pub reset: bool,
    pub message: String,
}

pub(crate) fn logs_after(
    id: &str,
    after: Option<&str>,
    host: &dyn Host,
) -> Result<Vec<Value>, LogReadError> {
    let mut args = run_strings(&["zeroshot", "logs", id]);
    if let Some(after) = after {
        args.extend(run_strings(&["--after", after]));
    }
    let done = host.stream_result(&args, 750, true);
    let rows: Vec<Value> = done
        .out
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .filter(Value::is_object)
        .collect();
    let reset = done.err.contains("HISTORY_RESET")
        || done.err.contains("history.reset")
        || done.err.contains("run history was rewound;")
        || rows.iter().any(|row| {
            ["reason", "code", "kind"].iter().any(|field| {
                matches!(
                    row[*field].as_str(),
                    Some("HISTORY_RESET" | "history.reset" | "history_reset")
                )
            })
        });
    if reset || !done.ok() {
        let diagnostic = compact(&done.err);
        return Err(LogReadError {
            reset,
            message: if reset {
                format!("HISTORY_RESET: {diagnostic}")
            } else {
                format!("log read failed ({}): {diagnostic}", done.code)
            },
        });
    }
    Ok(rows)
}

pub fn stream_logs(run_id: &str, cursor: &str) -> Vec<Value> {
    logs_after(run_id, Some(cursor), default_host()).unwrap_or_default()
}

pub(crate) fn execution_name<'a>(execs: &'a [Value], record: &Value) -> Option<&'a str> {
    let id = record.get("execution")?;
    execs.iter().find(|e| e.get("execution") == Some(id))?["node"].as_str()
}

fn active_payload(run_id: &str, host: &dyn Host) -> Option<Value> {
    let mut report = run_status(run_id, 60, host)?;
    report["runId"] = json!(run_id);
    let payload = activity_from_report(&report, &super::run_feed::HostRunFeed(host));
    Some(payload)
}

pub(crate) fn activity_from_report(report: &Value, feed: &(impl super::RunFeed + ?Sized)) -> Value {
    let execs = items(&report["status"]["activeExecutions"]);
    let mut active = Map::new();
    let mut names = Vec::new();
    for e in execs {
        let Some(name) = e["node"].as_str() else {
            continue;
        };
        names.push(name);
        active.insert(name.into(), json!(iso_ms(e["startedAt"].as_i64())));
    }
    let started = iso_ms(execs.iter().filter_map(|e| e["startedAt"].as_i64()).min());
    let mut log_diagnostic = None;
    let recent: Vec<_> = report["atCursor"]
        .as_str()
        .map(|cursor| {
            feed.logs(report["runId"].as_str().unwrap_or_default(), cursor)
                .unwrap_or_else(|error| {
                    log_diagnostic = Some(error.to_string());
                    vec![]
                })
        })
        .unwrap_or_default()
        .iter()
        .filter_map(|r| {
            let step = execution_name(execs, r)?;
            let mut action = action_from_record(r)?;
            action["step"] = json!(step);
            action["execution"] = r["execution"].clone();
            Some(action)
        })
        .collect();
    let executions = crate::world::health::execution_activity(execs, &Value::Null, &recent);
    let mut payload = json!({"active":active,"step":names.join(" + "),"stepStarted":started,"recent":recent,"executions":executions});
    if let Some(diagnostic) = log_diagnostic {
        payload["logDiagnostic"] = json!(diagnostic);
    }
    payload
}

pub fn activity(run_id: &str, host: Option<&dyn Host>) -> Value {
    active_payload(run_id, host.unwrap_or(default_host())).unwrap_or_else(|| json!({}))
}
