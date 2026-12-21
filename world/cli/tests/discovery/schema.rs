//! Validate the actual --json result in the existing offline fixtures, without another process.
use serde_json::{Value, json};
use std::sync::LazyLock;

static SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../docs/snapshot-v1.schema.json")).unwrap()
});
static VALIDATOR: LazyLock<jsonschema::Validator> =
    LazyLock::new(|| jsonschema::validator_for(&SCHEMA).unwrap());

pub(super) fn validate(snapshot: &Value) {
    let errors: Vec<_> = VALIDATOR
        .iter_errors(snapshot)
        .map(|e| e.to_string())
        .collect();
    assert!(
        errors.is_empty(),
        "published snapshot violates snapshot-v1.schema.json: {errors:#?}"
    );
}

#[test]
fn contract_checks_nested_records_and_accepts_additive_fields() {
    let mut data: Value =
        serde_json::from_str(include_str!("../../../core/tests/fixtures/world-v1.json")).unwrap();
    data["future"] = json!({"version": 2});
    data["factories"][0]["checkoutRoot"] = Value::Null;
    data["factories"][0]["future"] = json!([1, 2]);
    data["externalAgents"] = json!([{"id":"a", "title":"Agent", "future":{"nested":true}}]);
    data["factories"][0]["settlement"] = json!({"future":{"value":true}});
    data["externalAgents"][0]["checkoutRoot"] = Value::Null;
    data["expeditions"][0]["checkoutRoot"] = Value::Null;
    validate(&data);
    let round = zeroshot_world_core::world::WorldSnapshot::from_value(data.clone())
        .unwrap()
        .to_value();
    assert_eq!(
        round, data,
        "unknown fields and explicit null checkout survive"
    );
    for (path, bad) in [
        ("/schemaVersion", json!(2)),
        (
            "/factories/0/settlement",
            json!({"timeline":[{"at":"now", "total":"wrong"}]}),
        ),
        ("/externalAgents/0/observations", json!([{"atMs":"wrong"}])),
        (
            "/expeditionTimeline",
            json!([{"run":23,"title":"wrong id"}]),
        ),
        ("/markers", json!([{"id":"m","repo":"r","at":"now"}])),
    ] {
        let mut broken = data.clone();
        // These properties need not exist in the additive fixture yet.
        let (parent, key) = path.rsplit_once('/').unwrap();
        broken
            .pointer_mut(parent)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert(key.into(), bad);
        assert!(
            !VALIDATOR.is_valid(&broken),
            "schema accepted invalid {path}"
        );
    }
    assert!(VALIDATOR.is_valid(&json!({"schemaVersion":1,"loading":true})));
    assert!(!VALIDATOR.is_valid(&json!({"schemaVersion":1,"loading":false})));
    assert!(!VALIDATOR.is_valid(&json!({"schemaVersion":1,"loading":true,"factories":123})));
}

#[test]
fn factory_feed_command_and_server_preserve_numeric_config_and_graph_extensions() {
    use super::*;
    let mut f = Fixture::new();
    let bin = f.home.join("bin/factory-feed");
    fs::write(&bin, "#!/bin/sh\n/bin/cat \"$HOME/factory-response\"\n").unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    f.env.insert(
        "ZEROSHOT_WORLD_FACTORY_FEED".into(),
        bin.to_str().unwrap().into(),
    );
    let graph = json!({"kind":"seq", "future":1, "items":[
        {"kind":"node", "name":"work", "future":{"color":"red"}},
        {"kind":"par", "future":2, "branches":[
            {"kind":"loop", "future":3, "body":{
                "kind":"branch", "future":4, "main":{"kind":"node","name":"review","future":5}
            }}
        ]}
    ]});
    let mut raw = json!({"version":1, "runs":[], "factories":[{
        "name": "fixture",
        "baseBranch": "main",
        "lanes": [{"lane": "main", "checkout": f.cwd}],
        "stallConfig": {"hours": 4.0, "minJobs": 5},
        "graph": graph
    }]});
    for hours in [4.0, 0.5] {
        raw["factories"][0]["stallConfig"]["hours"] = json!(hours);
        write(&f.home.join("factory-response"), raw.clone());
        let data = f.snapshot(&["--factory-feed", bin.to_str().unwrap()]);
        assert_eq!(data["factories"][0]["stallConfig"]["hours"], hours);
        assert_eq!(data["factories"][0]["graph"], graph);
    }
    let server = f.server(&["--factory-feed", bin.to_str().unwrap()]);
    let data = server.until(|s| s.get("loading").is_none() && s.get("hydrating").is_none());
    validate(&data);
    assert_eq!(data["factories"][0]["stallConfig"]["hours"], 0.5);
    assert_eq!(data["factories"][0]["graph"], graph);
}

#[test]
fn factory_feed_json_file_renders_hosted_factories_without_local_paths() {
    use super::*;
    let mut f = Fixture::new();
    let feed = f.root.join("platform-factories.json");
    write(
        &feed,
        json!({
            "version": 1,
            "runs": [],
            "factories": [{
                "name": "platform-payments",
                "workSource": "schedule",
                "webUrl": "https://github.com/acme/payments",
                "roster": [{"step": "worker", "model": "claude-sonnet"}],
                "lanes": [{
                    "lane": "main",
                    "state": "running",
                    "run": "hosted-run-1",
                    "crew": [{"step": "worker", "model": "claude-sonnet", "active": true}],
                    "checkpoints": {"count": 2, "loopIteration": 1, "loopIterations": [1], "visited": ["worker", "review"]}
                }],
                "runTimeline": [{
                    "id": "hosted-run-1",
                    "lane": "main",
                    "title": "Hosted nightly batch",
                    "started": "2026-12-15T10:00:00Z",
                    "state": "running"
                }],
                "graphProfiles": [{
                    "name": "PR Review Factory",
                    "graphId": "sha256:abc123",
                    "factoryId": "fac_01test",
                    "canStart": true,
                    "nodes": [
                        {"name": "worker", "kind": "agent", "stage": 0},
                        {"name": "review", "kind": "agent", "stage": 1}
                    ],
                    "edges": [
                        {"from": "worker", "to": "review"},
                        {"from": "review", "to": "worker", "loop": true}
                    ]
                }]
            }]
        }),
    );
    // An explicit flag must ignore an invalid environment source.
    f.env.insert(
        "ZEROSHOT_WORLD_FACTORY_FEED".into(),
        f.root.join("missing.json").to_string_lossy().into_owned(),
    );
    let data = f.snapshot(&["--factory-feed", feed.to_str().unwrap()]);
    validate(&data);
    assert_eq!(data["factories"].as_array().unwrap().len(), 1);
    let entry = &data["factories"][0];
    assert_eq!(entry["factory"], "platform-payments");
    assert_eq!(entry["kind"], "factory");
    assert_eq!(entry["webUrl"], "https://github.com/acme/payments");
    assert_eq!(entry["graphProfiles"][0]["factoryId"], "fac_01test");
    assert_eq!(entry["graphProfiles"][0]["name"], "PR Review Factory");
    let run = entry["runTimeline"][0]["id"].as_str().unwrap();
    assert!(run.starts_with("run:") && run.ends_with(":hosted-run-1"));
    assert_eq!(entry["lanes"][0]["run"], run);
    assert_eq!(entry["lanes"][0]["crew"][0]["step"], "worker");
    assert_eq!(entry["lanes"][0]["crew"][0]["active"], true);
    assert_eq!(entry["lanes"][0]["checkpoints"]["count"], 2);

    // Environment-only feed launch behaves identically without positional paths.
    f.env.insert(
        "ZEROSHOT_WORLD_FACTORY_FEED".into(),
        feed.to_str().unwrap().into(),
    );
    let env_data = f.snapshot(&[]);
    validate(&env_data);
    assert_eq!(env_data["factories"].as_array().unwrap().len(), 1);
    assert_eq!(env_data["factories"][0]["factory"], "platform-payments");
    assert_eq!(env_data["factories"][0]["runTimeline"][0]["id"], run);
    assert_eq!(env_data["factories"][0]["lanes"][0]["run"], run);
}

#[test]
fn remote_only_feed_does_not_scan_or_clone_an_unselected_nearby_checkout() {
    use super::*;
    let mut f = Fixture::new();
    let nearby = f.recent("nearby", 0);
    super::worktrees::git(
        &nearby,
        &["remote", "add", "origin", "git@forge.example:org/api.git"],
    );
    f.cwd = f.root.join("outside-git");
    fs::create_dir(&f.cwd).unwrap();
    let feed = f.root.join("remote.json");
    write(
        &feed,
        json!({"version":1, "factories":[{"name":"remote", "webUrl":"https://forge.example/org/api"}]}),
    );
    let git = f.home.join("bin/git");
    fs::write(
        &git,
        "#!/bin/sh\necho git >> \"$HOME/git-calls\"\nexec /usr/bin/git \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
    let args = ["--factory-feed", feed.to_str().unwrap()];
    let exported = f.snapshot(&args);
    let server = f.server(&args);
    let status = server.until(|s| s.get("loading").is_none() && s.get("hydrating").is_none());
    for data in [exported, status] {
        assert_eq!(data["factories"].as_array().unwrap().len(), 1);
        let town = &data["factories"][0];
        assert_eq!(town["factory"], "remote");
        assert!(town["repoRoot"].is_null());
        assert!(town["checkoutRoot"].is_null());
        assert!(town["settlement"].is_null());
        assert_eq!(data["externalAgents"], json!([]));
    }
    assert!(
        !f.home.join("git-calls").exists(),
        "feed-only launch performed Git I/O"
    );
    assert_eq!(
        server
            .request_text(
                "GET",
                "/api/village?repo=remote&grouping=folders",
                Value::Null
            )
            .0,
        404
    );
}

#[test]
fn nested_extensions_survive_the_snapshot_contract() {
    let data: Value = serde_json::from_str(include_str!(
        "../../../core/tests/fixtures/snapshot-extensions.json"
    ))
    .unwrap();
    validate(&data);
    let round = zeroshot_world_core::world::WorldSnapshot::from_value(data.clone())
        .unwrap()
        .to_value();
    assert_eq!(
        round, data,
        "nested extensions must reach outside consumers unchanged"
    );
    validate(&round);
}

#[test]
fn public_json_export_strips_local_state_and_requires_json_flag() {
    use super::*;
    let f = Fixture::new();
    let repo_a = f.recent("alpha", 0);
    let repo_b = repo(&f.root, "beta");

    // Add two tagged commits and a cross-repo reference so normal --json populates diff,
    // connections, recentCommits, releaseReplay, and relation files.
    fs::create_dir_all(repo_a.join("src")).unwrap();
    fs::write(repo_a.join("src/init.txt"), "initial alpha\n").unwrap();
    for args in [
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/example/alpha.git",
        ][..],
        &["add", "src/init.txt"][..],
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "Initial alpha",
        ][..],
        &["tag", "v0.1.0"][..],
    ] {
        assert!(
            host::run_subprocess_env(
                &std::iter::once("git".to_owned())
                    .chain(args.iter().map(|s| (*s).to_owned()))
                    .collect::<Vec<_>>(),
                Some(&repo_a),
                None,
                10,
                None,
            )
            .ok()
        );
    }
    fs::write(
        repo_a.join("src/link.txt"),
        "depends on beta\nhttps://github.com/example/beta\n",
    )
    .unwrap();
    for args in [
        &["add", "src/link.txt"][..],
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "Reference beta",
        ][..],
        &["tag", "v0.2.0"][..],
    ] {
        assert!(
            host::run_subprocess_env(
                &std::iter::once("git".to_owned())
                    .chain(args.iter().map(|s| (*s).to_owned()))
                    .collect::<Vec<_>>(),
                Some(&repo_a),
                None,
                10,
                None,
            )
            .ok()
        );
    }
    fs::create_dir_all(repo_b.join("src")).unwrap();
    fs::write(repo_b.join("src/lib.rs"), "pub fn answer() -> u32 { 42 }\n").unwrap();
    for args in [
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/example/beta.git",
        ][..],
        &["add", "src/lib.rs"][..],
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "Initial beta",
        ][..],
    ] {
        assert!(
            host::run_subprocess_env(
                &std::iter::once("git".to_owned())
                    .chain(args.iter().map(|s| (*s).to_owned()))
                    .collect::<Vec<_>>(),
                Some(&repo_b),
                None,
                10,
                None,
            )
            .ok()
        );
    }
    fs::write(repo_a.join("src/dirty.txt"), "uncommitted local edit\n").unwrap();

    let git_rev = |dir: &std::path::Path, rev: &str| {
        let out = host::run_subprocess_env(
            &["git".into(), "rev-parse".into(), rev.into()],
            Some(dir),
            None,
            10,
            None,
        );
        assert!(out.ok(), "git rev-parse {rev} failed: {}", out.text());
        out.out.trim().to_owned()
    };
    let head_a = git_rev(&repo_a, "HEAD");
    let prev_a = git_rev(&repo_a, "HEAD~1");
    let head_b = git_rev(&repo_b, "HEAD");
    assert_eq!(head_a.len(), 40);
    assert_eq!(prev_a.len(), 40);
    assert_eq!(head_b.len(), 40);

    // --public without --json must fail cleanly.
    let rejected = host::run_subprocess_env(
        &[
            env!("CARGO_BIN_EXE_zeroshot-world").into(),
            "--public".into(),
            repo_a.to_str().unwrap().into(),
        ],
        Some(&f.cwd),
        Some(&f.env),
        30,
        None,
    );
    assert!(!rejected.ok(), "--public without --json must fail");
    assert!(
        rejected.err.contains("--json"),
        "expected --json requirement error, got: {}",
        rejected.err
    );

    // --json --public produces a valid, sanitized snapshot.
    let result = host::run_subprocess_env(
        &[
            env!("CARGO_BIN_EXE_zeroshot-world").into(),
            "--json".into(),
            "--public".into(),
            repo_a.to_str().unwrap().into(),
            repo_b.to_str().unwrap().into(),
        ],
        Some(&f.cwd),
        Some(&f.env),
        30,
        None,
    );
    assert!(result.ok(), "{}", result.text());
    let data: Value = serde_json::from_str(&result.out).unwrap();
    validate(&data);

    assert!(
        !result.out.contains(f.root.to_str().unwrap()),
        "public JSON must not leak temp/local root paths"
    );
    for secret in [
        head_a.as_str(),
        &head_a[..7],
        prev_a.as_str(),
        &prev_a[..7],
        head_b.as_str(),
        &head_b[..7],
        "Initial alpha",
        "Reference beta",
        "Initial beta",
    ] {
        assert!(
            !result.out.contains(secret),
            "public JSON must not leak commit hash or message {secret:?}"
        );
    }
    assert_eq!(
        data["host"],
        json!({ "localActions": false, "village": false })
    );
    for key in [
        "expeditions",
        "expeditionTimeline",
        "externalAgents",
        "externalAgentTimeline",
    ] {
        assert_eq!(data[key], json!([]));
    }
    assert!(data.get("harnesses").is_none());
    assert!(data.get("runDiscovery").is_none());
    assert!(data.get("markerDiagnostics").is_none());

    let factories = data["factories"].as_array().unwrap();
    assert_eq!(factories.len(), 2);
    for factory in factories {
        assert_eq!(factory["targets"], json!([]));
        assert!(factory.get("repoRoot").is_none());
        assert!(factory.get("checkoutRoot").is_none());
        assert!(factory.get("branch").is_none());
        assert!(factory.get("worktree").is_none());
        assert!(factory.get("diff").is_none());
        assert!(factory.get("connections").is_none());
        assert_eq!(
            factory["settlement"]["head"],
            json!("public"),
            "settlement.head must be replaced with non-empty 'public' placeholder"
        );
        assert!(
            factory["settlement"].get("releaseReplay").is_none(),
            "settlement.releaseReplay must be stripped"
        );
        assert!(
            factory["settlement"]["totalCommits"].as_i64().unwrap_or(0) >= 1,
            "settlement history must be preserved"
        );
        let folders = factory["folders"]
            .as_array()
            .expect("folders must be preserved as an array");
        assert!(!folders.is_empty(), "folders must be populated");
        for folder in folders {
            assert!(
                folder.get("recentCommits").is_none(),
                "folder.recentCommits must be stripped"
            );
        }
    }

    let relations = data["relations"].as_array().unwrap();
    assert!(
        !relations.is_empty(),
        "cross-repo relation edge should be preserved"
    );
    for rel in relations {
        if let Some(forward) = rel.get("forward") {
            assert_eq!(forward["files"], json!([]));
        }
        if let Some(reverse) = rel.get("reverse") {
            assert_eq!(reverse["files"], json!([]));
        }
    }
}

#[test]
fn complete_and_loading_snapshots_require_version_one() {
    for mut data in [
        json!({"factories": [], "at": "now", "expeditions": [], "expeditionTimeline": [], "externalAgents": [], "externalAgentTimeline": [], "relations": []}),
        json!({"loading": true}),
    ] {
        assert!(!VALIDATOR.is_valid(&data));
        assert!(zeroshot_world_core::world::WorldSnapshot::from_value(data.clone()).is_err());
        for version in [json!(null), json!(0), json!(2), json!("1"), json!(true)] {
            data["schemaVersion"] = version;
            assert!(!VALIDATOR.is_valid(&data));
            assert!(zeroshot_world_core::world::WorldSnapshot::from_value(data.clone()).is_err());
        }
        data["schemaVersion"] = json!(1);
        validate(&data);
        assert!(zeroshot_world_core::world::WorldSnapshot::from_value(data).is_ok());
    }
}

#[test]
fn generated_world_read_schema_accepts_typed_sequence_and_rejects_drift() {
    use zeroshot_world_core::read::{WorldRead, example};
    let schema: Value =
        serde_json::from_str(include_str!("../../../docs/world-read-v1.schema.json")).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for (_, artifact) in example::artifacts().unwrap() {
        let value: Value = serde_json::from_str(&artifact).unwrap();
        assert!(
            validator.is_valid(&value),
            "{:#?}",
            validator.iter_errors(&value).collect::<Vec<_>>()
        );
        serde_json::from_value::<WorldRead>(value.clone()).unwrap();
        let mut bad = value.clone();
        bad["kind"] = json!("world.checkpoint/v2");
        assert!(!validator.is_valid(&bad));
        assert!(serde_json::from_value::<WorldRead>(bad).is_err());
        let mut bad = value;
        bad["data"]["position"]["revision"] = json!("history-cursor");
        assert!(!validator.is_valid(&bad));
    }
    let (checkpoint, changes, _) = example::sequence();
    let checkpoint = serde_json::to_value(WorldRead::Checkpoint(checkpoint)).unwrap();
    let change = serde_json::to_value(WorldRead::Changes(changes[0].clone())).unwrap();
    for field in ["eligibility", "repositoryRelations", "aliases"] {
        let mut missing = checkpoint.clone();
        missing["data"]["state"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(!validator.is_valid(&missing), "missing {field}");
        assert!(serde_json::from_value::<WorldRead>(missing).is_err());
        for invalid in [Value::Null, json!({}), json!("not-an-array")] {
            let mut bad = checkpoint.clone();
            bad["data"]["state"][field] = invalid.clone();
            assert!(!validator.is_valid(&bad), "checkpoint {field}: {invalid}");
            assert!(serde_json::from_value::<WorldRead>(bad).is_err());
            let mut bad = change.clone();
            bad["data"]["changes"][field] = invalid.clone();
            assert!(!validator.is_valid(&bad), "change {field}: {invalid}");
            assert!(serde_json::from_value::<WorldRead>(bad).is_err());
        }
    }
    for invalid in [Value::Null, json!([]), json!("not-a-map")] {
        let mut bad = change.clone();
        bad["data"]["changes"]["extensions"] = invalid.clone();
        assert!(!validator.is_valid(&bad), "change extensions: {invalid}");
        assert!(serde_json::from_value::<WorldRead>(bad).is_err());
    }
}
