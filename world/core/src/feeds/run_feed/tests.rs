use super::*;
use crate::feeds::{
    DiscoveryOutcome, FactoryFeed, FactoryFeedEntry, FactoryFeedPayload, FactoryFeedSet,
};
use crate::world::{WorldConfig, snapshot_once, WorldSnapshot};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Fixture {
    source: &'static str,
    data: Value,
    stage: AtomicUsize,
    calls: parking_lot::Mutex<Vec<String>>,
}

impl Fixture {
    fn new() -> Arc<Self> {
        Self::named("local")
    }
    fn named(source: &'static str) -> Arc<Self> {
        let mut data: Value =
            serde_json::from_str(include_str!("../../../tests/fixtures/zeroshot-run.json"))
                .unwrap();
        // Keep retention checks independent of the calendar while preserving event intervals.
        let started =
            (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64 - 3_600_000;
        let original = data["events"][0]["recordedAt"].as_i64().unwrap();
        for event in data["events"].as_array_mut().unwrap() {
            event["recordedAt"] = json!(started + event["recordedAt"].as_i64().unwrap() - original);
        }
        data["definition"]["createdAt"] = json!(started);
        Arc::new(Self {
            source,
            data,
            stage: AtomicUsize::new(0),
            calls: Default::default(),
        })
    }
    fn available(&self) -> usize {
        if self.stage.load(Ordering::SeqCst) == 0 {
            self.data["repairCursor"].as_u64().unwrap() as usize
        } else {
            super::super::items(&self.data["events"]).len()
        }
    }
    fn note(&self, method: &str) {
        self.calls.lock().push(method.into());
    }
}

impl RunFeed for Fixture {
    fn source(&self) -> &str {
        self.source
    }
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(1800000000).unwrap()
    }
    fn list(&self) -> Listing {
        self.note("list");
        Listing {
            runs: Some(self.data["listing"].as_array().cloned().unwrap_or_else(|| {
                vec![
                    json!({"runId":self.data["runId"],"title":"Repair","attachedTo":"demo"}),
                    json!({"runId":self.data["runId"]}),
                    json!({"broken":true}),
                    json!({"runId":"bad-revision","revision":42}),
                ]
            })),
            outcome: DiscoveryOutcome::Ready,
        }
    }
    fn status(&self, _: &str) -> Result<Value> {
        self.note("status");
        Ok(
            json!({"atCursor":format!("opaque:{}",self.available()),"historyRevision":format!("revision:{}",self.stage.load(Ordering::SeqCst)),"parentRunId":"parent",
            "status":{"phase":if self.stage.load(Ordering::SeqCst) == 0 {"running"} else {"finished"},
            "activeExecutions":[],"terminalResult":{"status":"failed","reason":"after_delivery"},
            "metadata":{"deliveryReceipt":self.data["delivery"]}}}),
        )
    }
    fn definition(&self, _: &str) -> Result<Value> {
        self.note("definition");
        let mut definition = self.data["definition"].clone();
        definition["historyRevision"] =
            json!(format!("revision:{}", self.stage.load(Ordering::SeqCst)));
        Ok(definition)
    }
    fn history(&self, _: &str, after: Option<&str>) -> Result<Value> {
        self.note("history");
        if self.stage.load(Ordering::SeqCst) == 2 {
            return Err(WorldError::External("stale remote revision".into()));
        }
        let events = super::super::items(&self.data["events"]);
        let start = after
            .map(|cursor| events.iter().position(|e| e["cursor"] == cursor).unwrap() + 1)
            .unwrap_or(0);
        let end = self.available().min(start + 4);
        Ok(
            json!({"events":events[start..end],"nextCursor":events[end-1]["cursor"],"complete":end==self.available()}),
        )
    }
    fn logs(&self, _: &str, _: &str) -> Result<Vec<Value>> {
        self.note("logs");
        Ok(vec![])
    }
    fn checkpoints(&self, _: &str) -> Result<Value> {
        self.note("checkpoints");
        Ok(json!({"checkpoints":[]}))
    }
}

struct Town;
impl FactoryFeed for Town {
    fn snapshot(&self) -> Result<FactoryFeedPayload> {
        Ok(FactoryFeedPayload {
            version: 1,
            factories: vec![FactoryFeedEntry {
                name: "demo".into(),
                ..Default::default()
            }],
            ..Default::default()
        })
    }
}

fn workflow_history_remains_scoped(injected: bool) {
    struct Workflows;
    impl FactoryFeed for Workflows {
        fn snapshot(&self) -> Result<FactoryFeedPayload> {
            Ok(serde_json::from_value(json!({"version":1,"factories":[{
                "name":"demo","operations":{"workflows":[
                    {"name":"nightly","jobs":[]}, {"name":"nightly-digest","jobs":[]},
                    {"name":"","jobs":[]}
                ]}
            }]}))
            .unwrap())
        }
    }
    let mut fixture = Fixture::new();
    fixture.stage.store(1, Ordering::SeqCst);
    let now = (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64;
    let runs: Vec<_> = [
        "nightly job 1",
        "NIGHTLY/2",
        "Nightly: job 3",
        "scheduled NIGHTLY job 4",
        "nightly",
        "nightly-digest: send",
        "nightlyish job 6",
        "scheduled nightly work",
        "unrelated job 7",
    ]
    .iter()
    .enumerate()
    .map(|(i, title)| {
        json!({
            "runId":format!("workflow-{i}"),"title":title,"state":"failed",
            "startedMs":now-1000,"endedMs":now,
            "status":{"phase":"finished","terminalResult":{"status":"failed"}},
            "origin":{"source":"local","id":format!("workflow-{i}")},
            "runDetails":{"nodes":[],"executions":[],"complete":true}
        })
    })
    .collect();
    Arc::get_mut(&mut fixture).unwrap().data["listing"] = json!(runs);
    let dir = tempfile::tempdir().unwrap();
    let config = WorldConfig::new(dir.path())
        .factory_feeds(FactoryFeedSet::none().with_feed(Arc::new(Workflows)))
        .run_feeds(RunFeedSet::new(vec![fixture.clone()]));
    let snapshot = snapshot_once(&config, (!injected).then(|| runs.clone()));
    let groups = snapshot["factories"][0]["operations"]["workflows"]
        .as_array()
        .unwrap();
    let ids = |group: &Value| {
        super::super::items(&group["jobs"])
            .iter()
            .flat_map(|job| super::super::items(&job["runs"]))
            .map(|run| run["id"].as_str().unwrap().to_owned())
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(
        ids(&groups[0]),
        (0..5).map(|i| format!("workflow-{i}")).collect(),
        "{snapshot}"
    );
    assert_eq!(ids(&groups[1]), ["workflow-5".into()].into());
    assert!(ids(&groups[2]).is_empty());
    assert_eq!(
        fixture
            .calls
            .lock()
            .iter()
            .filter(|call| *call == "status")
            .count(),
        if injected { 6 } else { 0 }
    );
}

#[test]
fn injected_workflow_runs_remain_in_selected_factory_history() {
    workflow_history_remains_scoped(true);
}

#[test]
fn supplied_workflow_runs_remain_in_selected_factory_history() {
    workflow_history_remains_scoped(false);
}

#[test]
fn injected_runs_retain_retry_evidence_and_recover_without_duplicates() {
    let fixture = Fixture::new();
    let dir = tempfile::tempdir().unwrap();
    let feeds = RunFeedSet::new(vec![fixture.clone()]);
    let config = WorldConfig::new(dir.path())
        .factory_feeds(FactoryFeedSet::none().with_feed(Arc::new(Town)))
        .run_feeds(feeds);
    let first = snapshot_once(&config, None);
    let run = &first["expeditionTimeline"][0];
    assert_eq!(first["expeditionTimeline"].as_array().unwrap().len(), 1);
    assert_eq!(run["runDetails"]["executions"].as_array().unwrap().len(), 4);
    assert_eq!(run["runDetails"]["executions"][3]["state"], "running");
    fixture.stage.store(2, Ordering::SeqCst);
    let failed = snapshot_once(&config, None);
    assert_eq!(failed["expeditionTimeline"][0]["run"], run["run"]);
    assert_eq!(
        failed["expeditionTimeline"][0]["runDetails"]["complete"],
        false
    );
    assert_eq!(
        failed["expeditionTimeline"][0]["runDetails"]["unavailable"],
        true
    );
    // A revision change bypasses read backoff and stages a fresh, complete history.
    fixture.stage.store(1, Ordering::SeqCst);
    let complete = snapshot_once(&config, None);
    let final_run = &complete["expeditionTimeline"][0];
    assert_eq!(final_run["run"], run["run"]);
    assert_eq!(final_run["outcome"], "failed");
    assert_eq!(
        final_run["runDetails"]["delivery"]["links"]["url"],
        fixture.data["delivery"]["links"]["url"]
    );
    assert_eq!(
        final_run["runDetails"]["executions"]
            .as_array()
            .unwrap()
            .len(),
        7
    );
    assert_eq!(final_run["runDetails"]["complete"], true);
    assert!(
        complete["factories"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["error"].as_str().is_some_and(|e| e.contains("malformed")))
    );
    let (_, public) = WorldSnapshot::publish_public(complete).unwrap();
    let public = String::from_utf8(public).unwrap();
    assert!(!public.contains("after_delivery") && !public.contains("parentRunId"));
}

#[test]
fn finished_runs_skip_live_logs_and_resume_polling_when_active() {
    let mut fixture = Fixture::new();
    Arc::get_mut(&mut fixture).unwrap().data["listing"] = json!([{"runId":fixture.data["runId"]}]);
    let feeds = RunFeedSet::new(vec![fixture.clone()]);
    let mut finished = Value::Null;
    for (stage, logs) in [(0, 1), (1, 1), (1, 1), (0, 2)] {
        fixture.stage.store(stage, Ordering::SeqCst);
        let result = feeds.read(vec![], feeds.list(true), &|_| true);
        let run = &result.contributions[0].record;
        assert_eq!(
            fixture
                .calls
                .lock()
                .iter()
                .filter(|call| *call == "logs")
                .count(),
            logs
        );
        assert!(
            !run["runDetails"]["executions"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        if stage == 1 {
            assert_eq!(run["state"], "failed");
            assert_eq!(run["runDetails"]["complete"], true);
            if finished.is_null() {
                finished = run["runDetails"].clone();
            } else {
                assert_eq!(run["runDetails"], finished);
            }
        } else {
            assert_eq!(run["state"], "running");
        }
    }
}

#[test]
fn finished_local_lanes_skip_live_logs_despite_stale_factory_state() {
    let mut fixture = Fixture::new();
    let id = fixture.data["runId"].clone();
    Arc::get_mut(&mut fixture).unwrap().data["listing"] = json!([{"runId":id}]);
    let dir = tempfile::tempdir().unwrap();
    let checkout = dir.path().canonicalize().unwrap();
    let factory = PartialFactoryFeed::new("demo", Some(&checkout));
    *factory.payload.lock() = json!({"version":1,"factories":[{
        "name":"demo","runTimeline":[{"id":id,"origin":{"source":"local"}}],
        "lanes":[{"lane":"local","state":"running","run":id,"checkout":checkout}]
    }]});
    let config = WorldConfig::new(dir.path().join("config"))
        .factory_feeds(FactoryFeedSet::none().with_feed(factory))
        .run_feeds(RunFeedSet::new(vec![fixture.clone()]));
    let mut finished = Value::Null;
    for (index, (stage, logs)) in [(1, 0), (1, 0), (1, 0), (0, 2), (1, 2)]
        .into_iter()
        .enumerate()
    {
        fixture.stage.store(stage, Ordering::SeqCst);
        let snapshot = snapshot_once(&config, None);
        let entry = &snapshot["factories"][0];
        let run = &entry["runTimeline"][0];
        assert_eq!(run["id"], id);
        assert!(entry["lanes"][0]["checkpoints"].is_object());
        let calls = fixture.calls.lock();
        assert_eq!(calls.iter().filter(|call| *call == "logs").count(), logs);
        assert_eq!(
            calls.iter().filter(|call| *call == "checkpoints").count(),
            index + 1
        );
        if stage == 1 {
            assert_eq!(entry["lanes"][0]["state"], "failed");
            assert_eq!(run["runDetails"]["complete"], true);
            assert_eq!(run["runDetails"]["executions"].as_array().unwrap().len(), 7);
            if finished.is_null() {
                finished = run["runDetails"].clone();
            } else {
                assert_eq!(run["runDetails"], finished);
            }
        } else {
            assert_eq!(entry["lanes"][0]["state"], "running");
        }
    }
}

fn claimed_local_runs_keep_canonical_evidence(route: &'static str) {
    struct ClaimedFactory(&'static str, String);
    impl FactoryFeed for ClaimedFactory {
        fn snapshot(&self) -> Result<FactoryFeedPayload> {
            let mut factory = json!({"name":"demo"});
            if self.0 == "workflow" {
                factory["operations"] = json!({"workflows":[{"name":"nightly","jobs":[]}]});
            } else if self.0 == "prefix" {
                factory["titlePrefix"] = json!("nightly");
            } else {
                factory["runTimeline"] = json!([{"id":self.1,"state":"running","title":"Feed title", "providerTag":"retained", "jobTitle":"Provider job", "origin":{"source":"local"}}]);
            }
            Ok(serde_json::from_value(json!({"version":1,"factories":[factory]})).unwrap())
        }
    }
    let mut fixture = Fixture::new();
    let data = &mut Arc::get_mut(&mut fixture).unwrap().data;
    data["listing"] = json!([{"runId":data["runId"],"title":"nightly job 1","attachedTo":"demo","revision":"admitted-r1"}]);
    // Keep one completion without its start through every refresh.
    data["events"].as_array_mut().unwrap().remove(1);
    let feeds = RunFeedSet::new(vec![fixture.clone()]);
    let dir = tempfile::tempdir().unwrap();
    let control = WorldConfig::new(dir.path())
        .factory_feeds(FactoryFeedSet::none().with_feed(Arc::new(Town)))
        .run_feeds(feeds.clone());
    let claimed = WorldConfig::new(dir.path())
        .factory_feeds(FactoryFeedSet::none().with_feed(Arc::new(ClaimedFactory(
            route,
            fixture.data["runId"].as_str().unwrap().into(),
        ))))
        .run_feeds(feeds);
    let path = if route == "workflow" {
        "/factories/0/operations/workflows/0/jobs/0/runs/0"
    } else {
        "/factories/0/runTimeline/0"
    };
    for stage in [0, 1, 1] {
        fixture.stage.store(stage, Ordering::SeqCst);
        let expected = snapshot_once(&control, None);
        let expected = &expected["expeditionTimeline"][0];
        let snapshot = snapshot_once(&claimed, None);
        assert!(super::super::items(&snapshot["expeditionTimeline"]).is_empty());
        let row = snapshot.pointer(path).unwrap();
        assert_eq!(row["id"], expected["run"]);
        for key in [
            "runDetails",
            "origin",
            "parentRunId",
            "revision",
            "startedMs",
            "endedMs",
        ] {
            assert_eq!(row[key], expected[key], "{key}, stage {stage}");
        }
        assert_eq!(row["runDetails"]["complete"], false);
        if route == "reference" {
            assert_eq!(row["providerTag"], "retained");
            assert_eq!(row["title"], "Feed title");
            assert_eq!(row["jobTitle"], "Provider job");
        }
        if stage == 1 {
            assert_eq!(row["state"], "failed");
            assert_eq!(row["outcome"], "failed");
            assert_eq!(row["runDetails"]["result"]["status"], "failed");
            assert_eq!(row["runDetails"]["executions"].as_array().unwrap().len(), 7);
            assert_eq!(
                row["runDetails"]["delivery"]["links"]["url"],
                fixture.data["delivery"]["links"]["url"]
            );
        }
        let (_, bytes) = WorldSnapshot::publish(snapshot.clone()).unwrap();
        let roundtrip: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            roundtrip.pointer(path).unwrap()["runDetails"],
            row["runDetails"]
        );
        let (_, public) = WorldSnapshot::publish_public(snapshot).unwrap();
        let public = String::from_utf8(public).unwrap();
        assert!(
            !public.contains("after_delivery")
                && !public.contains("parentRunId")
                && !public.contains("admitted-r1")
        );
    }
}

#[test]
fn workflow_claims_preserve_canonical_local_execution_evidence() {
    claimed_local_runs_keep_canonical_evidence("workflow");
}

#[test]
fn title_prefix_claims_preserve_canonical_local_execution_evidence() {
    claimed_local_runs_keep_canonical_evidence("prefix");
}

#[test]
fn existing_timeline_references_preserve_canonical_local_execution_evidence() {
    claimed_local_runs_keep_canonical_evidence("reference");
}

#[test]
fn supplied_history_uses_the_same_reader_without_local_probes() {
    let feeds = RunFeedSet::default();
    let supplied = |complete, executions| {
        vec![RunContribution {
            source: "hosted:demo".into(),
            id: "same".into(),
            record: json!({"runId":"same","parentRunId":"parent","runDetails":{
        "nodes":[],"executions":executions,"complete":complete,"observations":[{"at":10,"phase":"running"}],
        "delivery":{"url":"https://example.invalid/pull/1"}}}),
        }]
    };
    let first = feeds.read(supplied(false,json!([{"id":"try-1","node":"worker","instance":"1","attempt":1,"state":"running","startedAt":10}])),vec![], &|_| true);
    let second = feeds.read(supplied(false,json!([{"id":"try-1","node":"worker","instance":"1","attempt":1,"state":"completed","endedAt":20},
        {"id":"try-2","node":"worker","instance":"1","attempt":2,"state":"running","startedAt":30}])),vec![], &|_| true);
    assert_eq!(first.contributions[0].id, second.contributions[0].id);
    let run = &second.contributions[0].record;
    assert_eq!(run["runDetails"]["executions"].as_array().unwrap().len(), 2);
    assert_eq!(
        run["steps"],
        json!([["worker", 10, 20], ["worker", 30, null]])
    );
    assert_eq!(run["runDetails"]["complete"], false);
    let partial = feeds.read(
        vec![RunContribution {
            source: "hosted:demo".into(),
            id: "same".into(),
            record: json!({}),
        }],
        vec![],
        &|_| true,
    );
    assert_eq!(
        partial.contributions[0].record["parentRunId"],
        public_run_id("hosted:demo", "parent")
    );
    assert_eq!(
        partial.contributions[0].record["runDetails"]["executions"],
        run["runDetails"]["executions"]
    );
    assert_eq!(
        run["runDetails"]["observations"].as_array().unwrap().len(),
        1
    );
}

struct Repositories;
impl crate::world::RepositoryReader for Repositories {
    fn head(&self, path: &str) -> Result<crate::world::RepositoryHead> {
        if path == "broken" {
            return Err(WorldError::External("checkout unavailable".into()));
        }
        Ok(crate::world::RepositoryHead {
            root: path.into(),
            id: Some(format!("fixture:{path}")),
            checkout: None,
            base: "main".into(),
            branch: None,
        })
    }
    fn local(&self, entry: &mut Value) {
        entry["settlement"] = json!({"head":"fixture","totalCommits":1});
    }
    fn complete(&self, entry: &mut Value, _: &mut dyn FnMut(&Value)) {
        entry["settlement"]["historyComplete"] = json!(true);
    }
}

#[test]
fn failed_checkout_and_failed_provider_leave_unrelated_repository_complete() {
    struct Failed;
    impl RunFeed for Failed {
        fn source(&self) -> &str {
            "remote"
        }
        fn list(&self) -> Listing {
            Listing {
                runs: None,
                outcome: DiscoveryOutcome::Failed(
                    crate::world::schema::RunDiscoveryReason::ExitFailed,
                ),
            }
        }
        fn status(&self, _: &str) -> Result<Value> {
            panic!("failed listing must not read runs")
        }
        fn definition(&self, _: &str) -> Result<Value> {
            panic!("failed listing must not read history")
        }
        fn history(&self, _: &str, _: Option<&str>) -> Result<Value> {
            panic!("failed listing must not read history")
        }
        fn logs(&self, _: &str, _: &str) -> Result<Vec<Value>> {
            panic!("failed listing must not read logs")
        }
        fn checkpoints(&self, _: &str) -> Result<Value> {
            panic!("failed listing must not read checkpoints")
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let config = WorldConfig::new(dir.path())
        .paths(Arc::new(|| vec!["healthy".into(), "broken".into()]))
        .repositories(Arc::new(Repositories))
        .run_feeds(RunFeedSet::new(vec![Arc::new(Failed)]));
    let snapshot = snapshot_once(&config, None);
    let rows = snapshot["factories"].as_array().unwrap();
    let healthy = rows.iter().find(|r| r["factory"] == "healthy").unwrap();
    assert_eq!(healthy["settlement"]["historyComplete"], true);
    assert_eq!(rows.iter().filter(|r| !r["error"].is_null()).count(), 2);
    assert_eq!(snapshot["runDiscovery"]["state"], "unavailable");
}

#[test]
fn cli_adapter_and_injected_reader_project_the_same_execution_history() {
    use crate::host::{CmdResult, Host};
    struct Cli(Arc<Fixture>);
    impl Host for Cli {
        fn now(&self) -> OffsetDateTime {
            self.0.now()
        }
        fn run(
            &self,
            args: &[String],
            _: Option<&std::path::Path>,
            _: u64,
            _: Option<&str>,
        ) -> CmdResult {
            assert_eq!(args[0], "zeroshot");
            let value = match args[1].as_str() {
                "list" => {
                    let mut runs = self.0.list().runs.unwrap();
                    runs.retain(|r| r["runId"].is_string());
                    json!({"runs":runs})
                }
                "status" => self.0.status(&args[2]).unwrap(),
                "history" if args[2] == "--help" => {
                    return CmdResult {
                        code: 0,
                        out: "--definition".into(),
                        err: String::new(),
                    };
                }
                "history" if args.iter().any(|a| a == "--definition") => {
                    self.0.definition(&args[2]).unwrap()
                }
                "history" => self
                    .0
                    .history(
                        &args[2],
                        args.iter()
                            .position(|a| a == "--after")
                            .map(|i| args[i + 1].as_str()),
                    )
                    .unwrap(),
                other => panic!("unexpected command {other}"),
            };
            CmdResult {
                code: 0,
                out: value.to_string(),
                err: String::new(),
            }
        }
        fn stream_lines(&self, args: &[String], _: u64, _: bool) -> Vec<String> {
            assert_eq!(args[1], "logs");
            vec![]
        }
    }
    let fixture = Fixture::new();
    fixture.stage.store(1, Ordering::SeqCst);
    let direct_feeds = RunFeedSet::new(vec![fixture.clone()]);
    let direct = direct_feeds.read(vec![], direct_feeds.list(true), &|_| true);
    let cli_feeds = RunFeedSet::new(vec![Arc::new(CliRunFeed::new(
        Arc::new(Cli(fixture)),
        RunTarget::Local,
    ))]);
    let cli = cli_feeds.read(vec![], cli_feeds.list(true), &|_| true);
    assert_eq!(direct.contributions[0].record, cli.contributions[0].record);
}

#[test]
fn source_namespaces_and_parent_links_stay_stable_across_refreshes() {
    let feeds = RunFeedSet::new(vec![Fixture::named("first"), Fixture::named("second")]);
    let first = feeds.read(vec![], feeds.list(true), &|_| true);
    let next = feeds.read(vec![], feeds.list(true), &|_| true);
    assert_eq!(first.contributions.len(), 2);
    assert_ne!(
        first.contributions[0].record["runId"],
        first.contributions[1].record["runId"]
    );
    for (a, b) in first.contributions.iter().zip(&next.contributions) {
        assert_eq!(a.record["runId"], b.record["runId"]);
        assert_eq!(
            a.record["runDetails"]["executions"],
            b.record["runDetails"]["executions"]
        );
        assert_eq!(
            a.record["parentRunId"],
            feeds
                .feeds
                .iter()
                .find(|f| f.source() == a.source)
                .unwrap()
                .public_id("parent")
        );
    }
}

#[test]
fn cli_log_tail_is_bounded_and_resumes_only_from_delivered_opaque_cursors() {
    use crate::host::CmdResult;
    struct Logs(parking_lot::Mutex<Vec<Vec<String>>>);
    impl Host for Logs {
        fn now(&self) -> OffsetDateTime {
            OffsetDateTime::UNIX_EPOCH
        }
        fn run(
            &self,
            _: &[String],
            _: Option<&std::path::Path>,
            _: u64,
            _: Option<&str>,
        ) -> CmdResult {
            panic!("log reads do not need another command")
        }
        fn stream_lines(&self, args: &[String], _: u64, _: bool) -> Vec<String> {
            let mut calls = self.0.lock();
            let poll = calls.len();
            calls.push(args.to_vec());
            if poll > 0 {
                assert_eq!(args[3..], ["--after", "opaque/log/124:position"]);
            } else {
                assert_eq!(args, ["zeroshot", "logs", "run"]);
            }
            let indices: Vec<_> = match poll {
                0 => (0..125).collect(),
                1 => vec![],
                _ => vec![125],
            };
            indices.into_iter().map(|i| json!({"cursor":format!("opaque/log/{i}:position"),"record":{"message":format!("line {i}")}}).to_string()).collect()
        }
    }
    let feed = CliRunFeed::new(Arc::new(Logs(Default::default())), RunTarget::Local);
    let first = feed.logs("run", "unrelated-status-cursor:9000").unwrap();
    assert_eq!(first.len(), 60);
    assert_eq!(first[0]["record"]["message"], "line 65");
    assert_eq!(
        feed.logs("run", "unrelated-status-cursor:9001").unwrap(),
        first
    );
    let next = feed.logs("run", "unrelated-status-cursor:9002").unwrap();
    assert_eq!(next.len(), 60);
    assert_eq!(next[0]["record"]["message"], "line 66");
    assert_eq!(next[59]["record"]["message"], "line 125");
}

fn snapshot_details(feeds: &RunFeedSet, details: Value) -> Value {
    let read = feeds.read(
        vec![RunContribution {
            source: "fixture:history".into(),
            id: "same".into(),
            record: json!({"runDetails":details}),
        }],
        vec![],
        &|_| true,
    );
    assert_eq!(read.contributions.len(), 1);
    read.contributions[0].record["runDetails"].clone()
}

#[test]
fn supplied_observations_stay_bounded_across_sliding_snapshot_windows() {
    let feeds = RunFeedSet::default();
    let executions: Vec<_> = (0..300)
        .map(|i| json!({"id":format!("attempt-{i}"),"node":"worker","state":"completed","startedAt":i,"endedAt":i+1}))
        .collect();
    let mut latest = Value::Null;
    for end in [256, 320, 512, 576] {
        let observations: Vec<_> = (end - 256..end)
            .rev()
            .map(|at| json!({"at":at,"phase":"running","active":[{"node":format!("step-{at}")}]}))
            .collect();
        let supplied_executions = if latest.is_null() {
            executions.clone()
        } else {
            vec![]
        };
        latest = snapshot_details(
            &feeds,
            json!({"complete":false,"observations":observations,"executions":supplied_executions}),
        );
        let timestamps: Vec<_> = super::super::items(&latest["observations"])
            .iter()
            .map(|row| row["at"].as_i64().unwrap())
            .collect();
        assert_eq!(timestamps, (end - 256..end).collect::<Vec<_>>());
        assert_eq!(latest["executions"], json!(executions));
        assert_eq!(latest["complete"], false);
    }
    let stale = snapshot_details(
        &feeds,
        json!({"complete":false,"observations":[{"at":0,"phase":"running"}]}),
    );
    assert_eq!(stale, latest);
    assert_eq!(snapshot_details(&feeds, json!({"complete":false})), latest);
}

#[test]
fn oversized_supplied_observations_are_deduplicated_sorted_and_bounded() {
    let feeds = RunFeedSet::default();
    let mut observations: Vec<_> = (0..300)
        .rev()
        .map(|at| json!({"at":at,"phase":"running"}))
        .collect();
    observations.push(observations[0].clone());
    let details = snapshot_details(
        &feeds,
        json!({"complete":false,"observations":observations}),
    );
    let timestamps: Vec<_> = super::super::items(&details["observations"])
        .iter()
        .map(|row| row["at"].as_i64().unwrap())
        .collect();
    assert_eq!(timestamps, (44..300).collect::<Vec<_>>());
    assert_eq!(snapshot_details(&feeds, json!({"complete":false})), details);
}

#[test]
fn supplied_history_replacement_does_not_borrow_an_earlier_interval() {
    for changed in ["part", "revision"] {
        for in_report in [false, true] {
            let read = |feeds: &RunFeedSet, mut details: Value| {
                let mut report = json!({"runDetails":details});
                if in_report {
                    details = report["runDetails"].clone();
                    let fields = details.as_object_mut().unwrap();
                    report["currentPartId"] = fields.remove("part").unwrap();
                    report["historyRevision"] = fields.remove("revision").unwrap();
                    report["runDetails"] = details;
                }
                let rows = feeds.read(
                    vec![RunContribution {
                        source: "fixture:history".into(),
                        id: "same".into(),
                        record: report,
                    }],
                    vec![],
                    &|_| true,
                );
                rows.contributions[0].record["runDetails"].clone()
            };
            let feeds = RunFeedSet::default();
            let initial = json!({"part":"p1","revision":"r1","graphId":"old-graph","nodes":[{"name":"old-worker"}],
                "phase":"running","complete":true,"observations":[{"at":10,"phase":"running"}],
                "executions":[{"id":"try1","node":"worker","state":"running","startedAt":10}]});
            read(&feeds, initial);
            let same_history = read(
                &feeds,
                json!({"part":"p1","revision":"r1","complete":true,"executions":[{"id":"try1","node":"worker","state":"completed","endedAt":20}]}),
            );
            assert_eq!(same_history["executions"][0]["startedAt"], 10);
            assert_eq!(same_history["complete"], true);
            let mut replacement = json!({"part":"p1","revision":"r1","graphId":"replacement-graph","nodes":[{"name":"new-worker"}],
                "phase":"finished","complete":true,"observations":[{"at":20,"phase":"finished"}],
                "executions":[{"id":"try1","node":"worker","state":"completed","endedAt":20}]});
            replacement[changed] = json!("replacement");
            let cold = read(&RunFeedSet::default(), replacement.clone());
            let warm = read(&feeds, replacement.clone());
            assert_eq!(warm, cold, "{changed}, report markers: {in_report}");
            assert_eq!(warm["complete"], false);
            assert!(warm["executions"][0]["startedAt"].is_null());
            assert_eq!(warm["observations"].as_array().unwrap().len(), 1);
            assert_eq!(read(&feeds, replacement), cold);
            // Sparse snapshots within a history retain its compatibility markers.
            let sparse = snapshot_details(&feeds, json!({"complete":false,"executions":[]}));
            assert_eq!(sparse["part"], cold["part"]);
            assert_eq!(sparse["revision"], cold["revision"]);
        }
    }
}

#[test]
fn stale_snapshot_start_cannot_resurrect_a_completed_execution() {
    let feeds = RunFeedSet::default();
    snapshot_details(
        &feeds,
        json!({"executions":[{"id":"try1","node":"worker","state":"completed","endedAt":20}],"complete":false}),
    );
    let details = snapshot_details(
        &feeds,
        json!({"executions":[{"id":"try1","node":"worker","state":"running","startedAt":10}],"complete":true}),
    );
    assert_eq!(details["executions"][0]["state"], "completed");
    assert_eq!(details["executions"][0]["startedAt"], 10);
    assert_eq!(details["executions"][0]["endedAt"], 20);
    let stale = snapshot_details(
        &feeds,
        json!({"executions":[{"id":"try1","node":"worker","state":"running","startedAt":999}],"complete":true}),
    );
    assert_eq!(stale["executions"], details["executions"]);
}

#[test]
fn backfilled_snapshot_executions_restore_chronological_order() {
    let feeds = RunFeedSet::default();
    snapshot_details(
        &feeds,
        json!({"executions":[{"id":"try2","node":"worker","state":"completed","startedAt":30,"endedAt":40}],"complete":false}),
    );
    let details = snapshot_details(
        &feeds,
        json!({"executions":[
        {"id":"try1","node":"worker","state":"completed","startedAt":10,"endedAt":20},
        {"id":"parallel","node":"reviewer","state":"completed","startedAt":15,"endedAt":35},
        {"id":"try2","node":"worker","state":"completed","startedAt":30,"endedAt":40}],"complete":true}),
    );
    assert_eq!(
        details["executions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["try1", "parallel", "try2"]
    );
}

#[test]
fn first_snapshot_orders_execution_evidence_before_identical_refresh() {
    let feeds = RunFeedSet::default();
    let supplied = json!({"complete":false,"observations":[{"at":30,"phase":"running"},{"at":10,"phase":"running"}],"executions":[
        {"id":"try2","node":"worker","state":"running","startedAt":30},
        {"id":"completion-only","node":"reviewer","state":"completed","endedAt":25},
        {"id":"unknown","node":"worker","state":"running"},
        {"id":"try1","node":"worker","state":"completed","startedAt":10,"endedAt":20},
        {"id":"parallel","node":"reviewer","state":"completed","startedAt":15,"endedAt":35}]});
    let first = snapshot_details(&feeds, supplied.clone());
    assert_eq!(
        first["executions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["try1", "parallel", "completion-only", "try2", "unknown"]
    );
    assert_eq!(first["observations"][0]["at"], 10);
    assert_eq!(first["executions"][3]["state"], "running");
    assert!(first["executions"][2]["startedAt"].is_null());
    assert_eq!(first, snapshot_details(&feeds, supplied));
}

#[test]
fn finished_details_keep_unknown_execution_end_incomplete_without_status_phase() {
    let feeds = RunFeedSet::default();
    let running = snapshot_details(
        &feeds,
        json!({"phase":"running","complete":true,"executions":[
            {"id":"worker","node":"worker","state":"running","startedAt":10}]}),
    );
    assert_eq!(running["complete"], true);
    let finished = snapshot_details(
        &feeds,
        json!({"phase":"finished","endedAt":30,"result":{"status":"failed"},"complete":true,"executions":[]}),
    );
    assert_eq!(finished["phase"], "finished");
    assert_eq!(finished["executions"][0]["startedAt"], 10);
    assert!(finished["executions"][0]["endedAt"].is_null());
    assert_eq!(finished["complete"], false);
    let sparse = snapshot_details(&feeds, json!({"complete":true,"executions":[]}));
    assert_eq!(sparse["phase"], "finished");
    assert_eq!(sparse["complete"], false);
    let backfilled = snapshot_details(
        &feeds,
        json!({"complete":true,"executions":[{"id":"worker","node":"worker","state":"completed","endedAt":20}]}),
    );
    assert_eq!(backfilled["executions"][0]["startedAt"], 10);
    assert_eq!(backfilled["executions"][0]["endedAt"], 20);
    assert_eq!(backfilled["result"]["status"], "failed");
    assert_eq!(backfilled["complete"], true);
}

#[test]
fn late_admitted_graph_fills_unknown_snapshot_nodes_then_stays_frozen() {
    let feeds = RunFeedSet::default();
    snapshot_details(&feeds, json!({"nodes":[],"executions":[],"complete":false}));
    let admitted = json!({"graphId":"admitted","topologyId":"topology","nodes":[{"id":"worker"}],"executions":[],"complete":true});
    let details = snapshot_details(&feeds, admitted.clone());
    assert_eq!(details["nodes"], admitted["nodes"]);
    let changed = snapshot_details(
        &feeds,
        json!({"graphId":"catalog-now","topologyId":"other","nodes":[{"id":"replacement"}],"executions":[]}),
    );
    for field in ["graphId", "topologyId", "nodes"] {
        assert_eq!(changed[field], admitted[field]);
    }
    let feeds = RunFeedSet::default();
    snapshot_details(
        &feeds,
        json!({"graphId":"admitted","nodes":[],"executions":[]}),
    );
    assert_eq!(
        snapshot_details(&feeds, admitted.clone())["nodes"],
        admitted["nodes"]
    );
}

#[test]
fn completion_only_snapshot_keeps_missing_worker_interval_incomplete() {
    let details = snapshot_details(
        &RunFeedSet::default(),
        json!({"executions":[
        {"id":"completion-only","node":"worker","state":"completed","endedAt":90}],"complete":true}),
    );
    assert_eq!(details["complete"], false);
    assert!(details["executions"][0]["startedAt"].is_null());
}

#[test]
fn sparse_snapshot_retains_terminal_result_and_public_outcome_separately_from_delivery() {
    struct Sparse(parking_lot::Mutex<Value>);
    impl FactoryFeed for Sparse {
        fn snapshot(&self) -> Result<FactoryFeedPayload> {
            Ok(FactoryFeedPayload {
                version: 1,
                factories: vec![FactoryFeedEntry {
                    name: "demo".into(),
                    ..Default::default()
                }],
                runs: vec![
                    json!({"runId":"same","attachedTo":"demo","state":"finished","runDetails":self.0.lock().clone()}),
                ],
                ..Default::default()
            })
        }
    }
    let terminal = json!({"nodes":[],"executions":[{"id":"worker","node":"worker","state":"completed","startedAt":10,"endedAt":20}],
        "complete":true,"phase":"finished","endedAt":30,"result":{"status":"failed","reason":"after_delivery"},"delivery":{"url":"https://example.invalid/pull/1"}});
    let feed = Arc::new(Sparse(parking_lot::Mutex::new(terminal.clone())));
    let dir = tempfile::tempdir().unwrap();
    let config =
        WorldConfig::new(dir.path()).factory_feeds(FactoryFeedSet::none().with_feed(feed.clone()));
    let first = snapshot_once(&config, None);
    *feed.0.lock() = json!({"nodes":[],"executions":[],"complete":false});
    let next = snapshot_once(&config, None);
    let before = &first["expeditionTimeline"][0];
    let after = &next["expeditionTimeline"][0];
    assert_eq!(after["run"], before["run"]);
    assert_eq!(after["runDetails"]["result"], terminal["result"]);
    assert_eq!(after["outcome"], "failed");
    for field in ["phase", "delivery", "endedAt", "executions"] {
        assert_eq!(after["runDetails"][field], terminal[field]);
    }
    assert_eq!(after["runDetails"]["complete"], false);
}

#[test]
fn supplied_source_keys_keep_colliding_runs_and_their_references_distinct() {
    struct Source {
        key: &'static str,
        label: AtomicUsize,
    }
    impl FactoryFeed for Source {
        fn cache_key(&self) -> String {
            self.key.into()
        }
        fn label(&self) -> String {
            format!("display-{}", self.label.load(Ordering::SeqCst))
        }
        fn snapshot(&self) -> Result<FactoryFeedPayload> {
            Ok(serde_json::from_value(json!({"version":1,"factories":[{
                "name":self.key,"lanes":[{"lane":"hosted","state":"running","run":"same"}],
                "runTimeline":[{"id":"same"}]}],"runs":[{
                "runId":"same","attachedTo":self.key,"parentRunId":"parent","status":{"phase":"running"},
                "runDetails":{"nodes":[],"executions":[],"complete":false}}]}))
            .unwrap())
        }
    }
    let first = Arc::new(Source {
        key: "first",
        label: AtomicUsize::new(0),
    });
    let second = Arc::new(Source {
        key: "second",
        label: AtomicUsize::new(0),
    });
    let dir = tempfile::tempdir().unwrap();
    let local = Fixture::new();
    let config = WorldConfig::new(dir.path())
        .factory_feeds(
            FactoryFeedSet::none()
                .with_feed(first.clone())
                .with_feed(second.clone()),
        )
        .run_feeds(RunFeedSet::new(vec![local.clone()]));
    let before = snapshot_once(&config, Some(vec![]));
    let runs = before["expeditionTimeline"].as_array().unwrap();
    assert_eq!(runs.len(), 2, "{before}");
    assert_ne!(runs[0]["run"], runs[1]["run"]);
    first.label.store(1, Ordering::SeqCst);
    second.label.store(1, Ordering::SeqCst);
    let config = config.factory_feeds(FactoryFeedSet::none().with_feed(second).with_feed(first));
    let after = snapshot_once(&config, Some(vec![]));
    for run in runs {
        let next = after["expeditionTimeline"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["attachedTo"] == run["attachedTo"])
            .unwrap();
        assert_eq!(next["run"], run["run"]);
        assert_eq!(next["parentRunId"], run["parentRunId"]);
        let factory = after["factories"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["factory"] == run["attachedTo"])
            .unwrap();
        assert_eq!(factory["runTimeline"][0]["id"], run["run"]);
        assert_eq!(factory["lanes"][0]["run"], run["run"]);
    }
    assert!(
        local.calls.lock().is_empty(),
        "hosted lanes must not probe local run history"
    );
}

struct PartialFactoryFeed {
    key: &'static str,
    payload: parking_lot::Mutex<Value>,
}

impl PartialFactoryFeed {
    fn new(key: &'static str, checkout: Option<&std::path::Path>) -> Arc<Self> {
        Arc::new(Self {
            key,
            payload: parking_lot::Mutex::new(json!({"version":1,"factories":[{
                "name":key,"runTimeline":[{"id":"same"}],
                "lanes":[{"lane":"hosted","state":"running","run":"same","checkout":checkout}],
                "operations":{"workflows":[{"name":"nightly","jobs":[{"id":"job","runs":[{"id":"same"}]}]}]}
            }],"runs":[{"runId":"same","attachedTo":key,"status":{"phase":"running"},
                "runDetails":{"nodes":[],"executions":[],"complete":false}}]})),
        })
    }
}

impl FactoryFeed for PartialFactoryFeed {
    fn cache_key(&self) -> String {
        self.key.into()
    }
    fn snapshot(&self) -> Result<FactoryFeedPayload> {
        Ok(serde_json::from_value(self.payload.lock().clone()).unwrap())
    }
}

#[test]
fn partial_factory_payload_keeps_source_run_references() {
    let first = PartialFactoryFeed::new("first", None);
    let second = PartialFactoryFeed::new("second", None);
    let dir = tempfile::tempdir().unwrap();
    let config = WorldConfig::new(dir.path()).factory_feeds(
        FactoryFeedSet::none()
            .with_feed(first.clone())
            .with_feed(second.clone()),
    );
    let check = |snapshot: &Value| {
        for key in ["first", "second"] {
            let factory = super::super::items(&snapshot["factories"])
                .iter()
                .find(|factory| factory["factory"] == key)
                .unwrap();
            let expected = public_run_id(&format!("factory:{key}"), "same");
            assert_eq!(factory["runTimeline"][0]["id"], expected);
            assert_eq!(factory["lanes"][0]["run"], expected);
            assert_eq!(
                factory["operations"]["workflows"][0]["jobs"][0]["runs"][0]["id"],
                expected
            );
        }
    };
    check(&snapshot_once(&config, None));
    let summary = first
        .payload
        .lock()
        .as_object_mut()
        .unwrap()
        .remove("runs")
        .unwrap();
    second.payload.lock()["runs"] = json!([]);
    // A new ordering of the same sources must reuse their known identities.
    let config = config.factory_feeds(
        FactoryFeedSet::none()
            .with_feed(second)
            .with_feed(first.clone()),
    );
    check(&snapshot_once(&config, None));
    first.payload.lock()["runs"] = summary;
    check(&snapshot_once(&config, None));
}

#[test]
fn partial_factory_payload_keeps_hosted_lanes_out_of_local_reader() {
    let dir = tempfile::tempdir().unwrap();
    let checkout = dir.path().canonicalize().unwrap();
    let hosted = PartialFactoryFeed::new("demo", Some(&checkout));
    let mut local = Fixture::new();
    Arc::get_mut(&mut local).unwrap().data["listing"] = json!([]);
    let config = WorldConfig::new(dir.path().join("config"))
        .factory_feeds(FactoryFeedSet::none().with_feed(hosted.clone()))
        .run_feeds(RunFeedSet::new(vec![local.clone()]));
    snapshot_once(&config, None);
    assert!(local.calls.lock().iter().all(|call| call == "list"));
    hosted
        .payload
        .lock()
        .as_object_mut()
        .unwrap()
        .remove("runs");
    snapshot_once(&config, None);
    assert!(
        local.calls.lock().iter().all(|call| call == "list"),
        "{:?}",
        local.calls.lock()
    );
    // A legacy lane without supplied provenance still uses the native local reader.
    hosted.payload.lock()["factories"][0]["lanes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"lane":"local","state":"running","run":"local-only","checkout":checkout}));
    snapshot_once(&config, None);
    for method in ["status", "checkpoints"] {
        assert_eq!(
            local
                .calls
                .lock()
                .iter()
                .filter(|call| *call == method)
                .count(),
            1
        );
    }
}

fn first_partial_evidence_keeps_provenance(timeline: bool) {
    let dir = tempfile::tempdir().unwrap();
    let checkout = dir.path().canonicalize().unwrap();
    let hosted = PartialFactoryFeed::new("demo", Some(&checkout));
    let summary = {
        let mut payload = hosted.payload.lock();
        let summary = payload.as_object_mut().unwrap().remove("runs").unwrap();
        let omitted = if timeline {
            "operations"
        } else {
            "runTimeline"
        };
        payload["factories"][0]
            .as_object_mut()
            .unwrap()
            .remove(omitted);
        summary
    };
    let mut local = Fixture::new();
    Arc::get_mut(&mut local).unwrap().data["listing"] = json!([]);
    let config = WorldConfig::new(dir.path().join("config"))
        .factory_feeds(FactoryFeedSet::none().with_feed(hosted.clone()))
        .run_feeds(RunFeedSet::new(vec![local.clone()]));
    let check = |snapshot: &Value| {
        assert!(local.calls.lock().iter().all(|call| call == "list"));
        let factory = &snapshot["factories"][0];
        let expected = public_run_id("factory:demo", "same");
        assert_eq!(factory["lanes"][0]["run"], expected);
        let reference = if timeline {
            &factory["runTimeline"][0]["id"]
        } else {
            &factory["operations"]["workflows"][0]["jobs"][0]["runs"][0]["id"]
        };
        assert_eq!(reference, &json!(expected));
    };
    check(&snapshot_once(&config, None));
    hosted.payload.lock()["runs"] = summary;
    check(&snapshot_once(&config, None));
    // Reference evidence remains authoritative when the summary disappears again.
    hosted
        .payload
        .lock()
        .as_object_mut()
        .unwrap()
        .remove("runs");
    check(&snapshot_once(&config, None));
    hosted.payload.lock()["factories"][0]["lanes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"lane":"local","state":"running","run":"local-only","checkout":checkout}));
    snapshot_once(&config, None);
    for method in ["status", "checkpoints"] {
        assert_eq!(
            local
                .calls
                .lock()
                .iter()
                .filter(|call| *call == method)
                .count(),
            1
        );
    }
}

#[test]
fn first_partial_timeline_scopes_references_without_local_reads() {
    first_partial_evidence_keeps_provenance(true);
}

#[test]
fn first_partial_operations_scope_references_without_local_reads() {
    first_partial_evidence_keeps_provenance(false);
}

#[test]
#[ignore = "subprocess fixture for the CLI history-reset regression"]
fn history_reset_process() {
    eprintln!(
        "run history was rewound; discard the observed history and reload the run without --after"
    );
    std::process::exit(2);
}

#[test]
fn cli_history_reset_preserves_diagnostic_and_reloads_without_removed_cursor() {
    use crate::host::CmdResult;
    struct Logs(AtomicUsize);
    impl Host for Logs {
        fn now(&self) -> OffsetDateTime {
            OffsetDateTime::UNIX_EPOCH
        }
        fn run(
            &self,
            _: &[String],
            _: Option<&std::path::Path>,
            _: u64,
            _: Option<&str>,
        ) -> CmdResult {
            panic!("logs use bounded stream reads")
        }
        fn stream_result(&self, args: &[String], _: u64, _: bool) -> CmdResult {
            assert_eq!(&args[args.len() - 2..], ["--target", "hosted"]);
            let poll = self.0.fetch_add(1, Ordering::SeqCst);
            match poll {
                0 | 2 | 5 | 7 => assert!(!args.iter().any(|arg| arg == "--after")),
                1 => assert_eq!(&args[3..5], ["--after", "opaque/removed"]),
                _ => assert_eq!(&args[3..5], ["--after", "opaque/surviving"]),
            }
            if poll == 1 {
                let done = SystemHost::default().stream_result(
                    &[
                        std::env::current_exe()
                            .unwrap()
                            .to_string_lossy()
                            .into_owned(),
                        "--exact".into(),
                        "feeds::run_feed::tests::history_reset_process".into(),
                        "--ignored".into(),
                        "--nocapture".into(),
                    ],
                    5000,
                    true,
                );
                assert_eq!(done.code, 2, "{done:?}");
                return done;
            }
            if poll == 4 {
                return CmdResult { code: 2, out: String::new(), err: json!({"kind":"history_reset","code":"history.reset","message":"reload without --after"}).to_string() };
            }
            if poll == 6 {
                return CmdResult {
                    code: 0,
                    out: json!({"reason":"HISTORY_RESET"}).to_string(),
                    err: String::new(),
                };
            }
            let rows = match poll {
                0 => json!({"cursor":"opaque/removed","record":{"message":"removed"}}).to_string(),
                2 | 5 | 7 => json!({"cursor":"opaque/surviving","record":{"message":"surviving"}})
                    .to_string(),
                _ => String::new(),
            };
            CmdResult {
                code: 0,
                out: rows,
                err: String::new(),
            }
        }
    }
    let feed = CliRunFeed::new(
        Arc::new(Logs(AtomicUsize::new(0))),
        RunTarget::Named("hosted".into()),
    );
    assert_eq!(
        feed.logs("run", "status/1").unwrap()[0]["record"]["message"],
        "removed"
    );
    let activity = feed
        .activity(&json!({"runId":"run","atCursor":"status/2","status":{"activeExecutions":[]}}));
    let error = activity["logDiagnostic"].as_str().unwrap();
    assert!(
        error.contains("HISTORY_RESET") && error.contains("run history was rewound"),
        "{error}"
    );
    let surviving = feed.logs("run", "status/3").unwrap();
    assert_eq!(surviving.len(), 1);
    assert_eq!(surviving[0]["record"]["message"], "surviving");
    assert_eq!(feed.logs("run", "status/4").unwrap(), surviving);
    for _ in 0..2 {
        assert!(
            feed.logs("run", "status/reset")
                .unwrap_err()
                .to_string()
                .contains("HISTORY_RESET")
        );
        assert_eq!(feed.logs("run", "status/reloaded").unwrap(), surviving);
    }
}

fn unavailable_history_does_not_finish_resumed_run(fail_status: bool) {
    struct Resuming {
        fixture: Arc<Fixture>,
        stage: AtomicUsize,
        fail_status: bool,
    }
    impl RunFeed for Resuming {
        fn source(&self) -> &str {
            "local"
        }
        fn list(&self) -> Listing {
            Listing {
                runs: Some(vec![
                    json!({"runId":"resumed","title":"Repair","attachedTo":"demo",
                "state":if self.stage.load(Ordering::SeqCst)==0 {"failed"} else {"running"}}),
                ]),
                outcome: DiscoveryOutcome::Ready,
            }
        }
        fn status(&self, _: &str) -> Result<Value> {
            let stage = self.stage.load(Ordering::SeqCst);
            if stage == 1 && self.fail_status {
                return Err(WorldError::External("status offline".into()));
            }
            Ok(
                json!({"currentPartId":if stage==0 {"old"} else {"new"},"historyRevision":if stage==0 {"old"} else {"new"},"atCursor":stage.to_string(),
                "status":{"phase":if stage==0 {"finished"} else {"running"},"activeExecutions":[],"terminalResult":if stage==0 {json!({"status":"failed"})} else {Value::Null}}}),
            )
        }
        fn definition(&self, _: &str) -> Result<Value> {
            let stage = self.stage.load(Ordering::SeqCst);
            if stage == 1 {
                return Err(WorldError::External("history offline".into()));
            }
            let mut definition = self.fixture.data["definition"].clone();
            definition["currentPartId"] = json!(if stage == 0 { "old" } else { "new" });
            definition["historyRevision"] = definition["currentPartId"].clone();
            Ok(definition)
        }
        fn history(&self, _: &str, _: Option<&str>) -> Result<Value> {
            let events = super::super::items(&self.fixture.data["events"]);
            let events = if self.stage.load(Ordering::SeqCst) == 0 {
                events
            } else {
                &events[..2]
            };
            Ok(
                json!({"events":events,"nextCursor":events.last().unwrap()["cursor"],"complete":true}),
            )
        }
        fn logs(&self, _: &str, _: &str) -> Result<Vec<Value>> {
            Ok(vec![])
        }
        fn checkpoints(&self, _: &str) -> Result<Value> {
            Ok(json!({"checkpoints":[]}))
        }
    }
    let fixture = Arc::new(Resuming {
        fixture: Fixture::new(),
        stage: AtomicUsize::new(0),
        fail_status,
    });
    let dir = tempfile::tempdir().unwrap();
    let config = WorldConfig::new(dir.path())
        .factory_feeds(FactoryFeedSet::none().with_feed(Arc::new(Town)))
        .run_feeds(RunFeedSet::new(vec![fixture.clone()]));
    let before = snapshot_once(&config, None);
    let old = &before["expeditionTimeline"][0];
    assert_eq!(old["state"], "failed");
    assert!(old["endedMs"].is_i64());
    fixture.stage.store(1, Ordering::SeqCst);
    for _ in 0..2 {
        let snapshot = snapshot_once(&config, None);
        let run = &snapshot["expeditionTimeline"][0];
        assert_eq!(run["run"], old["run"]);
        assert_eq!(run["runDetails"]["unavailable"], true);
        assert_eq!(run["runDetails"]["complete"], false);
        assert_eq!(
            run["runDetails"]["executions"],
            old["runDetails"]["executions"]
        );
        assert_eq!(run["state"], "running");
        assert_eq!(run["runDetails"]["phase"], "running");
        assert!(run["runDetails"]["result"].is_null());
        assert!(run["runDetails"]["endedAt"].is_null());
        for field in ["ended", "endedMs", "endedAt", "outcome"] {
            assert!(run[field].is_null(), "{field}: {run}");
        }
        assert_eq!(snapshot["expeditions"].as_array().unwrap().len(), 1);
    }
    fixture.stage.store(2, Ordering::SeqCst);
    let recovered = snapshot_once(&config, None);
    let run = &recovered["expeditionTimeline"][0];
    assert_eq!(run["run"], old["run"]);
    assert_eq!(run["state"], "running");
    assert_eq!(run["runDetails"]["unavailable"], false);
    assert_eq!(run["runDetails"]["complete"], true);
    assert_eq!(run["runDetails"]["executions"].as_array().unwrap().len(), 1);
    assert_eq!(run["runDetails"]["executions"][0]["state"], "running");
    assert!(run["endedMs"].is_null());
    assert!(run["runDetails"]["endedAt"].is_null());
}

#[test]
fn unavailable_replacement_history_keeps_resumed_run_live_and_recovers() {
    unavailable_history_does_not_finish_resumed_run(false);
}

#[test]
fn unavailable_status_keeps_resumed_listing_live_and_recovers() {
    unavailable_history_does_not_finish_resumed_run(true);
}

mod delivery;

mod ownership;
mod supplied;
