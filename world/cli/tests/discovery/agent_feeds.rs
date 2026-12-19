use super::*;

fn feed(f: &Fixture, name: &str, value: Value) -> PathBuf {
    let path = f.root.join(format!("{name}.json"));
    write(&path, value);
    path
}
fn command(f: &Fixture, args: &[&str]) -> host::CmdResult {
    let mut cmd = vec![env!("CARGO_BIN_EXE_zeroshot-world").into()];
    cmd.extend(args.iter().map(|s| s.to_string()));
    host::run_subprocess_env(&cmd, Some(&f.cwd), Some(&f.env), 30, None)
}

#[test]
fn agent_feed_sources_are_repeatable_and_environment_is_overridden_without_local_discovery() {
    let mut f = Fixture::new();
    f.recent("private-local", 0);
    let a = feed(
        &f,
        "a",
        json!({"version":1,"agents":[{"id":"same","title":"One"}],"timeline":[{"id":"same","title":"Old"}]}),
    );
    let b = feed(
        &f,
        "b",
        json!({"version":1,"timeline":[{"id":"same","title":"Two"}]}),
    );
    let env = feed(
        &f,
        "environment",
        json!({"version":1,"agents":[{"id":"ambient","title":"Environment"}]}),
    );
    f.env.insert(
        "ZEROSHOT_WORLD_AGENT_FEED".into(),
        env.to_str().unwrap().into(),
    );
    let result = command(
        &f,
        &[
            "--json",
            "--agent-feed",
            a.to_str().unwrap(),
            "--agent-feed",
            b.to_str().unwrap(),
        ],
    );
    assert!(result.ok(), "{}", result.text());
    let data: Value = serde_json::from_str(&result.out).unwrap();
    schema::validate(&data);
    assert_eq!(data["externalAgentTimeline"].as_array().unwrap().len(), 2);
    assert_eq!(data["externalAgents"].as_array().unwrap().len(), 1);
    assert!(data["factories"].as_array().unwrap().is_empty());
    assert!(!result.out.contains("private-local"));
    assert!(!result.out.contains("Environment"));
    let result = command(&f, &["--json"]);
    assert!(result.ok(), "{}", result.text());
    let data: Value = serde_json::from_str(&result.out).unwrap();
    assert_eq!(data["externalAgentTimeline"].as_array().unwrap().len(), 1);
    assert_eq!(data["externalAgents"][0]["title"], "Environment");
}

#[test]
fn agent_feed_errors_are_isolated_and_remote_paths_are_never_probed() {
    let mut f = Fixture::new();
    let path = f.home.join("bin/git");
    fs::write(&path, "#!/bin/sh\ncase \"$*\" in *never-probe*) echo probed >> \"$HOME/probes\"; exit 99;; esac\nexec /usr/bin/git \"$@\"\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    let good = feed(
        &f,
        "good",
        json!({"version":1,"agents":[
        {"id":"ok","title":"Remote","cwd":"/never-probe/checkout","repoRoot":"/never-probe/root","attachedTo":"remote"},
        {"id":"bad","title":42}]}),
    );
    let factory = feed(
        &f,
        "factories",
        json!({"version":1,"factories":[{"name":"remote","webUrl":"https://forge.example/acme/repo"}]}),
    );
    let adapter = f.home.join("bin/agent-adapter");
    fs::write(&adapter, "#!/bin/sh\necho adapter-failed >&2\nexit 7\n").unwrap();
    fs::set_permissions(&adapter, fs::Permissions::from_mode(0o755)).unwrap();
    let invalid = feed(&f, "invalid", json!({"version":2}));
    f.env
        .insert("ZEROSHOT_WORLD_AGENT_FEED".into(), String::new());
    let result = command(
        &f,
        &[
            "--json",
            "--factory-feed",
            factory.to_str().unwrap(),
            "--agent-feed",
            good.to_str().unwrap(),
            "--agent-feed",
            invalid.to_str().unwrap(),
            "--agent-feed",
            adapter.to_str().unwrap(),
        ],
    );
    assert!(!result.ok());
    let data: Value = serde_json::from_str(&result.out).unwrap();
    schema::validate(&data);
    assert_eq!(data["externalAgents"].as_array().unwrap().len(), 1);
    assert_eq!(data["externalAgents"][0]["attachedTo"], "remote");
    assert!(result.out.contains("adapter-failed"));
    assert!(result.out.contains("unsupported agent-feed schema version"));
    assert!(!f.home.join("probes").exists());
}

#[test]
fn agent_original_run_aliases_attach_live_and_historical_sessions_without_a_checkout() {
    let f = Fixture::new();
    let factory = feed(
        &f,
        "factory",
        json!({"version":1,"factories":[{"name":"remote","repoId":"remote-repo",
            "runTimeline":[{"id":"remote-run","title":"Remote run","state":"running"}]}],
            "runs":[{"runId":"remote-run","attachedTo":"remote","repoId":"remote-repo",
                "title":"Remote run","status":{"phase":"running"}}]}),
    );
    let session = json!({"id":"agent","title":"Remote session","attachedTo":"remote-run"});
    let agents = feed(
        &f,
        "agents",
        json!({"version":1,"agents":[session],"timeline":[session]}),
    );
    let result = command(
        &f,
        &[
            "--json",
            "--factory-feed",
            factory.to_str().unwrap(),
            "--agent-feed",
            agents.to_str().unwrap(),
        ],
    );
    assert!(result.ok(), "{}", result.text());
    let data: Value = serde_json::from_str(&result.out).unwrap();
    schema::validate(&data);
    assert_eq!(data["expeditionTimeline"][0]["origin"]["id"], "remote-run");
    assert_ne!(data["expeditionTimeline"][0]["run"], "remote-run");
    for field in ["externalAgents", "externalAgentTimeline"] {
        assert_eq!(data[field].as_array().unwrap().len(), 1);
        assert_eq!(data[field][0]["attachedTo"], "remote");
        assert_eq!(data[field][0]["repoId"], "remote-repo");
        assert!(data[field][0]["checkoutRoot"].is_null());
    }
}

#[test]
fn agent_native_run_aliases_attach_without_a_checkout_and_reject_ambiguous_ids() {
    let f = Fixture::new();
    let base = json!({"version":1,"factories":[],"workspaces":[{
        "scope":{"id":"authorized","sources":["provider","other"]},
        "factories":[],"eligibility":[],"graphs":[],"executions":[],"sessions":[],
        "artifacts":[],"work":[],"repositoryRelations":[],"aliases":[],
        "repositories":[
            {"id":{"source":"provider","id":"repo"},"label":"Remote"},
            {"id":{"source":"other","id":"repo"},"label":"Other"}
        ],
        "runs":[
            {"id":{"source":"provider","id":"native-run"},"repository":{"source":"provider","id":"repo"}},
            {"id":{"source":"provider","id":"shared"},"repository":{"source":"provider","id":"repo"}},
            {"id":{"source":"other","id":"shared"},"repository":{"source":"other","id":"repo"}}
        ]
    }]});
    let sessions = json!([
        {"id":"unique","title":"Native run alias","attachedTo":"native-run"},
        {"id":"scoped","title":"Scoped run","run":{"source":"provider","id":"native-run"}},
        {"id":"ambiguous","title":"Reused ID","attachedTo":"shared"}
    ]);
    let agents = feed(
        &f,
        "native-agents",
        json!({"version":1,"agents":sessions,"timeline":sessions}),
    );
    for scenario in ["available", "missing-owner", "conflicting-run"] {
        let mut payload = base.clone();
        if scenario == "missing-owner" {
            payload["workspaces"][0]["repositories"]
                .as_array_mut()
                .unwrap()
                .pop();
        }
        if scenario == "conflicting-run" {
            payload["workspaces"][0]["runs"].as_array_mut().unwrap().push(json!({"id":{"source":"other","id":"shared"},"repository":{"source":"provider","id":"repo"}}));
        }
        for _ in 0..2 {
            let factory = feed(&f, "native-factory", payload.clone());
            let result = command(
                &f,
                &[
                    "--json",
                    "--factory-feed",
                    factory.to_str().unwrap(),
                    "--agent-feed",
                    agents.to_str().unwrap(),
                ],
            );
            assert!(result.ok(), "{}", result.text());
            let data: Value = serde_json::from_str(&result.out).unwrap();
            schema::validate(&data);
            let remote = data["factories"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["displayName"] == "Remote")
                .unwrap();
            assert!(remote["checkoutRoot"].is_null());
            for field in ["externalAgents", "externalAgentTimeline"] {
                let rows = data[field].as_array().unwrap();
                assert_eq!(rows.len(), 3);
                for row in rows {
                    if row["sessionId"] == "ambiguous" {
                        assert!(row["attachedTo"].is_null());
                        assert!(row["repoId"].is_null());
                    } else {
                        assert_eq!(row["attachedTo"], remote["factory"]);
                        assert_eq!(row["repoId"], remote["repoId"]);
                    }
                    assert!(row["checkoutRoot"].is_null());
                }
            }
            payload["workspaces"][0]["runs"]
                .as_array_mut()
                .unwrap()
                .reverse();
            payload["workspaces"][0]["repositories"]
                .as_array_mut()
                .unwrap()
                .reverse();
        }
    }
}

#[test]
fn agent_explicit_run_links_retain_unresolved_owners_across_scopes() {
    let f = Fixture::new();
    let sessions = json!([
        {"id":"unscoped","title":"Unscoped","run":{"source":"provider","id":"shared"}},
        {"id":"one","title":"Selected scope","scope":"one","run":{"source":"provider","id":"shared"}},
        {"id":"two","title":"Other scope","scope":"two","run":{"source":"provider","id":"shared"}}
    ]);
    for scenario in [
        "available",
        "missing-owner",
        "conflicting-run",
        "missing-repository",
        "aliased-repository",
        "chained-repository",
        "session-repository",
        "execution-run",
    ] {
        let repository_link = scenario.ends_with("repository");
        let mut rows = sessions.clone();
        if repository_link {
            for row in rows.as_array_mut().unwrap() {
                row.as_object_mut().unwrap().remove("run");
                row["repository"] = json!({"source":"provider","id":"repo"});
            }
        }
        if scenario == "execution-run" {
            rows.as_array_mut()
                .unwrap()
                .push(json!({"id":"alias","title":"Unscoped alias","attachedTo":"shared"}));
        }
        let agents = feed(
            &f,
            "scoped-agents",
            json!({"version":1,"agents":rows,"timeline":rows}),
        );
        let mut views: Vec<Value> = ["one", "two"].into_iter().map(|scope| json!({
            "scope":{"id":scope,"sources":["provider","alias"]},
            "factories":[],"eligibility":[],"graphs":[],"executions":[],"sessions":[],
            "artifacts":[],"work":[],"repositoryRelations":[],"aliases":[],
            "repositories":[{"id":{"source":"provider","id":"repo"},"label":scope}],
            "runs":[{"id":{"source":"provider","id":"shared"},"repository":{"source":"provider","id":"repo"}}]
        })).collect();
        if scenario == "missing-owner" || repository_link {
            views[1]["repositories"] = json!([]);
        }
        if matches!(scenario, "aliased-repository" | "chained-repository") {
            views[1]["runs"][0]["repository"] = json!({"source":"alias","id":"old"});
            views[1]["aliases"] = json!([
                {"kind":"repository","alias":{"source":"alias","id":"old"},"canonical":{"source":"provider","id":"repo"}}
            ]);
        }
        if scenario == "chained-repository" {
            views[1]["aliases"][0]["canonical"] = json!({"source":"alias","id":"middle"});
            views[1]["aliases"].as_array_mut().unwrap().push(json!({
                "kind":"repository","alias":{"source":"alias","id":"middle"},"canonical":{"source":"provider","id":"repo"}
            }));
        }
        if scenario == "conflicting-run" {
            views[1]["runs"].as_array_mut().unwrap().push(json!({"id":{"source":"provider","id":"shared"},"repository":{"source":"provider","id":"missing"}}));
        }
        if scenario == "session-repository" {
            views[1]["runs"] = json!([]);
            views[1]["sessions"] = json!([{"id":{"source":"provider","id":"claim"},"repository":{"source":"provider","id":"repo"}}]);
        }
        if scenario == "execution-run" {
            views[1]["runs"] = json!([]);
            views[1]["executions"] = json!([{"id":{"source":"provider","id":"claim"},"run":{"source":"provider","id":"shared"},"node":"worker"}]);
        }
        for _ in 0..2 {
            let factory = feed(
                &f,
                "scoped-factories",
                json!({"version":1,"factories":[],"workspaces":views}),
            );
            let result = command(
                &f,
                &[
                    "--json",
                    "--factory-feed",
                    factory.to_str().unwrap(),
                    "--agent-feed",
                    agents.to_str().unwrap(),
                ],
            );
            assert!(result.ok(), "{}", result.text());
            let data: Value = serde_json::from_str(&result.out).unwrap();
            schema::validate(&data);
            for field in ["externalAgents", "externalAgentTimeline"] {
                let rows = data[field].as_array().unwrap();
                assert_eq!(
                    rows.len(),
                    if scenario == "execution-run"
                        || scenario == "session-repository" && field == "externalAgentTimeline"
                    {
                        4
                    } else {
                        3
                    }
                );
                for row in rows {
                    let owner = if row["sessionId"] == "one"
                        || row["sessionId"] == "two" && scenario == "available"
                    {
                        data["factories"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .find(|r| r["displayName"] == row["sessionId"])
                    } else {
                        None
                    };
                    assert_eq!(row.get("attachedTo"), owner.map(|r| &r["factory"]));
                    assert_eq!(row.get("repoId"), owner.map(|r| &r["repoId"]));
                    assert!(row["checkoutRoot"].is_null());
                }
            }
            views.reverse();
        }
    }
}

#[test]
fn public_export_rejects_explicit_agent_feeds_and_skips_environment_adapters_and_local_transcripts()
{
    let mut f = Fixture::new();
    f.recent("private-local", 0);
    let adapter = f.home.join("bin/private-adapter");
    fs::write(&adapter, "#!/bin/sh\ntouch \"$HOME/adapter-invoked\"\necho '{\"version\":1,\"agents\":[{\"id\":\"secret\",\"title\":\"private-session\"}]}'\n").unwrap();
    fs::set_permissions(&adapter, fs::Permissions::from_mode(0o755)).unwrap();
    f.env.insert(
        "ZEROSHOT_WORLD_AGENT_FEED".into(),
        adapter.to_str().unwrap().into(),
    );
    let explicit = command(
        &f,
        &[
            "--json",
            "--public",
            "--agent-feed",
            adapter.to_str().unwrap(),
        ],
    );
    assert!(!explicit.ok());
    let result = command(
        &f,
        &[
            "--json",
            "--public",
            "--include-agents",
            f.cwd.to_str().unwrap(),
        ],
    );
    assert!(result.ok(), "{}", result.text());
    assert!(!f.home.join("adapter-invoked").exists());
    assert!(!result.out.contains("private-session"));
    assert!(!result.out.contains("private-local"));
    let normal = command(&f, &["--json", "--agent-feed", adapter.to_str().unwrap()]);
    assert!(normal.ok(), "{}", normal.text());
    assert!(f.home.join("adapter-invoked").exists());
    assert!(normal.out.contains("private-session"));
}

#[test]
fn generated_agent_schema_accepts_v1_and_rejects_invalid_versions_and_records() {
    let schema: Value =
        serde_json::from_str(include_str!("../../../docs/agent-feed-v1.schema.json")).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let positive: Value = serde_json::from_str(include_str!(
        "../../../core/tests/fixtures/agent-feed-v1.json"
    ))
    .unwrap();
    assert!(validator.is_valid(&positive));
    for collection in ["agents", "timeline"] {
        assert!(validator.is_valid(&json!({
            "version": 1,
            collection: [{"id": "minimal", "title": "Minimal session"}]
        })));
    }
    let invalid: Value = serde_json::from_str(include_str!(
        "../../../core/tests/fixtures/agent-feed-invalid-version.json"
    ))
    .unwrap();
    assert!(!validator.is_valid(&invalid));
    assert!(!validator.is_valid(&json!({"version":1,"agents":[{"id":42,"title":"wrong"}]})));
    for collection in ["agents", "timeline"] {
        for spans in [json!([]), json!([[10, 20]]), json!([[10, 20], [30, 40]])] {
            assert!(validator.is_valid(&json!({"version":1,
                collection:[{"id":"valid","title":"Valid spans","spans":spans}]
            })));
        }
        for spans in [json!([[]]), json!([[10]]), json!([[10, 20, 30]])] {
            assert!(
                !validator.is_valid(&json!({"version":1,
                    collection:[{"id":"invalid","title":"Invalid spans","spans":spans}]
                })),
                "{collection}, {spans}"
            );
        }
    }
}

#[test]
fn local_transcripts_and_supplied_duplicate_evidence_keep_independent_session_identity() {
    let f = Fixture::new();
    let local = f.recent("local", 0);
    // Scoped scans use the archive's encoded checkout key, as a real local archive does.
    fs::rename(
        f.home.join(".claude/projects/local"),
        f.home
            .join(".claude/projects")
            .join(zeroshot_world_core::agents::project_dir(
                local.to_str().unwrap(),
            )),
    )
    .unwrap();
    let initial = f.snapshot(&[local.to_str().unwrap()]);
    let id = initial["externalAgentTimeline"][0]["id"].as_str().unwrap();
    let a = feed(
        &f,
        "a",
        json!({"version":1,"agents":[{"id":id,"title":"Provider live"}],
        "timeline":[{"id":id,"title":"Provider history"},{"id":id,"title":"Duplicate"},
        {"id":"standalone","title":"Standalone"}]}),
    );
    let b = feed(
        &f,
        "b",
        json!({"version":1,"timeline":[{"id":id,"title":"Another provider"}]}),
    );
    for _ in 0..2 {
        let data = f.snapshot(&[
            local.to_str().unwrap(),
            "--agent-feed",
            a.to_str().unwrap(),
            "--agent-feed",
            b.to_str().unwrap(),
        ]);
        let rows = data["externalAgentTimeline"].as_array().unwrap();
        assert_eq!(rows.len(), 4, "{rows:?}");
        assert_eq!(rows.iter().filter(|r| r["id"] == id).count(), 1);
        let ids: std::collections::BTreeSet<_> =
            rows.iter().map(|r| r["id"].as_str().unwrap()).collect();
        assert_eq!(ids.len(), 4);
    }
}
