use super::*;

fn inline_repository_identity(timeline: bool, derived: bool, reverse: bool) {
    let dir = tempfile::tempdir().unwrap();
    let feed = PartialFactoryFeed::new("inline-owners", None);
    let config =
        WorldConfig::new(dir.path()).factory_feeds(FactoryFeedSet::none().with_feed(feed.clone()));
    let mut factories: Vec<_> = ["one", "two"]
        .into_iter()
        .map(|id| {
            let mut entry = json!({"name":"same","webUrl":format!("https://{id}.example/acme/repo")});
            if !derived {
                entry["repoId"] = json!(format!("forge:{id}"));
            }
            let row = json!({"id":id,"state":"running","runDetails":{"nodes":[],
                "executions":[{"id":format!("{id}-attempt"),"node":"worker","startedAt":10,"state":"running"}],"complete":false}});
            if timeline {
                entry["runTimeline"] = json!([row]);
            } else {
                entry["operations"] = json!({"workflows":[{"name":"nightly","jobs":[{"id":"job","runs":[row]}]}]});
            }
            entry
        })
        .collect();
    if reverse {
        factories.reverse();
    }
    for stage in 0..3 {
        if stage == 1 {
            factories.reverse();
        }
        *feed.payload.lock() = json!({"version":1,"factories":factories});
        let snapshot = snapshot_once(&config, None);
        let history = snapshot["expeditionTimeline"].as_array().unwrap();
        assert_eq!(history.len(), 2, "{snapshot}");
        for entry in snapshot["factories"].as_array().unwrap() {
            let rows = assigned_rows(entry, if timeline { "prefix" } else { "workflow" });
            let row = rows[0];
            let replay = history.iter().find(|run| run["run"] == row["id"]).unwrap();
            assert_eq!(replay["repoId"], entry["repoId"]);
            assert_eq!(replay["attachedTo"], "same");
            assert_eq!(replay["runDetails"], row["runDetails"]);
            assert_eq!(replay["origin"]["source"], "factory:inline-owners");
            assert_eq!(replay["runDetails"]["complete"], false);
        }
    }
}

#[test]
fn inline_timeline_runs_inherit_repository_identity_for_replay() {
    for (derived, reverse) in [(false, false), (false, true), (true, false), (true, true)] {
        inline_repository_identity(true, derived, reverse);
    }
}

#[test]
fn inline_operation_runs_inherit_repository_identity_for_replay() {
    for (derived, reverse) in [(false, false), (false, true), (true, false), (true, true)] {
        inline_repository_identity(false, derived, reverse);
    }
}

fn binding_payload(route: &str, mode: &str) -> Value {
    let shared_name = mode == "name" || mode.starts_with("explicit-id");
    let shared_repo = mode == "repo-and-name" || mode == "explicit-id-shared";
    let now = (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64;
    let mut factories: Vec<_> = ["one", "two"]
        .into_iter()
        .map(|id| {
            let mut entry = json!({"name":if shared_name {"same"} else {id},
            "repoId":if shared_repo {"forge:shared".to_owned()} else {format!("forge:{id}")},
            "webUrl":format!("https://{id}.example/acme/repo")});
            if route == "workflow" {
                entry["operations"] = json!({"workflows":[{"name":"nightly","jobs":[]}]});
            } else {
                entry["titlePrefix"] = json!("nightly");
            }
            entry
        })
        .collect();
    let mut run = json!({"runId":"hosted","title":"nightly job","status":{"phase":"running"},
        "runDetails":{"nodes":[],"executions":[{"id":"try","node":"worker","startedAt":now,"state":"running"}],"startedAt":now,"complete":false}});
    match mode {
        "slug" | "explicit-id" | "explicit-id-shared" => {
            run["source"] = json!({"repository":"acme/repo"})
        }
        "name" => run["attachedTo"] = json!("same"),
        "repo" => run["repoId"] = json!("forge:two"),
        "repo-and-name" => {
            run["repoId"] = json!("forge:shared");
            run["attachedTo"] = json!("two");
        }
        "conflict" => {
            run["repoId"] = json!("forge:one");
            run["attachedTo"] = json!("two");
        }
        _ => {}
    }
    if mode.starts_with("explicit-id") {
        let row = json!({"id":"hosted","state":"queued"});
        if route == "workflow" {
            factories[1]["operations"]["workflows"][0]["jobs"] = json!([{"id":"job","runs":[row]}]);
        } else {
            factories[1]["runTimeline"] = json!([row]);
        }
    }
    json!({"version":1,"factories":factories,"runs":[run]})
}

fn assigned_rows<'a>(entry: &'a Value, route: &str) -> Vec<&'a Value> {
    if route == "workflow" {
        entry["operations"]["workflows"][0]["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|job| job["runs"].as_array().unwrap())
            .collect()
    } else {
        entry["runTimeline"].as_array().unwrap().iter().collect()
    }
}

fn check_title_binding(route: &str, mode: &str, expected: Option<&str>) {
    let dir = tempfile::tempdir().unwrap();
    let feed = PartialFactoryFeed::new("ownership", None);
    let config =
        WorldConfig::new(dir.path()).factory_feeds(FactoryFeedSet::none().with_feed(feed.clone()));
    let mut payload = binding_payload(route, mode);
    let id = public_run_id("factory:ownership", "hosted");
    for stage in 0..3 {
        if stage > 0 {
            payload["factories"].as_array_mut().unwrap().reverse();
        }
        payload["runs"][0]["title"] = json!(format!("nightly job one two {stage}"));
        *feed.payload.lock() = payload.clone();
        let snapshot = snapshot_once(&config, None);
        let entries = snapshot["factories"].as_array().unwrap();
        let rows: Vec<_> = entries
            .iter()
            .flat_map(|entry| {
                assigned_rows(entry, route)
                    .into_iter()
                    .map(move |row| (entry, row))
            })
            .collect();
        assert_eq!(
            rows.len(),
            usize::from(expected.is_some()),
            "{route}/{mode}/{stage}: {snapshot}"
        );
        if let Some(expected) = expected {
            let (owner, row) = rows[0];
            let field = if mode == "repo-and-name" {
                "factory"
            } else {
                "repoId"
            };
            assert_eq!(owner[field], expected, "{route}/{mode}/{stage}");
            assert_eq!(row["id"], id);
            assert_eq!(row["state"], "running");
            assert_eq!(row["runDetails"]["executions"][0]["id"], "try");
        } else {
            assert_eq!(snapshot["expeditions"], json!([]));
            assert_eq!(
                snapshot["expeditionTimeline"],
                json!([]),
                "{route}/{mode}/{stage}: {snapshot}"
            );
        }
    }
}

#[test]
fn title_backfill_rejects_ambiguous_repository_aliases() {
    for route in ["workflow", "prefix"] {
        for mode in ["slug", "name", "unbound"] {
            check_title_binding(route, mode, None);
        }
        check_title_binding(route, "repo", Some("forge:two"));
        check_title_binding(route, "explicit-id", Some("forge:two"));
        check_title_binding(route, "explicit-id-shared", Some("forge:shared"));
    }
}

#[test]
fn title_backfill_honors_repository_and_factory_together() {
    for route in ["workflow", "prefix"] {
        check_title_binding(route, "repo-and-name", Some("two"));
        check_title_binding(route, "conflict", None);
    }
}

#[test]
fn replay_keeps_explicit_repository_identity() {
    let dir = tempfile::tempdir().unwrap();
    let feed = PartialFactoryFeed::new("replay-owner", None);
    let config =
        WorldConfig::new(dir.path()).factory_feeds(FactoryFeedSet::none().with_feed(feed.clone()));
    let mut payload = binding_payload("workflow", "repo");
    payload["runs"][0]["title"] = json!("Independent work");
    for _ in 0..3 {
        payload["factories"].as_array_mut().unwrap().reverse();
        *feed.payload.lock() = payload.clone();
        let snapshot = snapshot_once(&config, None);
        let history = snapshot["expeditionTimeline"].as_array().unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0]["repoId"], "forge:two");
        assert_eq!(history[0]["attachedTo"], "two");
        assert_eq!(history[0]["runDetails"]["executions"][0]["id"], "try");
        assert_eq!(snapshot["expeditions"][0]["run"], history[0]["run"]);
    }
}

#[test]
fn prefixes_preserve_same_name_repository_bindings() {
    for derived in [false, true] {
        for same_prefix in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let feed = PartialFactoryFeed::new("prefixes", None);
            let config = WorldConfig::new(dir.path())
                .factory_feeds(FactoryFeedSet::none().with_feed(feed.clone()));
            let mut factories = Vec::new();
            let mut runs = Vec::new();
            for (label, prefix) in [
                ("one", "alpha"),
                ("two", if same_prefix { "alpha" } else { "beta" }),
            ] {
                let url = format!("https://{label}.example/acme/repo");
                let id = if derived {
                    crate::repo::git_tools::remote_id(&url).unwrap()
                } else {
                    format!("forge:{label}")
                };
                let mut entry = json!({"name":"same","webUrl":url,"titlePrefix":prefix});
                if !derived {
                    entry["repoId"] = json!(id);
                }
                factories.push(entry);
                runs.push(json!({"runId":label,"repoId":id,"attachedTo":"same","title":format!("{prefix} job"),
                    "status":{"phase":"running"},"runDetails":{"nodes":[],"executions":[],"complete":false}}));
            }
            factories.push(json!({"name":"same","titlePrefix":"gamma"}));
            for stage in 0..3 {
                if stage > 0 {
                    factories.reverse();
                }
                *feed.payload.lock() = json!({"version":1,"factories":factories,"runs":runs});
                let snapshot = snapshot_once(&config, None);
                for entry in snapshot["factories"].as_array().unwrap() {
                    if entry["webUrl"].is_null() {
                        assert_eq!(entry["runTimeline"], json!([]));
                        continue;
                    }
                    let label = if entry["webUrl"] == "https://one.example/acme/repo" {
                        "one"
                    } else {
                        "two"
                    };
                    let rows = entry["runTimeline"].as_array().unwrap();
                    assert_eq!(
                        rows.len(),
                        1,
                        "derived={derived}, same_prefix={same_prefix}, stage={stage}: {snapshot}"
                    );
                    assert_eq!(rows[0]["id"], public_run_id("factory:prefixes", label));
                }
                assert!(snapshot["expeditions"].as_array().unwrap().is_empty());
            }
        }
    }
}
