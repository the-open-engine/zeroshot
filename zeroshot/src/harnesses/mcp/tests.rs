use super::*;
use crate::harnesses::adapters::core::{antigravity, claude, codex, copilot, pi};
use openengine_cluster_protocol::{RuntimeLane, UniformRuntimePlan};
use openengine_cluster_testkit::fixture::run_size;
use serde_json::{json, Value};

#[path = "local_tests.rs"]
mod native;

fn selection(value: Value) -> DeclaredMcp {
    serde_json::from_value(value).unwrap()
}

fn runtime() -> RuntimePlan {
    let mut plan = RuntimePlan::new(
        RuntimeLane::new("codex", "openai").unwrap(),
        run_size("small"),
        Default::default(),
    );
    for (node, tools) in [
        ("worker", json!({"demo":["read_card"],"other":"*"})),
        ("reviewer", json!({"demo":["archive_card"]})),
        ("helper", json!({})),
    ] {
        let mut binding = json!({"kind":"agent","model":"test","mcp":tools});
        if node == "reviewer" {
            binding["lane"] = json!({"harness":"claude","provider":"anthropic"});
        }
        plan.nodes.insert(
            NodeName::new(node).unwrap(),
            serde_json::from_value(binding).unwrap(),
        );
    }
    plan
}

fn endpoint(url: String, handle: Option<String>) -> Result<McpEndpoint, &'static str> {
    McpEndpoint::new(url, handle, ["read_card".into(), "archive_card".into()])
}

struct Host(&'static str);

impl McpResolver for Host {
    fn capability(&self, _: &str) -> Option<McpCapability> {
        Some(McpCapability {
            tool_filtering: self.0 != "whole",
        })
    }
    fn resolve(
        &self,
        run: &RunId,
        required: &McpRequirements,
    ) -> Option<BTreeMap<ConnectionKey, McpEndpoint>> {
        if run != &RunId::new("authorized") || required != &runtime().mcp_requirements() {
            return None;
        }
        let mut values = BTreeMap::new();
        for name in ["demo", "other", "extra"] {
            if name == "extra" && self.0 != "extra" || name == "demo" && self.0 == "missing" {
                continue;
            }
            values.insert(
                ConnectionKey::new(name).unwrap(),
                endpoint(format!("https://proxy.invalid/{name}"), Some(self.0.into())).unwrap(),
            );
        }
        if self.0 == "outdated" {
            values.insert(
                ConnectionKey::new("demo").unwrap(),
                McpEndpoint::new(
                    "https://proxy.invalid/demo".into(),
                    None,
                    ["archive_card".to_string()],
                )
                .unwrap(),
            );
        }
        Some(values)
    }
}

#[test]
fn hosted_mcp_rejects_stale_extra_missing_and_unsupported_bindings() {
    let plan = runtime();
    let run = RunId::new("authorized");
    assert!(Inventory::resolve(&run, &plan, None).is_err());
    assert!(Inventory::resolve(&RunId::new("other"), &plan, Some(&Host("ok"))).is_err());
    for mode in ["extra", "missing", "whole", "outdated"] {
        assert!(Inventory::resolve(&run, &plan, Some(&Host(mode))).is_err());
    }
    let mut cap = discovery(&Host("ok"));
    cap.harnesses.remove(&plan.harness);
    assert!(
        validate_capability(&plan, Some(&cap))
            .unwrap_err()
            .contains("worker")
    );
    for url in [
        "http://host",
        "https://user:secret@host",
        "https://host/#secret",
        "https://host/${ENV}",
    ] {
        assert!(endpoint(url.into(), None).is_err());
    }
    assert!(endpoint("https://host".into(), Some("abc\r\nHeader".into())).is_err());
}

#[test]
fn hosted_mcp_preflight_checks_native_names_after_wildcard_expansion() {
    let mut plan = runtime();
    let mut bindings = Host("ok")
        .resolve(&RunId::new("authorized"), &plan.mcp_requirements())
        .unwrap();
    validate_inventory(&plan, &bindings).unwrap();
    for (harness, names) in [
        (
            "codex",
            vec!["read-card".to_string(), "read_card".to_string()],
        ),
        ("antigravity", vec!["read.card".to_string()]),
        ("copilot", vec!["a".repeat(59)]),
    ] {
        plan.harness = RuntimeLane::new(harness, "openai").unwrap().harness;
        bindings.insert(
            ConnectionKey::new("other").unwrap(),
            McpEndpoint::new("https://proxy.invalid/other".into(), None, names).unwrap(),
        );
        let error = validate_inventory(&plan, &bindings).unwrap_err();
        assert!(error.contains("worker") && error.contains(harness) && error.contains("other"));
    }
}

#[test]
fn hosted_mcp_projects_each_node_separately_and_renews_without_serializing() {
    let plan = runtime();
    assert_eq!(plan.mcp_requirements().len(), 2);
    let run = RunId::new("authorized");
    for token in ["current-secret", "replacement-secret"] {
        let inventory = Inventory::resolve(&run, &plan, Some(&Host(token))).unwrap();
        for (node, binding) in plan.nodes() {
            let servers = inventory.select(node, binding.mcp()).unwrap();
            assert_eq!(servers.len(), binding.mcp().as_map().len());
            for server in servers.iter() {
                assert_eq!(server.endpoint.handle.as_deref(), Some(token));
                if server.name == "demo" {
                    assert_eq!(server.tools.permits("read_card"), node.as_str() == "worker");
                }
            }
            let mut env =
                crate::native_v2_runner::ResolvedEnvironment::exact(binding, BTreeMap::new())
                    .unwrap();
            env.mcp = servers;
            assert!(!format!("{env:?}").contains(token));
            assert!(env.iter().next().is_none());
            assert_eq!(
                env.mcp_redactions().any(|v| v == token),
                !binding.mcp().is_empty()
            );
            assert!(
                inventory
                    .select(node, &selection(json!({"demo":"*"})))
                    .is_err()
            );
        }
        let wire = serde_json::to_string(&plan).unwrap();
        assert!(!wire.contains(token) && !wire.contains("proxy.invalid"));
        assert_eq!(
            serde_json::from_str::<RuntimePlan>(&wire)
                .unwrap()
                .mcp_requirements(),
            plan.mcp_requirements()
        );
    }
}

#[test]
fn uniform_mcp_expands_and_conflicting_native_overrides_fail() {
    let mut uniform: UniformRuntimePlan = serde_json::from_value(
        json!({"harness":"codex","provider":"openai","model":"test","mcp":{"demo":["read_card"]}}),
    )
    .unwrap();
    let binding = uniform.agent_binding();
    assert_eq!(binding.mcp(), &uniform.mcp);
    uniform.harness_config = Some(
        serde_json::from_value(json!({"args":["-c","mcp_servers.demo.enabled=false"]})).unwrap(),
    );
    assert!(validate_selection(&uniform.agent_binding(), "codex").is_err());
}

fn servers(value: Value) -> Vec<Server> {
    selection(value)
        .as_map()
        .iter()
        .map(|(key, tools)| Server {
            name: alias(key),
            tools: tools.clone(),
            endpoint: endpoint(
                format!(
                    "https://fixture.invalid/{}",
                    if key.as_str() == "demo" {
                        "mcp"
                    } else {
                        "other"
                    }
                ),
                Some("labtoken".to_owned()),
            )
            .unwrap(),
        })
        .collect()
}

fn installed_file(home: &std::path::Path, path: &str) -> String {
    let path = home.join(path);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, MetadataExt};
        let metadata = std::fs::metadata(&path).unwrap();
        assert_eq!(metadata.permissions().mode() & 0o077, 0);
        assert_eq!(metadata.uid(), std::fs::metadata(home).unwrap().uid());
    }
    std::fs::read_to_string(path).unwrap()
}

fn invocation(value: &Value) -> crate::native_v2_runner::DriverInvocation {
    use crate::native_v2_candidate::test_support::NodeRequestFixture;
    use crate::native_v2_runner::test_support::{CountingSession, null_worker_invocation};
    let binding: NodeRuntimeBinding =
        serde_json::from_value(json!({"kind":"agent","model":"model","mcp":value})).unwrap();
    let request = NodeRequestFixture {
        run_id: "mcp-config",
        node: "worker",
        node_instance: 1,
        execution: 1,
        worker: "agent.worker@1",
        instructions: "Call a fixture.",
        input: Value::Null,
        binding,
        environment: BTreeMap::new(),
    }
    .into_request();
    null_worker_invocation(
        request,
        Arc::new(CountingSession {
            closed: Default::default(),
        }),
    )
}

#[test]
fn local_claude_mcp_keeps_native_identity_and_only_projects_selected_definitions() {
    let invocation = invocation(&json!({"demo":["read_card"]}));
    let user = tempfile::tempdir().unwrap();
    let session = tempfile::tempdir().unwrap();
    let args = || {
        claude::mcp::arguments(
            &invocation,
            session.path(),
            Some((user.path(), session.path())),
            &mut Vec::new(),
        )
    };
    assert!(args().is_err());
    let config = user.path().join(".claude.json");
    let native = json!({"mcpServers":{
        "demo":{"type":"http","url":"https://fixture.invalid/mcp","headers":{"Authorization":"Bearer user-secret"}},
        "other":{"command":"local-command"}
    }}).to_string();
    let mut disabled: Value = serde_json::from_str(&native).unwrap();
    disabled["projects"][session.path().to_str().unwrap()]["disabledMcpServers"] = json!(["demo"]);
    std::fs::write(&config, disabled.to_string()).unwrap();
    assert!(args().is_err());
    std::fs::write(&config, &native).unwrap();
    let args = args().unwrap().join(" ");
    assert!(args.contains("mcp__demo__read_card"));
    for blocked in [
        "user-secret",
        "fixture.invalid",
        "mcp__other",
        "local-command",
    ] {
        assert!(!args.contains(blocked));
    }
    assert_eq!(std::fs::read_to_string(&config).unwrap(), native);
    assert!(args.contains("--strict-mcp-config"));
    let selected: Value =
        serde_json::from_str(&installed_file(session.path(), "mcp.json")).unwrap();
    assert!(selected["mcpServers"].get("other").is_none());
    assert_eq!(
        selected["mcpServers"]["demo"]["url"],
        "https://fixture.invalid/mcp"
    );
    std::fs::write(&config, r#"{"mcpServers":{"other":{}}}"#).unwrap();
    assert!(
        claude::mcp::arguments(
            &invocation,
            session.path(),
            Some((user.path(), session.path())),
            &mut Vec::new()
        )
        .is_err()
    );
}

fn render(value: Value) -> Value {
    let mut invocation = invocation(&value);
    invocation.environment.mcp = servers(value).into();
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let mut env = BTreeMap::new();
    codex::mcp::install(&invocation, home, &mut env).unwrap();
    let config = installed_file(home, "config.toml");
    let args = claude::mcp::arguments(&invocation, home, None, &mut Vec::new()).unwrap();
    assert_eq!(&args[..2], ["--strict-mcp-config", "--mcp-config"]);
    assert_eq!(std::path::Path::new(&args[2]), home.join("mcp.json"));
    let claude: Value = serde_json::from_str(&installed_file(home, "mcp.json")).unwrap();
    let mut pi_args = vec![
        "--no-extensions".into(),
        "--no-approve".into(),
        "--tools".into(),
        "read,bash,edit,write".into(),
    ];
    pi::mcp::install(&invocation, home, &mut pi_args, true).unwrap();
    assert_eq!(
        &pi_args[..3],
        ["--no-extensions", "--no-approve", "--tools"]
    );
    assert_eq!(&pi_args[4..], ["--extension", "builtin:mcp"]);
    let pi: Value = serde_json::from_str(&installed_file(home, "mcp.json")).unwrap();
    antigravity::mcp::install(&invocation, home).unwrap();
    let agy: Value =
        serde_json::from_str(&installed_file(home, ".gemini/config/mcp_config.json")).unwrap();
    let output = json!({
        "codex":{"config":config,"env":env},
        "claude":{"config":claude,"args":&args[3..]},
        "copilot":{"mcpServers":copilot::mcp::render(&invocation.environment.mcp)},
        "pi":{"config":pi,"tools":pi_args[3]},
        "agy":agy
    });
    let directory = home.to_owned();
    root.close().unwrap();
    assert!(!directory.exists());
    output
}

#[test]
fn mcp_rejects_native_alias_collisions_but_preserves_raw_tool_names() {
    let binding = |tools: Value| {
        serde_json::from_value::<NodeRuntimeBinding>(
            json!({"kind":"agent","model":"opaque","mcp":{"demo":tools}}),
        )
        .unwrap()
    };
    let ambiguous = binding(json!(["read-card", "read_card"]));
    for harness in ["pi", "codex"] {
        assert!(validate_selection(&ambiguous, harness).is_err());
    }
    let named = binding(json!(["read-card"]));
    validate_selection(&named, "pi").unwrap();
    assert_eq!(
        native_name("pi", "demo", "read-card"),
        "mcp__demo__read_card"
    );
    assert!(validate_selection(&binding(json!(["read.card"])), "antigravity").is_err());
}

#[test]
fn mcp_native_configurations_cover_all_five_harnesses() {
    let value = render(json!({"demo":["read_card"],"other":"*"}));
    let text = value["codex"]["config"].as_str().unwrap();
    let codex = toml::from_str::<toml::Table>(text).unwrap();
    assert!(!text.contains("labtoken"));
    assert_eq!(
        codex["mcp_servers"]["demo"]["enabled_tools"][0].as_str(),
        Some("read_card")
    );
    assert!(codex["mcp_servers"]["other"].get("enabled_tools").is_none());
    let agent = &value["claude"]["args"][1].as_str().unwrap();
    assert!(
        agent.contains("mcp__demo__read_card")
            && agent.contains("mcp__other__*")
            && agent.contains("StructuredOutput")
            && !agent.contains("labtoken")
    );
    assert_eq!(
        value["copilot"]["mcpServers"]["demo"]["tools"],
        json!(["read_card"])
    );
    assert_eq!(
        value["copilot"]["mcpServers"]["other"]["tools"],
        json!(["*"])
    );
    assert_eq!(
        value["pi"]["config"]["mcpServers"]["demo"]["exposure"],
        "hidden"
    );
    assert_eq!(
        value["pi"]["tools"],
        "read,bash,edit,write,mcp__demo__read_card,mcp__other__*"
    );
    assert_eq!(
        value["agy"]["mcpServers"]["demo"]["enabledTools"],
        json!(["read_card"])
    );
    assert!(
        value["agy"]["mcpServers"]["other"]
            .get("enabledTools")
            .is_none()
    );
}

#[test]
fn mcp_copilot_permissions_require_matching_identities_and_host_consent() {
    let set = copilot::mcp::render(&servers(json!({"demo":["read_card"]})));
    let event = json!({"permissionRequest":{"kind":"mcp","serverName":"demo","toolCallId":"c1","toolName":"demo-read_card"},
        "promptRequest":{"kind":"mcp","serverName":"demo","toolName":"read_card","toolCallId":"c1"},
        "approvalPolicy":{"hostAutoApprovalAllowed":true}});
    assert!(copilot::mcp::approve(&set, &event));
    for (path, value) in [
        ("/promptRequest/toolName", json!("archive_card")),
        ("/permissionRequest/serverName", json!("other")),
        ("/permissionRequest/toolCallId", json!("c2")),
        ("/approvalPolicy/hostAutoApprovalAllowed", json!(false)),
    ] {
        let mut changed = event.clone();
        *changed.pointer_mut(path).unwrap() = value;
        assert!(!copilot::mcp::approve(&set, &changed));
    }
    for key in ["managedApprovalRequired", "requestSandboxBypass"] {
        let mut changed = event.clone();
        changed["permissionRequest"][key] = json!(true);
        assert!(!copilot::mcp::approve(&set, &changed));
    }
    assert!(!copilot::mcp::approve(
        &copilot::mcp::render(&servers(json!({"demo":["archive_card"]}))),
        &event
    ));
}

#[test]
#[ignore = "invoked by tests/mcp/probe.sh to supply real adapter settings to the pinned CLIs"]
fn export_mcp_conformance_inputs() {
    let output = std::env::var_os("ZEROSHOT_MCP_FIXTURE_OUTPUT").unwrap();
    let mut value = json!({});
    for (shape, selection) in [
        ("all", json!({"demo":"*"})),
        ("one", json!({"demo":["read_card"]})),
        (
            "dual",
            json!({"demo":["read_card"],"other":["archive_card"]}),
        ),
    ] {
        value[shape] = render(selection.clone());
        value[shape]["local"] = native::render(&selection);
    }
    value["auxiliary"]["local"] = native::render(&json!({}));
    std::fs::write(output, serde_json::to_vec(&value).unwrap()).unwrap();
}
