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
            config_dir: dir.path().join("config"),
            unlisted: false,
            include_agents: true,
            focus: Some(0),
            runs: Some(vec![]),
            repositories: std::sync::Arc::new(super::super::GitRepositories),
            run_feeds: crate::feeds::RunFeedSet::default(),
            factory_feeds: crate::feeds::FactoryFeedSet::none(),
            agent_feeds: crate::agents::AgentFeedSet::none(),
            previous_workspaces: vec![],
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
    let mut once = snapshot_once(
        &crate::world::WorldConfig::new(dir.path())
            .paths(std::sync::Arc::new(move || paths.to_vec()))
            .include_agents(true)
            .focus(Some(0)),
        Some(vec![]),
    );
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
    let snapshot = snapshot_once(
        &crate::world::WorldConfig::new(dir.path())
            .paths(std::sync::Arc::new(move || paths.to_vec()))
            .include_agents(true),
        Some(vec![]),
    );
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

#[test]
fn publishes_repository_while_run_listing_is_blocked() {
    use crate::{
        error::Result,
        feeds::{DiscoveryOutcome, Listing, RunFeed, RunFeedSet},
    };
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    };
    use std::time::Duration;

    struct Blocked {
        entered: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<()>>,
        calls: AtomicUsize,
    }
    impl RunFeed for Blocked {
        fn source(&self) -> &str {
            "local"
        }
        fn list(&self) -> Listing {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.entered.send(()).unwrap();
            self.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(15))
                .unwrap();
            Listing {
                runs: Some(vec![]),
                outcome: DiscoveryOutcome::Ready,
            }
        }
        fn status(&self, _: &str) -> Result<Value> {
            unreachable!()
        }
        fn definition(&self, _: &str) -> Result<Value> {
            unreachable!()
        }
        fn history(&self, _: &str, _: Option<&str>) -> Result<Value> {
            unreachable!()
        }
        fn logs(&self, _: &str, _: &str) -> Result<Vec<Value>> {
            unreachable!()
        }
        fn checkpoints(&self, _: &str) -> Result<Value> {
            unreachable!()
        }
    }
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"], None);
    std::fs::create_dir(dir.path().join("src")).unwrap();
    let paths = [dir.path().to_string_lossy().into_owned()];
    let (entered, waiting) = mpsc::channel();
    let (release, receiver) = mpsc::channel();
    let (publish, published) = mpsc::channel();
    let reader = Arc::new(Blocked {
        entered,
        release: Mutex::new(receiver),
        calls: AtomicUsize::new(0),
    });
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            assemble(
                &paths,
                SnapshotOptions {
                    config_dir: dir.path().join("config"),
                    unlisted: false,
                    include_agents: false,
                    focus: None,
                    runs: None,
                    repositories: Arc::new(super::super::GitRepositories),
                    run_feeds: RunFeedSet::new(vec![reader.clone()]),
                    factory_feeds: crate::feeds::FactoryFeedSet::none(),
                    agent_feeds: crate::agents::AgentFeedSet::none(),
                    previous_workspaces: vec![],
                },
                Some(&|snapshot, _| {
                    let _ = publish.send(snapshot);
                }),
            )
        });
        waiting.recv_timeout(Duration::from_secs(5)).unwrap();
        let first = published.recv_timeout(Duration::from_secs(2));
        // Always release and join, including on the old implementation's failing control.
        release.send(()).unwrap();
        let (snapshot, _) = worker.join().unwrap();
        let first = first.expect("run listing blocked the initial repository map");
        assert_ne!(first["loading"], true);
        assert_eq!(first["hydrating"], true);
        assert_eq!(first["factories"][0]["folders"][0]["name"], "src");
        assert_eq!(
            snapshot["factories"][0]["folders"],
            first["factories"][0]["folders"]
        );
        assert_eq!(
            snapshot["factories"][0]["settlement"]["historyComplete"],
            true
        );
        assert_eq!(reader.calls.load(Ordering::SeqCst), 1);
    });
}

#[test]
fn custom_hosted_feed_preserves_run_timeline_and_active_run_details() {
    use crate::feeds::{
        FACTORY_FEED_VERSION, FactoryFeed, FactoryFeedEntry, FactoryFeedPayload, FactoryFeedSet,
    };
    use crate::world::schema;
    use std::sync::Arc;

    struct HostedFeed;
    impl FactoryFeed for HostedFeed {
        fn snapshot(&self) -> crate::error::Result<FactoryFeedPayload> {
            Ok(FactoryFeedPayload {
                version: FACTORY_FEED_VERSION,
                runs: vec![
                    json!({
                        "runId": "hosted-done-1",
                        "title": "Platform: nightly check",
                        "status": { "phase": "terminal" }
                    }),
                    json!({
                        "runId": "hosted-live-1",
                        "title": "Live review run",
                        "status": { "phase": "running" },
                        "attachedTo": "acme/payments",
                        "started": "2026-12-15T10:00:00Z",
                        "runDetails": {
                            "factoryId": "fac-1",
                            "graphId": "g-1"
                        }
                    }),
                ],
                factories: vec![FactoryFeedEntry {
                    name: "acme/payments".into(),
                    title_prefix: Some("Platform:".into()),
                    web_url: Some("https://github.com/acme/payments".into()),
                    run_timeline: vec![schema::Run {
                        id: "hosted-done-1".into(),
                        title: Some("Platform: nightly check".into()),
                        started: Some(Some("2026-12-15T09:00:00Z".into())),
                        ended: Some(Some("2026-12-15T09:05:00Z".into())),
                        state: Some("succeeded".into()),
                        outcome: Some("succeeded".into()),
                        steps: Some(schema::RunSteps::V1(vec![(
                            "review".into(),
                            Some(1000),
                            Some(2000),
                        )])),
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
                ..Default::default()
            })
        }
        fn label(&self) -> String {
            "platform".into()
        }
        fn cache_key(&self) -> String {
            "target:platform".into()
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let feeds = FactoryFeedSet::none().with_feed(Arc::new(HostedFeed));
    let (snapshot, _) = assemble(
        &[],
        SnapshotOptions {
            config_dir: dir.path().join("config"),
            unlisted: false,
            include_agents: false,
            focus: None,
            runs: Some(vec![]),
            repositories: std::sync::Arc::new(super::super::GitRepositories),
            run_feeds: crate::feeds::RunFeedSet::default(),
            factory_feeds: feeds,
            agent_feeds: crate::agents::AgentFeedSet::none(),
            previous_workspaces: vec![],
        },
        None,
    );
    let factory = &snapshot["factories"][0];
    assert_eq!(factory["factory"], "acme/payments");
    assert_eq!(factory["runTimeline"].as_array().unwrap().len(), 1);
    assert_eq!(
        factory["runTimeline"][0]["id"],
        crate::feeds::public_run_id("factory:target:platform", "hosted-done-1")
    );
    assert_eq!(factory["runTimeline"][0]["started"], "2026-12-15T09:00:00Z");
    assert_eq!(
        factory["runTimeline"][0]["steps"],
        json!([["review", 1000, 2000]])
    );
    let expeditions = snapshot["expeditions"].as_array().unwrap();
    assert_eq!(expeditions.len(), 1);
    assert_eq!(expeditions[0]["origin"]["id"], "hosted-live-1");
    assert_eq!(expeditions[0]["attachedTo"], "acme/payments");
    assert_eq!(expeditions[0]["runDetails"]["factoryId"], "fac-1");
}
