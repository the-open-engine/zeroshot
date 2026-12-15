use super::{SnapshotOptions, assemble, merge_runs, snapshot_once};
use crate::host::{Host, default_host, run_strings};
use serde_json::{Value, json};
use std::{cell::RefCell, path::Path};

fn git(root: &Path, args: &[&str], input: Option<&str>) {
    let mut cmd = run_strings(&["git"]);
    cmd.extend(run_strings(args));
    let result = default_host().run(&cmd, Some(root), 15, input);
    assert!(result.ok(), "{}", result.err);
}

fn deep_repo(root: &Path) {
    git(root, &["init", "-q", "-b", "main"], None);
    let mut input = String::new();
    // 256 recent, a first page of 2048, then a short second page: every paging branch.
    for i in 0..2100 {
        let content = format!("export const value = {i};\n");
        input.push_str(&format!(
            "commit refs/heads/main\ncommitter Test <t@example.invalid> {} +0000\ndata 6\nchange\nM 100644 inline src/main.ts\ndata {}\n{content}\n",
            1600000000 + i * 3600, content.len(),
        ));
    }
    git(root, &["fast-import", "--quiet"], Some(&input));
}

#[test]
fn publishes_local_then_recent_then_older_history_and_keeps_json_complete() {
    let dir = tempfile::tempdir().unwrap();
    deep_repo(dir.path());
    let paths = [dir.path().to_string_lossy().into_owned()];
    let stages = RefCell::new(Vec::new());
    let (snapshot, _) = assemble(
        &paths,
        SnapshotOptions {
            unlisted: false,
            include_agents: true,
            focus: Some(0),
            runs: Some(vec![]),
            target: crate::feeds::RunTarget::default(),
            factory_feeds: crate::feeds::FactoryFeedSet::none(),
        },
        Some(&|value, _| stages.borrow_mut().push(value)),
    );
    let stages = stages.into_inner();
    let first = &stages[0];
    assert_ne!(first["loading"], true);
    assert_eq!(first["hydrating"], true);
    assert_eq!(first["factories"][0]["folders"][0]["name"], "src");
    assert_eq!(first["factories"][0]["settlement"]["totalCommits"], 0);
    let counts: Vec<_> = stages
        .iter()
        .map(|v| {
            v["factories"][0]["settlement"]["totalCommits"]
                .as_u64()
                .unwrap()
        })
        .collect();
    assert!(counts.windows(2).all(|w| w[0] <= w[1]));
    for count in [256, 2048, 2100] {
        assert!(counts.contains(&count), "{counts:?}");
    }
    let recent = stages
        .iter()
        .find(|v| v["factories"][0]["settlement"]["totalCommits"] == 256)
        .unwrap();
    let final_state = &snapshot["factories"][0]["settlement"];
    assert_eq!(
        recent["factories"][0]["settlement"]["lastAt"],
        final_state["lastAt"]
    );
    assert_eq!(final_state["totalCommits"], 2100);
    // The frames sample these commits, so replay dates the ones between two frames by day: every day with one is kept.
    let days: Vec<i64> =
        (1_600_000_000 / 86_400..=(1_600_000_000 + 2099 * 3600) / 86_400).collect();
    assert_eq!(final_state["commitDays"], serde_json::json!(days));
    assert_eq!(final_state["totalLoc"], 1);
    assert!(snapshot["factories"][0].get("connections").is_none());
    assert_eq!(final_state["historyComplete"], true);
    assert!(snapshot.get("hydrating").is_none());
    let mut once = snapshot_once(&paths, false, Some(0), Some(vec![]));
    let exported = once["factories"][0].as_object_mut().unwrap();
    assert!(exported.remove("connections").is_some());
    assert_eq!(once["factories"], snapshot["factories"]);
    assert!(once.get("loading").is_none() && once.get("hydrating").is_none());
}

#[test]
fn unborn_repo_is_a_founding_site_with_local_districts() {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"], None);
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::create_dir(dir.path().join("node_modules")).unwrap();
    let paths = [dir.path().to_string_lossy().into_owned()];
    let snapshot = snapshot_once(&paths, false, None, Some(vec![]));
    let entry = &snapshot["factories"][0];
    assert!(entry.get("error").is_none());
    assert_eq!(entry["settlement"]["totalCommits"], 0);
    assert_eq!(entry["settlement"]["totalLoc"], 0);
    assert_eq!(entry["settlement"]["head"], Value::Null);
    assert_eq!(entry["folders"].as_array().unwrap().len(), 1);
    assert_eq!(entry["folders"][0]["name"], "src");
    assert_eq!(entry["settlement"]["timeline"], serde_json::json!([]));
}

#[test]
fn merge_runs_keeps_local_and_feed_runs_without_duplicating_run_ids() {
    let local = vec![
        json!({"runId": "local-1", "title": "Local run"}),
        json!({"runId": "shared-1", "title": "Local view of shared run"}),
    ];
    let feed = vec![
        json!({"runId": "shared-1", "title": "Feed view of shared run"}),
        json!({"runId": "hosted-1", "title": "Hosted platform run"}),
    ];
    let merged = merge_runs(local, feed);
    let ids: Vec<_> = merged.iter().filter_map(|r| r["runId"].as_str()).collect();
    assert_eq!(ids, vec!["local-1", "shared-1", "hosted-1"]);
    assert_eq!(merged[1]["title"], "Local view of shared run");
}
