//! Core configuration is independent of a launcher's home and environment feed.
use serde_json::{Value, json};
use std::{fs, process::Command, sync::Arc};
use zeroshot_world_core::{
    feeds::{FactoryFeedSet, FactoryFeedSource},
    world::{WorldConfig, WorldStore, snapshot_once, snapshot_public_once},
};

fn assert_harness(data: &Value, label: &str) {
    let harness = data["harnesses"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["id"] == "claude")
        .unwrap();
    assert_eq!(harness["label"], label);
}

#[test]
fn explicit_configuration_ignores_environment_defaults() {
    const ROOT: &str = "ZEROSHOT_WORLD_CONFIG_TEST_ROOT";
    const TEST: &str = "world_config_tests::explicit_configuration_ignores_environment_defaults";
    let Ok(root) = std::env::var(ROOT) else {
        let dir = tempfile::tempdir().unwrap();
        let result = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env(ROOT, dir.path())
            .env("HOME", dir.path())
            .env("USERPROFILE", dir.path())
            .env(
                "ZEROSHOT_WORLD_AGENT_FEED",
                dir.path().join("ambient-agents.json"),
            )
            .env(
                "ZEROSHOT_WORLD_FACTORY_FEED",
                dir.path().join("ambient.json"),
            )
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
        return;
    };
    let root = std::path::Path::new(&root);
    let ambient = root.join(".config/zeroshot-world");
    let explicit = root.join("explicit");
    let other = root.join("other");
    let repo = super::common::repo(root, "repo", None);
    for (dir, name) in [
        (&ambient, "ambient"),
        (&explicit, "explicit"),
        (&other, "other"),
    ] {
        fs::create_dir_all(dir.join("markers")).unwrap();
        fs::create_dir_all(dir.join("harnesses")).unwrap();
        fs::write(
            dir.join("harnesses/claude.toml"),
            format!(
                "id = \"claude\"\nlabel = \"{name}\"\n[transcript]\nroot = {}\npattern = \"{{session}}.jsonl\"\nkey = \"session\"\n",
                json!(dir.join("transcripts"))
            ),
        )
        .unwrap();
        super::common::write(
            &dir.join(format!("transcripts/{name}.jsonl")),
            &[
                json!({"type":"user","cwd":repo,"timestamp":zeroshot_world_core::host::fmt_iso_secs(time::OffsetDateTime::now_utc() - time::Duration::seconds(60)),"message":{"content":name}}),
            ],
            time::OffsetDateTime::now_utc().unix_timestamp(),
        );
        fs::write(dir.join("targets"), format!("/{name}\n")).unwrap();
        fs::write(dir.join("hidden"), format!("{name}\n")).unwrap();
        fs::write(
            dir.join("markers/note.jsonl"),
            json!({"id":name,"repo":"chosen","kind":"note","at":"2026-12-15T10:00:00Z"})
                .to_string(),
        )
        .unwrap();
    }
    for name in ["ambient", "chosen"] {
        fs::write(root.join(format!("{name}.json")), json!({"version":1,"factories":[{"name":name,"repoId":name,"webUrl":"https://codeberg.org/team/chosen"}]}).to_string()).unwrap();
    }
    fs::write(
        root.join("ambient-agents.json"),
        json!({"version":1,"agents":[{"id":"ambient-agent","title":"Private ambient session"}]})
            .to_string(),
    )
    .unwrap();
    let config = WorldConfig::new(&explicit).unlisted(true);
    assert!(!config.include_agents);
    assert!((config.paths)().is_empty());
    assert!(config.factory_feeds.is_empty());
    assert!(config.agent_feeds.is_empty());
    let data = snapshot_once(&config, Some(vec![]));
    assert_harness(&data, "explicit");
    assert_eq!(data["externalAgents"], json!([]));
    assert_eq!(data["externalAgentTimeline"], json!([]));
    assert_harness(&snapshot_public_once(&config), "explicit");
    assert_eq!(
        data["factories"],
        json!([]),
        "the environment feed must not be loaded"
    );
    let feeds =
        FactoryFeedSet::from_sources(vec![FactoryFeedSource::File(root.join("chosen.json"))]);
    let config = config.factory_feeds(feeds).focus(Some(0));
    let data = snapshot_once(&config, Some(vec![]));
    assert_eq!(data["factories"][0]["factory"], "chosen");
    assert_eq!(data["markers"][0]["id"], "explicit");
    assert_eq!(data["defaultFocus"], 0);
    let store = WorldStore::new(config);
    assert_eq!(store.config_dir(), explicit);
    assert_eq!(store.configured_targets(), ["/explicit"]);
    assert_eq!(store.hidden_targets(), ["explicit"]);
    let initial: Value = serde_json::from_slice(&store.get()).unwrap();
    assert_eq!(initial["schemaVersion"], 1);
    assert_eq!(initial["loading"], true);
    assert_harness(&initial, "explicit");

    // The registry cache must be scoped to the supplied directory, including when agents are off.
    let other_config = WorldConfig::new(&other);
    assert_harness(&snapshot_once(&other_config, Some(vec![])), "other");
    let other_store = WorldStore::new(other_config);
    assert_harness(
        &serde_json::from_slice(&other_store.get()).unwrap(),
        "other",
    );

    let config = WorldConfig::new(&explicit)
        .paths(Arc::new(move || vec![repo.to_string_lossy().into_owned()]))
        .include_agents(true);
    // Repeated reads also exercise the persisted transcript cache.
    for _ in 0..2 {
        let data = snapshot_once(&config, Some(vec![]));
        assert_harness(&data, "explicit");
        let timeline = data["externalAgentTimeline"].as_array().unwrap();
        assert_eq!(timeline.len(), 1, "{timeline:?}");
        assert_eq!(timeline[0]["id"], "claude:explicit");
        assert_eq!(timeline[0]["harnessStyle"]["name"], "explicit");
    }
}
