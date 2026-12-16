use super::records::{cut, first, string};
use crate::world::schema::{self, Run, Factory as FactoryRecord, Lane, WorkItem};
use crate::{feeds::FactoryBinding, traces::timestamps::parse_ms};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

#[cfg(test)]
mod tests;

#[allow(clippy::expect_used)] // Literal pattern: compiling it cannot fail at runtime.
static LANE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\blane\s+([A-Za-z0-9_-]+)\b").expect("literal regex"));
#[allow(clippy::expect_used)] // Literal pattern: compiling it cannot fail at runtime.
static ISSUE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"#(\d+)\b").expect("literal regex"));

pub(super) fn run_title(run: &Value) -> String {
    run["title"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| cut(string(&run["runId"]), 12))
}

pub(super) fn state(trace: &Value) -> Value {
    if trace["ended"].is_null() {
        json!("running")
    } else {
        first(&[&trace["outcome"], &json!("finished")]).clone()
    }
}

fn ledger_match<'a>(run: &Value, tr: &Value, ledger: &'a [WorkItem]) -> Option<&'a WorkItem> {
    let title = run_title(run);
    let cap = ISSUE.captures(&title);
    let issue = cap.as_ref().map(|m| &m[1]);
    let direct = ledger.iter().find(|r| {
        r.extra.get("runId").unwrap_or(&Value::Null) == &run["runId"]
            || issue.is_some_and(|n| {
                r.extra.get("issueNumber").unwrap_or(&Value::Null).as_str() == Some(n)
                    || r.extra
                        .get("issueNumber")
                        .unwrap_or(&Value::Null)
                        .as_number()
                        .is_some_and(|v| v.to_string() == n)
            })
    });
    if direct.is_some() {
        return direct;
    }
    let end = tr["endedMs"]
        .as_i64()
        .filter(|n| *n != 0)?
        .saturating_add(600_000);
    let start = tr["startedMs"].as_i64()?;
    ledger.iter().rev().find(|r| {
        r.at.as_deref()
            .and_then(|s| parse_ms(&json!(s)))
            .is_some_and(|t| (start..=end).contains(&t))
    })
}

struct Factory<'a> {
    cfg: &'a FactoryBinding,
    entry: &'a FactoryRecord,
    folders: Vec<&'a str>,
}

impl Factory<'_> {
    fn lane(&self, run: &Value) -> Option<&str> {
        if let Some(name) = self
            .entry
            .lanes
            .as_deref()
            .unwrap_or_default()
            .iter()
            .find(|l| l.run.as_ref().and_then(|r| r.as_deref()) == run["runId"].as_str())
            .map(|l| l.lane.as_str())
            .filter(|name| !name.is_empty())
        {
            return Some(name);
        }
        let lanes = &self.cfg.lanes;
        let from_title = LANE
            .captures(string(&run["title"]))
            .and_then(|cap| lanes.iter().find(|l| l.name.eq_ignore_ascii_case(&cap[1])));
        if let Some(lane) = from_title {
            return Some(&lane.name);
        }
        lanes.first().map(|l| l.name.as_str())
    }

    fn folder_hints(&self, title: &str) -> Vec<&str> {
        self.folders
            .iter()
            .copied()
            .filter(|f| {
                Regex::new(&format!(r"\b{}\b", regex::escape(f))).is_ok_and(|re| re.is_match(title))
            })
            .take(3)
            .collect()
    }

    fn meta(
        &self,
        run: &Value,
        tr: &Value,
        live: Option<&Lane>,
    ) -> (String, Option<String>, Option<Vec<String>>) {
        let title = run_title(run);
        if let Some(l) = live {
            let j = l.job.as_ref().and_then(|j| j.as_ref());
            return (
                j.and_then(|j| j.title.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(title),
                j.and_then(|j| {
                    j.category
                        .clone()
                        .filter(|s| !s.is_empty())
                        .or_else(|| j.kind.clone().filter(|s| !s.is_empty()))
                }),
                l.diff
                    .as_ref()
                    .and_then(|d| d.as_ref())
                    .and_then(|d| d.folders.clone()),
            );
        }
        if let Some(row) = ledger_match(
            run,
            tr,
            self.entry.ledger_timeline.as_deref().unwrap_or_default(),
        ) {
            return (
                row.title.clone().filter(|s| !s.is_empty()).unwrap_or(title),
                row.category.clone(),
                Some(
                    row.extra
                        .get("folders")
                        .and_then(schema::field)
                        .unwrap_or_default(),
                ),
            );
        }
        let folders = self
            .folder_hints(&title)
            .into_iter()
            .map(str::to_owned)
            .collect();
        (title, None, Some(folders))
    }

    fn item(&self, run: &Value, tr: &Value) -> Run {
        let live = self
            .entry
            .lanes
            .as_deref()
            .unwrap_or_default()
            .iter()
            .rev()
            .find(|l| l.run.as_ref().and_then(|r| r.as_deref()) == run["runId"].as_str());
        let (title, cat, folders) = self.meta(run, tr, live);
        Run {
            id: string(&run["runId"]).into(),
            lane: self.lane(run).map(str::to_owned),
            title: Some(run_title(run)),
            job_title: Some(title),
            category: cat,
            started: schema::field(&tr["started"]),
            ended: schema::field(&tr["ended"]),
            state: schema::field(&state(tr)),
            outcome: schema::field(&tr["outcome"]),
            folders,
            steps: schema::field(&tr["steps"]),
            ..Default::default()
        }
    }
}

pub(super) fn runs(
    entry: &FactoryRecord,
    cfg: &FactoryBinding,
    all: &[Value],
    traces: &Map<String, Value>,
    _now: i64,
) -> Vec<Run> {
    if cfg.title_prefix.is_empty() {
        return vec![];
    }
    let ctx = Factory {
        cfg,
        entry,
        folders: entry
            .folders
            .iter()
            .flatten()
            .map(|f| f.name.as_str())
            .filter(|s| !s.is_empty())
            .collect(),
    };
    let mut out: Vec<_> = all
        .iter()
        .filter(|r| string(&r["title"]).starts_with(&cfg.title_prefix))
        .filter_map(|r| Some(ctx.item(r, traces.get(string(&r["runId"]))?)))
        .collect();
    out.sort_by_cached_key(|r| {
        r.started
            .as_ref()
            .and_then(|v| v.as_ref())
            .and_then(|v| parse_ms(&json!(v)))
            .unwrap_or_default()
    });
    out
}
