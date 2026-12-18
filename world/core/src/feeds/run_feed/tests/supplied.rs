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
