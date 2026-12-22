use super::{
    environment_names_match_for_platform, private_command_environment_name_for_platform,
    reserved_process_environment_for_platform, secret_environment_name_for_platform,
};

#[test]
fn windows_secret_environment_names_are_case_insensitive_and_canonical() {
    assert!(environment_names_match_for_platform("Path", "PATH", true));
    assert!(!environment_names_match_for_platform("Path", "PATH", false));
    assert_eq!(
        secret_environment_name_for_platform("Helper_Secret", true),
        "HELPER_SECRET"
    );
    assert!(!private_command_environment_name_for_platform(
        "ZEROSHOT_NODE_NAME",
        false
    ));
    assert!(!private_command_environment_name_for_platform(
        "Zeroshot_Node_Iteration",
        true
    ));
    assert!(!private_command_environment_name_for_platform(
        "Gh_Token", true
    ));
    assert!(!private_command_environment_name_for_platform(
        "Copilot_Provider_Api_Key",
        true
    ));
}

#[test]
fn context_path_is_reserved_for_the_host_on_every_platform() {
    for (name, windows) in [("ZEROSHOT_CONTEXT", false), ("Zeroshot_Context", true)] {
        assert!(reserved_process_environment_for_platform(name, windows));
        assert!(!private_command_environment_name_for_platform(
            name, windows
        ));
    }
}

#[test]
fn copilot_rpc_v3_accepts_only_disabled_mcp_entries() {
    use super::{apply_mcp, Protocol};
    use serde_json::json;
    let agent =
        |mcp| serde_json::from_value(json!({"kind":"agent","model":"test","mcp":mcp})).unwrap();
    let specialist = agent(json!({}));
    for mask in [json!({}), json!({"private":{"disabled":true, "tools":[]}})] {
        let mut params = json!({});
        apply_mcp(&mut params, &specialist, &Protocol::V3, &mask).unwrap();
        assert_eq!(params["mcpServers"], mask);
    }
    let enabled = json!({"private":{"tools":["read"]}});
    let selected = agent(json!({"private":["read"]}));
    let mut params = json!({});
    assert!(apply_mcp(&mut params, &specialist, &Protocol::V3, &enabled).is_err());
    assert!(apply_mcp(&mut params, &selected, &Protocol::V3, &enabled).is_err());
    assert_eq!(params, json!({}));
    apply_mcp(&mut params, &selected, &Protocol::V4, &enabled).unwrap();
    assert_eq!(params["mcpServers"], enabled);
}
