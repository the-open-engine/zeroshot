//! Settlement entries, lane telemetry and standalone runs.
use super::schema::{self, Activity, CrewMember, Expedition, Factory, Lane, Settlement};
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

pub(super) fn error_entry(path: &str, error: impl ToString) -> Factory {
    let target = Path::new(path);
    let label = target.file_name();
    Factory {
        factory: label.and_then(|s| s.to_str()).unwrap_or(path).into(),
        error: Some(error.to_string()),
        ..Default::default()
    }
}

pub(super) fn public_settlement(state: &Value) -> Option<Box<Settlement>> {
    let mut settlement: Settlement = schema::field(state)?;
    settlement.extra.remove("folders");
    settlement.total_loc.get_or_insert(0);
    Some(Box::new(settlement))
}

pub(super) fn folder_names(state: &Factory) -> Vec<String> {
    state
        .folders
        .iter()
        .flatten()
        .map(|f| f.name.clone())
        .collect()
}

fn unique_name(root: &str, entries: &[Factory]) -> String {
    let path = Path::new(root);
    let base = path.file_name().and_then(|p| p.to_str()).unwrap_or(root);
    let taken: BTreeSet<_> = entries.iter().map(|entry| entry.factory.as_str()).collect();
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

pub(super) use super::domain::Town as RepoHead;
pub(super) fn repo_head(root: String) -> RepoHead {
    RepoHead::at(root)
}

pub(super) fn repo_report(root: &str, entries: &[Factory], auto: bool) -> Factory {
    head_report(&repo_head(root.to_owned()), entries, auto)
}

pub(super) fn head_report(head: &RepoHead, entries: &[Factory], auto: bool) -> Factory {
    let RepoHead {
        root,
        checkout,
        base,
        branch,
    } = head;
    Factory {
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
        repo_id: repo::git_tools::repository_id(root),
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
    }
}

/// Resolve HEAD in the selected worktree. A bare repository can have only a
/// shared Git directory, which remains the identity for every checkout.
pub(crate) fn history_root(entry: &Factory) -> Option<&str> {
    entry
        .checkout_root
        .as_ref()
        .and_then(|v| v.as_deref())
        .or(entry.repo_root.as_deref())
}

pub(super) fn load_local_settlement(entry: &mut Factory) {
    if let Some(root) = history_root(entry) {
        let web_url = repo::git_tools::web_url(root);
        let state = repo::settlement::local_settlement(root);
        entry.web_url = web_url;
        apply_settlement(entry, &state);
    }
}

pub(super) fn apply_settlement(entry: &mut Factory, state: &Value) {
    entry.settlement = public_settlement(state);
    entry.folders = schema::field(&state["folders"]);
}

pub(crate) fn ensure_repo_entry(entries: &mut Vec<Factory>, root: &str) -> String {
    let canonical = repo::checkouts::canonical_root(root);
    if let Some(entry) = entries
        .iter()
        .find(|entry| entry.repo_root.as_deref() == Some(&canonical))
    {
        return entry.factory.clone();
    }
    let mut entry = repo_report(root, entries, true);
    load_local_settlement(&mut entry);
    let name = entry.factory.clone();
    entries.push(entry);
    name
}

pub(super) fn tag_actions(
    mut recent: Vec<Activity>,
    checkout: Option<&str>,
    names: &[String],
) -> (Vec<Activity>, Option<String>) {
    let mut folder = None;
    for action in &mut recent {
        action.folder = repo::match_folder(Some(&action.text), checkout, names);
        if action.folder.is_some() {
            folder.clone_from(&action.folder);
        }
    }
    (recent, folder)
}

pub(super) fn retag_expeditions(
    expeditions: &mut [Expedition],
    metadata: &super::metadata::SnapshotMetadata,
) {
    for expedition in expeditions {
        let Some(root) = expedition.repo_root.as_deref() else {
            continue;
        };
        let Some(names) = metadata.folders.get(root).or_else(|| {
            expedition
                .canonical_repo_root
                .as_ref()
                .and_then(|r| metadata.folders.get(r))
        }) else {
            continue;
        };
        let (recent, folder) = tag_actions(
            expedition.recent.take().unwrap_or_default(),
            Some(root),
            names,
        );
        expedition.recent = Some(recent);
        expedition.folder = folder;
    }
}

fn roster(members: &[CrewMember], active: &Value) -> Vec<CrewMember> {
    let mut out = members.to_vec();
    let names: BTreeSet<_> = members.iter().map(|m| m.step.as_str()).collect();
    let stage = members
        .iter()
        .enumerate()
        .map(|(i, m)| m.stage.unwrap_or(i as i64))
        .max()
        .unwrap_or(-1)
        + 1;
    out.extend(
        active
            .as_object()
            .into_iter()
            .flat_map(|map| map.keys())
            .filter(|n| !names.contains(n.as_str()))
            .enumerate()
            .map(|(i, name)| CrewMember {
                step: name.clone(),
                kind: Some("agent".into()),
                model: Some(String::new()),
                parallel: Some(None),
                stage: Some(stage + i as i64),
                ..Default::default()
            }),
    );
    out
}

type LastSeen = BTreeMap<(String, String), String>;
static LAST_SEEN: LazyLock<Mutex<LastSeen>> = LazyLock::new(Mutex::default);

pub(super) fn crew(
    members: &[CrewMember],
    lane: &Lane,
    seen: &Value,
    names: &[String],
) -> Vec<CrewMember> {
    let active = &seen["active"];
    let now = host::fmt_iso_secs(time::OffsetDateTime::now_utc());
    roster(members, active)
        .into_iter()
        .map(|mut member| {
            let step = &member.step;
            let key = (
                lane.run
                    .as_ref()
                    .and_then(|r| r.clone())
                    .unwrap_or_default(),
                step.clone(),
            );
            let start = active.get(step);
            let last_seen = {
                let mut cache = LAST_SEEN.lock();
                if start.is_some() {
                    cache.insert(key.clone(), now.clone());
                }
                cache.get(&key).cloned()
            };
            let recent: Vec<Activity> = rows(&seen["recent"])
                .iter()
                .rev()
                .filter(|a| a["step"] == *step)
                .take(6)
                .filter_map(schema::field)
                .collect();
            let (actions, folder) = tag_actions(
                recent.into_iter().rev().collect(),
                lane.checkout.as_deref(),
                names,
            );
            member.extra.insert(
                "executions".into(),
                json!(
                    rows(&seen["executions"])
                        .iter()
                        .filter(|e| e["step"] == *step)
                        .collect::<Vec<_>>()
                ),
            );
            member.started = Some(start.and_then(Value::as_str).map(str::to_owned));
            member.active = Some(start.is_some());
            member.last_seen = Some(last_seen);
            member.recent = Some(actions);
            if folder.is_some() {
                member.folder = Some(folder);
            }
            member
        })
        .collect()
}

fn local_lane_telemetry(
    config: &FactoryBinding,
    lane: &mut Lane,
    names: &[String],
    feed: &dyn feeds::RunFeed,
) -> Value {
    let Some(id) = lane
        .run
        .as_ref()
        .and_then(|r| r.as_deref())
        .filter(|id| !id.is_empty())
    else {
        return Value::Null;
    };
    if lane.state.as_deref() != Some("running") {
        return Value::Null;
    }
    let seen = feeds::zeroshot_logs::activity_with_feed(id, false, feed);
    if let Some(step) = seen.get("step") {
        lane.step = Some(schema::field(step));
    }
    if let Some(value) = seen.get("stepStarted") {
        lane.extra.insert("stepStarted".into(), value.clone());
    }
    let workspace = config
        .lanes
        .iter()
        .any(|spec| spec.workspace && lane.lane == spec.name);
    if let Some(path) = lane.checkout.as_deref().filter(|_| !workspace)
        && let Some(diff) = repo::lane_diff(path, &config.base_branch, names)
    {
        lane.diff = Some(schema::field(&diff));
    }
    if let Some(checkpoints) = feed.checkpoints(id) {
        let has_local = checkpoints["count"].as_u64().unwrap_or(0) > 0
            || checkpoints["visited"]
                .as_array()
                .is_some_and(|v| !v.is_empty());
        if has_local || lane.checkpoints.as_ref().is_none_or(Option::is_none) {
            lane.checkpoints = Some(schema::field(&checkpoints));
        }
    } else if lane.checkpoints.as_ref().is_none_or(Option::is_none) {
        lane.checkpoints = Some(schema::field(
            &json!({"count":0,"loopIteration":0,"loopIterations":[],"visited":[]}),
        ));
    }
    seen
}

pub(super) fn lane_run_state(run: &Value) -> Option<&str> {
    if host::is_active(run) {
        Some("running")
    } else {
        host::terminal(run).0
    }
}

pub(super) fn lane_owns_run(lane: &Lane, run: &Value) -> bool {
    let id = text(run, "runId");
    !id.is_empty() && lane.run.as_ref().and_then(|r| r.as_deref()) == Some(id)
}

pub(crate) fn claimed_run_ids(entries: &[Factory]) -> BTreeSet<String> {
    let mut claimed = BTreeSet::new();
    for entry in entries {
        for workflow in entry.operations.iter().flatten().flat_map(|o| &o.workflows) {
            claimed.extend(
                workflow
                    .jobs
                    .iter()
                    .flat_map(|j| j.runs.iter().flatten())
                    .map(|r| r.id.clone())
                    .filter(|id| !id.is_empty()),
            );
        }
        claimed.extend(
            entry
                .lanes
                .iter()
                .flatten()
                .filter_map(|l| l.run.as_ref()?.clone())
                .filter(|id| !id.is_empty()),
        );
    }
    claimed
}

pub(super) fn apply_lane_states(entries: &mut [Factory], runs: &[Value]) {
    for lane in entries
        .iter_mut()
        .flat_map(|e| e.lanes.iter_mut().flatten())
    {
        if let Some(run) = runs.iter().find(|r| lane_owns_run(lane, r))
            && let Some(state) = lane_run_state(run)
        {
            lane.state = Some(state.into());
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

/// Remote feed telemetry remains authoritative. Only existing checkouts are hydrated.
pub(super) fn hydrate_lane(
    config: &FactoryBinding,
    members: &[CrewMember],
    mut lane: Lane,
    names: &[String],
    feed: &dyn feeds::RunFeed,
) -> Lane {
    let has_supplied_crew = lane.crew.as_ref().is_some_and(|rows| !rows.is_empty());
    let local_checkout = lane
        .checkout
        .as_deref()
        .filter(|p| !p.is_empty())
        .map(host::expand_tilde)
        .filter(|p| p.is_dir());
    let Some(checkout) = local_checkout else {
        if !has_supplied_crew && !members.is_empty() {
            lane.crew = Some(crew(members, &lane, &Value::Null, names));
        }
        return lane;
    };
    let seen = local_lane_telemetry(config, &mut lane, names, feed);
    if let Some(info) = repo::git_tools::git_info(&checkout) {
        lane.checkout_root = Some(Some(info.checkout_root.clone()));
        lane.branch = info.branch.clone();
        lane.worktree = Some(info.is_worktree());
        lane.extra
            .insert("canonicalRepoRoot".into(), json!(info.canonical_root));
        lane.repo_root = Some(info.canonical_root);
    }
    if has_local_activity(&seen) || !has_supplied_crew {
        lane.crew = Some(crew(members, &lane, &seen, names));
    }
    lane
}

#[cfg(test)]
mod tests {
    use super::*;

    struct LaneFeed {
        status: Option<Value>,
        calls: Mutex<Vec<&'static str>>,
    }

    impl feeds::RunFeed for LaneFeed {
        fn list(&self) -> feeds::Listing {
            unreachable!("lane hydration does not list runs")
        }
        fn status(&self, _: &str) -> Option<Value> {
            self.calls.lock().push("status");
            self.status.clone()
        }
        fn definition(&self, _: &str) -> Option<Value> {
            self.calls.lock().push("definition");
            Some(
                json!({"graph":{"root":{"kind":"step","name":"review","worker":"agent.review@1"}}}),
            )
        }
        fn history(&self, _: &str, _: Option<&str>) -> Option<Value> {
            self.calls.lock().push("history");
            Some(json!({"events":[],"nextCursor":"opaque-end","complete":true}))
        }
        fn watch(&self, _: &Value) -> Vec<Value> {
            unreachable!("activity does not trace runs")
        }
        fn logs(&self, _: &str) -> Vec<Value> {
            self.calls.lock().push("logs");
            vec![]
        }
    }

    fn running_lane(checkout: &Path) -> Lane {
        serde_json::from_value(json!({
            "lane":"main", "checkout":checkout, "state":"running", "run":"local-run",
            "step":"review", "crew":[{"step":"review","active":true}]
        }))
        .unwrap()
    }

    #[test]
    fn unavailable_lane_status_preserves_supplied_step_and_crew() {
        let checkout = tempfile::tempdir().unwrap();
        let feed = LaneFeed {
            status: None,
            calls: Mutex::new(vec![]),
        };
        let lane = running_lane(checkout.path());
        let hydrated = hydrate_lane(&FactoryBinding::default(), &[], lane.clone(), &[], &feed);
        assert_eq!(hydrated.step, lane.step);
        assert_eq!(hydrated.crew, lane.crew);
        assert_eq!(*feed.calls.lock(), ["status"]);
    }

    #[test]
    fn lanes_read_activity_only_while_expeditions_retain_run_details() {
        let checkout = tempfile::tempdir().unwrap();
        let report = json!({"runId":"local-run","atCursor":"opaque-status", "status":{
            "phase":"running","activeExecutions":[{"node":"review","startedAt":1000}]
        }});
        let feed = LaneFeed {
            status: Some(report.clone()),
            calls: Mutex::new(vec![]),
        };
        let hydrated = hydrate_lane(
            &FactoryBinding::default(),
            &[],
            running_lane(checkout.path()),
            &[],
            &feed,
        );
        assert_eq!(
            hydrated.step.as_ref().and_then(|s| s.as_deref()),
            Some("review")
        );
        assert_eq!(*feed.calls.lock(), ["status", "logs"]);
        feed.calls.lock().clear();
        let rows = expeditions(
            &[report],
            &BTreeSet::from(["local-run".into()]),
            &super::super::metadata::SnapshotMetadata::default(),
            &mut vec![],
            true,
            &feed,
        );
        let rows = schema::value(rows);
        assert_eq!(rows[0]["runDetails"]["nodes"][0]["name"], "review");
        assert_eq!(rows[0]["runDetails"]["complete"], true);
        assert_eq!(
            *feed.calls.lock(),
            ["status", "definition", "history", "logs"]
        );
    }

    #[test]
    fn hosted_lane_without_local_checkout_preserves_feed_crew_and_checkpoints() {
        let cfg = FactoryBinding {
            name: "platform-api".into(),
            base_branch: "main".into(),
            ..Default::default()
        };
        let roster = vec![
            serde_json::from_value(json!({"step": "worker", "model": "claude-sonnet"})).unwrap(),
        ];
        let supplied = json!({
            "lane": "main",
            "state": "running",
            "run": "hosted-run-99",
            "step": "review",
            "crew": [{"step": "worker", "model": "claude-sonnet", "active": true}],
            "checkpoints": {"count": 3, "loopIteration": 1, "loopIterations": [1], "visited": ["worker", "review"]}
        });
        let hydrated = schema::value(hydrate_lane(
            &cfg,
            &roster,
            serde_json::from_value(supplied.clone()).unwrap(),
            &[],
            &feeds::CliRunFeed::default(),
        ));
        assert_eq!(hydrated, supplied);

        let without_crew = json!({
            "lane": "idle",
            "state": "idle",
        });
        let filled = schema::value(hydrate_lane(
            &cfg,
            &roster,
            serde_json::from_value(without_crew).unwrap(),
            &[],
            &feeds::CliRunFeed::default(),
        ));
        assert_eq!(filled["crew"][0]["step"], "worker");
        assert_eq!(filled["crew"][0]["active"], false);
    }
}
