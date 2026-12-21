//! Bounded, cursor-aware projections of the admitted graph and retained node results.
//! Called by background observers and complete assembly, never by HTTP handlers.
use super::{items, RunFeed};
#[cfg(test)]
use super::run_feed::HostRunFeed;
#[cfg(test)]
use crate::host::Host;
use serde_json::{Value, json};

pub(crate) mod profiles;

const MAX_EXECUTIONS: usize = 256;
const MAX_NODES: usize = 128;

fn children(node: &Value) -> Vec<&Value> {
    let mut children: Vec<_> = items(&node["children"])
        .iter()
        .chain(items(&node["branches"]))
        .map(|n| {
            n.get("node")
                .filter(|_| n.get("when").is_some())
                .unwrap_or(n)
        })
        .collect();
    for key in ["body", "otherwise"] {
        if node[key].is_object() {
            children.push(&node[key]);
        }
    }
    children
}

fn graph_nodes(node: &Value, stage: usize, nodes: &mut Vec<Value>, truncated: &mut bool) -> usize {
    if nodes.len() >= MAX_NODES {
        *truncated = true;
        return stage;
    }
    let kind = node["kind"].as_str().unwrap_or_default();
    if matches!(kind, "step" | "verifier") {
        let kind = if node["worker"]
            .as_str()
            .is_some_and(|s| s.starts_with("builtin.git-delivery."))
        {
            "delivery"
        } else {
            kind
        };
        nodes.push(json!({"name":node["name"], "kind":kind, "stage":stage}));
        return stage + 1;
    }
    let mut next = stage;
    for child in children(node) {
        let start = if matches!(kind, "par" | "choice") {
            stage
        } else {
            next
        };
        next = next.max(graph_nodes(child, start, nodes, truncated));
    }
    next
}

// Project only the declared issue number. Other inputs can include private task text.
fn issue_number(source: &Value) -> Option<String> {
    let raw = &source["initialInput"]["issueNumber"];
    let number = match raw.as_str() {
        Some(s) if s.len() <= 15 && s.bytes().all(|b| b.is_ascii_digit()) => s.parse().ok()?,
        _ => raw.as_u64()?,
    };
    (1..1_000_000_000_000_000)
        .contains(&number)
        .then(|| number.to_string())
}

fn definition(id: &str, feed: &(impl RunFeed + ?Sized)) -> Option<Value> {
    let source = feed.definition(id).ok()?;
    let root = source["graph"].get("root")?;
    let mut nodes = Vec::new();
    let mut graph_truncated = false;
    graph_nodes(root, 0, &mut nodes, &mut graph_truncated);
    for node in &mut nodes {
        let binding = &source["runtime"]["nodes"][node["name"].as_str().unwrap_or_default()];
        node["model"] = binding["model"].clone();
    }
    let topology = (!graph_truncated)
        .then(|| profiles::topology_id(root, &nodes))
        .flatten();
    let mut details = json!({"nodes":nodes, "graphTruncated":graph_truncated, "executions":[],
        "complete":false, "graphId":profiles::graph_id(&source["graph"]),
        "issueNumber":issue_number(&source),
        "part":source["currentPartId"], "revision":source["historyRevision"],
        "startedAt":source["createdAt"], "historyIncomplete":(source["phase"] == "finished" && source.pointer("/history/complete") == Some(&json!(false))) || source.pointer("/observation/state").and_then(Value::as_str) == Some("incomplete")});
    if let Some(topology) = topology {
        details["topologyId"] = json!(topology);
    }
    Some(details)
}

const MAX_TEXT: usize = 16000;
const MAX_ARTIFACTS: usize = 16;
const MAX_ARTIFACT_FIELD: usize = 512;

/// Text stays a string; structured values become compact JSON. Both share one bound.
fn bounded_text(value: Option<&Value>) -> (Option<String>, bool) {
    let Some(text) = value.filter(|v| !v.is_null()).map(|v| {
        v.as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| v.to_string())
    }) else {
        return (None, false);
    };
    let truncated = text.chars().count() > MAX_TEXT;
    (Some(text.chars().take(MAX_TEXT).collect()), truncated)
}

fn artifact_field(raw: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| raw[*k].as_str().filter(|s| !s.is_empty()))
        .map(|s| s.chars().take(MAX_ARTIFACT_FIELD).collect())
}

/// Artifact references carry identity and type, never bytes. Confidential ones stay out.
fn artifacts(raw: &Value) -> Vec<Value> {
    items(&raw["artifacts"])
        .iter()
        .filter(|a| !matches!(a["redaction"].as_str(), Some("confidential" | "restricted")))
        .filter_map(|a| {
            let mut row = serde_json::Map::new();
            let fields = [
                ("name", &["name", "artifactId"][..]),
                ("kind", &["kind", "mediaType", "typeId"][..]),
                ("path", &["path"][..]),
            ];
            for (key, from) in fields {
                if let Some(v) = artifact_field(a, from) {
                    row.insert(key.into(), json!(v));
                }
            }
            if let Some(url) = artifact_field(a, &["url"])
                .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            {
                row.insert("url".into(), json!(url));
            }
            (!row.is_empty()).then_some(Value::Object(row))
        })
        .collect()
}

fn outcome(raw: &Value) -> Value {
    let feedback = raw["diagnostic"]
        .get("feedback")
        .filter(|v| !v.is_null())
        .or(raw.get("diagnostic"))
        .or(raw.get("reason"));
    let (feedback, feedback_truncated) = bounded_text(feedback);
    let (output, output_truncated) = bounded_text(raw.get("output"));
    let mut row = json!({"status":raw["status"], "signals":raw["signals"],
        "feedbackTruncated":feedback_truncated, "feedback":feedback});
    if let Some(output) = output {
        row["output"] = json!(output);
        row["outputTruncated"] = json!(output_truncated);
    }
    let mut artifacts = artifacts(raw);
    if !artifacts.is_empty() {
        row["artifactsTruncated"] = json!(artifacts.len() > MAX_ARTIFACTS);
        artifacts.truncate(MAX_ARTIFACTS);
        row["artifacts"] = Value::Array(artifacts);
    }
    row
}

fn execution_key(reference: &Value) -> String {
    // Preserve numeric IDs as text before JavaScript sees them (they can exceed 2^53).
    format!("{}:{}", reference["runId"], reference["execution"])
}

fn apply_event(details: &mut Value, envelope: &Value) {
    let event = &envelope["event"];
    let kind = event["kind"].as_str().unwrap_or_default();
    if kind == "terminal" {
        details["endedAt"] = envelope["recordedAt"].clone();
    }
    let reference = if kind == "node_completed" {
        &event["completion"]["reference"]
    } else {
        &event["reference"]
    };
    let key = execution_key(reference);
    if matches!(kind, "node_completed" | "execution_voided")
        && !items(&details["executions"])
            .iter()
            .any(|row| row["id"] == key)
    {
        details["historyIncomplete"] = json!(true);
    }
    let Some(rows) = details["executions"].as_array_mut() else {
        return;
    };
    match kind {
        "node_started" => {
            let start = json!({"id":key, "node":reference["node"],
            "instance":reference["nodeInstance"].to_string(), "attempt":event["attempt"],
            "mapIndices":event["occurrence"]["mapIndices"],
            "startedAt":envelope["recordedAt"], "state":"running"});
            if let Some(row) = rows.iter_mut().find(|row| row["id"] == key) {
                if row["startedAt"].is_null() {
                    for field in ["startedAt", "attempt", "mapIndices"] {
                        row[field] = start[field].clone();
                    }
                }
            } else {
                rows.push(start);
            }
        }
        "node_completed" | "execution_voided" => {
            if !rows.iter().any(|row| row["id"] == key) {
                rows.push(json!({"id":key, "node":reference["node"], "instance":reference["nodeInstance"].to_string(), "attempt":0}));
            }
            if let Some(row) = rows.iter_mut().find(|r| r["id"] == key) {
                row["state"] = json!(if kind == "execution_voided" {
                    "voided"
                } else {
                    "completed"
                });
                row["endedAt"] = envelope["recordedAt"].clone();
                row["outcome"] = outcome(&event["completion"]["outcome"]);
            }
        }
        _ => {}
    }
    if rows.len() > MAX_EXECUTIONS {
        rows.remove(0);
        details["truncated"] = json!(true);
    }
}

fn page(id: &str, details: &mut Value, feed: &(impl RunFeed + ?Sized)) -> Option<bool> {
    let after = details["cursor"].as_str();
    let page = feed.history(id, after).ok()?;
    let events = page["events"].as_array()?;
    let cursor = page["nextCursor"].as_str()?;
    if after == Some(cursor) && page["complete"] != true {
        return None;
    }
    for event in events {
        apply_event(details, event);
    }
    details["cursor"] = json!(cursor);
    if page.pointer("/observation/state").and_then(Value::as_str) == Some("incomplete") {
        details["historyIncomplete"] = json!(true);
    }
    details["caughtUp"] = json!(page["complete"] == true);
    details["complete"] = json!(
        page["complete"] == true
            && details["historyIncomplete"] != true
            && page.pointer("/observation/state").and_then(Value::as_str) != Some("incomplete")
            && details["truncated"] != true
    );
    details["unavailable"] = json!(false);
    Some(page["complete"] == true)
}

/// Live reads consume one page per tick; one-shot assembly drains a bounded history.
#[cfg(test)]
pub(crate) fn read(report: &Value, prior: Option<&Value>, host: &dyn Host, pages: usize) -> Value {
    read_with_feed(report, prior, &HostRunFeed(host), pages)
}

pub(crate) fn read_with_feed(
    report: &Value,
    prior: Option<&Value>,
    feed: &(impl RunFeed + ?Sized),
    pages: usize,
) -> Value {
    let mut details = history(report, prior, feed, pages);
    if items(&details["executions"]).iter().any(|row| {
        row["startedAt"].is_null()
            || (report["status"]["phase"] == "finished" && row["endedAt"].is_null())
    }) {
        details["complete"] = json!(false);
    }
    // A delayed replacement can retain old feedback, never its association to live work.
    if changed_part(report, &details)
        && let Some(object) = details.as_object_mut()
    {
        object.remove("graphId");
        object.remove("topologyId");
        object.remove("issueNumber");
    }
    details["statusCursor"] = report["atCursor"].clone();
    details["phase"] = report["status"]["phase"].clone();
    details["active"] = report["status"]["activeExecutions"].clone();
    details["result"] = report["status"]["terminalResult"].clone();
    if let Some(delivery) = report
        .pointer("/status/metadata/deliveryReceipt")
        .filter(|v| !v.is_null())
    {
        details["delivery"] = delivery.clone();
    }
    details
}

fn changed_part(report: &Value, prior: &Value) -> bool {
    [("currentPartId", "part"), ("historyRevision", "revision")]
        .iter()
        .any(|(from, to)| report.get(from).is_some_and(|v| v != &prior[to]))
}

fn failed(details: &mut Value, feed: &(impl RunFeed + ?Sized)) {
    details["complete"] = json!(false);
    details["unavailable"] = json!(true);
    details["reload"] = json!(true);
    details["retryAfter"] =
        json!((feed.now().unix_timestamp_nanos() as f64 / 1_000_000_000.0) + 15.0);
}

fn delayed(report: &Value, prior: &Value, feed: &(impl RunFeed + ?Sized)) -> bool {
    !changed_part(report, prior)
        && prior["retryAfter"]
            .as_f64()
            .is_some_and(|at| (feed.now().unix_timestamp_nanos() as f64 / 1_000_000_000.0) < at)
}

// A reload is staged until caught up. Evidence coverage can remain incomplete.
// Staging uses the same execution/feedback bounds as live data.
fn retain_until_ready(
    prior: Option<&Value>,
    mut details: Value,
    feed: &(impl RunFeed + ?Sized),
) -> Value {
    if let Some(prior) = prior {
        if details["unavailable"] == true {
            let mut retained = prior.clone();
            if let Some(object) = retained.as_object_mut() {
                object.remove("pendingHistory");
            }
            failed(&mut retained, feed);
            return retained;
        }
        if (prior["reload"] == true || prior["pendingHistory"].is_object())
            && details["caughtUp"] != true
        {
            let mut retained = prior.clone();
            retained["pendingHistory"] = details;
            retained["complete"] = json!(false);
            retained["unavailable"] = json!(false);
            return retained;
        }
        if (prior["reload"] == true || prior["pendingHistory"].is_object())
            && let Some(rows) = details["executions"].as_array_mut()
        {
            rows.sort_by_key(|row| {
                row["startedAt"]
                    .as_i64()
                    .or_else(|| row["endedAt"].as_i64())
                    .unwrap_or(i64::MAX)
            });
        }
    }
    details
}

fn history(
    report: &Value,
    prior: Option<&Value>,
    feed: &(impl RunFeed + ?Sized),
    pages: usize,
) -> Value {
    let id = report["runId"].as_str().unwrap_or_default();
    let prior = prior.filter(|p| p.is_object());
    if let Some(prior) = prior.filter(|p| delayed(report, p, feed)) {
        return prior.clone();
    }
    let mut details = prior
        .and_then(|p| p.get("pendingHistory"))
        .filter(|p| p.is_object() && !changed_part(report, p))
        .or_else(|| prior.filter(|p| p["reload"] != true && !changed_part(report, p)))
        .cloned()
        .or_else(|| {
            definition(id, feed).map(|mut fresh| {
                // A transient read failure cannot revoke evidence from the same history.
                if let Some(prior) = prior.filter(|p| {
                    !changed_part(report, p)
                        && ["part", "revision", "graphId"]
                            .iter()
                            .all(|key| p[*key] == fresh[*key])
                }) {
                    fresh["executions"] = json!(items(&prior["executions"]));
                    for field in ["startedAt", "endedAt", "delivery"] {
                        if fresh[field].is_null() && !prior[field].is_null() {
                            fresh[field] = prior[field].clone();
                        }
                    }
                    if prior["truncated"] == true {
                        fresh["truncated"] = json!(true);
                    }
                }
                fresh
            })
        })
        .unwrap_or_else(|| json!({"nodes":[], "executions":[], "complete":false}));
    let available = details["graphId"].is_string();
    let unchanged = details["statusCursor"] == report["atCursor"] && details["caughtUp"] == true;
    if available && !unchanged {
        for _ in 0..pages {
            match page(id, &mut details, feed) {
                Some(false) => continue,
                Some(true) => break,
                None => {
                    failed(&mut details, feed);
                    break;
                }
            }
        }
    }
    if !available {
        failed(&mut details, feed);
    }
    retain_until_ready(prior, details, feed)
}

#[cfg(test)]
mod tests;
