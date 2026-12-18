use super::*;

fn supplied_projection_keeps_canonical_history(timeline: bool) {
    for mode in ["inline", "summary", "id-only", "supplement"] {
        let dir = tempfile::tempdir().unwrap();
        let checkout = dir.path().canonicalize().unwrap();
        let factory = PartialFactoryFeed::new("demo", Some(&checkout));
        let mut local = Fixture::new();
        Arc::get_mut(&mut local).unwrap().data["listing"] = json!([]);
        let config = WorldConfig::new(dir.path().join("config"))
            .factory_feeds(FactoryFeedSet::none().with_feed(factory.clone()))
            .run_feeds(RunFeedSet::new(vec![local.clone()]));
        let started = (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64 - 1000;
        let first = json!({"id":"try1","node":"worker","instance":"1","attempt":1,"state":"completed","startedAt":started,"endedAt":started+10,"outcome":{"status":"verified"}});
        let completion = json!({"id":"try2","node":"worker","instance":"1","attempt":2,"state":"completed","endedAt":started+30,"outcome":{"status":"error"}});
        let parallel = json!({"id":"parallel","node":"reviewer","instance":"1","attempt":1,"state":"completed","startedAt":started+5,"endedAt":started+15});
        let path = if timeline {
            "/factories/0/runTimeline/0"
        } else {
            "/factories/0/operations/workflows/0/jobs/0/runs/0"
        };
        let public = public_run_id("factory:demo", "same");
        for stage in 0..4 {
            let mut details = json!({"nodes":[],"executions":[if stage==0 {first.clone()} else {completion.clone()}],
                "part":"part","revision":if stage==3 {"replacement"} else {"history"},"complete":true,
                "phase":if stage==0 {"running"} else {"finished"},"startedAt":started-10});
            if stage == 0 {
                details["delivery"] = json!({"url":"https://example.invalid/pull/1"});
            } else {
                details["endedAt"] = json!(started + 40);
                details["result"] = json!({"status":"failed","reason":"after_delivery"});
            }
            let reference = if stage == 2 || mode == "id-only" {
                json!({"id":"same","providerTag":"retained","title":"Provider title"})
            } else {
                json!({"id":"same","providerTag":"retained","title":"Provider title","parentRunId":"parent","runDetails":details})
            };
            let mut payload = json!({"version":1,"factories":[{"name":"demo","lanes":[{"lane":"hosted","run":"same","state":"running","checkout":checkout}]}]});
            if timeline {
                payload["factories"][0]["runTimeline"] = json!([reference]);
            } else {
                payload["factories"][0]["operations"] = json!({"workflows":[{"name":"nightly","jobs":[{"id":"job","runs":[reference]}]}]});
            }
            if mode != "inline" && stage != 2 {
                if mode == "supplement" {
                    details["executions"] = if stage == 0 {
                        json!([parallel])
                    } else {
                        json!([])
                    };
                }
                payload["runs"] = json!([{"runId":"same","attachedTo":"demo","parentRunId":"parent","runDetails":details}]);
            }
            *factory.payload.lock() = payload;
            let snapshot = snapshot_once(&config, None);
            let row = snapshot.pointer(path).unwrap();
            let history = &row["runDetails"];
            assert!(history.is_object(), "{mode}, stage {stage}: {snapshot}");
            assert_eq!(row["id"], public);
            assert_eq!(row["origin"]["source"], "factory:demo");
            assert_eq!(row["parentRunId"], public_run_id("factory:demo", "parent"));
            assert_eq!(row["providerTag"], "retained");
            assert_eq!(row["title"], "Provider title");
            let ids: Vec<_> = history["executions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|execution| execution["id"].as_str().unwrap())
                .collect();
            let expected = if stage == 3 {
                vec!["try2"]
            } else if mode == "supplement" {
                if stage == 0 {
                    vec!["try1", "parallel"]
                } else {
                    vec!["try1", "parallel", "try2"]
                }
            } else if stage == 0 {
                vec!["try1"]
            } else {
                vec!["try1", "try2"]
            };
            assert_eq!(ids, expected, "{mode}, stage {stage}");
            if stage > 0 {
                assert_eq!(history["complete"], false);
                assert!(
                    history["executions"].as_array().unwrap().last().unwrap()["startedAt"]
                        .is_null()
                );
                assert_eq!(history["result"]["status"], "failed");
                assert_eq!(row["outcome"], "failed");
                assert_eq!(row["state"], "failed");
                if stage < 3 {
                    assert_eq!(history["delivery"]["url"], "https://example.invalid/pull/1");
                }
            }
            if let Some(expedition) = snapshot["expeditionTimeline"]
                .as_array()
                .unwrap()
                .iter()
                .find(|run| run["run"] == public)
            {
                assert_eq!(expedition["runDetails"], *history);
            }
            let (_, bytes) = WorldSnapshot::publish(snapshot.clone()).unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&bytes)
                    .unwrap()
                    .pointer(path)
                    .unwrap()["runDetails"],
                *history
            );
            let (_, public) = WorldSnapshot::publish_public(snapshot).unwrap();
            assert!(
                !String::from_utf8(public)
                    .unwrap()
                    .contains("after_delivery")
            );
        }
        assert!(
            local.calls.lock().iter().all(|call| call == "list"),
            "hosted records must not probe a local reader: {:?}",
            local.calls.lock()
        );
    }
}

#[test]
fn supplied_timeline_records_share_canonical_execution_history() {
    supplied_projection_keeps_canonical_history(true);
}

#[test]
fn supplied_operation_records_share_canonical_execution_history() {
    supplied_projection_keeps_canonical_history(false);
}

fn mixed_history_markers(timeline: bool, terminal: &str) {
    for markers in [
        vec![("revision", "historyRevision")],
        vec![("part", "currentPartId")],
        vec![("revision", "historyRevision"), ("part", "currentPartId")],
    ] {
        for (summary_report, inline_report) in
            [(true, false), (false, true), (true, true), (false, false)]
        {
            for replaced in [false, true] {
                let dir = tempfile::tempdir().unwrap();
                let factory = PartialFactoryFeed::new("demo", None);
                let config = WorldConfig::new(dir.path())
                    .factory_feeds(FactoryFeedSet::none().with_feed(factory.clone()));
                let mut summary = json!({"runId":"same","attachedTo":"demo","status":{"phase":"running"},"runDetails":{"nodes":[],"executions":[{"id":"try1","node":"worker","state":"running","startedAt":10}],"complete":false,"delivery":{"url":"https://example.invalid/pull/7"}}});
                let mut inline = json!({"id":"same","status":{"phase":"finished","terminalResult":{"status":"failed","reason":"after_delivery"}},"runDetails":{"nodes":[],"executions":[{"id":"try1","node":"worker","state":"completed","endedAt":20,"outcome":{"status":"verified"}}],"complete":true,"phase":"finished","result":{"status":"failed","reason":"after_delivery"}}});
                if terminal != "details" {
                    let details = inline["runDetails"].as_object_mut().unwrap();
                    details.remove("phase");
                    details.remove("result");
                }
                if terminal == "state" {
                    inline.as_object_mut().unwrap().remove("status");
                    inline["state"] = json!("failed");
                    inline["outcome"] = json!("failed");
                }
                for (nested, report) in &markers {
                    if summary_report {
                        summary[*report] = json!("original");
                    } else {
                        summary["runDetails"][*nested] = json!("original");
                    }
                    let marker = if replaced { "replacement" } else { "original" };
                    if inline_report {
                        inline[*report] = json!(marker);
                    } else {
                        inline["runDetails"][*nested] = json!(marker);
                    }
                }
                let mut payload = json!({"version":1,"runs":[summary],"factories":[{"name":"demo","lanes":[{"lane":"hosted","run":"same","state":"running"}]}]});
                let path = if timeline {
                    payload["factories"][0]["runTimeline"] = json!([inline]);
                    "/factories/0/runTimeline/0"
                } else {
                    payload["factories"][0]["operations"] = json!({"workflows":[{"name":"nightly","jobs":[{"id":"job","runs":[inline]}]}]});
                    "/factories/0/operations/workflows/0/jobs/0/runs/0"
                };
                *factory.payload.lock() = payload;
                for poll in 0..2 {
                    let snapshot = snapshot_once(&config, None);
                    let run = snapshot.pointer(path).unwrap();
                    let details = &run["runDetails"];
                    let context = format!(
                        "{terminal}, {markers:?}, summary report={summary_report}, inline report={inline_report}, replaced={replaced}, poll={poll}"
                    );
                    assert_eq!(
                        details["executions"].as_array().unwrap().len(),
                        1,
                        "{context}"
                    );
                    assert_eq!(
                        details["executions"][0]["startedAt"],
                        if replaced { Value::Null } else { json!(10) },
                        "{context}"
                    );
                    assert_eq!(details["executions"][0]["endedAt"], 20, "{context}");
                    assert_eq!(details["delivery"].is_object(), !replaced, "{context}");
                    assert_eq!(details["complete"], !replaced, "{context}");
                    assert_eq!(details["result"]["status"], "failed", "{context}");
                    assert_eq!(run["outcome"], "failed", "{context}");
                    assert_eq!(run["state"], "failed", "{context}");
                    assert_eq!(
                        snapshot["factories"][0]["lanes"][0]["state"], "failed",
                        "{context}"
                    );
                    for (nested, _) in &markers {
                        assert_eq!(
                            details[*nested],
                            if replaced { "replacement" } else { "original" },
                            "{context}"
                        );
                    }
                }
            }
        }
    }
}

fn replacement_history(timeline: bool) {
    for marker in ["part", "revision", "both"] {
        for phase in ["status", "state"] {
            for (history, warm) in [
                ("omitted", false),
                ("omitted", true),
                ("empty", false),
                ("empty", true),
                ("started", false),
                ("started", true),
            ] {
                let dir = tempfile::tempdir().unwrap();
                let factory = PartialFactoryFeed::new("demo", None);
                let config = WorldConfig::new(dir.path())
                    .factory_feeds(FactoryFeedSet::none().with_feed(factory.clone()));
                let mut summary = json!({"runId":"same","attachedTo":"demo","state":"failed","outcome":"failed","status":{"phase":"finished","terminalResult":{"status":"failed"}},
                    "started":"1970-01-01T00:00:00.010Z","startedMs":10,"ended":"1970-01-01T00:00:00.020Z","endedMs":20,"steps":[["old",10,20]],
                    "step":"old","stepStarted":"1970-01-01T00:00:00.010Z","active":{"old":"1970-01-01T00:00:00.010Z"},"executions":[{"execution":"old","step":"old","started":"1970-01-01T00:00:00.010Z"}],"recent":[{"at":"1970-01-01T00:00:00.010Z","kind":"tool","step":"old","text":"old action"}],"logDiagnostic":"old diagnostic",
                    "runDetails":{"nodes":[],"executions":[{"id":"old","node":"old","state":"completed","startedAt":10,"endedAt":20}],"complete":true,"startedAt":10,"endedAt":20,"delivery":{"url":"https://example.invalid/pull/7"}}});
                let mut inline =
                    json!({"id":"same","started":"1970-01-01T00:00:00.030Z","startedMs":30});
                if phase == "status" {
                    inline["status"] = json!({"phase":"running"});
                } else {
                    inline["state"] = json!("running");
                }
                for (field, alias) in [("part", "currentPartId"), ("revision", "historyRevision")] {
                    if marker == field || marker == "both" {
                        summary[alias] = json!("old");
                        inline[alias] = json!("fresh");
                    }
                }
                if history != "omitted" {
                    inline["runDetails"] = json!({"nodes":[],"executions":[],"complete":false});
                    if history == "started" {
                        inline["runDetails"]["startedAt"] = json!(30);
                        inline["runDetails"]["executions"] =
                            json!([{"id":"new","node":"new","state":"running","startedAt":30}]);
                        inline["step"] = json!("new");
                        inline["stepStarted"] = json!("1970-01-01T00:00:00.030Z");
                        inline["executions"] = json!([{"execution":"new","step":"new","started":"1970-01-01T00:00:00.030Z"}]);
                        inline["active"] = json!({"new":"1970-01-01T00:00:00.030Z"});
                        inline["recent"] = json!([{"at":"1970-01-01T00:00:00.030Z","kind":"tool","step":"new","text":"new action"}]);
                    }
                }
                let path = if timeline {
                    "/factories/0/runTimeline/0"
                } else {
                    "/factories/0/operations/workflows/0/jobs/0/runs/0"
                };
                let mut payload = json!({"version":1,"runs":[summary],"factories":[{"name":"demo","lanes":[{"lane":"hosted","run":"same","state":"running"}]}]});
                if warm {
                    *factory.payload.lock() = payload.clone();
                    let snapshot = snapshot_once(&config, None);
                    assert_eq!(snapshot["factories"][0]["lanes"][0]["state"], "failed");
                }
                if timeline {
                    payload["factories"][0]["runTimeline"] = json!([inline]);
                } else {
                    payload["factories"][0]["operations"] = json!({"workflows":[{"name":"nightly","jobs":[{"id":"job","runs":[inline]}]}]});
                }
                *factory.payload.lock() = payload;
                for poll in 0..2 {
                    let snapshot = snapshot_once(&config, None);
                    let run = snapshot.pointer(path).unwrap();
                    let details = &run["runDetails"];
                    let context = format!("{marker}, {phase}, {history}, warm={warm}, poll={poll}");
                    assert_eq!(run["state"], "running", "{context}");
                    assert_eq!(
                        snapshot["factories"][0]["lanes"][0]["state"], "running",
                        "{context}"
                    );
                    assert_eq!(details["phase"], "running", "{context}");
                    assert_eq!(details["complete"], false, "{context}");
                    assert!(details["result"].is_null(), "{context}");
                    assert!(details["delivery"].is_null(), "{context}");
                    assert!(details["endedAt"].is_null(), "{context}");
                    assert!(run["outcome"].is_null(), "{context}");
                    assert!(run["ended"].is_null(), "{context}: {run}");
                    assert!(run["endedMs"].is_null(), "{context}");
                    assert_eq!(run["startedMs"], 30, "{context}");
                    let expected = if history == "started" {
                        json!([["new", 30, null]])
                    } else {
                        json!([])
                    };
                    assert_eq!(run["steps"], expected, "{context}");
                    assert_eq!(
                        details["executions"].as_array().unwrap().len(),
                        usize::from(history == "started"),
                        "{context}"
                    );
                    let expedition = snapshot["expeditionTimeline"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|expedition| expedition["run"] == run["id"])
                        .unwrap();
                    if history == "started" {
                        assert_eq!(expedition["step"], "new", "{context}");
                        assert_eq!(
                            expedition["stepStarted"], "1970-01-01T00:00:00.030Z",
                            "{context}"
                        );
                        assert_eq!(expedition["executions"][0]["step"], "new", "{context}");
                        assert_eq!(
                            expedition["executions"][0]["started"], "1970-01-01T00:00:00.030Z",
                            "{context}"
                        );
                        assert_eq!(expedition["recent"][0]["text"], "new action", "{context}");
                    } else {
                        assert!(expedition["step"].is_null(), "{context}");
                        assert!(expedition["stepStarted"].is_null(), "{context}");
                        assert!(expedition["executions"].is_null(), "{context}");
                        assert_eq!(expedition["recent"], json!([]), "{context}");
                    }
                    assert_eq!(expedition["steps"], expected, "{context}");
                }
            }
        }
    }
    // Legacy-only records retain their supplied timing when no history is replaced.
    let dir = tempfile::tempdir().unwrap();
    let factory = PartialFactoryFeed::new("demo", None);
    let config = WorldConfig::new(dir.path())
        .factory_feeds(FactoryFeedSet::none().with_feed(factory.clone()));
    let mut payload = json!({"version":1,"runs":[{"runId":"same","attachedTo":"demo","state":"failed","started":"1970-01-01T00:00:00.010Z","startedMs":10,"ended":"1970-01-01T00:00:00.020Z","endedMs":20,"steps":[["legacy",10,20]],"step":"legacy","stepStarted":"1970-01-01T00:00:00.010Z","executions":[{"execution":"legacy","step":"legacy","started":"1970-01-01T00:00:00.010Z"}]}],"factories":[{"name":"demo"}]});
    let path = if timeline {
        payload["factories"][0]["runTimeline"] = json!([{"id":"same"}]);
        "/factories/0/runTimeline/0"
    } else {
        payload["factories"][0]["operations"] =
            json!({"workflows":[{"name":"nightly","jobs":[{"id":"job","runs":[{"id":"same"}]}]}]});
        "/factories/0/operations/workflows/0/jobs/0/runs/0"
    };
    *factory.payload.lock() = payload;
    for _ in 0..2 {
        let snapshot = snapshot_once(&config, None);
        let run = snapshot.pointer(path).unwrap();
        assert_eq!(run["state"], "failed");
        assert_eq!(run["startedMs"], 10);
        assert_eq!(run["endedMs"], 20);
        assert_eq!(run["steps"], json!([["legacy", 10, 20]]));
        let expedition = snapshot["expeditionTimeline"]
            .as_array()
            .unwrap()
            .iter()
            .find(|expedition| expedition["run"] == run["id"])
            .unwrap();
        assert_eq!(expedition["step"], "legacy");
        assert_eq!(expedition["stepStarted"], "1970-01-01T00:00:00.010Z");
        assert_eq!(expedition["executions"][0]["step"], "legacy");
    }
}

fn compatible_activity(timeline: bool) {
    for activity in ["supplied", "empty", "null"] {
        let dir = tempfile::tempdir().unwrap();
        let factory = PartialFactoryFeed::new("demo", None);
        let config = WorldConfig::new(dir.path())
            .factory_feeds(FactoryFeedSet::none().with_feed(factory.clone()));
        let summary = json!({"runId":"same","attachedTo":"demo","historyRevision":"same",
            "step":"a","stepStarted":"1970-01-01T00:00:00.010Z","active":{"a":"1970-01-01T00:00:00.010Z"},
            "executions":[{"execution":"a","step":"a","started":"1970-01-01T00:00:00.010Z"}],
            "recent":[{"at":"1970-01-01T00:00:00.010Z","kind":"tool","step":"a","text":"a action"}],
            "logDiagnostic":"old diagnostic",
            "runDetails":{"nodes":[],"executions":[{"id":"a","node":"a","state":"running","startedAt":10}],"phase":"running","complete":false}});
        let mut inline = json!({"id":"same","historyRevision":"same","logDiagnostic":null,
            "runDetails":{"nodes":[],"executions":[{"id":"a","node":"a","state":"completed","endedAt":20}],"phase":"running","complete":false}});
        if activity == "supplied" {
            inline["runDetails"]["executions"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":"b","node":"b","state":"running","startedAt":30}));
            inline["step"] = json!("b");
            inline["stepStarted"] = json!("1970-01-01T00:00:00.030Z");
            inline["active"] = json!({"b":"1970-01-01T00:00:00.030Z"});
            inline["executions"] =
                json!([{"execution":"b","step":"b","started":"1970-01-01T00:00:00.030Z"}]);
            inline["recent"] = json!([{"at":"1970-01-01T00:00:00.030Z","kind":"tool","step":"b","text":"b action"}]);
        } else {
            for (field, empty) in [
                ("step", json!("")),
                ("stepStarted", Value::Null),
                ("active", json!({})),
                ("executions", json!([])),
                ("recent", json!([])),
            ] {
                inline[field] = if activity == "null" {
                    Value::Null
                } else {
                    empty
                };
            }
        }
        let mut payload = json!({"version":1,"runs":[summary],"factories":[{"name":"demo"}]});
        let path = if timeline {
            payload["factories"][0]["runTimeline"] = json!([inline.clone()]);
            "/factories/0/runTimeline/0"
        } else {
            payload["factories"][0]["operations"] = json!({"workflows":[{"name":"nightly","jobs":[{"id":"job","runs":[inline.clone()]}]}]});
            "/factories/0/operations/workflows/0/jobs/0/runs/0"
        };
        *factory.payload.lock() = payload;
        for poll in 0..2 {
            let snapshot = snapshot_once(&config, None);
            let row = snapshot.pointer(path).unwrap();
            let expedition = snapshot["expeditionTimeline"]
                .as_array()
                .unwrap()
                .iter()
                .find(|run| run["run"] == row["id"])
                .unwrap();
            let context = format!("activity={activity}, poll={poll}");
            let executions = row["runDetails"]["executions"].as_array().unwrap();
            assert_eq!(
                executions.len(),
                if activity == "supplied" { 2 } else { 1 },
                "{context}"
            );
            assert_eq!(executions[0]["startedAt"], 10, "{context}");
            assert_eq!(executions[0]["endedAt"], 20, "{context}");
            assert_eq!(executions[0]["state"], "completed", "{context}");
            if activity == "supplied" {
                assert_eq!(executions[1]["startedAt"], 30, "{context}");
                assert!(executions[1]["endedAt"].is_null(), "{context}");
            }
            assert_eq!(expedition["runDetails"], row["runDetails"], "{context}");
            for field in ["step", "stepStarted", "executions"] {
                assert_eq!(expedition[field], inline[field], "{context}: {field}");
            }
            assert_eq!(
                expedition["recent"],
                if activity == "null" {
                    json!([])
                } else {
                    inline["recent"].clone()
                },
                "{context}"
            );
            assert!(
                !snapshot["runDiscovery"]
                    .to_string()
                    .contains("old diagnostic"),
                "{context}"
            );
        }
    }
}

#[test]
fn supplied_timeline_merges_equivalent_report_and_details_markers() {
    for terminal in ["details", "status", "state"] {
        mixed_history_markers(true, terminal);
    }
    replacement_history(true);
    compatible_activity(true);
}

#[test]
fn supplied_operations_merge_equivalent_report_and_details_markers() {
    for terminal in ["details", "status", "state"] {
        mixed_history_markers(false, terminal);
    }
    replacement_history(false);
    compatible_activity(false);
}

#[test]
fn supplied_history_respects_explicit_repository_ownership() {
    for route in ["timeline", "operation", "prefix", "shared-workflow"] {
        for binding in ["repoId", "attachedTo", "source"] {
            for reverse in [false, true] {
                let dir = tempfile::tempdir().unwrap();
                let feed = PartialFactoryFeed::new("owners", None);
                let config = WorldConfig::new(dir.path())
                    .factory_feeds(FactoryFeedSet::none().with_feed(feed.clone()));
                let mut unrelated = json!({"name":"unrelated","repoId":"forge:a",
                    "webUrl":"https://github.com/example/a",
                    "operations":{"workflows":[{"name":"nightly","jobs":[]}]}});
                if route == "prefix" {
                    unrelated["titlePrefix"] = json!("nightly");
                }
                let mut owning = json!({"name":"owning","repoId":"forge:b",
                    "webUrl":"https://github.com/example/b",
                    "runTimeline":[{"id":"hosted","state":"running"}]});
                if route == "operation" || route == "shared-workflow" {
                    owning["runTimeline"] = json!([]);
                    owning["operations"] = json!({"workflows":[{"name":"nightly","jobs":
                        if route == "operation" {json!([{"id":"job","runs":[{"id":"hosted","state":"running"}]}])} else {json!([])}
                    }]});
                }
                let now = (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64;
                let mut run = json!({"runId":"hosted","title":"nightly job 1",
                    "status":{"phase":"finished","terminalResult":{"status":"failed"}},
                    "runDetails":{"nodes":[],"executions":[{"id":"try","node":"worker","state":"completed","startedAt":now-10,"endedAt":now}],
                        "startedAt":now-10,"endedAt":now,"complete":true,"phase":"finished","result":{"status":"failed"}}});
                run[binding] = match binding {
                    "repoId" => json!("forge:b"),
                    "attachedTo" => json!("owning"),
                    _ => json!({"repository":"example/b"}),
                };
                let factories = if reverse {
                    vec![owning, unrelated]
                } else {
                    vec![unrelated, owning]
                };
                *feed.payload.lock() = json!({"version":1,"factories":factories,"runs":[run]});
                for _ in 0..2 {
                    let snapshot = snapshot_once(&config, None);
                    let entries = snapshot["factories"].as_array().unwrap();
                    let unrelated = entries.iter().find(|e| e["repoId"] == "forge:a").unwrap();
                    let owning = entries.iter().find(|e| e["repoId"] == "forge:b").unwrap();
                    assert_eq!(
                        unrelated["operations"]["workflows"][0]["jobs"],
                        json!([]),
                        "{route}, {binding}, reverse={reverse}"
                    );
                    assert_eq!(unrelated["runTimeline"], json!([]));
                    let row = if route == "operation" || route == "shared-workflow" {
                        &owning["operations"]["workflows"][0]["jobs"][0]["runs"][0]
                    } else {
                        &owning["runTimeline"][0]
                    };
                    assert_eq!(
                        row["id"],
                        public_run_id("factory:owners", "hosted"),
                        "{route}, {binding}, reverse={reverse}: {snapshot}"
                    );
                    assert_eq!(row["state"], "failed");
                    assert_eq!(row["runDetails"]["executions"][0]["startedAt"], now - 10);
                    assert_eq!(row["runDetails"]["executions"][0]["endedAt"], now);
                }
            }
        }
    }
}

#[test]
fn explicit_local_timeline_claim_precedes_workflow_backfill() {
    let dir = tempfile::tempdir().unwrap();
    let feed = PartialFactoryFeed::new("claims", None);
    *feed.payload.lock() = json!({"version":1,"factories":[
        {"name":"unrelated","operations":{"workflows":[{"name":"nightly","jobs":[]}]}},
        {"name":"owning","runTimeline":[{"id":"local","origin":{"source":"local"}}]}
    ]});
    let config = WorldConfig::new(dir.path()).factory_feeds(FactoryFeedSet::none().with_feed(feed));
    let run = json!({"runId":"local","title":"nightly job 1","origin":{"source":"local"},
        "status":{"phase":"running"},"state":"running",
        "runDetails":{"nodes":[],"executions":[],"phase":"running","complete":false}});
    let snapshot = snapshot_once(&config, Some(vec![run]));
    assert_eq!(
        snapshot["factories"][0]["operations"]["workflows"][0]["jobs"],
        json!([])
    );
    assert_eq!(snapshot["factories"][1]["runTimeline"][0]["id"], "local");
    assert_eq!(
        snapshot["factories"][1]["runTimeline"][0]["runDetails"]["phase"],
        "running"
    );
}

#[test]
fn supplied_expedition_retains_repository_identity_and_activity() {
    for route in ["runs", "timeline", "operation", "foreign-prefix"] {
        let dir = tempfile::tempdir().unwrap();
        let feed = PartialFactoryFeed::new("projection", None);
        let config = WorldConfig::new(dir.path())
            .factory_feeds(FactoryFeedSet::none().with_feed(feed.clone()));
        let now = (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64;
        let mut run = json!({"runId":"hosted","title":"Independent run","repoId":"forge:two","attachedTo":"same",
            "prUrl":"https://example.invalid/pull/9","status":{"phase":"running"},
            "step":"worker","stepStarted":"1970-01-01T00:00:00.010Z",
            "executions":[{"execution":"1","step":"worker","started":"1970-01-01T00:00:00.010Z"}],
            "recent":[{"at":"1970-01-01T00:00:00.010Z","kind":"tool","step":"worker","text":"observed action"}],
            "runDetails":{"nodes":[],"executions":[{"id":"1","node":"worker","startedAt":now-100,"state":"running"}],"complete":false}});
        let mut owning = json!({"name":"same","repoId":"forge:two"});
        let mut unrelated = json!({"name":"same","repoId":"forge:one"});
        if route == "foreign-prefix" {
            unrelated["name"] = json!("unrelated");
            unrelated["titlePrefix"] = json!("nightly");
            owning["name"] = json!("owning");
            run["attachedTo"] = json!("owning");
            run["title"] = json!("nightly job 1");
        }
        if route == "timeline" {
            owning["runTimeline"] = json!([{"id":"hosted"}]);
        } else if route == "operation" {
            owning["operations"] = json!({"workflows":[{"name":"nightly","jobs":[{"id":"job","runs":[{"id":"hosted"}]}]}]});
        }
        *feed.payload.lock() =
            json!({"version":1,"factories":[unrelated,owning],"runs":[run.clone()]});
        for _ in 0..2 {
            let snapshot = snapshot_once(&config, None);
            if route == "runs" || route == "foreign-prefix" {
                assert_eq!(
                    snapshot["expeditions"].as_array().unwrap().len(),
                    1,
                    "{route}"
                );
                assert_eq!(snapshot["expeditions"][0]["repoId"], "forge:two");
            }
            let timeline = snapshot["expeditionTimeline"].as_array().unwrap();
            assert_eq!(timeline.len(), 1, "{route}: {snapshot}");
            let expedition = &timeline[0];
            assert_eq!(
                expedition["run"],
                public_run_id("factory:projection", "hosted")
            );
            for field in [
                "repoId",
                "attachedTo",
                "prUrl",
                "step",
                "stepStarted",
                "executions",
                "recent",
            ] {
                assert_eq!(expedition[field], run[field], "{route}: {field}");
            }
            assert_eq!(
                expedition["runDetails"]["executions"][0]["startedAt"],
                now - 100
            );
            assert_eq!(expedition["runDetails"]["complete"], false);
            let (_, bytes) = WorldSnapshot::publish(snapshot.clone()).unwrap();
            let saved: Value = serde_json::from_slice(&bytes).unwrap();
            let saved = &saved["expeditionTimeline"][0];
            for field in [
                "run",
                "repoId",
                "attachedTo",
                "prUrl",
                "step",
                "stepStarted",
                "executions",
                "recent",
            ] {
                assert_eq!(saved[field], expedition[field], "{route}: saved {field}");
            }
            assert_eq!(saved["runDetails"]["executions"][0]["startedAt"], now - 100);
            assert_eq!(saved["runDetails"]["complete"], false);
        }
    }
}
