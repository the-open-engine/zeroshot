//! Read-only run providers. Embedders supply native readers; standalone launchers opt into CLI reads.
use crate::{
    error::{Result, WorldError},
    host::{Host, SystemHost, run_strings},
};
use super::{Listing, RunTarget, run_discovery, zeroshot_logs};
use serde_json::Value;
use std::sync::Arc;
use time::OffsetDateTime;

/// Maximum timestamped activity observations retained for one supplied run.
pub const MAX_OBSERVATIONS_PER_RUN: usize = 256;

pub trait RunFeed: Send + Sync {
    /// Stable source namespace, also used to isolate retained evidence.
    fn source(&self) -> &str;
    fn public_id(&self, id: &str) -> String {
        public_run_id(self.source(), id)
    }
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }
    fn list(&self) -> Listing;
    fn details(&self, report: &Value, prior: Option<&Value>) -> Value {
        super::run_details::read_with_feed(report, prior, self, 32)
    }
    fn activity(&self, report: &Value) -> Value {
        super::zeroshot_logs::activity_from_report(report, self)
    }
    fn status(&self, id: &str) -> Result<Value>;
    fn definition(&self, id: &str) -> Result<Value>;
    fn history(&self, id: &str, after: Option<&str>) -> Result<Value>;
    fn logs(&self, id: &str, cursor: &str) -> Result<Vec<Value>>;
    fn checkpoints(&self, id: &str) -> Result<Value>;
}

pub(crate) fn public_run_id(source: &str, id: &str) -> String {
    if source == "local" {
        return id.to_owned();
    }
    use sha2::{Digest, Sha256};
    format!("run:{:x}:{id}", Sha256::digest(source.as_bytes()))
}

type CliLogTail = Arc<parking_lot::Mutex<Vec<Value>>>;

/// Explicit subprocess adapter. No assembly code constructs one implicitly.
pub struct CliRunFeed {
    host: Arc<dyn Host>,
    target: RunTarget,
    logs: parking_lot::Mutex<std::collections::BTreeMap<String, CliLogTail>>,
}

impl Default for CliRunFeed {
    fn default() -> Self {
        Self::new(Arc::new(SystemHost::default()), RunTarget::Local)
    }
}

impl CliRunFeed {
    pub fn new(host: Arc<dyn Host>, target: RunTarget) -> Self {
        Self {
            host,
            target,
            logs: Default::default(),
        }
    }
}

/// Borrowed adapter for existing standalone read helpers and their fixtures.
pub(crate) struct HostRunFeed<'a>(pub &'a dyn Host);

fn required(value: Option<Value>) -> Result<Value> {
    value.ok_or_else(|| WorldError::External("run read unavailable".into()))
}

impl RunFeed for HostRunFeed<'_> {
    fn source(&self) -> &str {
        "local"
    }
    fn now(&self) -> OffsetDateTime {
        self.0.now()
    }
    fn list(&self) -> Listing {
        run_discovery::discover(self.0, 60)
    }
    fn status(&self, id: &str) -> Result<Value> {
        required(zeroshot_logs::run_status(id, 60, self.0))
    }
    fn definition(&self, id: &str) -> Result<Value> {
        required(zeroshot_logs::query(
            self.0,
            &["zeroshot", "history", id, "--definition"],
            1,
        ))
    }
    fn history(&self, id: &str, after: Option<&str>) -> Result<Value> {
        let mut args = vec!["zeroshot", "history", id];
        if let Some(after) = after {
            args.extend(["--after", after]);
        }
        required(zeroshot_logs::query(self.0, &args, 1))
    }
    fn logs(&self, id: &str, _cursor: &str) -> Result<Vec<Value>> {
        let mut rows = zeroshot_logs::logs_after(id, None, self.0)
            .map_err(|error| WorldError::External(error.message))?;
        rows.drain(..rows.len().saturating_sub(60));
        Ok(rows)
    }
    fn checkpoints(&self, id: &str) -> Result<Value> {
        let done = self.0.run(
            &run_strings(&["zeroshot", "checkpoints", id]),
            None,
            10,
            None,
        );
        required(
            done.ok()
                .then(|| serde_json::from_str(&done.out).ok())
                .flatten(),
        )
    }
}

impl RunFeed for CliRunFeed {
    fn source(&self) -> &str {
        match &self.target {
            RunTarget::Local => "local",
            RunTarget::Named(name) => name,
        }
    }
    fn now(&self) -> OffsetDateTime {
        self.host.now()
    }
    fn list(&self) -> Listing {
        HostRunFeed(&self.target.on(self.host.as_ref())).list()
    }
    fn status(&self, id: &str) -> Result<Value> {
        HostRunFeed(&self.target.on(self.host.as_ref())).status(id)
    }
    fn definition(&self, id: &str) -> Result<Value> {
        HostRunFeed(&self.target.on(self.host.as_ref())).definition(id)
    }
    fn history(&self, id: &str, after: Option<&str>) -> Result<Value> {
        HostRunFeed(&self.target.on(self.host.as_ref())).history(id, after)
    }
    fn logs(&self, id: &str, _cursor: &str) -> Result<Vec<Value>> {
        let tail = self.logs.lock().entry(id.to_owned()).or_default().clone();
        let mut tail = tail.lock();
        let after = tail.last().and_then(|row| row["cursor"].as_str());
        let rows = zeroshot_logs::logs_after(id, after, &self.target.on(self.host.as_ref()))
            .map_err(|error| {
                if error.reset {
                    tail.clear();
                }
                WorldError::External(error.message)
            })?;
        tail.extend(rows.into_iter().filter(|row| row["record"].is_object()));
        let excess = tail.len().saturating_sub(60);
        tail.drain(..excess);
        Ok(tail.clone())
    }
    fn checkpoints(&self, id: &str) -> Result<Value> {
        HostRunFeed(&self.target.on(self.host.as_ref())).checkpoints(id)
    }
}

/// One provider's contribution. A label is never used to join source namespaces.
#[derive(Clone, Debug)]
pub struct RunContribution {
    pub source: String,
    pub id: String,
    pub record: Value,
}

#[derive(Clone, Default)]
pub struct RunFeedSet {
    feeds: Vec<Arc<dyn RunFeed>>,
    retained: Arc<parking_lot::Mutex<std::collections::BTreeMap<(String, String), Value>>>,
    local_ids: Arc<parking_lot::Mutex<std::collections::BTreeSet<String>>>,
    supplied_ids: Arc<parking_lot::Mutex<std::collections::BTreeMap<String, SourceRunIds>>>,
}

#[derive(Default)]
struct SourceRunIds {
    supplied: std::collections::BTreeSet<String>,
    factories: Vec<FactoryRunIds>,
}

#[derive(Default)]
struct FactoryRunIds {
    name: String,
    repo_id: Option<String>,
    aliases: std::collections::BTreeSet<String>,
    run_ids: std::collections::BTreeSet<String>,
    local: std::collections::BTreeSet<String>,
    hosted: std::collections::BTreeSet<String>,
    references: std::collections::BTreeSet<String>,
}

impl FactoryRunIds {
    fn from_entry(entry: &super::FactoryFeedEntry) -> Self {
        let binding = entry.binding();
        let aliases = [
            binding
                .repository_root(entry)
                .as_deref()
                .and_then(crate::repo::git_tools::repository_id),
            entry
                .web_url
                .as_deref()
                .and_then(crate::repo::git_tools::remote_id),
            binding.repo_id,
        ]
        .into_iter()
        .flatten()
        .collect();
        Self {
            name: entry.name.clone(),
            repo_id: entry.repo_id.clone(),
            aliases,
            run_ids: factory_references(entry)
                .map(|run| &run.id)
                .chain(
                    entry
                        .lanes
                        .iter()
                        .filter_map(|lane| lane.run.as_ref().and_then(Option::as_ref)),
                )
                .filter(|id| !id.is_empty())
                .cloned()
                .collect(),
            ..Self::default()
        }
    }

    fn compatible(&self, entry: &Self) -> bool {
        entry
            .repo_id
            .as_ref()
            .is_none_or(|id| self.repo_id.as_ref().is_none_or(|known| known == id))
            && (entry.aliases.is_empty()
                || self.aliases.is_empty()
                || !self.aliases.is_disjoint(&entry.aliases))
    }

    fn candidates(factories: &[Self], entry: &Self) -> Vec<usize> {
        let mut matching: Vec<_> = factories
            .iter()
            .enumerate()
            .filter(|(_, known)| {
                known.compatible(entry) && !known.run_ids.is_disjoint(&entry.run_ids)
            })
            .map(|(index, _)| index)
            .collect();
        let named = matching.iter().any(|&i| factories[i].name == entry.name);
        matching.retain(|&i| !named || factories[i].name == entry.name);
        matching
    }

    // Keep unambiguous run ownership when factories regroup their references.
    fn provenance(factories: &[Self], entry: &Self) -> Self {
        let mut retained = Self::default();
        for id in &entry.run_ids {
            let mut matching = factories.iter().filter(|known| known.compatible(entry));
            let local = matching.clone().any(|known| known.local.contains(id));
            let hosted = matching.any(|known| known.hosted.contains(id));
            if local && !hosted {
                retained.local.insert(id.clone());
            }
            if hosted && !local {
                retained.hosted.insert(id.clone());
            }
        }
        retained
    }

    // Match the complete snapshot before updating any retained ownership.
    fn associate(factories: &mut Vec<Self>, current: &[Self]) -> Vec<Option<usize>> {
        let mut candidates: Vec<_> = current
            .iter()
            .map(|entry| Self::candidates(factories, entry))
            .collect();
        let new: Vec<_> = candidates.iter().map(Vec::is_empty).collect();
        let mut matched = vec![None; current.len()];
        loop {
            let unique: Vec<_> = candidates
                .iter()
                .enumerate()
                .filter_map(|(i, choices)| {
                    let [index] = choices.as_slice() else {
                        return None;
                    };
                    (candidates
                        .iter()
                        .filter(|other| other.len() == 1 && other[0] == *index)
                        .count()
                        == 1)
                        .then_some((i, *index))
                })
                .collect();
            if unique.is_empty() {
                break;
            }
            for (i, index) in unique {
                matched[i] = Some(index);
                for choices in &mut candidates {
                    choices.retain(|&candidate| candidate != index);
                }
            }
        }
        for (i, entry) in current.iter().enumerate() {
            if new[i] && !entry.run_ids.is_empty() {
                matched[i] = Some(factories.len());
                factories.push(Self::default());
            }
            if let Some(index) = matched[i] {
                let known = &mut factories[index];
                known.name = entry.name.clone();
                known.aliases.extend(entry.aliases.iter().cloned());
                known.run_ids.extend(entry.run_ids.iter().cloned());
                if entry.repo_id.is_some() {
                    known.repo_id = entry.repo_id.clone();
                }
            }
        }
        matched
    }
}

pub(crate) fn factory_references(
    entry: &super::FactoryFeedEntry,
) -> impl Iterator<Item = &crate::world::schema::Run> {
    entry.run_timeline.iter().chain(
        entry
            .operations
            .iter()
            .flat_map(|operations| &operations.workflows)
            .flat_map(|workflow| &workflow.jobs)
            .flat_map(|job| job.runs.iter().flatten()),
    )
}

pub(crate) type RunListings = Vec<(Arc<dyn RunFeed>, Listing)>;

pub(crate) struct RunRead {
    pub contributions: Vec<RunContribution>,
    pub diagnostics: Vec<(String, String)>,
    pub discovery: Option<Value>,
}

impl RunFeedSet {
    pub fn new(feeds: Vec<Arc<dyn RunFeed>>) -> Self {
        Self {
            feeds,
            ..Self::default()
        }
    }
    pub fn is_empty(&self) -> bool {
        self.feeds.is_empty()
    }
    pub(crate) fn local(&self) -> Option<&dyn RunFeed> {
        self.feeds
            .iter()
            .find(|f| f.source() == "local")
            .map(AsRef::as_ref)
    }
    pub(crate) fn cache_keys(&self) -> Vec<String> {
        self.feeds.iter().map(|f| f.source().to_owned()).collect()
    }

    pub(crate) fn remember_local(&self, runs: &[Value]) {
        self.local_ids.lock().extend(
            runs.iter()
                .filter_map(|run| run["runId"].as_str())
                .filter(|id| !id.is_empty())
                .map(str::to_owned),
        );
    }

    pub(crate) fn list(&self, configured: bool) -> RunListings {
        self.feeds
            .iter()
            .filter(|_| configured)
            .map(|feed| {
                let listing = feed.list();
                if feed.source() == "local" {
                    self.remember_local(listing.runs.as_deref().unwrap_or_default());
                }
                (feed.clone(), listing)
            })
            .collect()
    }

    /// Preserve supplied identities, while resolving tentative references against local bindings.
    pub(crate) fn supplied_public_ids(
        &self,
        source: &str,
        runs: &[Value],
        factories: &[super::FactoryFeedEntry],
    ) -> Vec<std::collections::BTreeMap<String, String>> {
        let local = self.local_ids.lock();
        let mut supplied = self.supplied_ids.lock();
        let ids = supplied.entry(source.to_owned()).or_default();
        ids.supplied.extend(
            runs.iter()
                .filter_map(|run| run["runId"].as_str())
                .filter(|id| !id.is_empty())
                .map(str::to_owned),
        );
        let bindings: Vec<_> = factories.iter().map(FactoryRunIds::from_entry).collect();
        let provenance: Vec<_> = bindings
            .iter()
            .map(|entry| FactoryRunIds::provenance(&ids.factories, entry))
            .collect();
        let associations = FactoryRunIds::associate(&mut ids.factories, &bindings);
        factories
            .iter()
            .zip(associations)
            .zip(provenance)
            .map(|((entry, association), inherited)| {
                let mut unassigned = inherited;
                let references = association.map(|index| &mut ids.factories[index]);
                let identified = references.is_some();
                let references = references.unwrap_or(&mut unassigned);
                for run in factory_references(entry).filter(|run| !run.id.is_empty()) {
                    references.references.insert(run.id.clone());
                    if let Some(source) = run
                        .extra
                        .get("origin")
                        .and_then(|origin| origin["source"].as_str())
                    {
                        if source == "local" {
                            references.local.insert(run.id.clone());
                            references.hosted.remove(&run.id);
                        } else {
                            references.hosted.insert(run.id.clone());
                            references.local.remove(&run.id);
                        }
                    }
                }
                // A sibling factory's hosted reference cannot revoke this local binding.
                // Retain proven provenance when a partial payload omits the reference.
                references.local.extend(
                    entry
                        .lanes
                        .iter()
                        .filter(|lane| {
                            lane.checkout
                                .as_deref()
                                .is_some_and(|path| !path.is_empty())
                        })
                        .filter_map(|lane| lane.run.as_ref().and_then(Option::as_ref))
                        .filter(|id| {
                            identified
                                && local.contains(*id)
                                && !ids.supplied.contains(*id)
                                && !references.hosted.contains(*id)
                        })
                        .cloned(),
                );
                factory_references(entry)
                    .map(|run| &run.id)
                    .chain(
                        entry
                            .lanes
                            .iter()
                            .filter_map(|lane| lane.run.as_ref().and_then(Option::as_ref)),
                    )
                    .filter(|id| {
                        !references.local.contains(*id)
                            && (!identified
                                || ids.supplied.contains(*id)
                                || references.references.contains(*id))
                    })
                    .map(|id| (id.clone(), public_run_id(source, id)))
                    .collect()
            })
            .collect()
    }

    pub(crate) fn read(
        &self,
        supplied: Vec<RunContribution>,
        mut listings: RunListings,
        include: &dyn Fn(&Value) -> bool,
    ) -> RunRead {
        let mut out = RunRead {
            contributions: vec![],
            diagnostics: vec![],
            discovery: None,
        };
        let mut retained = self.retained.lock();
        let mut groups: std::collections::BTreeMap<String, Vec<Value>> = Default::default();
        for mut run in supplied {
            if !run.id.is_empty() && run.record.is_object() {
                run.record["runId"] = serde_json::json!(run.id);
            }
            groups.entry(run.source).or_default().push(run.record);
        }
        for (source, runs) in groups {
            let feed: Arc<dyn RunFeed> = Arc::new(SnapshotRunFeed { source, runs });
            let listing = feed.list();
            listings.push((feed, listing));
        }
        let mut all_seen = std::collections::BTreeSet::new();
        for (feed, listing) in listings {
            let health = super::run_discovery::health(listing.outcome, feed.now());
            if out.discovery.is_none()
                || health.state != crate::world::schema::RunDiscoveryState::Ready
            {
                out.discovery = Some(crate::world::schema::value(health));
            }
            let Some(runs) = listing.runs else {
                out.diagnostics
                    .push((feed.source().into(), "run listing unavailable".into()));
                continue;
            };
            let mut jobs = Vec::new();
            let mut seen = std::collections::BTreeSet::new();
            for run in runs {
                let Some(id) = run["runId"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
                else {
                    out.diagnostics
                        .push((feed.source().into(), "malformed run record".into()));
                    continue;
                };
                if !seen.insert(id.clone()) {
                    continue;
                }
                let mut public = run.clone();
                public["runId"] = serde_json::json!(feed.public_id(&id));
                if !include(&public) {
                    continue;
                }
                let key = (feed.source().to_owned(), id.clone());
                if all_seen.insert(key.clone()) {
                    jobs.push((id, run, retained.get(&key).cloned()));
                }
            }
            let workers = jobs.len().min(8);
            let queue = parking_lot::Mutex::new(jobs.into_iter().enumerate());
            let mut results: Vec<_> = std::thread::scope(|scope| {
                let handles: Vec<_> = (0..workers)
                    .map(|_| {
                        scope.spawn(|| {
                            let mut rows = Vec::new();
                            loop {
                                let Some((index, (id, run, prior))) = queue.lock().next() else {
                                    break;
                                };
                                let (run, diagnostics) =
                                    read_run(feed.as_ref(), run, prior.as_ref());
                                rows.push((index, id, run, diagnostics));
                            }
                            rows
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .filter_map(|handle| handle.join().ok())
                    .flatten()
                    .collect()
            });
            results.sort_by_key(|row| row.0);
            for (_, id, run, diagnostics) in results {
                out.diagnostics.extend(
                    diagnostics
                        .into_iter()
                        .map(|message| (feed.source().into(), message)),
                );
                let Some(mut run) = run else {
                    continue;
                };
                retained.insert((feed.source().into(), id.clone()), run.clone());
                run["runId"] = serde_json::json!(feed.public_id(&id));
                if let Some(parent) = run["parentRunId"].as_str() {
                    run["parentRunId"] = serde_json::json!(feed.public_id(parent));
                }
                out.contributions.push(RunContribution {
                    source: feed.source().into(),
                    id,
                    record: run,
                });
            }
        }
        out
    }
}

fn read_run(
    feed: &dyn RunFeed,
    mut run: Value,
    prior: Option<&Value>,
) -> (Option<Value>, Vec<String>) {
    let id = run["runId"].as_str().unwrap_or_default().to_owned();
    let mut diagnostics = Vec::new();
    match feed.status(&id) {
        Ok(mut report) if report.is_object() => {
            report["runId"] = serde_json::json!(id);
            let details = feed.details(&report, prior.and_then(|run| run.get("runDetails")));
            if details["unavailable"] == true {
                diagnostics.push(format!("history unavailable for run {id}"));
            }
            if let (Some(row), Some(status)) = (run.as_object_mut(), report.as_object()) {
                row.extend(status.clone());
            }
            let activity = if crate::host::phase(&report) == Some("finished") {
                Value::Null
            } else {
                feed.activity(&report)
            };
            if let Some(diagnostic) = activity["logDiagnostic"].as_str() {
                diagnostics.push(format!("logs unavailable for run {id}: {diagnostic}"));
            }
            if let (Some(row), Some(activity)) = (run.as_object_mut(), activity.as_object()) {
                row.extend(activity.clone());
            }
            run["runDetails"] = details;
        }
        _ => {
            diagnostics.push(format!("status unavailable for run {id}"));
            if let Some(prior) = prior {
                run["runDetails"] = prior["runDetails"].clone();
            }
            if !run["runDetails"].is_object() {
                run["runDetails"] =
                    serde_json::json!({"nodes":[],"executions":[],"complete":false});
            }
            run["runDetails"]["unavailable"] = serde_json::json!(true);
            run["runDetails"]["complete"] = serde_json::json!(false);
        }
    }
    if let Some(prior) = prior {
        for field in ["parentRunId", "parent"] {
            if run[field].is_null() && !prior[field].is_null() {
                run[field] = prior[field].clone();
            }
        }
    }
    run["origin"] = serde_json::json!({"source":feed.source(), "id":id});
    project_evidence(&mut run);
    if serde_json::from_value::<crate::world::schema::Expedition>(run.clone()).is_err() {
        diagnostics.push(format!("malformed run record {id}"));
        return (None, diagnostics);
    }
    (Some(run), diagnostics)
}

/// Exact intervals require both ends. An absent start or end remains unknown.
fn project_evidence(run: &mut Value) {
    // Retained feedback cannot finish work that the current reader says is still live.
    if run["runDetails"]["unavailable"] == true
        && let Some(phase) = crate::host::phase(run).or_else(|| {
            run["state"]
                .as_str()
                .filter(|phase| crate::host::ACTIVE_PHASES.contains(phase))
        })
        && phase != "finished"
    {
        run["runDetails"]["phase"] = serde_json::json!(phase);
        for field in ["result", "endedAt"] {
            run["runDetails"][field] = Value::Null;
        }
        for field in ["outcome", "ended", "endedMs", "endedAt", "finished"] {
            run[field] = Value::Null;
        }
        if run["status"].is_object() {
            run["status"]["terminalResult"] = Value::Null;
        }
    }
    let details = run["runDetails"].clone();
    // Compatible merged history can finish after the listing or summary was read.
    let finished = details["phase"] == "finished";
    if (finished || run.pointer("/status/phase").is_none_or(Value::is_null))
        && details["phase"].is_string()
    {
        if !run["status"].is_object() {
            run["status"] = serde_json::json!({});
        }
        run["status"]["phase"] = details["phase"].clone();
    }
    if run["status"].is_object()
        && (finished || run["status"]["terminalResult"].is_null())
        && details["result"].is_object()
    {
        run["status"]["terminalResult"] = details["result"].clone();
    }
    let steps: Vec<_> = super::items(&details["executions"])
        .iter()
        .map(|row| serde_json::json!([row["node"], row["startedAt"], row["endedAt"]]))
        .collect();
    if !steps.is_empty() || run["steps"].is_null() {
        run["steps"] = serde_json::json!(steps);
    }
    if let Some(at) = details["startedAt"].as_i64() {
        run["startedMs"] = serde_json::json!(at);
        run["started"] = serde_json::json!(crate::cache_io::iso_ms(Some(at)));
    }
    if let Some(at) = details["endedAt"].as_i64() {
        run["endedMs"] = serde_json::json!(at);
        run["ended"] = serde_json::json!(crate::cache_io::iso_ms(Some(at)));
    }
    if let Some(phase) = run.pointer("/status/phase").and_then(Value::as_str) {
        run["state"] = serde_json::json!(if phase == "finished" {
            run.pointer("/status/terminalResult/status")
                .and_then(Value::as_str)
                .unwrap_or("finished")
        } else {
            phase
        });
    }
    if !details["result"]["status"].is_null() {
        run["outcome"] = details["result"]["status"].clone();
    }
}

/// Self-contained hosted/file contributions never fall back to a local reader.
struct SnapshotRunFeed {
    source: String,
    runs: Vec<Value>,
}

fn supplied_details(report: &Value) -> Value {
    let mut details = report["runDetails"].clone();
    let state = report["state"].as_str();
    let phase = if matches!(state, Some("failed" | "succeeded" | "finished")) {
        Some("finished")
    } else {
        crate::host::phase(report)
            .or_else(|| state.filter(|state| crate::host::ACTIVE_PHASES.contains(state)))
    };
    if details.is_null()
        && (phase == Some("finished")
            || report["currentPartId"].is_string()
            || report["historyRevision"].is_string())
    {
        details = serde_json::json!({"nodes":[],"executions":[],"complete":false});
    }
    if details.is_object() {
        for (field, alias) in [("part", "currentPartId"), ("revision", "historyRevision")] {
            if details[field].is_null() && !report[alias].is_null() {
                details[field] = report[alias].clone();
            }
        }
        if details["phase"].is_null()
            && let Some(phase) = phase
        {
            details["phase"] = serde_json::json!(phase);
        }
        if details["phase"] == "finished" && details["result"].is_null() {
            if report["status"]["terminalResult"].is_object() {
                details["result"] = report["status"]["terminalResult"].clone();
            } else if let Some(outcome) = report["outcome"]
                .as_str()
                .or_else(|| state.filter(|state| matches!(*state, "failed" | "succeeded")))
            {
                details["result"] = serde_json::json!({"status":outcome});
            }
        }
    }
    details
}

fn compatible_history(current: &Value, prior: &Value) -> bool {
    ["part", "revision"].iter().all(|field| {
        current
            .get(field)
            .is_none_or(|value| value == &prior[field])
    })
}

impl RunFeed for SnapshotRunFeed {
    fn source(&self) -> &str {
        &self.source
    }
    fn list(&self) -> Listing {
        Listing {
            runs: Some(self.runs.clone()),
            outcome: super::DiscoveryOutcome::Ready,
        }
    }
    fn status(&self, id: &str) -> Result<Value> {
        let mut rows = self.runs.iter().filter(|run| run["runId"] == id);
        let mut report = required(rows.next().cloned())?;
        // Normalize report-level markers before this contribution becomes prior evidence.
        report["runDetails"] = supplied_details(&report);
        for row in rows {
            // Summaries and inline records can contribute different intervals in one poll.
            let current = supplied_details(row);
            if current.is_object()
                || row.get("currentPartId").is_some()
                || row.get("historyRevision").is_some()
            {
                if !compatible_history(&current, &report["runDetails"]) {
                    // Reject projections of the old history along with its canonical evidence.
                    // Nulls also overwrite stale fields from the listing in read_run.
                    for field in [
                        "status",
                        "state",
                        "outcome",
                        "started",
                        "startedMs",
                        "ended",
                        "endedMs",
                        "finished",
                        "steps",
                        "stepSpans",
                        "step",
                        "stepStarted",
                        "executions",
                        "active",
                        "recent",
                        "logDiagnostic",
                        "currentPartId",
                        "historyRevision",
                    ] {
                        report[field] = Value::Null;
                    }
                }
                report["runDetails"] = self.details(row, report.get("runDetails"));
            }
            if let (Some(report), Some(row)) = (report.as_object_mut(), row.as_object()) {
                for (key, value) in row {
                    // Activity is a current projection; explicit later values replace it.
                    if matches!(
                        key.as_str(),
                        "step"
                            | "stepStarted"
                            | "executions"
                            | "active"
                            | "recent"
                            | "logDiagnostic"
                    ) || (!value.is_null() && report.get(key).is_none_or(Value::is_null))
                    {
                        report.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        if report["runDetails"]["phase"].is_string() {
            if !report["status"].is_object() {
                report["status"] = serde_json::json!({});
            }
            report["status"]["phase"] = report["runDetails"]["phase"].clone();
            report["status"]["terminalResult"] = report["runDetails"]["result"].clone();
            report["outcome"] = report["runDetails"]["result"]["status"].clone();
        }
        Ok(report)
    }
    fn details(&self, report: &Value, prior: Option<&Value>) -> Value {
        let mut current = supplied_details(report);
        let identity = [("part", "currentPartId"), ("revision", "historyRevision")];
        let prior = prior.filter(|prior| compatible_history(&current, prior));
        if !current.is_object() {
            current = prior
                .cloned()
                .unwrap_or_else(|| serde_json::json!({"nodes":[],"executions":[]}));
            current["complete"] = serde_json::json!(false);
        }
        for (field, report_field) in identity {
            if current.get(field).is_none()
                && let Some(value) = report.get(report_field)
            {
                current[field] = value.clone();
            }
        }
        if let Some(prior) = prior {
            merge_admitted_graph(&mut current, prior);
            for field in [
                "part",
                "revision",
                "result",
                "phase",
                "delivery",
                "startedAt",
                "endedAt",
            ] {
                if (current[field].is_null() || (field == "phase" && prior[field] == "finished"))
                    && !prior[field].is_null()
                {
                    current[field] = prior[field].clone();
                }
            }
        }
        for field in ["observations", "executions"] {
            let mut rows = prior
                .map(|prior| super::items(&prior[field]).to_vec())
                .unwrap_or_default();
            for row in super::items(&current[field]) {
                if field == "executions"
                    && let Some(old) = rows.iter_mut().find(|old| old["id"] == row["id"])
                {
                    merge_execution(old, row);
                } else if !rows.contains(row) {
                    rows.push(row.clone());
                }
            }
            rows.sort_by_key(|r| {
                if field == "observations" {
                    r["at"].as_i64().unwrap_or(i64::MAX)
                } else {
                    r["startedAt"]
                        .as_i64()
                        .or_else(|| r["endedAt"].as_i64())
                        .unwrap_or(i64::MAX)
                }
            });
            if field == "observations" {
                let excess = rows.len().saturating_sub(MAX_OBSERVATIONS_PER_RUN);
                rows.drain(..excess);
            }
            if !rows.is_empty() {
                current[field] = Value::Array(rows);
            }
        }
        let finished =
            current["phase"] == "finished" || crate::host::phase(report) == Some("finished");
        if super::items(&current["executions"]).iter().any(|row| {
            !row["startedAt"].is_i64()
                || ((execution_finished(row) || finished) && !row["endedAt"].is_i64())
        }) {
            current["complete"] = serde_json::json!(false);
        }
        current
    }
    fn activity(&self, report: &Value) -> Value {
        report.clone()
    }
    fn definition(&self, _: &str) -> Result<Value> {
        required(None)
    }
    fn history(&self, _: &str, _: Option<&str>) -> Result<Value> {
        required(None)
    }
    fn logs(&self, _: &str, _: &str) -> Result<Vec<Value>> {
        Ok(vec![])
    }
    fn checkpoints(&self, _: &str) -> Result<Value> {
        required(None)
    }
}

fn merge_admitted_graph(current: &mut Value, prior: &Value) {
    let admitted = prior["graphId"].as_str().is_some_and(|id| !id.is_empty());
    let same_graph = current["graphId"] == prior["graphId"];
    for field in ["graphId", "nodes", "topologyId", "factoryId", "source"] {
        let known = match field {
            "nodes" => !super::items(&prior[field]).is_empty(),
            _ => prior[field].as_str().is_some_and(|id| !id.is_empty()),
        };
        // Missing graph evidence may be filled, but another catalog graph cannot
        // replace an admitted definition or provide its missing nodes.
        if admitted && (known || !same_graph) {
            if let Some(value) = prior.get(field) {
                current[field] = value.clone();
            } else if let Some(current) = current.as_object_mut() {
                current.remove(field);
            }
        } else if current[field].is_null() && !prior[field].is_null() {
            current[field] = prior[field].clone();
        }
    }
}

fn execution_finished(row: &Value) -> bool {
    row["endedAt"].is_i64() || matches!(row["state"].as_str(), Some("completed" | "voided"))
}

fn merge_execution(old: &mut Value, new: &Value) {
    let stale_start = execution_finished(old) && !execution_finished(new);
    if let (Some(old), Some(new)) = (old.as_object_mut(), new.as_object()) {
        for (key, value) in new {
            if value.is_null()
                || (stale_start
                    && (matches!(key.as_str(), "state" | "outcome" | "endedAt")
                        || old.get(key).is_some_and(|value| !value.is_null())))
            {
                continue;
            }
            old.insert(key.clone(), value.clone());
        }
    }
}

#[cfg(test)]
mod tests;
