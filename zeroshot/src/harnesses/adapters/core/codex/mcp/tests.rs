use super::*;
use serde_json::json;

#[test]
fn local_mcp_does_not_export_credentials_mutate_native_config_or_broaden_policy() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("config.toml");
    let binding = |tools: serde_json::Value| {
        serde_json::from_value::<NodeRuntimeBinding>(
            json!({"kind":"agent","model":"opaque","mcp":{"demo":tools}}),
        )
        .unwrap()
    };
    let selected = binding(json!(["read_card"]));
    assert!(local(&selected, home.path()).is_err());
    let text = r#"[mcp_servers.demo]
url="https://fixture.invalid/mcp"
enabled_tools=["read_card"]
bearer_token_env_var="NATIVE_LOGIN"
[mcp_servers.stdio]
command="local-command"
"#;
    std::fs::write(&file, text).unwrap();
    let args = local(&selected, home.path()).unwrap();
    assert!(args.contains(&"mcp_servers.stdio.enabled=false".to_owned()));
    assert!(args.contains(&r#"mcp_servers.demo.enabled_tools=["read_card"]"#.to_owned()));
    assert!(!args.join(" ").contains("NATIVE_LOGIN"));
    assert!(local(&binding(json!(["archive_card"])), home.path()).is_err());
    assert!(local(&binding(json!("*")), home.path()).is_err());
    assert_eq!(std::fs::read_to_string(file).unwrap(), text);
}

#[test]
fn registered_codex_uses_the_same_tool_filter_without_placing_handles_in_arguments() {
    use openengine_cluster_testkit::assertions::AssertValue;
    let servers = [Server {
        name: "docs".to_owned(),
        tools: serde_json::from_value(json!(["read"])).assert_value(),
        endpoint: crate::harnesses::mcp::McpEndpoint::new(
            "https://docs.example/mcp".into(),
            Some("zs_credential_attempt".into()),
            ["read".into(), "write".into()],
        )
        .assert_value(),
    }];
    let mut argv = Vec::new();
    let mut env = BTreeMap::new();
    managed_overrides(&servers, &mut argv, &mut env).assert_value();
    assert_eq!(env["ZEROSHOT_MCP_0"], "zs_credential_attempt");
    assert!(!argv.join(" ").contains("zs_credential_attempt"));
    let private = render(&servers, &mut BTreeMap::new()).assert_value();
    let parse = |text: &str| toml::from_str::<toml::Table>(text).assert_value();
    assert_eq!(parse(&argv[1]), parse(&private));
}
