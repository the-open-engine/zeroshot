use super::records::{array, copy_run_evidence, cut, first, string, title_owner, truth};
use crate::world::schema::{self, Run};
use crate::{feeds::FactoryBinding, traces::timestamps::parse_ms};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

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
    if let Some(state) = trace.get("state").filter(|v| v.is_string()) {
        return state.clone();
    }
    if trace["ended"].is_null() {
        json!("running")
    } else {
        first(&[&trace["outcome"], &json!("finished")]).clone()
    }
}

fn ledger_match<'a>(run: &Value, tr: &Value, ledger: &'a [Value]) -> Option<&'a Value> {
    let title = run_title(run);
    let cap = ISSUE.captures(&title);
    let issue = cap.as_ref().map(|m| &m[1]);
    let direct = ledger.iter().find(|r| {
        r["runId"] == run["runId"]
            || issue.is_some_and(|n| {
                r["issueNumber"].as_str() == Some(n)
                    || r["issueNumber"]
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
    ledger
        .iter()
        .rev()
        .find(|r| parse_ms(&r["at"]).is_some_and(|t| (start..=end).contains(&t)))
}

struct Factory<'a> {
    cfg: &'a FactoryBinding,
    entry: &'a Value,
    folders: Vec<&'a str>,
}

impl Factory<'_> {
    fn lane(&self, run: &Value) -> Option<&str> {
        if let Some(name) = array(&self.entry["lanes"])
            .iter()
            .find(|l| l["run"] == run["runId"])
            .and_then(|l| l["lane"].as_str())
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

    fn meta(&self, run: &Value, tr: &Value, live: Option<&Value>) -> (Value, Value, Value) {
        let title = run_title(run);
        let fallback = json!(title);
        if let Some(l) = live {
            let j = &l["job"];
            return (
                first(&[&j["title"], &fallback]).clone(),
                first(&[&j["category"], &j["kind"]]).clone(),
                json!(array(&l["diff"]["folders"])),
            );
        }
        if let Some(row) = ledger_match(run, tr, array(&self.entry["ledgerTimeline"])) {
            return (
                first(&[&row["title"], &fallback]).clone(),
                row["category"].clone(),
                json!(array(&row["folders"])),
            );
        }
        (fallback, Value::Null, json!(self.folder_hints(&title)))
    }

    fn item(&self, run: &Value, tr: &Value) -> Value {
        let live = array(&self.entry["lanes"])
            .iter()
            .rev()
            .find(|l| l["run"] == run["runId"]);
        let (title, cat, folders) = self.meta(run, tr, live);
        let mut item = schema::value(Run {
            id: string(&run["runId"]).into(),
            lane: self.lane(run).map(str::to_owned),
            title: Some(run_title(run)),
            job_title: schema::field(&title),
            category: schema::field(&cat),
            started: schema::field(&tr["started"]),
            ended: schema::field(&tr["ended"]),
            state: schema::field(&state(tr)),
            outcome: schema::field(&tr["outcome"]),
            folders: schema::field(&folders),
            steps: schema::field(&tr["steps"]),
            ..Default::default()
        });
        copy_run_evidence(&mut item, run);
        item
    }
}

pub(crate) fn prefix_owner(
    run: &Value,
    entries: &[Value],
    configs: &[FactoryBinding],
) -> Option<usize> {
    title_owner(run, entries, |entry| {
        FactoryBinding::for_entry(configs, entry).is_some_and(|cfg| {
            !cfg.title_prefix.is_empty() && string(&run["title"]).starts_with(&cfg.title_prefix)
        })
    })
}

pub(super) fn runs(
    entry: &Value,
    cfg: &FactoryBinding,
    all: &[&Value],
    traces: &Map<String, Value>,
    _now: i64,
) -> Vec<Value> {
    if cfg.title_prefix.is_empty() {
        return vec![];
    }
    let ctx = Factory {
        cfg,
        entry,
        folders: array(&entry["folders"])
            .iter()
            .filter(|f| truth(&f["name"]))
            .filter_map(|f| f["name"].as_str())
            .collect(),
    };
    let mut out: Vec<_> = all
        .iter()
        .filter_map(|r| Some(ctx.item(r, traces.get(string(&r["runId"]))?)))
        .collect();
    out.sort_by_cached_key(|r| parse_ms(&r["started"]).unwrap_or_default());
    out
}
