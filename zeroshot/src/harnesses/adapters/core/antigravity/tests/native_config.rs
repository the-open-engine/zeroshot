use openengine_cluster_protocol::HarnessConfiguration;
use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::json;

fn validate(args: serde_json::Value) -> Result<(), String> {
    let config: HarnessConfiguration = serde_json::from_value(json!({"args": args})).assert_value();
    super::validate(&config)
}

#[test]
fn native_arguments_that_stay_with_the_caller_are_accepted() {
    for args in [
        json!(["--mode", "plan"]),
        json!(["--sandbox", "--dangerously-skip-permissions"]),
        json!([
            "--settings",
            r#"{"customModelsConfig":{"customModels":{}}}"#
        ]),
        json!([r#"-settings={"toolPermission":"strict"}"#, "-mode=plan"]),
        // An option's separate value is no option, whatever it looks like.
        json!(["--log-file", "--settings=not-settings", "--mode", "-plan"]),
        json!(["--later-version-option=value"]),
    ] {
        validate(args.clone()).unwrap_or_else(|detail| panic!("{args}: {detail}"));
    }
}

#[test]
fn runtime_owned_controls_are_refused_in_every_spelling_antigravity_reads() {
    for args in [
        json!(["--model", "other"]),
        json!(["-model=other"]),
        json!(["--effort=max"]),
        json!(["-p"]),
        json!(["--print"]),
        json!(["--prompt-interactive"]),
        json!(["-i"]),
        json!(["--input-format", "text"]),
        json!(["-output-format=json"]),
        json!(["--json-schema={}"]),
        json!(["--print-timeout=1s"]),
        json!(["--agent", "reviewer"]),
        json!(["--add-dir", "/shared/reference"]),
        json!(["-add-dir=/"]),
        json!(["-c"]),
        json!(["--continue"]),
        json!(["-r", "other-conversation"]),
        json!(["--resume=other-conversation"]),
        json!(["--conversation", "other-conversation"]),
        json!(["--project", "p"]),
        json!(["--new-project"]),
        json!(["--remote-agent"]),
        json!(["--remote-control"]),
        json!(["--help"]),
        json!(["-version"]),
    ] {
        let detail = validate(args.clone()).expect_err(&args.to_string());
        assert!(detail.contains("owned by Zeroshot"), "{args}: {detail}");
    }
}

#[test]
fn positional_input_and_settings_the_runtime_cannot_join_are_refused() {
    for args in [
        json!(["a prompt"]),
        json!(["--mode"]),
        json!(["--sandbox", "stray"]),
        json!(["--settings"]),
        json!(["--settings", "/etc/agy/settings.json"]),
        json!(["--settings=[]"]),
        json!(["--settings", r#"{"modelProvider":"gemini"}"#]),
        json!(["--settings={}", "-settings={}"]),
    ] {
        assert!(validate(args.clone()).is_err(), "{args}");
    }
    let config: HarnessConfiguration =
        serde_json::from_value(json!({"options": {"mode": "plan"}})).assert_value();
    assert!(super::validate(&config).is_err());
}
