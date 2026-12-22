use super::*;
use std::{fs, path::Path};

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn profiles() -> (tempfile::TempDir, tempfile::TempDir) {
    (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap())
}

fn user_servers() -> Value {
    let mut config = json!({});
    for (name, path) in [("demo", "mcp"), ("other", "other")] {
        config["mcpServers"][name] = json!({
            "type":"http","url":format!("https://fixture.invalid/{path}"),
            "headers":{"Authorization":"Bearer labtoken"}
        });
    }
    config
}

/// Exercise the same local renderers used by the launchers. Only synthetic
/// settings from this temporary user ever reach the conformance container.
pub(super) fn render(selection: &Value) -> Value {
    let mut task = invocation(selection);
    task.auxiliary = task.node.binding.mcp().is_empty();
    let (user, session) = profiles();
    let (home, dir) = (user.path(), session.path());
    let full = user_servers();
    let text = full.to_string();
    let native = r#"[mcp_servers.demo]
url = "https://fixture.invalid/mcp"
http_headers = {Authorization = "Bearer labtoken"}
default_tools_approval_mode = "approve"
[mcp_servers.other]
url = "https://fixture.invalid/other"
http_headers = {Authorization = "Bearer labtoken"}
default_tools_approval_mode = "approve"
"#;
    write(home, "config.toml", native);
    let codex_args = if task.auxiliary {
        let config: toml::Table = toml::from_str(native).unwrap();
        codex::mcp::disabled_args(&json!(config)).unwrap()
    } else {
        codex::mcp::local(&task.node.binding, home).unwrap()
    };
    write(home, ".claude.json", &text);
    let args = claude::mcp::arguments(&task, dir, Some((home, dir)), &mut Vec::new()).unwrap();
    let claude_args = &args[3..];
    let claude_config: Value = serde_json::from_str(&installed_file(dir, "mcp.json")).unwrap();
    write(home, "mcp-config.json", &format!("// user file\n{text}"));
    let copilot = copilot::mcp::session(&task, Some(home)).unwrap();
    let mut pi_user = full.clone();
    // These entries rely on Pi's own saved MCP login.
    for server in pi_user["mcpServers"].as_object_mut().unwrap().values_mut() {
        server.as_object_mut().unwrap().remove("headers");
    }
    write(home, "mcp.json", &pi_user.to_string());
    let (pi, pi_extension, pi_args) = if task.auxiliary {
        let mut args = Vec::new();
        pi::mcp::install(&task, dir, &mut args, false).unwrap();
        (json!({}), String::new(), args)
    } else {
        pi::mcp::local_profile(&task, home, dir, true).unwrap();
        let config: Value =
            serde_json::from_str(&installed_file(dir, "selected-mcp.json")).unwrap();
        let mut args = pi::mcp::arguments(dir).unwrap();
        *args.last_mut().unwrap() = "selected-mcp.ts".into();
        (config, installed_file(dir, "selected-mcp.ts"), args)
    };
    let mut agy_user = full.clone();
    for server in agy_user["mcpServers"].as_object_mut().unwrap().values_mut() {
        server["serverUrl"] = server["url"].take();
        server.as_object_mut().unwrap().remove("url");
        server.as_object_mut().unwrap().remove("type");
    }
    let agy_text = agy_user.to_string();
    write(home, ".gemini/config/mcp_config.json", &agy_text);
    antigravity::mcp::local_profile(&task, dir, home).unwrap();
    let agy: Value =
        serde_json::from_str(&installed_file(dir, ".gemini/config/mcp_config.json")).unwrap();
    assert!(dir.join(".gemini/config/.migrated").is_file());
    assert_eq!(
        fs::read_to_string(home.join(".gemini/config/mcp_config.json")).unwrap(),
        agy_text
    );
    assert_eq!(
        fs::read_to_string(home.join("mcp.json")).unwrap(),
        pi_user.to_string()
    );
    assert_eq!(
        fs::read_to_string(home.join("mcp-config.json")).unwrap(),
        format!("// user file\n{text}")
    );
    json!({
        "codex":{"config":native, "args":codex_args, "env":{}},
        "claude":{"config":claude_config,"args":claude_args,"user":full},
        "copilot":{"config":full,"mcpServers":copilot},
        "pi":{"config":pi, "user":pi_user,"extension":pi_extension,"args":pi_args},
        "agy":{"config":agy, "user":agy_user}
    })
}

#[test]
fn local_mcp_selects_native_names_and_masks_other_accounts() {
    let config = render(&json!({"demo":["read_card"]}));
    assert_eq!(config["copilot"]["mcpServers"]["other"]["disabled"], true);
    assert!(
        !config["copilot"]["mcpServers"]["other"]
            .to_string()
            .contains("labtoken")
    );
    assert_eq!(
        config["pi"]["config"]["mcpServers"]["demo"]["exposure"],
        "hidden"
    );
    assert_eq!(
        config["agy"]["config"]["mcpServers"]["demo"]["enabledTools"],
        json!(["read_card"])
    );
    for harness in ["pi", "agy"] {
        assert!(
            config[harness]["config"]["mcpServers"]
                .get("other")
                .is_none()
        );
    }
    for harness in ["codex", "claude"] {
        assert!(!config[harness]["args"].to_string().contains("labtoken"));
    }
}

#[test]
fn local_mcp_missing_servers_and_disabled_native_tools_fail_closed() {
    let (user, session) = profiles();
    let (home, dir) = (user.path(), session.path());
    let task = invocation(&json!({"demo":["read_card"]}));
    let rejected = || {
        assert!(copilot::mcp::session(&task, Some(home)).is_err());
        assert!(pi::mcp::local_profile(&task, home, dir, true).is_err());
        assert!(antigravity::mcp::local_profile(&task, dir, home).is_err());
    };
    rejected();
    for entry in [
        json!({"url":"https://fixture.invalid","disabled":true}),
        json!({"command":"helper","enabled":false}),
        json!({"command":"helper","tools":[],"enabledTools":["*"],"toolExposure":{"read_*":"hidden"}}),
        json!({"command":"helper","tools":["archive_card"],"disabledTools":["read_card"],"exposure":"hidden"}),
    ] {
        let text = json!({"mcpServers":{"demo":entry}}).to_string();
        for path in [
            "mcp-config.json",
            "mcp.json",
            ".gemini/config/mcp_config.json",
        ] {
            write(home, path, &text);
        }
        rejected();
    }
    assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
}

#[test]
fn local_mcp_copilot_preserves_user_policy_and_checks_normalized_dispatch() {
    let home = tempfile::tempdir().unwrap();
    let config =
        |selection: Value| copilot::mcp::session(&invocation(&selection), Some(home.path()));
    let task = json!({"demo":["read.card"]});
    write(home.path(), "mcp-config.json", &user_servers().to_string());
    let allowed = config(task.clone()).unwrap();
    let event = json!({
        "permissionRequest":{"serverName":"demo","toolName":"demo-read-card","toolCallId":"c","kind":"mcp"},
        "promptRequest":{"serverName":"demo","toolName":"read-card","toolCallId":"c","kind":"mcp"},
        "approvalPolicy":{"hostAutoApprovalAllowed":true}
    });
    assert!(copilot::mcp::approve(&allowed, &event));
    assert!(config(json!({"demo":["x".repeat(64)]})).is_err());
    write(
        home.path(),
        "settings.json",
        r#"{"disabledMcpServers":["Demo"],}"#,
    );
    assert!(config(task).is_err());
    write(home.path(), "settings.json", "{}");
    write(
        home.path(),
        "mcp-config.json",
        r#"{"mcpServers":{"demo":{"type":"stdio","url":"https://fixture.invalid"}}}"#,
    );
    assert!(config(json!({"demo":"*"})).is_err());
    write(
        home.path(),
        "mcp-config.json",
        r#"{"mcpServers":{"demo":{"type":"http","url":" ","command":"helper"}}}"#,
    );
    assert!(config(json!({"demo":"*"})).is_err());
    let short = json!({"my-org":["x".repeat(40)]});
    validate_selection(&invocation(&short).node.binding, "copilot").unwrap();
    write(
        home.path(),
        "mcp-config.json",
        r#"{"mcpServers":{"my-org":{"command":"helper"}}}"#,
    );
    assert!(config(short).is_ok());
    write(
        home.path(),
        "mcp-config.json",
        r#"{"mcpServers":{"a-b":{"command":"c"},"a":{"command":"c"}}}"#,
    );
    assert!(config(json!({"a-b":["c"],"a":["b-c"]})).is_err());
}

#[cfg(unix)]
#[test]
fn local_mcp_native_logins_survive_reuse_cleanup_and_separate_model_authority() {
    let task = invocation(&json!({"demo":["local_lookup"]}));
    let (user, session) = profiles();
    let (home, dir) = (user.path(), session.path());
    let text = r#"{"mcpServers":{"demo":{"command":"helper","args":["--token=hidden-secret"],"enabledTools":[]}}}"#;
    write(home, ".gemini/antigravity-cli/mcp_config.json", text);
    write(
        home,
        ".gemini/antigravity-cli/mcp_oauth_tokens.json",
        "native-token",
    );
    write(home, "mcp.json", text);
    write(home, "auth.json", "model-secret");
    write(home, "mcp-auth.json", "native-token");
    for _ in 0..2 {
        pi::mcp::local_profile(&task, home, dir, false).unwrap();
        let secrets = antigravity::mcp::local_profile(&task, dir, home).unwrap();
        assert!(secrets.iter().any(|s| s == "hidden-secret"));
    }
    assert!(!dir.join("auth.json").exists());
    assert!(dir.join("mcp-auth.json").is_symlink());
    assert!(dir.join(".gemini/antigravity-cli").is_symlink());
    let agy: Value =
        serde_json::from_str(&installed_file(dir, ".gemini/config/mcp_config.json")).unwrap();
    assert_eq!(agy["mcpServers"]["demo"]["env"]["HOME"], json!(home));
    fs::write(dir.join("mcp-auth.json"), "native-refresh").unwrap();
    session.close().unwrap();
    assert_eq!(
        fs::read_to_string(home.join("mcp-auth.json")).unwrap(),
        "native-refresh"
    );
    assert_eq!(
        fs::read_to_string(home.join(".gemini/antigravity-cli/mcp_config.json")).unwrap(),
        text
    );
    assert_eq!(
        fs::read_to_string(home.join(".gemini/antigravity-cli/mcp_oauth_tokens.json")).unwrap(),
        "native-token"
    );
}

#[test]
fn local_mcp_pi_respects_project_disables_and_aliases() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let task = invocation(&json!({"my-org":["read_card"]}));
    let check = || pi::mcp::check_project(&task, root);
    check().unwrap();
    write(
        root,
        ".pi/mcp.json",
        r#"{"mcpServers":{"another":{"command":"helper"}}}"#,
    );
    check().unwrap();
    for name in ["my-org", "my_org"] {
        let conflict = json!({"mcpServers":{(name):{"enabled":false}}});
        write(root, ".pi/mcp.json", &conflict.to_string());
        assert!(check().is_err());
    }
    write(root, ".pi/mcp.json", "{}");
    write(
        root,
        ".pi/settings.json",
        r#"{"extensions":["-builtin:mcp"]}"#,
    );
    assert!(check().is_err());
}

#[test]
fn local_mcp_redacts_padded_and_flag_like_stdio_tokens() {
    let fixture =
        json!({"server":{"args":["--token","abc123==","--key","-secret","--flag=value=="]}});
    let redactions = local::redactions(fixture.as_object().unwrap());
    for value in ["abc123==", "-secret", "value=="] {
        assert!(redactions.iter().any(|s| s == value));
    }
    assert!(!redactions.iter().any(|s| s == "=" || s.is_empty()));
}

#[test]
fn auxiliary_mcp_suppresses_native_discovery_across_core_harnesses() {
    let (user, session) = profiles();
    let (home, dir) = (user.path(), session.path());
    let mut task = invocation(&json!({}));
    let source = user_servers();
    write(home, "mcp-config.json", &source.to_string());
    // A normal agent without a declaration still uses the native defaults.
    assert!(copilot::mcp::session(&task, Some(home)).unwrap().is_null());
    task.auxiliary = true;
    let masked = copilot::mcp::session(&task, Some(home)).unwrap();
    for key in ["demo", "other"] {
        assert_eq!(masked[key]["disabled"], true);
        assert_eq!(masked[key]["tools"], json!([]));
    }
    assert!(!masked.to_string().contains("labtoken"));
    let settings = json!({"mcp_servers":{"user":{},"project":{}}});
    let flags = codex::mcp::disabled_args(&settings).unwrap();
    for key in ["user", "project"] {
        assert!(flags.contains(&format!("mcp_servers.{key}.enabled=false")));
    }
    assert!(codex::mcp::disabled_args(&json!({})).is_none());
    assert!(codex::mcp::disabled_args(&json!({"mcp_servers":{"bad.key":{}}})).is_none());
    let args = claude::mcp::arguments(&task, dir, Some((home, dir)), &mut Vec::new()).unwrap();
    assert!(args.iter().any(|arg| arg == "--strict-mcp-config"));
    let empty = json!({"mcpServers":{}});
    let file = |name| serde_json::from_str::<Value>(&installed_file(dir, name)).unwrap();
    assert_eq!(file("mcp.json"), empty);
    let mut argv = Vec::new();
    pi::mcp::install(&task, dir, &mut argv, false).unwrap();
    assert_eq!(argv, ["--no-mcp"]);
    write(home, ".gemini/config/mcp_config.json", &source.to_string());
    antigravity::mcp::local_profile(&task, dir, home).unwrap();
    assert_eq!(file(".gemini/config/mcp_config.json"), empty);
    assert!(dir.join(".gemini/config/.migrated").exists());
}
