//! Pure-data routing for supplied sessions. Provider paths never reach local Git or transcript readers.
use super::{AgentFeedSession, AgentFeedSet, feed::validate_version};
use crate::{
    repo::git_tools::remote_id,
    world::{
        compatibility::token,
        schema::{EntityId, EntityKind, HarnessDescriptor, WorkspaceState},
    },
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(crate) struct AgentContributions {
    rows: Vec<(String, AgentFeedSession, bool)>,
    harnesses: Vec<Value>,
    pub diagnostics: Vec<(String, String)>,
}

fn key(source: &str, id: &str) -> String {
    format!("agent:{}", json!([source, id]))
}
fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

impl AgentContributions {
    pub fn load(feeds: &AgentFeedSet) -> Self {
        let mut out = Self::default();
        let mut seen = BTreeSet::new();
        for feed in feeds.feeds() {
            let source = feed.cache_key();
            if !seen.insert(source.clone()) {
                continue;
            }
            let payload = match feed.snapshot().and_then(|p| {
                validate_version(&p)?;
                Ok(p)
            }) {
                Ok(payload) => payload,
                Err(err) => {
                    out.diagnostics.push((feed.label(), err.to_string()));
                    continue;
                }
            };
            let mut styles = BTreeMap::new();
            for row in payload.harnesses {
                match serde_json::from_value::<HarnessDescriptor>(row) {
                    Ok(mut h) if !h.id.trim().is_empty() && !h.name.trim().is_empty() => {
                        let id = h.id.clone();
                        h.id = key(&source, &id);
                        styles.insert(id, h.clone());
                        out.harnesses.push(json!(h));
                    }
                    _ => out
                        .diagnostics
                        .push((feed.label(), "invalid agent-feed-v1 harness".into())),
                }
            }
            for (rows, live) in [(payload.timeline, false), (payload.agents, true)] {
                for row in rows {
                    match serde_json::from_value::<AgentFeedSession>(row) {
                        Ok(mut row)
                            if !row.agent.id.trim().is_empty()
                                && !row.agent.title.trim().is_empty()
                                && row.agent.spans.as_ref().is_none_or(|spans| {
                                    spans.iter().all(|s| s.len() == 2 && s[0] <= s[1])
                                }) =>
                        {
                            if let Some(h) =
                                row.agent.harness.as_ref().and_then(|id| styles.get(id))
                            {
                                row.agent.label.get_or_insert(h.label.clone());
                                row.agent.harness_style.get_or_insert_with(|| {
                                    crate::world::schema::HarnessStyle {
                                        name: h.label.clone(),
                                        color: h.style.color.clone(),
                                        cloak: h.style.cloak.clone(),
                                        glow: h.style.glow.clone(),
                                        ..Default::default()
                                    }
                                });
                            }
                            row.agent.harness =
                                row.agent.harness.take().map(|id| key(&source, &id));
                            out.rows.push((source.clone(), row, live));
                        }
                        _ => out
                            .diagnostics
                            .push((feed.label(), "invalid agent-feed-v1 session".into())),
                    }
                }
            }
        }
        out
    }

    pub fn append(self, data: &mut Value, views: &[WorkspaceState]) {
        let mut sessions = BTreeMap::<String, Value>::new();
        let mut session_starts = BTreeMap::<String, i64>::new();
        let mut session_ends = BTreeMap::<String, BTreeSet<i64>>::new();
        let mut live_starts = BTreeMap::<String, BTreeMap<i64, String>>::new();
        for (source, mut row, live) in self.rows {
            let id = key(&source, &row.agent.id);
            row.agent.session_id.get_or_insert(row.agent.id.clone());
            row.agent.id = id.clone();
            row.agent.live = Some(live);
            let mut value = json!(row);
            if !live && let Some(end) = session_end(&value) {
                bound_history(&mut value, end);
                session_ends.entry(id.clone()).or_default().insert(end);
            }
            if let Some(start) = session_start(&value) {
                session_starts
                    .entry(id.clone())
                    .and_modify(|at| *at = (*at).min(start))
                    .or_insert(start);
            }
            if live {
                let starts = live_starts.entry(id.clone()).or_default();
                if let Some(start) = explicit_start(&value) {
                    starts.insert(start, value["state"].as_str().unwrap_or("idle").into());
                }
            }
            if let Some(previous) = sessions.get(&id) {
                let mut merged = previous.clone();
                if let (Some(kept), Some(next)) = (merged.as_object_mut(), value.as_object()) {
                    kept.extend(next.clone());
                }
                // Merge bounded historical evidence with any live contribution.
                let spans =
                    super::observations::union(items(&previous["spans"]), items(&value["spans"]));
                if !spans.is_empty() {
                    merged["spans"] = json!(spans);
                }
                let observations: Vec<_> = items(&previous["observations"])
                    .iter()
                    .chain(items(&value["observations"]))
                    .cloned()
                    .collect();
                if !observations.is_empty() || previous["observations"].is_array() {
                    merged["observations"] = json!(observations);
                }
                value = merged;
            }
            sessions.insert(id, value);
        }
        for (id, value) in &mut sessions {
            replay_bounds(
                value,
                session_starts.get(id).copied(),
                session_ends.get(id),
                live_starts.get(id),
            );
            // Resolve once after merging evidence, so an unresolved explicit live link cannot
            // inherit an earlier compatibility attachment from historical evidence.
            let row: AgentFeedSession = serde_json::from_value(value.clone()).unwrap_or_default();
            let attached = resolve(&row, data, views);
            bind_attachment(value, attached.as_ref());
            // Supplied paths are display metadata, never authority to read a local worktree.
            value["checkoutRoot"] = Value::Null;
            if let Some(observations) = value["observations"].as_array_mut() {
                for observation in observations {
                    bind_attachment(observation, attached.as_ref());
                    if let Some(root) = observation.get_mut("checkoutRoot") {
                        *root = Value::Null;
                    }
                }
            }
        }
        let live: Vec<_> = sessions
            .iter()
            .filter(|(id, _)| live_starts.contains_key(*id))
            .map(|(_, v)| v.clone())
            .collect();
        extend(data, "externalAgents", live);
        extend(
            data,
            "externalAgentTimeline",
            sessions.into_values().collect(),
        );
        extend(data, "harnesses", self.harnesses);
    }
}

fn bind_attachment(row: &mut Value, attached: Option<&Value>) {
    if let Some(object) = row.as_object_mut() {
        object.remove("attachedTo");
        object.remove("repoId");
        if let Some(entry) = attached {
            object.insert("attachedTo".into(), entry["factory"].clone());
            if entry["repoId"].is_string() {
                object.insert("repoId".into(), entry["repoId"].clone());
            }
        }
    }
}

fn explicit_start(row: &Value) -> Option<i64> {
    ["startedAt", "started"]
        .into_iter()
        .filter_map(|field| crate::traces::timestamps::parse_ms(&row[field]))
        .chain(row["startedMs"].as_i64())
        .min()
}

fn session_start(row: &Value) -> Option<i64> {
    explicit_start(row)
        .into_iter()
        .chain(items(&row["spans"]).iter().filter_map(|s| s[0].as_i64()))
        .min()
}

fn session_end(row: &Value) -> Option<i64> {
    use crate::traces::timestamps::parse_ms;
    // An explicit end bounds this record's spans, before other records are merged.
    parse_ms(&row["endedAt"])
        .or_else(|| parse_ms(&row["ended"]))
        .or_else(|| row["endedMs"].as_i64())
        .or_else(|| {
            items(&row["spans"])
                .iter()
                .filter_map(|s| s[1].as_i64())
                .max()
        })
}

fn bound_history(row: &mut Value, end: i64) {
    if let Some(spans) = row.get_mut("spans").and_then(Value::as_array_mut) {
        spans.retain_mut(|span| {
            let Some(stop) = span[1].as_i64() else {
                return false;
            };
            span[1] = json!(stop.min(end));
            span[0].as_i64().is_some_and(|start| start < end)
        });
    }
    if let Some(observations) = row.get_mut("observations").and_then(Value::as_array_mut) {
        observations.retain(|o| o["atMs"].as_i64().is_some_and(|at| at < end));
    }
}

fn replay_observations(
    row: &mut Value,
    spans: &[Value],
    ends: Option<&BTreeSet<i64>>,
    final_end: Option<i64>,
    live_starts: Option<&BTreeMap<i64, String>>,
) {
    let intervals: Vec<_> = spans
        .iter()
        .filter_map(|s| Some((s[0].as_i64()?, s[1].as_i64()?)))
        .collect();
    let covered_by_span = |at| {
        intervals
            .iter()
            .any(|&(start, end)| start <= at && at < end)
    };
    let mut observations: BTreeMap<_, _> = items(&row["observations"])
        .iter()
        .filter_map(|o| Some((o["atMs"].as_i64()?, o.clone())))
        .collect();
    for &at in ends.into_iter().flatten() {
        // Superseded stops must not overwrite explicit observations before reconciliation.
        if !covered_by_span(at) && live_starts.is_none_or(|starts| !starts.contains_key(&at)) {
            observations.insert(at, json!({"atMs":at,"state":"stopped"}));
        }
    }
    // Reconcile all evidence once: work can supersede an intermediate stop, while
    // a stop at an interval's end still records the gap before a later resumption.
    observations.retain(|&at, o| o["state"] != "stopped" || !covered_by_span(at));
    // Live starts record their state, including when they replace an equal-time stop.
    // Keep an explicit non-stopped observation at the same time and all later changes.
    let mut resumptions: BTreeMap<_, _> = intervals
        .iter()
        .map(|&(start, _)| (start, "working"))
        .collect();
    resumptions.extend(
        live_starts
            .into_iter()
            .flatten()
            .map(|(&start, state)| (start, state.as_str())),
    );
    for (start, state) in resumptions {
        let live_start = live_starts.is_some_and(|starts| starts.contains_key(&start));
        if observations
            .range(..=start)
            .next_back()
            .map_or(live_start, |(&at, o)| {
                (at < start && (live_start || o["state"] == "stopped"))
                    || (at == start && live_start && o["state"] == "stopped")
            })
        {
            observations.insert(start, json!({"atMs":start,"state":state}));
        }
    }
    // Match the native projection: a historical end bounds every sample.
    if let Some(end) = final_end {
        observations.retain(|&at, _| at < end);
        observations.insert(end, json!({"atMs":end,"state":"stopped"}));
    }
    if !observations.is_empty() || row["observations"].is_array() {
        row["observations"] = json!(observations.into_values().collect::<Vec<_>>());
    }
}

fn replay_bounds(
    row: &mut Value,
    start: Option<i64>,
    ends: Option<&BTreeSet<i64>>,
    live_starts: Option<&BTreeMap<i64, String>>,
) {
    use crate::traces::timestamps::parse_ms;
    let spans = super::observations::union(items(&row["spans"]), &[]);
    let final_end = if row["live"] == true {
        None
    } else {
        ends.and_then(|ends| ends.last().copied())
    };
    replay_observations(row, &spans, ends, final_end, live_starts);
    if !spans.is_empty() {
        row["spans"] = json!(spans);
    }
    if let Some(start) = start {
        row["startedMs"] = json!(start);
        if let Some(object) = row.as_object_mut() {
            for field in ["startedAt", "started"] {
                if object.get(field).and_then(parse_ms) != Some(start) {
                    object.remove(field);
                }
            }
        }
    }
    if row["live"] == true {
        if let Some(object) = row.as_object_mut() {
            for field in ["endedAt", "ended", "endedMs"] {
                object.remove(field);
            }
        }
    } else if let Some(end) = final_end {
        row["endedMs"] = json!(end);
        if let Some(object) = row.as_object_mut() {
            for field in ["endedAt", "ended"] {
                if object.get(field).and_then(parse_ms) != Some(end) {
                    object.remove(field);
                }
            }
        }
    }
}

fn extend(data: &mut Value, field: &str, incoming: Vec<Value>) {
    if !data[field].is_array() {
        data[field] = json!([]);
    }
    if let Some(rows) = data[field].as_array_mut() {
        rows.extend(incoming);
    }
}

fn unique(mut matches: impl Iterator<Item = Value>) -> Option<Value> {
    let first = matches.next()?;
    matches
        .all(|other| other["factory"] == first["factory"] && other["repoId"] == first["repoId"])
        .then_some(first)
}

fn resolve(row: &AgentFeedSession, data: &Value, views: &[WorkspaceState]) -> Option<Value> {
    let entries = items(&data["factories"]);
    if row.repository.is_some() || row.run.is_some() {
        let same = |a: &EntityId, b: &EntityId| a.source == b.source && a.id == b.id;
        let mut targets = Vec::new();
        for view in views.iter().filter(|v| {
            !v.scope.id.is_empty() && row.scope.as_ref().is_none_or(|s| s == &v.scope.id)
        }) {
            // Normalize claims without requiring their endpoint records to be available.
            let matches = |kind: EntityKind, claim: &EntityId, id: &EntityId| {
                same(
                    view.canonical(&kind, claim).unwrap_or(claim),
                    view.canonical(&kind, id).unwrap_or(id),
                )
            };
            let repository_claim = row.repository.as_ref().is_some_and(|id| {
                view.scope.sources.contains(&id.source)
                    && (view
                        .repositories
                        .iter()
                        .any(|r| matches(EntityKind::Repository, &r.id, id))
                        || view.runs.iter().any(|r| {
                            r.repository
                                .as_ref()
                                .is_some_and(|repo| matches(EntityKind::Repository, repo, id))
                        })
                        || view.aliases.iter().any(|a| {
                            a.kind == EntityKind::Repository
                                && matches(EntityKind::Repository, &a.alias, id)
                        }))
            });
            let run_claim = row.run.as_ref().is_some_and(|id| {
                view.scope.sources.contains(&id.source)
                    && (view
                        .runs
                        .iter()
                        .any(|r| matches(EntityKind::Run, &r.id, id))
                        || view.aliases.iter().any(|a| {
                            a.kind == EntityKind::Run && matches(EntityKind::Run, &a.alias, id)
                        }))
            });
            if !repository_claim && !run_claim {
                continue;
            }
            let repository = row
                .repository
                .as_ref()
                .and_then(|id| view.resolve(EntityKind::Repository, id));
            let run_repository = row
                .run
                .as_ref()
                .and_then(|id| view.resolve(EntityKind::Run, id))
                .and_then(|id| {
                    view.links()
                        .into_iter()
                        .find(|l| l.kind == "runRepository" && same(&l.from, id))
                        .map(|l| l.to)
                });
            if row.repository.is_some() && repository.is_none()
                || row.run.is_some() && run_repository.is_none()
            {
                return None;
            }
            if let (Some(repo), Some(run_repo)) = (repository, run_repository.as_ref())
                && !same(repo, run_repo)
            {
                return None;
            }
            if let Some(repo) = repository.or(run_repository.as_ref()) {
                let name = token(view, "repository", repo);
                targets.push(unique(
                    entries.iter().filter(|e| e["factory"] == name).cloned(),
                )?);
            }
        }
        // Read-only RunFeed projections retain their source identity in origin, including
        // providers that do not publish native workspace views.
        if row.scope.is_none()
            && row.repository.is_none()
            && let Some(id) = &row.run
        {
            for run in items(&data["expeditionTimeline"])
                .iter()
                .chain(items(&data["expeditions"]))
                .filter(|run| run["origin"]["source"] == id.source && run["origin"]["id"] == id.id)
            {
                targets.push(unique(
                    entries
                        .iter()
                        .filter(|e| {
                            e["factory"] == run["attachedTo"]
                                && (run["repoId"].is_null() || run["repoId"] == e["repoId"])
                        })
                        .cloned(),
                )?);
            }
        }
        return unique(targets.into_iter());
    }
    if let Some(alias) = &row.agent.attached_to {
        // Keep every authorized claim: an unresolved owner cannot prove an alias unique.
        let mut native = Vec::new();
        for view in views.iter().filter(|v| {
            !v.scope.id.is_empty() && row.scope.as_ref().is_none_or(|s| s == &v.scope.id)
        }) {
            let links = view.links();
            for id in view
                .runs
                .iter()
                .map(|r| &r.id)
                .chain(
                    view.aliases
                        .iter()
                        .filter(|a| a.kind == EntityKind::Run)
                        .map(|a| &a.alias),
                )
                .filter(|id| {
                    id.id == *alias
                        && !id.source.is_empty()
                        && view.scope.sources.contains(&id.source)
                })
            {
                let run = view.resolve(EntityKind::Run, id)?;
                let owner = links
                    .iter()
                    .find(|l| l.kind == "runRepository" && l.from == *run)?;
                let name = token(view, "repository", &owner.to);
                native.push(unique(
                    entries.iter().filter(|e| e["factory"] == name).cloned(),
                )?);
            }
        }
        let direct = entries.iter().filter(|e| e["factory"] == *alias).cloned();
        let run = items(&data["expeditionTimeline"])
            .iter()
            .filter(|r| r["run"] == *alias || r["origin"]["id"] == *alias)
            .map(|r| {
                unique(
                    entries
                        .iter()
                        .filter(|e| {
                            e["factory"] == r["attachedTo"]
                                && (r["repoId"].is_null() || r["repoId"] == e["repoId"])
                        })
                        .cloned(),
                )
            })
            .collect::<Option<Vec<_>>>()?;
        return unique(direct.chain(run).chain(native).filter(|e| {
            row.agent
                .repo_id
                .as_ref()
                .is_none_or(|id| e["repoId"] == *id)
        }));
    }
    if let Some(id) = &row.agent.repo_id {
        return unique(entries.iter().filter(|e| e["repoId"] == *id).cloned());
    }
    let alias = row.agent.web_url.as_deref().and_then(remote_id)?;
    unique(
        entries
            .iter()
            .filter(|e| {
                e["webUrl"].as_str().and_then(remote_id).as_ref() == Some(&alias)
                    || e["repoId"].as_str() == Some(alias.as_str())
            })
            .cloned(),
    )
}

#[cfg(test)]
#[path = "supplied_tests.rs"]
mod tests;
