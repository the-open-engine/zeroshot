use std::collections::BTreeMap;

use openengine_cluster_testkit::assertions::{AssertError, AssertValue};
use serde_json::{Value, json};

use super::*;
use crate::native_v2_candidate::test_support::environment_name;
use crate::native_v2_contract::NodeRuntimeBinding;

fn turn(api_key: bool) -> TurnArguments<'static> {
    TurnArguments {
        model: "provider-model",
        effort: Some(ReasoningEffort::Xhigh),
        conversation: Some("c-1"),
        json_schema: "{}",
        api_key,
    }
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn resolved(values: &[(&str, &str)]) -> ResolvedEnvironment {
    let names: Vec<_> = values.iter().map(|(name, _)| *name).collect();
    let connections = if names.is_empty() {
        json!({})
    } else {
        json!({"google": names})
    };
    let binding: NodeRuntimeBinding = serde_json::from_value(json!({
        "kind":"agent", "model":"provider-model", "connections":connections
    }))
    .assert_value();
    ResolvedEnvironment::exact(
        &binding,
        values
            .iter()
            .map(|(name, value)| (environment_name(name), (*value).to_owned()))
            .collect(),
    )
    .assert_value()
}

fn environment_for(
    declared: &[(&str, &str)],
    local: &[(&str, &str)],
) -> Result<BTreeMap<String, String>, NodeRunnerError> {
    let local = local
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    environment(EnvironmentRequest {
        base: BTreeMap::from([("PATH".to_owned(), "/usr/bin".to_owned())]),
        home: "/home/user",
        resolved: &resolved(declared),
        local: &local,
    })
}

#[test]
fn the_runtime_arguments_follow_the_callers_native_ones() {
    let argv = arguments(strings(&["--mode", "plan"]), turn(false)).assert_value();
    assert_eq!(
        argv,
        strings(&[
            "--mode",
            "plan",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--model",
            "provider-model",
            "--json-schema",
            "{}",
            "--effort",
            "xhigh",
            "--conversation",
            "c-1",
        ])
    );
    let fresh = arguments(
        Vec::new(),
        TurnArguments {
            effort: None,
            conversation: None,
            ..turn(false)
        },
    )
    .assert_value();
    assert!(
        !fresh
            .iter()
            .any(|argument| argument == "--effort" || argument == "--conversation")
    );
}

#[test]
fn a_declared_key_selects_the_gemini_api_within_the_callers_session_settings() {
    let settings = |argv: &[String]| -> Value {
        let at = argv
            .iter()
            .position(|argument| argument.starts_with("--settings"));
        let at = at.assert_value();
        let inline = match argv[at].strip_prefix("--settings=") {
            Some(joined) => joined,
            None => &argv[at + 1],
        };
        serde_json::from_str(inline).assert_value()
    };
    let alone = arguments(Vec::new(), turn(true)).assert_value();
    assert_eq!(settings(&alone), json!({"modelProvider":"gemini"}));
    for authored in [
        strings(&["--settings", r#"{"toolPermission":"strict"}"#, "--sandbox"]),
        strings(&[r#"--settings={"toolPermission":"strict"}"#, "--sandbox"]),
    ] {
        let joined = arguments(authored.clone(), turn(true)).assert_value();
        assert_eq!(
            settings(&joined),
            json!({"modelProvider":"gemini","toolPermission":"strict"})
        );
        assert_eq!(joined[authored.len() - 1], "--sandbox");
        // Without a declared key the caller's settings pass through as written.
        let untouched = arguments(authored.clone(), turn(false)).assert_value();
        assert_eq!(untouched[..authored.len()], authored);
    }
    // A token that only looks like settings is another option's value and stays as written.
    let operand = strings(&["--log-file", r#"--settings={"agentMode":"plan"}"#]);
    let joined = arguments(operand.clone(), turn(true)).assert_value();
    assert_eq!(joined[..2], operand);
    assert_eq!(settings(&joined[2..]), json!({"modelProvider":"gemini"}));
}

#[test]
fn a_declared_key_outranks_the_invoking_shell_and_an_empty_one_fails_closed() {
    let local = [
        ("GEMINI_API_KEY", "ambient"),
        ("GOOGLE_GEMINI_BASE_URL", "http://shell"),
    ];
    let declared = environment_for(&[("GEMINI_API_KEY", "declared")], &local).assert_value();
    assert_eq!(declared["GEMINI_API_KEY"], "declared");
    assert_eq!(declared["GOOGLE_GEMINI_BASE_URL"], "http://shell");
    assert_eq!(declared["HOME"], "/home/user");
    // Antigravity reads exactly this value as the switch.
    assert_eq!(declared["AGY_CLI_DISABLE_AUTO_UPDATE"], "true");

    let native = environment_for(&[], &local).assert_value();
    assert_eq!(native["GEMINI_API_KEY"], "ambient");

    let empty = environment_for(&[("GEMINI_API_KEY", "")], &local).assert_error();
    assert!(
        empty.to_string().contains("GEMINI_API_KEY is empty"),
        "{empty}"
    );
    // A connection cannot replace the process configuration the adapter owns.
    assert!(environment_for(&[("HOME", "/elsewhere")], &[]).is_err());
}

#[test]
fn a_user_message_is_one_json_line_with_its_text_intact() {
    let text = "line one\nline \"two\" \\ é\r\n";
    let line = user_message(text);
    assert_eq!(line.iter().filter(|byte| **byte == b'\n').count(), 1);
    assert_eq!(line.last(), Some(&b'\n'));
    let record: Value = serde_json::from_slice(&line).assert_value();
    assert_eq!(record, json!({"event":"user","message":{"content":text}}));
}
