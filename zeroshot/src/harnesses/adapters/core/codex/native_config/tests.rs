use serde_json::json;

fn admission(args: serde_json::Value) -> Result<(), crate::harnesses::HarnessError> {
    let runtime = serde_json::from_value(json!({
        "harness":"codex", "provider":"openai", "size":"small", "nodes":{
            "configured-node":{"kind":"agent","model":"opaque","harnessConfig":{"args":args}}
        }
    }))
    .unwrap();
    crate::harnesses::HarnessRegistry::local().validate_runtime(&runtime)
}

#[test]
fn ignore_user_config_is_rejected_with_actionable_node_and_config_path() {
    assert_unsupported("--ignore-user-config");
}

#[test]
fn ignore_rules_is_rejected_with_actionable_node_and_config_path() {
    assert_unsupported("--ignore-rules");
}

fn assert_unsupported(flag: &str) {
    for args in [json!([flag]), json!([format!("{flag}=true")])] {
        let detail = admission(args).unwrap_err().to_string();
        for expected in [
            "configured-node",
            "codex",
            "harnessConfig.args[0]",
            flag,
            "app-server",
            "Remove",
        ] {
            assert!(detail.contains(expected), "{detail}");
        }
    }
}

#[test]
fn remote_control_is_owned_at_admission() {
    for args in [
        json!(["--remote-control"]),
        json!(["--remote-control=true"]),
    ] {
        let detail = admission(args).unwrap_err().to_string();
        for expected in [
            "configured-node",
            "codex",
            "harnessConfig.args",
            "--remote-control",
            "owned",
        ] {
            assert!(detail.contains(expected), "{detail}");
        }
    }
}

#[test]
fn normal_native_configuration_remains_admitted() {
    for args in [
        json!([]),
        json!(["--config", "web_search=\"disabled\""]),
        json!(["--sandbox", "read-only"]),
    ] {
        admission(args).unwrap();
    }
}
