use super::{
    MatchFolderFn, observations as obs,
    routing::{Index, trail},
    sessions,
    values::{array, clean, extend, first, string, truth},
};
use crate::{
    cache_io::iso_ms,
    feeds::FactoryBinding,
    host::{Host, default_host, home_dir},
    repo::match_folder,
    traces::cache,
    traces::timestamps::parse_ms,
};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

/// Sessions kept for replay, newest first: enough for the 30 days the scan reaches back on a busy machine.
pub(super) const TIMELINE_SESSIONS: usize = 1200;

/// What the parsers keep from a transcript. A cached parse from an older version is read again.
const PARSED: u32 = 4;

pub(super) struct SessionCache {
    path: PathBuf,
    rows: Arc<Map<String, Value>>,
    dirty: Map<String, Value>,
}

impl SessionCache {
    fn open(dir: &Path) -> Self {
        let path = dir.join("agent-sessions.json");
        Self {
            rows: cache::read(&path),
            path,
            dirty: Map::new(),
        }
    }
    pub fn parse(
        &mut self,
        p: &Path,
        format: crate::agents::harnesses::Format,
        parser: impl FnOnce(&Path) -> Option<Value>,
    ) -> Option<Value> {
        let metadata = p.metadata().ok()?;
        let size = metadata.len();
        if size == 0 || size > 16 * 1024 * 1024 {
            return None;
        }
        let sig = json!([
            metadata
                .modified()
                .ok()?
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_secs(),
            size,
            PARSED,
            format
        ]);
        let key = p.to_str()?;
        if let Some(hit) = self
            .dirty
            .get(key)
            .or_else(|| self.rows.get(key))
            .filter(|r| r["_sig"] == sig)
        {
            return hit.get("data").filter(|r| r.is_object()).cloned();
        }
        let data = parser(p);
        let hit = json!({"_sig":sig,"data":data});
        self.dirty.insert(key.into(), hit);
        data
    }
    /// Parsed contents are cached independently of descriptor identity and layout.
    pub fn parse_session(
        &mut self,
        location: &super::harnesses::LocatedTranscript,
        format: super::harnesses::Format,
        parser: impl FnOnce(&Path) -> Option<Value>,
    ) -> Option<Value> {
        let mut row = self.parse(&location.path, format, parser)?;
        let session = row["_sessionId"].as_str().or(location.session.as_deref())?;
        row["id"] = json!(format!("{}:{session}", format.as_str()));
        Some(row)
    }

    fn save(self) {
        cache::merge(&self.path, self.dirty);
    }
}

pub struct HistoryOptions<'a> {
    pub home: &'a Path,
    pub config_dir: &'a Path,
    pub cache_dir: &'a Path,
    pub now: f64,
    pub record_observations: bool,
    pub match_folder: MatchFolderFn<'a>,
}

fn collect(
    entries: &[Value],
    configs: &[FactoryBinding],
    opts: &HistoryOptions<'_>,
    all_projects: bool,
) -> Vec<Value> {
    let cutoff = opts.now - 30.0 * 86400.0;
    let mut cache = SessionCache::open(opts.cache_dir);
    let registry = crate::agents::harnesses::registry(opts.config_dir);
    let mut out = Vec::new();
    for d in &registry.tools {
        let rows = sessions::collect(
            d,
            opts.home,
            cutoff,
            &mut cache,
            (entries, configs, all_projects),
        );
        out.extend(rows.into_iter().map(|mut row| {
            if let Some(id) = row["id"]
                .as_str()
                .and_then(|id| id.split_once(':').map(|(_, s)| s.to_owned()))
            {
                row["id"] = json!(format!("{}:{id}", d.id));
            }
            d.decorate(&mut row);
            row
        }));
    }
    out.extend(obs::read(opts.cache_dir, (cutoff * 1000.0) as i64));
    cache.save();
    out.retain(|row| {
        row["endedMs"]
            .as_i64()
            .is_some_and(|end| end >= (cutoff * 1000.0) as i64 && end <= (opts.now * 1000.0) as i64)
    });
    out
}

fn route(s: Value, index: &Index, entries: &[Value], matcher: MatchFolderFn<'_>) -> Option<Value> {
    let route = index.resolve(&s);
    let entry = index
        .entries
        .get(route.target.as_ref()?)
        .and_then(|&at| entries.get(at))
        .unwrap_or(&Value::Null);
    let mut out = clean(&s);
    if !out["title"].is_string() {
        out["title"] = json!("Coding agent");
    }
    extend(&mut out, route.metadata(entry, &s));
    if let Some(root) = out["checkoutRoot"].as_str() {
        let folders: Vec<_> = array(&entry["folders"])
            .iter()
            .filter_map(|f| f["name"].as_str())
            .collect();
        let work = trail::work_trail(&s["_trail"], root, &folders);
        if !work.is_empty() {
            out["workTrail"] = json!(work)
        }
    }
    let folder = if truth(&s["folder"]) {
        s["folder"].clone()
    } else {
        let mut paths = array(&s["_paths"])
            .iter()
            .map(|p| json!({"text":p}))
            .collect::<Vec<_>>();
        json!(route.folders(&mut paths, entry, matcher))
    };
    let map = out.as_object_mut()?;
    let start = map.remove("startedMs").and_then(|v| v.as_i64());
    let end = map.remove("endedMs").and_then(|v| v.as_i64());
    extend(
        &mut out,
        json!({
            "folder": folder,
            "startedAt": iso_ms(start),
            "endedAt": iso_ms(end),
            "live": false,
            "state": "idle",
            "recent": [],
        }),
    );
    Some(out)
}

fn live(rows: &mut Map<String, Value>, agent: &Value, now: i64) {
    let id = string(&agent["id"]);
    if id.is_empty() {
        return;
    }
    let base = rows.entry(id).or_insert_with(|| json!({}));
    let start = parse_ms(first(&[&agent["startedAt"], &base["startedAt"]]))
        .filter(|t| *t != 0)
        .unwrap_or(now);
    let mut spans = array(&base["spans"]).to_vec();
    if agent["state"] == "working" {
        if let Some(last) = spans.last_mut().filter(|s| {
            s[1].as_i64()
                .is_some_and(|end| now.saturating_sub(end) <= obs::GAP)
        }) {
            *last = json!([last[0], now])
        } else {
            spans.push(json!([start.max(now - obs::MIN), now]))
        }
    }
    extend(base, agent.clone());
    extend(
        base,
        json!({
            "startedAt": iso_ms(Some(start)),
            "endedAt": null,
            "live": true,
            "spans": spans,
        }),
    );
}

pub fn history_with(
    entries: &[Value],
    configs: &[FactoryBinding],
    live_agents: &[Value],
    opts: HistoryOptions<'_>,
) -> Vec<Value> {
    if opts.record_observations {
        obs::record_live_observations(live_agents, opts.cache_dir, opts.now)
    }
    let raw = collect(entries, configs, &opts, false);
    finish_history(
        raw,
        entries,
        configs,
        live_agents,
        (opts.now, opts.match_folder),
    )
}

fn finish_history(
    raw: Vec<Value>,
    entries: &[Value],
    configs: &[FactoryBinding],
    live_agents: &[Value],
    (now, match_folder): (f64, MatchFolderFn<'_>),
) -> Vec<Value> {
    let index = Index::build(entries, configs);
    let mut rows = Map::new();
    for row in raw
        .into_iter()
        .filter_map(|s| route(s, &index, entries, match_folder))
    {
        let id = string(&row["id"]).to_owned();
        let (mut kept, other) = match rows.remove(&id) {
            Some(prev) if array(&prev["spans"]).len() > array(&row["spans"]).len() => (prev, row),
            prev => (row, prev.unwrap_or_default()),
        };
        // A transcript and live observations of one agent: the record kept takes where the other worked if it has not.
        for key in ["fileTrail", "workTrail", "harnessStyleTrail"] {
            if array(&kept[key]).is_empty() && !array(&other[key]).is_empty() {
                kept[key] = other[key].clone()
            }
        }
        rows.insert(id, kept);
    }
    let now = (now * 1000.0) as i64;
    for a in live_agents {
        live(&mut rows, a, now)
    }
    obs::join_sessions(&mut rows);
    let mut out: Vec<_> = rows.into_iter().map(|(_, v)| v).collect();
    out.sort_by_cached_key(|v| {
        std::cmp::Reverse(
            parse_ms(first(&[&v["endedAt"], &v["lastActive"], &v["startedAt"]]))
                .filter(|t| *t != 0)
                .unwrap_or(now),
        )
    });
    out.truncate(TIMELINE_SESSIONS);
    out
}

pub fn external_agent_timeline(
    entries: &[Value],
    configs: &[FactoryBinding],
    live_agents: &[Value],
    config_dir: &Path,
) -> Vec<Value> {
    history_with(
        entries,
        configs,
        live_agents,
        HistoryOptions {
            home: &home_dir(),
            config_dir,
            cache_dir: &cache::directory(),
            now: default_host().time(),
            record_observations: true,
            match_folder: &match_folder,
        },
    )
}

/// Retain the raw session scan while districts hydrate, then route it exactly once.
#[derive(Default)]
pub(crate) struct AgentHistory(Vec<Value>);

impl AgentHistory {
    pub(crate) fn from_raw(rows: Vec<Value>) -> Self {
        Self(rows)
    }
    pub(super) fn into_raw(self) -> Vec<Value> {
        self.0
    }
    /// Keep per-target recency independent of the bounded replay timeline.
    pub(crate) fn index_activity(&self, entries: &mut [Value], configs: &[FactoryBinding]) {
        let index = Index::build(entries, configs);
        let mut latest = std::collections::HashMap::<String, i64>::new();
        for session in &self.0 {
            if let Some(target) = index.resolve(session).target
                && let Some(ended) = session["endedMs"].as_i64()
            {
                latest
                    .entry(target)
                    .and_modify(|at| *at = (*at).max(ended))
                    .or_insert(ended);
            }
        }
        for entry in entries {
            if let Some(at) = latest.get(string(&entry["factory"])) {
                entry["lastAgentActivityAt"] = json!(iso_ms(Some(*at)));
            }
        }
    }

    pub(crate) fn load(
        entries: &[Value],
        configs: &[FactoryBinding],
        unlisted: bool,
        config_dir: &Path,
    ) -> Self {
        Self(collect(
            entries,
            configs,
            &HistoryOptions {
                home: &home_dir(),
                config_dir,
                cache_dir: &cache::directory(),
                now: default_host().time(),
                record_observations: false,
                match_folder: &match_folder,
            },
            unlisted,
        ))
    }

    pub(crate) fn promote(
        &self,
        entries: &mut Vec<Value>,
        configs: &[FactoryBinding],
        ensure: super::EnsureRepoFn<'_>,
    ) {
        super::routing::promote_history(&self.0, entries, configs, ensure);
    }

    pub(crate) fn finish(self, entries: &[Value], configs: &[FactoryBinding]) -> Vec<Value> {
        finish_history(
            self.0,
            entries,
            configs,
            &[],
            (default_host().time(), &match_folder),
        )
    }
}
