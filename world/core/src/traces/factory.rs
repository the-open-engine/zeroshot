use super::records::{array, cut, first, string, truth};
use super::{ledger::read, run_traces::start_ms};
use crate::world::schema::{self, Run};
use crate::{
    feeds::{self, FactorySpec},
    traces::timestamps::parse_ms,
};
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
    cfg: &'a FactorySpec,
    entry: &'a Value,
    claims: Vec<Value>,
    folders: Vec<&'a str>,
    now: i64,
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
        let t = start_ms(run);
        self.claims
            .iter()
            .rev()
            .filter(|c| parse_ms(&c["at"]).is_some_and(|v| v.abs_diff(t) <= 900_000))
            .find_map(|c| {
                lanes
                    .iter()
                    .find(|l| l.checkout.to_str() == c["lane"].as_str())
            })
            .or_else(|| lanes.first())
            .map(|l| l.name.as_str())
    }
    fn claim_meta(&self, tr: &Value, title: &str) -> (Value, Value, Value) {
        let start = tr["startedMs"]
            .as_i64()
            .unwrap_or_default()
            .saturating_sub(300_000);
        let end = tr["endedMs"].as_i64().unwrap_or(self.now);
        let claim = self
            .claims
            .iter()
            .rev()
            .find(|c| parse_ms(&c["at"]).is_some_and(|t| (start..=end).contains(&t)))
            .unwrap_or(&Value::Null);
        let title = claim["title"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(title);
        let cat = claim.as_object().and_then(|r| feeds::category(r, None));
        let folders: Vec<_> = self
            .folders
            .iter()
            .filter(|f| {
                Regex::new(&format!(r"\b{}\b", regex::escape(f))).is_ok_and(|re| re.is_match(title))
            })
            .take(3)
            .collect();
        (json!(title), json!(cat), json!(folders))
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
        self.claim_meta(tr, &title)
    }
    fn item(&self, run: &Value, tr: &Value) -> Value {
        let live = array(&self.entry["lanes"])
            .iter()
            .rev()
            .find(|l| l["run"] == run["runId"]);
        let (title, cat, folders) = self.meta(run, tr, live);
        schema::value(Run {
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
        })
    }
}

pub(super) fn runs(
    entry: &Value,
    cfg: &FactorySpec,
    all: &[Value],
    traces: &Map<String, Value>,
    now: i64,
) -> Vec<Value> {
    if cfg.factory_title.is_empty() {
        return vec![];
    }
    let ctx = Factory {
        cfg,
        entry,
        claims: read(&cfg.claims_file),
        now,
        folders: array(&entry["folders"])
            .iter()
            .filter(|f| truth(&f["name"]))
            .filter_map(|f| f["name"].as_str())
            .collect(),
    };
    let mut out: Vec<_> = all
        .iter()
        .filter(|r| string(&r["title"]).starts_with(&cfg.factory_title))
        .filter_map(|r| Some(ctx.item(r, traces.get(string(&r["runId"]))?)))
        .collect();
    out.sort_by_cached_key(|r| parse_ms(&r["started"]).unwrap_or_default());
    out
}
