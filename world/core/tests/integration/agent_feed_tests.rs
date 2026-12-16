use std::sync::Arc;
use serde_json::{Value, json};
use zeroshot_world_core::{
    agents::{AgentFeed, AgentFeedPayload, AgentFeedSet, AgentFeedSource},
    feeds::{FactoryFeed, FactoryFeedPayload, FactoryFeedSet},
    world::{WorldConfig, WorldStore, snapshot_typed},
};

struct TownFeed;
impl FactoryFeed for TownFeed {
    fn snapshot(&self) -> zeroshot_world_core::error::Result<FactoryFeedPayload> {
        Ok(serde_json::from_value(
            json!({"version":1,"factories":[{"name":"remote-town","webUrl":"https://github.com/acme/app","repoRoot":"/remote/checkout"}]}),
        )?)
    }
}
struct MemoryFeed(AgentFeedPayload);
impl AgentFeed for MemoryFeed {
    fn snapshot(&self) -> zeroshot_world_core::error::Result<AgentFeedPayload> {
        Ok(self.0.clone())
    }
}
fn payload() -> Value {
    json!({"version":1,"harnesses":[{"harness":"custom","label":"Custom agent","harnessStyle":{"name":"Custom","color":"#123456","cloak":"#234567","glow":"#345678","providerStyle":true}},{"harness":"claude","label":"Custom label"},{"harness":"label-only","label":"Label only"}],
        "agents":[
            {"id":"explicit","title":"Explicit attachment","attachedTo":"remote-town","cwd":"/does/not/exist","state":"working","recent":[{"at":"2026-12-16T00:00:00Z","kind":"Edit","text":"remote edit","providerAction":7}],"providerAgent":{"a":1}},
            {"id":"url","title":"URL attachment","githubUrl":"https://github.com/acme/app.git","harness":"custom"},
            {"id":"root","title":"Root attachment","repoRoot":"/remote/checkout"}
        ],"timeline":[{"id":"past","title":"Completed remotely","attachedTo":"remote-town","spans":[[1,2]],"providerSpan":true}]})
}
fn config(dir: &std::path::Path) -> WorldConfig {
    WorldConfig::new(dir).factory_feeds(FactoryFeedSet::none().with_feed(Arc::new(TownFeed)))
}
#[test]
fn json_and_injected_agent_feeds_preserve_authority_and_custom_harnesses() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("agents.json");
    std::fs::write(&file, payload().to_string()).unwrap();
    let file_feed = AgentFeedSource::parse(file.to_str().unwrap()).unwrap();
    let mut replacement: AgentFeedPayload = serde_json::from_value(payload()).unwrap();
    replacement.agents[0].title = "Newest feed owns this agent".into();
    let config = config(dir.path()).agent_feeds(
        AgentFeedSet::from_sources(vec![file_feed]).with_feed(Arc::new(MemoryFeed(replacement))),
    );
    let (typed, bytes) = snapshot_typed(&config, Some(vec![])).unwrap();
    let data: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(typed.external_agents.len(), 3);
    assert_eq!(
        data["externalAgents"][0]["title"],
        "Newest feed owns this agent"
    );
    assert_eq!(data["externalAgents"][0]["cwd"], "/does/not/exist");
    assert_eq!(data["externalAgents"][0]["recent"][0]["providerAction"], 7);
    assert_eq!(data["externalAgents"][0]["providerAgent"]["a"], 1);
    assert_eq!(data["externalAgents"][1]["attachedTo"], "remote-town");
    assert_eq!(data["externalAgents"][2]["attachedTo"], "remote-town");
    assert_eq!(data["factories"][0]["repoRoot"], "/remote/checkout");
    assert!(data["factories"][0]["checkoutRoot"].is_null());
    assert_eq!(
        data["externalAgents"][1]["harnessStyle"]["color"],
        "#123456"
    );
    assert!(
        data["harnesses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["id"] == "custom" && h["label"] == "Custom agent")
    );
    assert!(
        data["harnesses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| { h["id"] == "custom" && h["style"]["providerStyle"] == true })
    );
    assert!(data["harnesses"].as_array().unwrap().iter().any(|h| {
        h["id"] == "claude"
            && h["label"] == "Custom label"
            && !h["models"].as_array().unwrap().is_empty()
    }));
    assert!(data["harnesses"].as_array().unwrap().iter().any(|h| {
        h["id"] == "label-only" && h["label"] == "Label only" && h["style"]["color"] == "#5f7285"
    }));
    assert_eq!(data["externalAgentTimeline"][0]["providerSpan"], true);
    let store = WorldStore::new(config);
    store.start();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while store.complete_snapshot().is_none() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let served: Value = serde_json::from_slice(&store.get()).unwrap();
    store.stop();
    assert_eq!(served["externalAgents"], data["externalAgents"]);
}

#[test]
fn agent_feed_rejects_unknown_versions_and_empty_ids() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("agents.json");
    for invalid in [
        json!({"version":2}),
        json!({"version":1,"at":"not a timestamp"}),
        json!({"version":1,"agents":[{"id":"","title":"invalid"}]}),
    ] {
        std::fs::write(&file, invalid.to_string()).unwrap();
        assert!(
            AgentFeedSource::parse(file.to_str().unwrap())
                .unwrap()
                .snapshot()
                .is_err()
        );
    }
}

#[cfg(unix)]
#[test]
fn executable_agent_adapter_uses_the_same_contract() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let command = dir.path().join("agent-adapter");
    std::fs::write(
        &command,
        format!("#!/bin/sh\ncat <<'FEED'\n{}\nFEED\n", payload()),
    )
    .unwrap();
    std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o700)).unwrap();
    let config = config(dir.path()).agent_feeds(AgentFeedSet::from_sources(vec![
        AgentFeedSource::parse(command.to_str().unwrap()).unwrap(),
    ]));
    let (snapshot, _) = snapshot_typed(&config, Some(vec![])).unwrap();
    assert_eq!(
        snapshot.external_agents[1].attached_to.as_deref(),
        Some("remote-town")
    );
}
