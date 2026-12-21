use std::fs;
use std::process::{Command, Output};

use openengine_cluster_protocol::{GraphSpec, RuntimePlan, UniformRuntimePlan};
use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::{Value, json};
use zeroshot_engine::native_v2_cli::{
    CliOutcome, parse_native_v2_args, try_execute_native_v2_static_with_terminal,
};
use zeroshot_engine::native_v2_wait;

#[test]
fn graph_schema_validates_a_complete_wait_verifier_and_requires_diagnostic() {
    let schema = exported_schema("graph");
    assert_eq!(
        schema,
        serde_json::to_value(schemars::schema_for!(GraphSpec)).assert_value()
    );
    let validator = jsonschema::validator_for(&schema).assert_value();
    let mut graph = wait_graph();
    serde_json::from_value::<GraphSpec>(graph.clone()).assert_value();
    validator.validate(&graph).assert_value();

    graph["root"]["children"][0]
        .as_object_mut()
        .assert_value()
        .remove("diagnostic");
    assert!(!validator.is_valid(&graph));
    assert!(serde_json::from_value::<GraphSpec>(graph).is_err());
}

#[test]
fn runtime_schema_validates_request_bindings_and_requires_harness() {
    let schema = exported_schema("runtime");
    assert_eq!(
        schema,
        serde_json::to_value(schemars::schema_for!(RuntimePlan)).assert_value()
    );
    let validator = jsonschema::validator_for(&schema).assert_value();
    let mut runtime = json!({
        "harness":"codex", "provider":"openai", "nodes":{"wait":{"kind":"request"}}
    });
    serde_json::from_value::<RuntimePlan>(runtime.clone()).assert_value();
    validator.validate(&runtime).assert_value();

    runtime.as_object_mut().assert_value().remove("harness");
    assert!(!validator.is_valid(&runtime));
    assert!(serde_json::from_value::<RuntimePlan>(runtime).is_err());

    let uniform = json!({"harness":"codex", "provider":"openai", "model":"provider-model"});
    serde_json::from_value::<UniformRuntimePlan>(uniform.clone()).assert_value();
    assert!(!validator.is_valid(&uniform));
}

#[test]
fn schema_static_dispatch_keeps_json_for_terminals_and_redirected_output() {
    for selector in ["graph", "runtime"] {
        let command = parse_native_v2_args(["schema", selector].map(Into::into)).assert_value();
        let expected = exported_schema(selector);
        for is_terminal in [false, true] {
            let mut output = Vec::new();
            assert_eq!(
                try_execute_native_v2_static_with_terminal(&command, &mut output, is_terminal)
                    .assert_value(),
                Some(CliOutcome::Completed)
            );
            assert_eq!(
                serde_json::from_slice::<Value>(&output).assert_value(),
                expected
            );
        }
    }
}

#[test]
fn invalid_schema_selectors_fail_without_json_output_or_state() {
    for arguments in [
        vec!["schema", "unknown"],
        vec!["schema", "graph", "extra"],
        vec!["schema", "runtime", "--target", "platform"],
    ] {
        let output = invoke(&arguments);
        assert!(!output.status.success(), "{arguments:?}");
        assert!(output.stdout.is_empty(), "{arguments:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("Usage: zeroshot schema"), "{stderr}");
    }
}

fn exported_schema(selector: &str) -> Value {
    let output = invoke(&["schema", selector]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let schema: Value = serde_json::from_slice(&output.stdout).assert_value();
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert!(schema["$defs"].is_object());
    assert_local_references(&schema, &schema);
    schema
}

fn assert_local_references(value: &Value, schema: &Value) {
    match value {
        Value::Object(fields) => {
            if let Some(reference) = fields.get("$ref") {
                let reference = reference.as_str().assert_value();
                let pointer = reference
                    .strip_prefix('#')
                    .assert_value_with("local reference");
                assert!(
                    schema.pointer(pointer).is_some(),
                    "unresolved reference: {reference}"
                );
            }
            for child in fields.values() {
                assert_local_references(child, schema);
            }
        }
        Value::Array(items) => {
            for child in items {
                assert_local_references(child, schema);
            }
        }
        _ => {}
    }
}

fn invoke(arguments: &[&str]) -> Output {
    let root = tempfile::tempdir().assert_value();
    let mut command = Command::new(env!("CARGO_BIN_EXE_zeroshot"));
    command.args(arguments).current_dir(root.path()).env_clear();
    // Keep native Windows process loading and instrumented CI output available.
    for key in ["SYSTEMROOT", "LLVM_PROFILE_FILE"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    for key in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_CONFIG_HOME",
        "XDG_STATE_HOME",
        "ZEROSHOT_CONFIG_DIR",
        "ZEROSHOT_STATE_DIR",
        "PATH",
    ] {
        command.env(key, root.path().join("unavailable"));
    }
    let output = command.output().assert_value();
    assert_eq!(
        fs::read_dir(root.path()).assert_value().count(),
        0,
        "command created persistent state"
    );
    output
}

fn wait_graph() -> Value {
    let state = json!({"kind":"record","fields":{
        "durationMs":{"type":{"kind":"integer"},"required":true}
    }});
    json!({
        "profile":"openengine.graph.full/v1", "initialInput":state,
        "policy":{"policy":"policy.native-v2@1","default":"deny"},
        "root":{"kind":"seq","name":"root","state":state,"promotedStatePaths":[],"children":[
            {"kind":"verifier","name":"wait","worker":native_v2_wait::WAIT_WORKER_REF,
             "input":native_v2_wait::input_schema().assert_value(),"output":{"kind":"null"},
             "signals":native_v2_wait::signal_labels().assert_value(),
             "diagnostic":native_v2_wait::diagnostic_schema().assert_value(),"attempts":1,
             "inputBindings":[{"target":["durationMs"],"value":{"source":"state","path":["durationMs"]}}],
             "writeBindings":[]},
            {"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}
        ]}
    })
}
