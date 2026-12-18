//! Settlement entries, lane telemetry and standalone runs.
use super::schema::{self, Factory, Settlement};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::LazyLock,
};

pub(super) use super::expedition_route::{expeditions, feed_expedition_timeline};

use crate::{
    feeds::{self, FactoryBinding},
    host, repo,
};

pub(super) fn rows(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

pub(super) fn text<'a>(item: &'a Value, key: &str) -> &'a str {
    item[key].as_str().unwrap_or_default()
}

pub(super) fn error_entry(path: &str, error: impl ToString) -> Value {
    let target = Path::new(path);
    let label = target.file_name();
    schema::value(Factory {
        factory: label.and_then(|s| s.to_str()).unwrap_or(path).into(),
        error: Some(error.to_string()),
        ..Default::default()
    })
}

pub(super) fn public_settlement(state: &Value) -> Value {
    if !state.is_object() {
        return Value::Null;
    }
    schema::value(Settlement {
        head: schema::field(&state["head"]),
        r#ref: schema::field(&state["ref"]),
        total_commits: state["totalCommits"].as_i64(),
        total_loc: Some(state["totalLoc"].as_i64().unwrap_or(0)),
        stack: schema::field(&state["stack"]),
        stacks: schema::field(&state["stacks"]),
        first_at: schema::field(&state["firstAt"]),
        last_at: schema::field(&state["lastAt"]),
        timeline: schema::field(&state["timeline"]),
        historical_folders: schema::field(&state["historicalFolders"]),
        commit_days: schema::field(&state["commitDays"]),
        history_complete: state["historyComplete"].as_bool(),
        loc_complete: state["locComplete"].as_bool(),
        release_replay: schema::field(&state["releaseReplay"]),
        ..Default::default()
    })
}

pub(super) fn folder_names(state: &Value) -> Vec<String> {
    rows(&state["folders"])
        .iter()
        .filter_map(|f| f["name"].as_str().map(str::to_owned))
        .collect()
}

fn unique_name(root: &str, entries: &[Value]) -> String {
    let path = Path::new(root);
    let base = path.file_name().and_then(|p| p.to_str()).unwrap_or(root);
    let taken: BTreeSet<_> = entries.iter().map(|entry| text(entry, "factory")).collect();
    if !taken.contains(base) {
        return base.to_owned();
    }
    if let Some(parent) = path.parent().and_then(Path::file_name) {
        let alt = format!("{}/{base}", parent.to_string_lossy());
        if !taken.contains(alt.as_str()) {
            return alt;
        }
    }
    (2..)
        .map(|i| format!("{base} ({i})"))
        .find(|name| !taken.contains(name.as_str()))
        .unwrap_or_default()
}

/// Branch facts for one repo. Each costs git subprocesses, so `Targets::load` gathers them in parallel.
#[derive(Clone, Debug)]
pub struct RepoHead {
    pub root: String,
    pub id: Option<String>,
    pub checkout: Option<String>,
    pub base: String,
    pub branch: Option<String>,
}

pub(super) fn repo_head(root: String) -> RepoHead {
    let checkout = repo::checkouts::selected_checkout(&root);
    let branch = checkout
        .as_deref()
        .and_then(|path| repo::git_tools::git_info(Path::new(path)))
        .and_then(|i| i.branch);
    RepoHead {
        id: repo::git_tools::repository_id(&root),
        checkout,
        base: repo::default_branch(&root),
        branch,
        root: repo::checkouts::canonical_root(&root),
    }
}

impl RepoHead {
    pub(super) fn root(&self) -> &str {
        &self.root
    }

    pub(super) fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }
}

pub(super) fn repo_report(root: &str, entries: &[Value], auto: bool) -> Value {
    head_report(&repo_head(root.to_owned()), entries, auto)
}

pub(super) fn head_report(head: &RepoHead, entries: &[Value], auto: bool) -> Value {
    let RepoHead {
        root,
        id,
        checkout,
        base,
        branch,
    } = head;
    schema::value(Factory {
        factory: unique_name(root, entries),
        kind: Some("repo".into()),
        auto: Some(auto),
        paused: Some(false),
        stalled: Some(None),
        lanes: Some(vec![]),
        roster: Some(vec![]),
        jobs_last24h: Some(0),
        delivered_last24h: Some(0),
        last_delivery: Some(None),
        changes: Some(vec![]),
        history: Some(vec![]),
        history_total: Some(0),
        delivered_total: Some(0),
        categories: Some(vec![]),
        repo_root: Some(root.clone()),
        repo_id: id.clone(),
        checkout_root: Some(checkout.clone()),
        folders: Some(vec![]),
        kept_changes: Some(0),
        last_run_failed: Some(false),
        waiting: Some(None),
        epics: Some(vec![]),
        owner_alerts: Some(vec![]),
        targets: Some(vec![]),
        branch: branch.clone(),
        worktree: checkout.as_ref().map(|path| path != root),
        diff: Some(None),
        base_branch: Some(base.clone()),
        ledger_timeline: Some(vec![]),
        change_timeline: Some(vec![]),
        queue_timeline: Some(vec![]),
        epic_timeline: Some(vec![]),
        alert_timeline: Some(vec![]),
        run_timeline: Some(vec![]),
        ..Default::default()
    })
}

/// Resolve HEAD in the selected worktree. A bare repository can have only a
/// shared Git directory, which remains the identity for every checkout.
pub(super) fn history_root(entry: &Value) -> Option<&str> {
    repo::checkouts::working_root(entry).or_else(|| entry["repoRoot"].as_str())
}

pub(super) fn load_local_settlement(entry: &mut Value) {
    if let Some(root) = history_root(entry) {
        let web_url = repo::git_tools::web_url(root);
        let state = repo::settlement::local_settlement(root);
        entry["webUrl"] = json!(web_url);
        apply_settlement(entry, &state);
    }
}

pub(super) fn apply_settlement(entry: &mut Value, state: &Value) {
    entry["settlement"] = public_settlement(state);
    entry["folders"] = json!(rows(&state["folders"]));
}

pub(super) fn ensure_repo_entry(entries: &mut Vec<Value>, root: &str) -> String {
    let canonical = repo::checkouts::canonical_root(root);
    if let Some(entry) = entries.iter().find(|entry| entry["repoRoot"] == canonical) {
        return text(entry, "factory").to_owned();
    }
    let mut entry = repo_report(root, entries, true);
    load_local_settlement(&mut entry);
    let name = text(&entry, "factory").to_owned();
    entries.push(entry);
    name
}

pub(super) fn tag_actions(
    mut recent: Vec<Value>,
    checkout: Option<&str>,
    names: &[String],
) -> (Vec<Value>, Option<String>) {
    let mut folder = None;
    for action in &mut recent {
        if let Some(fields) = action.as_object_mut() {
            fields.remove("folder");
        }
        if let Some(hit) = repo::match_folder(action["text"].as_str(), checkout, names) {
            action["folder"] = json!(hit);
            folder = Some(hit);
        }
    }
    (recent, folder)
}

pub(super) fn retag_expeditions(
    expeditions: &mut [Value],
    metadata: &super::metadata::SnapshotMetadata,
) {
    for expedition in expeditions {
        let Some(root) = expedition["repoRoot"].as_str() else {
            continue;
        };
        let Some(names) = metadata.folders.get(root).or_else(|| {
            expedition["canonicalRepoRoot"]
                .as_str()
                .and_then(|r| metadata.folders.get(r))
        }) else {
            continue;
        };
        let (recent, folder) = tag_actions(rows(&expedition["recent"]).to_vec(), Some(root), names);
        expedition["recent"] = json!(recent);
        expedition["folder"] = json!(folder);
    }
}

fn roster(members: &[Value], active: &Value) -> Vec<Value> {
    let mut out: Vec<_> = members.iter().filter(|m| m.is_object()).cloned().collect();
    let names: BTreeSet<_> = members.iter().map(|m| text(m, "step")).collect();
    let stage = members
        .iter()
        .enumerate()
        .map(|(i, m)| m["stage"].as_i64().unwrap_or(i as i64))
        .max()
        .unwrap_or(-1)
        + 1;
    let extra = active
        .as_object()
        .into_iter()
        .flat_map(|map| map.keys())
        .filter(|name| !names.contains(name.as_str()));
    out.extend(extra.enumerate().map(|(i, name)| {
        json!({"step": name, "kind": "agent", "model": "", "parallel": null, "stage": stage + i as i64})
    }));
    out
}

type LastSeen = BTreeMap<(String, String), String>;
static LAST_SEEN: LazyLock<Mutex<LastSeen>> = LazyLock::new(Mutex::default);

pub(super) fn crew(members: &[Value], lane: &Value, seen: &Value, names: &[String]) -> Vec<Value> {
    let active = &seen["active"];
    let now = host::fmt_iso_secs(time::OffsetDateTime::now_utc());
    roster(members, active)
        .into_iter()
        .map(|mut member| {
            let step = text(&member, "step");
            let key = (text(lane, "run").to_owned(), step.to_owned());
            let start = active.get(step);
            let last_seen = {
                let mut cache = LAST_SEEN.lock();
                if start.is_some() {
                    cache.insert(key.clone(), now.clone());
                }
                cache.get(&key).cloned()
            };
            let recent: Vec<_> = rows(&seen["recent"])
                .iter()
                .rev()
                .filter(|item| item["step"] == step)
                .take(6)
                .cloned()
                .collect();
            let (actions, folder) = tag_actions(
                recent.into_iter().rev().collect(),
                lane["checkout"].as_str(),
                names,
            );
            let executions: Vec<_> = rows(&seen["executions"])
                .iter()
                .filter(|e| e["step"] == step)
                .cloned()
                .collect();
            member["executions"] = json!(executions);
            member["started"] = json!(start);
            member["active"] = json!(start.is_some());
            member["lastSeen"] = json!(last_seen);
            member["recent"] = json!(actions);
            if let Some(folder) = folder {
                member["folder"] = json!(folder);
            }
            member
        })
        .collect()
}

fn local_lane_telemetry(
    config: &FactoryBinding,
    lane: &mut Value,
    names: &[String],
    feed: Option<&dyn feeds::RunFeed>,
) -> Value {
    let Some(id) = lane["run"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
    else {
        return Value::Null;
    };
    if lane["state"] != "running" {
        return Value::Null;
    }
    let seen = feed
        .and_then(|feed| {
            feed.status(&id)
                .ok()
                .filter(|report| host::phase(report) != Some("finished"))
                .map(|mut report| {
                    report["runId"] = json!(id);
                    feeds::zeroshot_logs::activity_from_report(&report, feed)
                })
        })
        .unwrap_or(Value::Null);
    for key in ["step", "stepStarted"] {
        if let Some(value) = seen.get(key) {
            lane[key] = value.clone();
        }
    }
    let workspace = config
        .lanes
        .iter()
        .any(|spec| spec.workspace && lane["lane"] == spec.name);
    if let Some(path) = lane["checkout"].as_str().filter(|_| !workspace)
        && let Some(diff) = repo::lane_diff(path, &config.base_branch, names)
    {
        lane["diff"] = diff;
    }
    if let Some(payload) = feed.and_then(|feed| feed.checkpoints(&id).ok()) {
        let checkpoints = repo::settlement::checkpoint_summary_payload(&payload);
        let has_local = checkpoints["count"].as_u64().unwrap_or(0) > 0;
        if has_local || lane["checkpoints"].is_null() {
            lane["checkpoints"] = checkpoints;
        }
    }
    seen
}

/// Match the factory status contract for a selected run, including its terminal result.
pub(super) fn lane_run_state(run: &Value) -> Option<&str> {
    if host::is_active(run) {
        Some("running")
    } else {
        host::terminal(run).0
    }
}

/// Factory metadata owns lane assignment. A shared checkout is not an assignment.
pub(super) fn lane_owns_run(lane: &Value, run: &Value) -> bool {
    let id = text(run, "runId");
    !id.is_empty() && lane["run"] == id
}

pub(super) fn claimed_run_ids(entries: &[Value]) -> std::collections::BTreeSet<String> {
    let mut claimed = assigned_run_ids(entries);
    claimed.extend(
        entries
            .iter()
            .flat_map(|entry| rows(&entry["runTimeline"]))
            .map(|run| text(run, "id"))
            .filter(|id| !id.is_empty())
            .map(str::to_owned),
    );
    claimed
}

/// Lane and operation assignments have their own live presentation; timeline references do not.
pub(super) fn assigned_run_ids(entries: &[Value]) -> std::collections::BTreeSet<String> {
    let mut claimed = feeds::claimed_operation_ids(entries);
    for lane in entries.iter().flat_map(|entry| rows(&entry["lanes"])) {
        let id = text(lane, "run");
        if !id.is_empty() {
            claimed.insert(id.to_owned());
        }
    }
    claimed
}

pub(super) fn apply_lane_states(entries: &mut [Value], runs: &[Value]) {
    for entry in entries {
        for lane in entry["lanes"].as_array_mut().into_iter().flatten() {
            if let Some(run) = runs.iter().find(|r| lane_owns_run(lane, r))
                && let Some(state) = lane_run_state(run)
            {
                lane["state"] = json!(state);
            }
        }
    }
}

fn has_local_activity(seen: &Value) -> bool {
    seen["active"]
        .as_object()
        .is_some_and(|map| !map.is_empty())
        || !rows(&seen["recent"]).is_empty()
        || !rows(&seen["executions"]).is_empty()
}

/// Hydrate a lane from its factory feed.
///
/// Hosted/remote lanes (with no existing local checkout directory) are authoritative
/// from the feed: World never spawns local `zeroshot` or `git` subprocesses for them.
/// Local lanes augment checkout identity, diffs, and live run telemetry when available.
#[cfg(test)]
pub(super) fn hydrate_lane(
    config: &FactoryBinding,
    members: &[Value],
    lane: Value,
    names: &[String],
) -> Value {
    hydrate_lane_with_feed((config, None), members, lane, names)
}

pub(super) fn hydrate_lane_with_feed(
    source: (&FactoryBinding, Option<&dyn feeds::RunFeed>),
    members: &[Value],
    mut lane: Value,
    names: &[String],
) -> Value {
    let (config, feed) = source;
    let has_supplied_crew = lane["crew"].as_array().is_some_and(|rows| !rows.is_empty());
    let local_checkout = lane["checkout"]
        .as_str()
        .filter(|p| !p.is_empty())
        .map(host::expand_tilde)
        .filter(|p| p.is_dir());
    let Some(checkout) = local_checkout else {
        if !has_supplied_crew && !members.is_empty() {
            lane["crew"] = json!(crew(members, &lane, &Value::Null, names));
        }
        return lane;
    };
    let seen = local_lane_telemetry(config, &mut lane, names, feed);
    if let Some(info) = repo::git_tools::git_info(&checkout) {
        if let (Some(row), Value::Object(fields)) =
            (lane.as_object_mut(), repo::checkouts::identity(&info))
        {
            row.extend(fields);
        }
        lane["repoRoot"] = json!(info.canonical_root);
    }
    if has_local_activity(&seen) || !has_supplied_crew {
        lane["crew"] = json!(crew(members, &lane, &seen, names));
    }
    lane
}

pub(super) fn discoverable_root(item: &Value) -> Option<&str> {
    let identity = item["canonicalRepoRoot"]
        .as_str()
        .or(item["repoRoot"].as_str())
        .filter(|root| !crate::agents::is_internal_data_path(root))?;
    // Eligibility and deduplication use identity; promotion must retain the checkout.
    item["checkoutRoot"]
        .as_str()
        .filter(|root| !crate::agents::is_internal_data_path(root))
        .or(Some(identity))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosted_lane_without_local_checkout_preserves_feed_crew_and_checkpoints() {
        let cfg = FactoryBinding {
            name: "platform-api".into(),
            base_branch: "main".into(),
            ..Default::default()
        };
        let roster = vec![json!({"step": "worker", "model": "claude-sonnet"})];
        let supplied = json!({
            "lane": "main",
            "state": "running",
            "run": "hosted-run-99",
            "step": "review",
            "crew": [{"step": "worker", "model": "claude-sonnet", "active": true}],
            "checkpoints": {"count": 3, "loopIteration": 1, "loopIterations": [1], "visited": ["worker", "review"]}
        });
        let hydrated = hydrate_lane(&cfg, &roster, supplied.clone(), &[]);
        assert_eq!(hydrated, supplied);

        let without_crew = json!({
            "lane": "idle",
            "state": "idle",
        });
        let filled = hydrate_lane(&cfg, &roster, without_crew, &[]);
        assert_eq!(filled["crew"][0]["step"], "worker");
        assert_eq!(filled["crew"][0]["active"], false);
    }
}
