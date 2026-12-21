use super::*;
use std::sync::atomic::AtomicBool;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

struct Reader {
    runs: Vec<Value>,
    listing_available: AtomicBool,
    phase: AtomicUsize,
    active: AtomicUsize,
    peak: AtomicUsize,
    released: Mutex<bool>,
    ready: Condvar,
    calls: Mutex<Vec<(String, String)>>,
}

impl Reader {
    fn new(runs: Vec<Value>) -> Arc<Self> {
        Arc::new(Self {
            runs,
            listing_available: AtomicBool::new(true),
            phase: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            released: Mutex::new(false),
            ready: Condvar::new(),
            calls: Mutex::new(vec![]),
        })
    }
    fn note(&self, method: &str, id: &str) {
        self.calls.lock().unwrap().push((method.into(), id.into()));
    }
}

impl RunFeed for Reader {
    fn source(&self) -> &str {
        "local"
    }
    fn list(&self) -> Listing {
        self.note("list", "");
        if !self.listing_available.load(Ordering::SeqCst) {
            return Listing {
                runs: None,
                outcome: DiscoveryOutcome::Failed(
                    crate::world::schema::RunDiscoveryReason::ExitFailed,
                ),
            };
        }
        Listing {
            runs: Some(self.runs.clone()),
            outcome: DiscoveryOutcome::Ready,
        }
    }
    fn status(&self, id: &str) -> Result<Value> {
        self.note("status", id);
        Ok(
            json!({"atCursor":"cursor","status":{"phase":if self.phase.load(Ordering::SeqCst)==0 {"running"} else {"finished"},
            "terminalResult":{"status":"failed"},"activeExecutions":[{"node":"worker","execution":"1","startedAt":10}]}}),
        )
    }
    fn details(&self, _: &Value, _: Option<&Value>) -> Value {
        json!({"nodes":[],"executions":[],"complete":false})
    }
    fn definition(&self, _: &str) -> Result<Value> {
        panic!("details supplied")
    }
    fn history(&self, _: &str, _: Option<&str>) -> Result<Value> {
        panic!("details supplied")
    }
    fn logs(&self, id: &str, _: &str) -> Result<Vec<Value>> {
        self.note("logs", id);
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(active, Ordering::SeqCst);
        if self.runs.len() > 1 {
            let mut released = self.released.lock().unwrap();
            if active > 1 {
                *released = true;
                self.ready.notify_all();
            }
            if !*released {
                let (mut released, _) = self
                    .ready
                    .wait_timeout_while(released, Duration::from_secs(1), |released| !*released)
                    .unwrap();
                *released = true;
            }
        }
        self.active.fetch_sub(1, Ordering::SeqCst);
        Ok(vec![])
    }
    fn checkpoints(&self, id: &str) -> Result<Value> {
        self.note("checkpoints", id);
        Ok(json!({"checkpoints":[]}))
    }
}

fn local_references_remain_local(timeline: bool) {
    let dir = tempfile::tempdir().unwrap();
    let checkout = dir.path().canonicalize().unwrap();
    let factory = PartialFactoryFeed::new("demo", Some(&checkout));
    {
        let mut payload = factory.payload.lock();
        payload.as_object_mut().unwrap().remove("runs");
        payload["factories"][0]
            .as_object_mut()
            .unwrap()
            .remove(if timeline {
                "operations"
            } else {
                "runTimeline"
            });
    }
    let reader = Reader::new(vec![
        json!({"runId":"same","title":"Local recorded run","attachedTo":"demo"}),
    ]);
    let config = WorldConfig::new(dir.path().join("config"))
        .factory_feeds(FactoryFeedSet::none().with_feed(factory))
        .run_feeds(RunFeedSet::new(vec![reader.clone()]));
    for phase in [0, 1, 1] {
        reader.phase.store(phase, Ordering::SeqCst);
        reader.calls.lock().unwrap().clear();
        let snapshot = snapshot_once(&config, None);
        let factory = &snapshot["factories"][0];
        assert_eq!(factory["lanes"][0]["run"], "same");
        assert_eq!(
            factory["lanes"][0]["state"],
            if phase == 0 { "running" } else { "failed" }
        );
        if phase == 0 {
            assert_eq!(factory["lanes"][0]["step"], "worker");
        }
        assert!(factory["lanes"][0]["checkpoints"].is_object());
        let reference = if timeline {
            &factory["runTimeline"][0]
        } else {
            &factory["operations"]["workflows"][0]["jobs"][0]["runs"][0]
        };
        assert_eq!(reference["id"], "same");
        if !timeline {
            assert_eq!(reference["origin"]["source"], "local");
        }
        let calls = reader.calls.lock().unwrap();
        assert_eq!(
            calls.iter().filter(|(method, _)| method == "list").count(),
            1
        );
        assert!(
            calls
                .iter()
                .any(|(method, id)| method == "checkpoints" && id == "same")
        );
        assert!(
            calls
                .iter()
                .all(|(method, id)| method == "list" || id == "same")
        );
    }
}

#[test]
fn local_timeline_references_keep_lane_updates() {
    local_references_remain_local(true);
}

#[test]
fn local_operation_references_keep_lane_updates() {
    local_references_remain_local(false);
}

fn partial_reference(
    timeline: bool,
    checkout: Option<&std::path::Path>,
    origin: Option<&str>,
) -> Arc<PartialFactoryFeed> {
    let factory = PartialFactoryFeed::new("demo", checkout);
    let mut payload = factory.payload.lock();
    payload.as_object_mut().unwrap().remove("runs");
    let entry = &mut payload["factories"][0];
    entry.as_object_mut().unwrap().remove(if timeline {
        "operations"
    } else {
        "runTimeline"
    });
    if let Some(source) = origin {
        let run = if timeline {
            &mut entry["runTimeline"][0]
        } else {
            &mut entry["operations"]["workflows"][0]["jobs"][0]["runs"][0]
        };
        run["origin"] = json!({"source":source,"id":"same"});
    }
    drop(payload);
    factory
}

#[test]
fn hosted_references_keep_source_ownership_despite_local_id_collisions() {
    for timeline in [true, false] {
        for (checkout, origin, summary) in [
            (false, None, false),
            (false, Some("hosted:test"), false),
            (true, Some("hosted:test"), false),
            (true, None, true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let factory = partial_reference(timeline, checkout.then_some(root.as_path()), origin);
            if summary {
                factory.payload.lock()["runs"] = json!([{"runId":"same","attachedTo":"demo",
                    "status":{"phase":"running"},"runDetails":{"nodes":[],"executions":[],"complete":false}}]);
            }
            let reader = Reader::new(vec![
                json!({"runId":"same","title":"Unrelated local run","attachedTo":"elsewhere"}),
            ]);
            reader.phase.store(1, Ordering::SeqCst);
            let config = WorldConfig::new(dir.path().join("config"))
                .factory_feeds(FactoryFeedSet::none().with_feed(factory.clone()))
                .run_feeds(RunFeedSet::new(vec![reader.clone()]));
            let expected = public_run_id("factory:demo", "same");
            for _ in 0..3 {
                reader.calls.lock().unwrap().clear();
                let snapshot = snapshot_once(&config, None);
                let entry = &snapshot["factories"][0];
                assert_eq!(entry["lanes"][0]["run"], expected);
                assert_eq!(entry["lanes"][0]["state"], "running");
                let reference = if timeline {
                    &entry["runTimeline"][0]
                } else {
                    &entry["operations"]["workflows"][0]["jobs"][0]["runs"][0]
                };
                assert_eq!(reference["id"], expected);
                assert!(
                    reader
                        .calls
                        .lock()
                        .unwrap()
                        .iter()
                        .all(|(method, _)| method != "checkpoints"),
                    "a supplied lane read unrelated local checkpoints"
                );
                factory
                    .payload
                    .lock()
                    .as_object_mut()
                    .unwrap()
                    .remove("runs");
            }
        }
    }
}

#[test]
fn mixed_factory_references_keep_local_and_hosted_namespaces_separate() {
    for timeline in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let checkout = dir.path().canonicalize().unwrap();
        let factory = partial_reference(timeline, Some(&checkout), Some("local"));
        {
            let mut payload = factory.payload.lock();
            let mut hosted = payload["factories"][0].clone();
            hosted["name"] = json!("hosted-neighbor");
            hosted["lanes"][0]
                .as_object_mut()
                .unwrap()
                .remove("checkout");
            let run = if timeline {
                &mut hosted["runTimeline"][0]
            } else {
                &mut hosted["operations"]["workflows"][0]["jobs"][0]["runs"][0]
            };
            run["origin"] = json!({"source":"hosted:test","id":"same"});
            payload["factories"].as_array_mut().unwrap().push(hosted);
        }
        let reader = Reader::new(vec![json!({"runId":"same","attachedTo":"demo"})]);
        reader.phase.store(1, Ordering::SeqCst);
        let config = WorldConfig::new(dir.path().join("config"))
            .factory_feeds(FactoryFeedSet::none().with_feed(factory))
            .run_feeds(RunFeedSet::new(vec![reader]));
        for _ in 0..2 {
            let snapshot = snapshot_once(&config, None);
            assert_eq!(snapshot["factories"][0]["lanes"][0]["run"], "same");
            assert_eq!(snapshot["factories"][0]["lanes"][0]["state"], "failed");
            assert_eq!(
                snapshot["factories"][1]["lanes"][0]["run"],
                public_run_id("factory:demo", "same")
            );
            assert_eq!(snapshot["factories"][1]["lanes"][0]["state"], "running");
        }
    }
}

fn matched_factory_provenance(timeline: bool, reverse: bool) {
    let dir = tempfile::tempdir().unwrap();
    let feed = partial_reference(timeline, None, Some("local"));
    {
        let mut payload = feed.payload.lock();
        let local = &mut payload["factories"][0];
        local.as_object_mut().unwrap().remove("lanes");
        local["repoId"] = json!("forge:shared");
        local["webUrl"] = json!("https://example.invalid/acme/repo");
        let mut hosted = local.clone();
        hosted["name"] = json!("hosted-neighbor");
        let row = transition_run(&mut hosted, timeline);
        row.as_object_mut().unwrap().remove("origin");
        row["state"] = json!("running");
        row["runDetails"] = json!({"nodes":[],"complete":false,"executions":[
            {"id":"hosted-attempt","node":"worker","state":"running","startedAt":10}
        ]});
        let entries = payload["factories"].as_array_mut().unwrap();
        entries.push(hosted);
        if reverse {
            entries.reverse();
        }
    }
    let mut reader = Fixture::new();
    // Native listings need not carry attachment, checkout or workflow metadata.
    Arc::get_mut(&mut reader).unwrap().data["listing"] = json!([
        {"runId":"same","title":"Local recorded run","status":{"phase":"finished"}}
    ]);
    reader.stage.store(1, Ordering::SeqCst);
    let config = WorldConfig::new(dir.path().join("config"))
        .factory_feeds(FactoryFeedSet::none().with_feed(feed.clone()))
        .run_feeds(RunFeedSet::new(vec![reader]));
    let expected = public_run_id("factory:demo", "same");
    for stage in 0..4 {
        if stage == 2 {
            feed.payload.lock()["factories"]
                .as_array_mut()
                .unwrap()
                .reverse();
        }
        let snapshot = snapshot_once(&config, None);
        for entry in snapshot["factories"].as_array().unwrap() {
            let hosted = entry["factory"] == "hosted-neighbor";
            let row = if timeline {
                &entry["runTimeline"][0]
            } else {
                &entry["operations"]["workflows"][0]["jobs"][0]["runs"][0]
            };
            assert_eq!(row["id"], if hosted { &expected } else { "same" });
            assert_eq!(row["state"], if hosted { "running" } else { "failed" });
            assert_eq!(
                row["origin"]["source"],
                if hosted { "factory:demo" } else { "local" }
            );
            if hosted {
                assert_eq!(row["runDetails"]["complete"], false);
                assert_eq!(row["runDetails"]["executions"][0]["id"], "hosted-attempt");
            } else {
                assert_eq!(row["runDetails"]["result"]["status"], "failed");
                assert!(
                    !row["runDetails"]["executions"]
                        .as_array()
                        .unwrap()
                        .is_empty()
                );
            }
        }
    }
}

#[test]
fn matched_timeline_provenance_ignores_sibling_local_collision() {
    for reverse in [false, true] {
        matched_factory_provenance(true, reverse);
    }
}

#[test]
fn matched_operation_provenance_ignores_sibling_local_collision() {
    for reverse in [false, true] {
        matched_factory_provenance(false, reverse);
    }
}

fn hosted_provenance_survives_optional_repository_metadata(timeline: bool) {
    let dir = tempfile::tempdir().unwrap();
    let checkout = dir.path().canonicalize().unwrap();
    let factory = partial_reference(timeline, Some(&checkout), Some("hosted:test"));
    factory.payload.lock()["factories"][0]["repoId"] = json!("forge:hosted");
    factory.payload.lock()["factories"][0]["webUrl"] = json!("https://example.invalid/acme/repo");
    let reader = Reader::new(vec![
        json!({"runId":"same","title":"Unrelated local run","attachedTo":"elsewhere"}),
    ]);
    reader.phase.store(1, Ordering::SeqCst);
    let config = WorldConfig::new(dir.path().join("config"))
        .factory_feeds(FactoryFeedSet::none().with_feed(factory.clone()))
        .run_feeds(RunFeedSet::new(vec![reader.clone()]));
    let expected = public_run_id("factory:demo", "same");
    for stage in 0..6 {
        reader.calls.lock().unwrap().clear();
        let snapshot = snapshot_once(&config, None);
        let entry = &snapshot["factories"][0];
        let row = if timeline {
            &entry["runTimeline"][0]
        } else {
            &entry["operations"]["workflows"][0]["jobs"][0]["runs"][0]
        };
        assert_eq!(row["id"], expected, "stage {stage}");
        assert_eq!(row["state"], "running");
        assert_eq!(entry["lanes"][0]["run"], expected);
        assert_eq!(entry["lanes"][0]["state"], "running");
        assert!(entry["lanes"][0]["checkpoints"].is_null());
        assert!(
            reader
                .calls
                .lock()
                .unwrap()
                .iter()
                .all(|(method, _)| method == "list")
        );
        let mut payload = factory.payload.lock();
        let entry = &mut payload["factories"][0];
        let row = if timeline {
            &mut entry["runTimeline"][0]
        } else {
            &mut entry["operations"]["workflows"][0]["jobs"][0]["runs"][0]
        };
        row.as_object_mut().unwrap().remove("origin");
        if stage == 2 {
            entry["repoId"] = json!("forge:hosted");
        } else if stage > 0 {
            entry.as_object_mut().unwrap().remove("repoId");
        }
        if stage == 3 {
            entry.as_object_mut().unwrap().remove("webUrl");
        }
    }
}

#[test]
fn hosted_timeline_provenance_survives_optional_repository_metadata() {
    hosted_provenance_survives_optional_repository_metadata(true);
}

#[test]
fn hosted_operation_provenance_survives_optional_repository_metadata() {
    hosted_provenance_survives_optional_repository_metadata(false);
}

fn check_factory_rename(timeline: bool, sibling: bool, hosted_first: bool) {
    let dir = tempfile::tempdir().unwrap();
    let checkout = dir.path().canonicalize().unwrap();
    let feed = partial_reference(timeline, Some(&checkout), Some("hosted:test"));
    {
        let mut payload = feed.payload.lock();
        let hosted = &mut payload["factories"][0];
        hosted["repoId"] = json!("forge:shared");
        hosted["webUrl"] = json!("https://example.invalid/acme/repo");
        hosted["name"] = json!("hosted-factory");
        if sibling {
            let mut local = hosted.clone();
            local["name"] = json!("local-factory");
            let row = if timeline {
                &mut local["runTimeline"][0]
            } else {
                &mut local["operations"]["workflows"][0]["jobs"][0]["runs"][0]
            };
            row["origin"] = json!({"source":"local","id":"same"});
            payload["factories"].as_array_mut().unwrap().push(local);
        }
        if !hosted_first {
            payload["factories"].as_array_mut().unwrap().reverse();
        }
    }
    let reader = Reader::new(vec![
        json!({"runId":"same","title":"Unrelated local run","attachedTo":"local-factory"}),
    ]);
    reader.phase.store(1, Ordering::SeqCst);
    let config = WorldConfig::new(dir.path().join("config"))
        .factory_feeds(FactoryFeedSet::none().with_feed(feed.clone()))
        .run_feeds(RunFeedSet::new(vec![reader.clone()]));
    for name in [
        "hosted-factory",
        "hosted-factory",
        "renamed-hosted",
        "renamed-hosted",
        "hosted-factory",
        "hosted-factory",
    ] {
        {
            let mut payload = feed.payload.lock();
            let entries = payload["factories"].as_array_mut().unwrap();
            let hosted = entries
                .iter_mut()
                .find(|entry| entry["name"] != "local-factory")
                .unwrap();
            hosted["name"] = json!(name);
        }
        reader.calls.lock().unwrap().clear();
        let snapshot = snapshot_once(&config, None);
        for entry in snapshot["factories"].as_array().unwrap() {
            let local = entry["factory"] == "local-factory";
            let expected = if local {
                "same".to_owned()
            } else {
                public_run_id("factory:demo", "same")
            };
            let row = if timeline {
                &entry["runTimeline"][0]
            } else {
                &entry["operations"]["workflows"][0]["jobs"][0]["runs"][0]
            };
            assert_eq!(row["id"], expected, "factory {name}, sibling {sibling}");
            assert_eq!(entry["lanes"][0]["run"], expected);
            let state = if local { "failed" } else { "running" };
            assert_eq!(entry["lanes"][0]["state"], state);
            assert_eq!(row["state"], state);
        }
        if !sibling {
            assert!(
                reader
                    .calls
                    .lock()
                    .unwrap()
                    .iter()
                    .all(|(method, _)| method == "list"),
                "hosted factory {name} probed the colliding local run"
            );
        }
        let mut payload = feed.payload.lock();
        let entries = payload["factories"].as_array_mut().unwrap();
        for entry in entries.iter_mut() {
            let row = if timeline {
                &mut entry["runTimeline"][0]
            } else {
                &mut entry["operations"]["workflows"][0]["jobs"][0]["runs"][0]
            };
            row.as_object_mut().unwrap().remove("origin");
        }
        entries.reverse();
    }
}

fn hosted_provenance_survives_factory_renames(timeline: bool) {
    for sibling in [false, true] {
        for hosted_first in [false, true] {
            check_factory_rename(timeline, sibling, hosted_first);
        }
    }
}

#[test]
fn hosted_timeline_provenance_survives_factory_renames() {
    hosted_provenance_survives_factory_renames(true);
}

#[test]
fn hosted_operation_provenance_survives_factory_renames() {
    hosted_provenance_survives_factory_renames(false);
}

fn transition_run(entry: &mut Value, timeline: bool) -> &mut Value {
    if timeline {
        &mut entry["runTimeline"][0]
    } else {
        &mut entry["operations"]["workflows"][0]["jobs"][0]["runs"][0]
    }
}

fn check_reference_transition(timeline: bool, case: &str, reverse: bool) {
    let dir = tempfile::tempdir().unwrap();
    let checkout = dir.path().canonicalize().unwrap();
    let feed = partial_reference(timeline, Some(&checkout), Some("hosted:test"));
    let mut hosted = feed.payload.lock()["factories"][0].clone();
    hosted["name"] = json!("hosted-factory");
    hosted["repoId"] = json!("forge:shared");
    hosted["webUrl"] = json!("https://example.invalid/acme/repo");
    let mut local = hosted.clone();
    local["name"] = json!("local-factory");
    local["lanes"][0]["run"] = json!("other");
    transition_run(&mut local, timeline)["id"] = json!("other");
    transition_run(&mut local, timeline)["origin"] = json!({"source":"local","id":"other"});
    let reader = Reader::new(vec![
        json!({"runId":"same","title":"Unrelated local failure","attachedTo":"elsewhere"}),
        json!({"runId":"other","title":"Local failure","attachedTo":"local-factory"}),
    ]);
    reader.phase.store(1, Ordering::SeqCst);
    let config = WorldConfig::new(dir.path().join("config"))
        .factory_feeds(FactoryFeedSet::none().with_feed(feed.clone()))
        .run_feeds(RunFeedSet::new(vec![reader.clone()]));
    for stage in 0..6 {
        let mut entries = vec![hosted.clone()];
        if case != "insert" || (2..4).contains(&stage) {
            entries.push(local.clone());
        }
        if stage > 0 {
            for entry in &mut entries {
                transition_run(entry, timeline)
                    .as_object_mut()
                    .unwrap()
                    .remove("origin");
            }
        }
        if (2..4).contains(&stage) {
            entries[0]["name"] = json!(if case == "swap" {
                "local-factory"
            } else {
                "renamed-hosted"
            });
            if case != "insert" {
                entries[1]["name"] = json!(if case == "swap" {
                    "hosted-factory"
                } else {
                    "renamed-local"
                });
            }
        }
        if reverse {
            entries.reverse();
        }
        feed.payload.lock()["factories"] = json!(entries);
        reader.calls.lock().unwrap().clear();
        let snapshot = snapshot_once(&config, None);
        for input in &entries {
            let entry = snapshot["factories"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["factory"] == input["name"])
                .unwrap();
            let is_local = input["lanes"][0]["run"] == "other";
            let expected = if is_local {
                "other".to_owned()
            } else {
                public_run_id("factory:demo", "same")
            };
            let state = if is_local { "failed" } else { "running" };
            let row = if timeline {
                &entry["runTimeline"][0]
            } else {
                &entry["operations"]["workflows"][0]["jobs"][0]["runs"][0]
            };
            assert_eq!(
                row["id"], expected,
                "{case}, stage {stage}, reverse {reverse}"
            );
            assert_eq!(row["state"], state);
            assert_eq!(entry["lanes"][0]["run"], expected);
            assert_eq!(entry["lanes"][0]["state"], state);
            assert_eq!(entry["lanes"][0]["checkpoints"].is_object(), is_local);
        }
        assert!(
            reader
                .calls
                .lock()
                .unwrap()
                .iter()
                .all(|(method, id)| method == "list" || id == "other"),
            "{case} probed the colliding hosted-only ID"
        );
    }
}

fn reference_transition(timeline: bool, case: &str) {
    for reverse in [false, true] {
        check_reference_transition(timeline, case, reverse);
    }
}

#[test]
fn timeline_provenance_survives_sibling_insertion() {
    reference_transition(true, "insert");
}

#[test]
fn operation_provenance_survives_sibling_insertion() {
    reference_transition(false, "insert");
}

#[test]
fn timeline_provenance_survives_factory_name_swap() {
    reference_transition(true, "swap");
}

#[test]
fn operation_provenance_survives_factory_name_swap() {
    reference_transition(false, "swap");
}

#[test]
fn timeline_provenance_survives_simultaneous_renames() {
    reference_transition(true, "rename");
}

#[test]
fn operation_provenance_survives_simultaneous_renames() {
    reference_transition(false, "rename");
}

fn check_split_references(timeline: bool, reverse: bool) {
    let feeds = RunFeedSet::default();
    feeds.remember_local(&[json!({"runId":"local"}), json!({"runId":"hosted"})]);
    let mut original = json!({"name":"original","repoId":"forge:shared","runTimeline":[
        {"id":"local","origin":{"source":"local"}},
        {"id":"hosted","origin":{"source":"hosted:test"}}
    ]});
    if !timeline {
        let runs = original
            .as_object_mut()
            .unwrap()
            .remove("runTimeline")
            .unwrap();
        original["operations"] =
            json!({"workflows":[{"name":"nightly","jobs":[{"id":"job","runs":runs}]}]});
    }
    let initial: FactoryFeedEntry = serde_json::from_value(original.clone()).unwrap();
    let expected = public_run_id("factory:split", "hosted");
    let first = feeds.supplied_public_ids("factory:split", &[], &[initial]);
    assert!(!first[0].contains_key("local"));
    assert_eq!(first[0]["hosted"], expected);
    let mut entries: Vec<FactoryFeedEntry> = ["local", "hosted"]
        .into_iter()
        .map(|id| {
            let mut entry = original.clone();
            entry["name"] = json!(id);
            let runs = if timeline {
                &mut entry["runTimeline"]
            } else {
                &mut entry["operations"]["workflows"][0]["jobs"][0]["runs"]
            };
            *runs = json!([{"id":id}]);
            serde_json::from_value(entry).unwrap()
        })
        .collect();
    if reverse {
        entries.reverse();
    }
    for _ in 0..2 {
        let mapped = feeds.supplied_public_ids("factory:split", &[], &entries);
        for (entry, ids) in entries.iter().zip(mapped) {
            if entry.name == "local" {
                assert!(!ids.contains_key("local"));
            } else {
                assert_eq!(ids["hosted"], expected);
            }
        }
        entries.reverse();
    }
}

#[test]
fn provenance_survives_factory_splits() {
    for (timeline, reverse) in [(true, false), (true, true), (false, false), (false, true)] {
        check_split_references(timeline, reverse);
    }
}

#[test]
fn ambiguous_factory_aliases_do_not_authorize_local_reads() {
    let feeds = RunFeedSet::default();
    feeds.remember_local(&[json!({"runId":"same"})]);
    let mut entries: Vec<FactoryFeedEntry> = serde_json::from_value(json!([
        {"name":"same","repoId":"forge:one","webUrl":"https://example.invalid/acme/repo",
         "lanes":[{"lane":"lane","run":"same","checkout":"/synthetic"}],
         "runTimeline":[{"id":"same","origin":{"source":"local"}}]},
        {"name":"same","repoId":"forge:two","webUrl":"https://example.invalid/acme/repo",
         "lanes":[{"lane":"lane","run":"same","checkout":"/synthetic"}],
         "runTimeline":[{"id":"same","origin":{"source":"hosted:test"}}]}
    ]))
    .unwrap();
    let expected = public_run_id("factory:alias", "same");
    let initial = feeds.supplied_public_ids("factory:alias", &[], &entries);
    assert!(!initial[0].contains_key("same"));
    assert_eq!(initial[1]["same"], expected);
    let original = entries.clone();
    for _ in 0..2 {
        entries.reverse();
        for entry in &mut entries {
            entry.repo_id = None;
            entry.run_timeline[0].extra.remove("origin");
        }
        let ambiguous = feeds.supplied_public_ids("factory:alias", &[], &entries);
        assert!(
            ambiguous
                .iter()
                .all(|ids| ids.get("same") == Some(&expected))
        );
    }
    entries = original;
    entries.reverse();
    for entry in &mut entries {
        entry.run_timeline[0].extra.remove("origin");
    }
    let restored = feeds.supplied_public_ids("factory:alias", &[], &entries);
    assert_eq!(restored[0]["same"], expected);
    assert!(!restored[1].contains_key("same"));
}

fn check_mixed_ownership(
    timeline: bool,
    origin: Option<&str>,
    same_name: bool,
    hosted_first: bool,
    derived: bool,
) {
    let dir = tempfile::tempdir().unwrap();
    let checkout = dir.path().canonicalize().unwrap();
    let factory = partial_reference(timeline, Some(&checkout), origin);
    {
        let mut payload = factory.payload.lock();
        payload["factories"][0]["webUrl"] = json!("https://one.example/acme/repo");
        let mut hosted = payload["factories"][0].clone();
        hosted["name"] = json!(if same_name { "demo" } else { "hosted-neighbor" });
        hosted["webUrl"] = json!("https://two.example/acme/repo");
        if !derived {
            payload["factories"][0]["repoId"] = json!("forge:one");
            hosted["repoId"] = json!("forge:two");
        }
        let hosted_checkout = dir.path().join("hosted");
        std::fs::create_dir(&hosted_checkout).unwrap();
        hosted["lanes"][0]["checkout"] = json!(hosted_checkout);
        let run = if timeline {
            &mut hosted["runTimeline"][0]
        } else {
            &mut hosted["operations"]["workflows"][0]["jobs"][0]["runs"][0]
        };
        run["origin"] = json!({"source":"hosted:test","id":"same"});
        let entries = payload["factories"].as_array_mut().unwrap();
        entries.push(hosted);
        if hosted_first {
            entries.reverse();
        }
    }
    let reader = Reader::new(vec![json!({"runId":"same","attachedTo":"demo"})]);
    reader.phase.store(1, Ordering::SeqCst);
    let config = WorldConfig::new(dir.path().join("config"))
        .factory_feeds(FactoryFeedSet::none().with_feed(factory.clone()))
        .run_feeds(RunFeedSet::new(vec![reader.clone()]));
    let local_url = "https://one.example/acme/repo";
    for stage in 0..8 {
        reader.calls.lock().unwrap().clear();
        let snapshot = snapshot_once(&config, None);
        let entries = snapshot["factories"].as_array().unwrap();
        let local = entries
            .iter()
            .find(|entry| entry["webUrl"] == local_url)
            .unwrap();
        assert_eq!(
            local["lanes"][0]["run"], "same",
            "stage {stage}, origin {origin:?}, same={same_name}, first={hosted_first}, derived={derived}"
        );
        assert_eq!(local["lanes"][0]["state"], "failed");
        assert!(local["lanes"][0]["checkpoints"].is_object());
        assert!(
            reader
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|(method, id)| method == "checkpoints" && id == "same")
        );
        if stage < 7 {
            let hosted = entries
                .iter()
                .find(|entry| entry["webUrl"] != local_url)
                .unwrap();
            assert_eq!(
                hosted["lanes"][0]["run"],
                public_run_id("factory:demo", "same")
            );
            assert_eq!(hosted["lanes"][0]["state"], "running");
            assert!(hosted["lanes"][0]["checkpoints"].is_null());
        }
        let mut payload = factory.payload.lock();
        let entries = payload["factories"].as_array_mut().unwrap();
        let local = entries
            .iter()
            .position(|entry| entry["webUrl"] == local_url)
            .unwrap();
        let reference = if timeline {
            "runTimeline"
        } else {
            "operations"
        };
        match stage {
            0 => {
                for entry in entries {
                    let run = if timeline {
                        &mut entry["runTimeline"][0]
                    } else {
                        &mut entry["operations"]["workflows"][0]["jobs"][0]["runs"][0]
                    };
                    run.as_object_mut().unwrap().remove("origin");
                }
            }
            1 => {
                for entry in entries {
                    entry.as_object_mut().unwrap().remove("repoId");
                }
            }
            2 if !derived => {
                entries[local]["repoId"] = json!("forge:one");
                entries[1 - local]["repoId"] = json!("forge:two");
            }
            3 => {
                entries[local].as_object_mut().unwrap().remove(reference);
            }
            4 => entries.reverse(),
            5 => {
                entries[1 - local]
                    .as_object_mut()
                    .unwrap()
                    .remove(reference);
            }
            6 => entries.retain(|entry| entry["webUrl"] == local_url),
            _ => {}
        }
    }
}

fn mixed_local_ownership_survives_partial_refreshes(timeline: bool) {
    for origin in [None, Some("local")] {
        for (same_name, hosted_first, derived) in [
            (false, false, false),
            (true, false, false),
            (true, true, false),
            (true, false, true),
            (true, true, true),
        ] {
            check_mixed_ownership(timeline, origin, same_name, hosted_first, derived);
        }
    }
}

#[test]
fn mixed_timeline_ownership_survives_partial_refreshes() {
    mixed_local_ownership_survives_partial_refreshes(true);
}

#[test]
fn mixed_operation_ownership_survives_partial_refreshes() {
    mixed_local_ownership_survives_partial_refreshes(false);
}

#[test]
fn local_reference_ownership_recovers_after_an_unavailable_first_listing() {
    for timeline in [true, false] {
        for origin in [None, Some("local")] {
            for omit_reference in [false, true] {
                let dir = tempfile::tempdir().unwrap();
                let checkout = dir.path().canonicalize().unwrap();
                let factory = partial_reference(timeline, Some(&checkout), origin);
                let reader = Reader::new(vec![
                    json!({"runId":"same","title":"Local recorded run","attachedTo":"demo"}),
                ]);
                reader.listing_available.store(false, Ordering::SeqCst);
                let config = WorldConfig::new(dir.path().join("config"))
                    .factory_feeds(FactoryFeedSet::none().with_feed(factory.clone()))
                    .run_feeds(RunFeedSet::new(vec![reader.clone()]));
                let first = snapshot_once(&config, None);
                assert_ne!(first["runDiscovery"]["state"], "ready");
                if origin == Some("local") {
                    assert_eq!(first["factories"][0]["lanes"][0]["run"], "same");
                }
                reader.listing_available.store(true, Ordering::SeqCst);
                reader.phase.store(1, Ordering::SeqCst);
                if omit_reference {
                    factory.payload.lock()["factories"][0]
                        .as_object_mut()
                        .unwrap()
                        .remove(if timeline {
                            "runTimeline"
                        } else {
                            "operations"
                        });
                }
                for _ in 0..2 {
                    reader.calls.lock().unwrap().clear();
                    let snapshot = snapshot_once(&config, None);
                    let entry = &snapshot["factories"][0];
                    assert_eq!(snapshot["runDiscovery"]["state"], "ready");
                    assert_eq!(entry["lanes"][0]["run"], "same");
                    assert_eq!(entry["lanes"][0]["state"], "failed");
                    assert!(
                        reader
                            .calls
                            .lock()
                            .unwrap()
                            .iter()
                            .any(|(method, id)| { method == "checkpoints" && id == "same" })
                    );
                }
            }
        }
    }
}

#[test]
fn quiet_run_reads_overlap_with_a_bound_and_keep_listing_order() {
    let rows: Vec<_> = (0..24)
        .map(|i| json!({"runId":format!("run-{i}")}))
        .collect();
    let mut listed = rows.clone();
    listed.push(rows[0].clone());
    listed.push(json!({"malformed":true}));
    let reader = Reader::new(listed);
    let feeds = RunFeedSet::new(vec![reader.clone()]);
    let first = feeds.read(vec![], feeds.list(true), &|_| true);
    assert!(
        reader.peak.load(Ordering::SeqCst) > 1,
        "quiet reads were serialized"
    );
    assert!(
        reader.peak.load(Ordering::SeqCst) <= 8,
        "run reads exceeded the worker bound"
    );
    assert_eq!(
        first
            .contributions
            .iter()
            .map(|row| row.record["runId"].clone())
            .collect::<Vec<_>>(),
        rows.iter()
            .map(|row| row["runId"].clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(first.diagnostics.len(), 1);
    let next = feeds.read(vec![], feeds.list(true), &|_| true);
    assert_eq!(
        first
            .contributions
            .iter()
            .map(|row| &row.record)
            .collect::<Vec<_>>(),
        next.contributions
            .iter()
            .map(|row| &row.record)
            .collect::<Vec<_>>()
    );
}

#[test]
fn cli_log_subscription_does_not_block_an_unrelated_run() {
    use crate::host::CmdResult;
    struct Quiet {
        entered: std::sync::mpsc::Sender<()>,
        release: Mutex<std::sync::mpsc::Receiver<()>>,
    }
    impl Host for Quiet {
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
            panic!("logs use stream_result")
        }

        fn stream_result(&self, args: &[String], _: u64, _: bool) -> CmdResult {
            if args[2] == "quiet" {
                self.entered.send(()).unwrap();
                self.release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
            }
            CmdResult {
                code: 0,
                out: String::new(),
                err: String::new(),
            }
        }
    }
    let (entered, ready) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let feed = Arc::new(CliRunFeed::new(
        Arc::new(Quiet {
            entered,
            release: Mutex::new(wait),
        }),
        RunTarget::Local,
    ));
    std::thread::scope(|scope| {
        let quiet = scope.spawn(|| feed.logs("quiet", ""));
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        let (sent, done) = std::sync::mpsc::channel();
        let other_feed = feed.clone();
        let other = scope.spawn(move || {
            sent.send(other_feed.logs("other", "")).unwrap();
        });
        let result = done.recv_timeout(Duration::from_secs(1));
        release.send(()).unwrap();
        quiet.join().unwrap().unwrap();
        other.join().unwrap();
        assert!(
            result.is_ok(),
            "an unrelated log read waited for the quiet subscription"
        );
        result.unwrap().unwrap();
    });
}
