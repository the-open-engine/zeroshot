use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use openengine_cluster_protocol::PROTOCOL_VERSION;
use openengine_cluster_server::method_registry::METHOD_REGISTRY;
use openengine_cluster_testkit::artifacts::{
    Artifact, ArtifactError, check_artifacts, generate_artifacts, write_artifacts,
};

#[path = "schema_support/mod.rs"]
mod schema_support;
use schema_support::find_schema;

fn generated_json(artifacts: &[Artifact], suffix: &str) -> serde_json::Value {
    let artifact = artifacts
        .iter()
        .find(|artifact| artifact.relative_path.ends_with(suffix))
        .assert_value_with(&format!("missing generated artifact {suffix}"));
    serde_json::from_slice(&artifact.bytes).assert_value()
}

#[tokio::test]
async fn generated_artifacts_are_complete_and_committed_without_drift() {
    let artifacts = generate_artifacts().await;
    let paths: Vec<_> = artifacts
        .iter()
        .map(|artifact| artifact.relative_path.as_str())
        .collect();
    for required in [
        "protocol/openengine-cluster/v1/schema.json",
        "protocol/openengine-cluster/v1/graph.schema.json",
        "protocol/openengine-cluster/v1/compiled-ir.schema.json",
        "protocol/openengine-cluster/v1/openrpc.json",
        "protocol/openengine-cluster/v1/worker.schema.json",
        "docs/reference/cluster/api.md",
        "protocol/openengine-cluster/v1/fixtures/workers/positive/portable-binding.json",
        "protocol/openengine-cluster/v1/fixtures/workers/positive/artifact-receipt.json",
        "protocol/openengine-cluster/v1/fixtures/workers/negative/bearer-token.json",
        "protocol/openengine-cluster/v1/fixtures/graph/positive/full-all-nodes.json",
        "protocol/openengine-cluster/v1/fixtures/graph/positive/single-worker.json",
        "protocol/openengine-cluster/v1/fixtures/graph/canonical/base.canonical.json",
        "protocol/openengine-cluster/v1/fixtures/graph/canonical/base.sha256",
        "protocol/openengine-cluster/v1/fixtures/graph/negative/unknown-node.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/positive/basic.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/positive/binding-channels.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/positive/guard-k-of-n.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/positive/map-item-k-of-map.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/positive/loop-and-group.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/positive/join-first.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/positive/nested-structural-folds.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/duplicate-node.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/terminal-fallthrough.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/illegal-control-selector.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/undefined-read.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/cyclic-read.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/type-mismatch.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/dead-choice.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/dead-otherwise.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/non-exhaustive-choice.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/unsatisfiable-loop.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/invalid-quorum.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/parallel-write-conflict.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/unsafe-promotion.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/impossible-map-outcomes.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/registry-not-found.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/registry-version-unavailable.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/registry-descriptor-contract.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/registry-descriptor-identity.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/registry-graph-profile.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/registry-input.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/registry-output.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/registry-verifier-contract.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/registry-signal-field.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/registry-signal-labels.json",
        "protocol/openengine-cluster/v1/fixtures/verifier/negative/registry-diagnostic.json",
        "protocol/openengine-cluster/v1/goldens/initialize.ndjson",
        "protocol/openengine-cluster/v1/goldens/get-empty.ndjson",
        "protocol/openengine-cluster/v1/goldens/admission-lifecycle.ndjson",
        "protocol/openengine-cluster/v1/goldens/admission-errors.ndjson",
        "protocol/openengine-cluster/v1/goldens/lifecycle-controls.ndjson",
        "protocol/openengine-cluster/v1/goldens/lifecycle-delete.ndjson",
        "protocol/openengine-cluster/v1/goldens/logs-session.json",
        "protocol/openengine-cluster/v1/fixtures/logs/logs-params.json",
        "protocol/openengine-cluster/v1/fixtures/logs/logs-closed.json",
        "protocol/openengine-cluster/v1/fixtures/logs/log-record.json",
    ] {
        assert!(paths.contains(&required), "missing {required}");
    }
    let unique: std::collections::BTreeSet<_> = paths.iter().copied().collect();
    assert_eq!(unique.len(), paths.len(), "artifact paths must be unique");
    for artifact in &artifacts {
        if artifact
            .relative_path
            .ends_with("/canonical/base.canonical.json")
        {
            assert!(
                !artifact.bytes.ends_with(b"\n"),
                "canonical-byte golden must contain exactly the hashed bytes"
            );
        } else {
            assert!(
                artifact.bytes.ends_with(b"\n"),
                "{} must be newline terminated",
                artifact.relative_path
            );
        }
    }

    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .assert_value()
        .parent()
        .assert_value()
        .to_path_buf();
    check_artifacts(&workspace)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
}

#[tokio::test]
async fn generated_artifacts_keep_exact_bytes_with_autocrlf_checkout() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .assert_value()
        .as_nanos();
    let workspace = std::env::temp_dir().join(format!(
        "openengine-artifact-checkout-{}-{unique}",
        std::process::id()
    ));
    write_artifacts(&workspace).await.assert_value();
    fs::write(
        workspace.join(".gitattributes"),
        include_bytes!("../../../.gitattributes"),
    )
    .assert_value();
    let git = |arguments: &[&str]| {
        let output = std::process::Command::new("git")
            .args(["-c", "core.autocrlf=true", "-c", "core.safecrlf=false"])
            .args(arguments)
            .current_dir(&workspace)
            .output()
            .assert_value();
        assert!(
            output.status.success(),
            "git {arguments:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init"]);
    git(&["add", "."]);
    for artifact in generate_artifacts().await {
        fs::remove_file(workspace.join(artifact.relative_path)).assert_value();
    }
    git(&["checkout-index", "--all"]);
    let result = check_artifacts(&workspace).await;
    fs::remove_dir_all(workspace).assert_value();
    result.unwrap_or_else(|error| panic!("{error}"));
}

#[tokio::test]
async fn openrpc_exposes_only_the_implemented_protocol_methods() {
    let artifacts = generate_artifacts().await;
    let openrpc = artifacts
        .iter()
        .find(|artifact| artifact.relative_path.ends_with("/openrpc.json"))
        .assert_value();
    let openrpc: serde_json::Value = serde_json::from_slice(&openrpc.bytes).assert_value();
    let methods: Vec<_> = openrpc
        .assert_key("methods")
        .as_array()
        .assert_value()
        .iter()
        .map(|method| method.assert_key("name").as_str().assert_value())
        .collect();
    let registry_methods = METHOD_REGISTRY
        .iter()
        .map(|descriptor| descriptor.name)
        .collect::<Vec<_>>();
    assert_eq!(methods, registry_methods);
    for component in [
        "GraphSpec",
        "CompiledGraphIr",
        "GraphDiagnostic",
        "StructuralBounds",
        "ArtifactRef",
        "WorkerDescriptor",
        "WorkerOutcome",
    ] {
        assert!(
            openrpc
                .assert_key("components")
                .assert_key("schemas")
                .get(component)
                .is_some()
        );
    }
}

#[tokio::test]
async fn openrpc_vector_parameters_resolve_in_the_generated_schema() {
    let artifacts = generate_artifacts().await;
    let openrpc = generated_json(&artifacts, "/openrpc.json");
    let schema = generated_json(&artifacts, "/schema.json");
    for (method_name, parameter_name, pointer) in [
        (
            "run/vectors",
            "after",
            "/$defs/RunVectorsParams/properties/after",
        ),
        ("run/vector", "id", "/$defs/VectorId"),
        (
            "run/resume",
            "runtime",
            "/$defs/RunResumeParams/properties/runtime",
        ),
    ] {
        let method = openrpc
            .assert_key("methods")
            .as_array()
            .assert_value()
            .iter()
            .find(|method| method.assert_key("name") == method_name)
            .assert_value();
        let parameter = method
            .assert_key("params")
            .as_array()
            .assert_value()
            .iter()
            .find(|parameter| parameter.assert_key("name") == parameter_name)
            .assert_value();
        let reference = parameter
            .assert_key("schema")
            .assert_key("$ref")
            .as_str()
            .assert_value();
        assert_eq!(reference, format!("schema.json#{pointer}"));
        assert!(schema.pointer(pointer).is_some());
    }
    let vector_id = schema.assert_key("$defs").assert_key("VectorId");
    assert_eq!(vector_id.assert_key("type"), "string");
    assert_eq!(
        schema
            .pointer("/$defs/RunVectorsParams/properties/after/anyOf/0/$ref")
            .assert_value(),
        "#/$defs/VectorId"
    );
}

#[tokio::test]
async fn openrpc_steer_parameter_references_resolve_and_enforce_their_contracts() {
    let artifacts = generate_artifacts().await;
    let openrpc = generated_json(&artifacts, "/openrpc.json");
    let schema = generated_json(&artifacts, "/schema.json");
    let (method_index, method) = openrpc
        .assert_key("methods")
        .as_array()
        .assert_value()
        .iter()
        .enumerate()
        .find(|(_, method)| method.assert_key("name") == "run/steer")
        .assert_value();
    let parameter_index = method
        .assert_key("params")
        .as_array()
        .assert_value()
        .iter()
        .position(|parameter| parameter.assert_key("name") == "text")
        .assert_value();
    let mode_index = method
        .assert_key("params")
        .as_array()
        .assert_value()
        .iter()
        .position(|parameter| parameter.assert_key("name") == "mode")
        .assert_value();
    let mode = &method.assert_key("params")[mode_index];
    assert_eq!(mode.assert_key("required"), false);
    assert_eq!(mode.assert_key("schema").assert_key("default"), "standing");
    let node_index = method
        .assert_key("params")
        .as_array()
        .assert_value()
        .iter()
        .position(|parameter| parameter.assert_key("name") == "node")
        .assert_value();
    assert_eq!(
        method.assert_key("params")[node_index].assert_key("required"),
        false
    );
    let options = jsonschema::options()
        .with_resource(
            "https://protocol.test/openrpc.json",
            jsonschema::Resource::from_contents(openrpc).assert_value(),
        )
        .with_resource(
            "https://protocol.test/schema.json",
            jsonschema::Resource::from_contents(schema).assert_value(),
        );
    let validator = options
        .build(&serde_json::json!({
            "$ref": format!("https://protocol.test/openrpc.json#/methods/{method_index}/params/{parameter_index}/schema")
        }))
        .assert_value();
    let mut text = "x".repeat(openengine_cluster_protocol::MAX_NODE_INSTRUCTIONS_BYTES);
    assert!(validator.is_valid(&serde_json::json!(&text)));
    text.push('x');
    assert!(!validator.is_valid(&serde_json::json!(text)));
    for invalid in [serde_json::json!(""), serde_json::json!(42)] {
        assert!(!validator.is_valid(&invalid));
    }

    let validator = options.build(&serde_json::json!({
        "$ref": format!("https://protocol.test/openrpc.json#/methods/{method_index}/params/{node_index}/schema")
    })).assert_value();
    for valid in [serde_json::json!("e2e_tester"), serde_json::json!(null)] {
        assert!(validator.is_valid(&valid));
    }
    for invalid in [
        serde_json::json!("bad/name"),
        serde_json::json!(""),
        serde_json::json!(42),
    ] {
        assert!(!validator.is_valid(&invalid));
    }

    let validator = options
        .build(&serde_json::json!({
            "$ref": format!("https://protocol.test/openrpc.json#/methods/{method_index}/params/{mode_index}/schema")
        }))
        .assert_value();
    for valid in ["once", "standing"] {
        assert!(validator.is_valid(&serde_json::json!(valid)));
    }
    for invalid in [
        serde_json::json!(""),
        serde_json::json!("ONCE"),
        serde_json::json!("persistent"),
        serde_json::json!(42),
        serde_json::json!(null),
    ] {
        assert!(!validator.is_valid(&invalid));
    }
}

#[tokio::test]
async fn openrpc_resume_runtime_references_resolve_and_validate_replacements() {
    let artifacts = generate_artifacts().await;
    let openrpc = generated_json(&artifacts, "/openrpc.json");
    let schema = generated_json(&artifacts, "/schema.json");
    let options = jsonschema::options()
        .with_resource(
            "https://protocol.test/openrpc.json",
            jsonschema::Resource::from_contents(openrpc.clone()).assert_value(),
        )
        .with_resource(
            "https://protocol.test/schema.json",
            jsonschema::Resource::from_contents(schema).assert_value(),
        );
    for method_name in ["run/resume", "run/resume_requirements"] {
        let (method_index, method) = openrpc
            .assert_key("methods")
            .as_array()
            .assert_value()
            .iter()
            .enumerate()
            .find(|(_, method)| method.assert_key("name") == method_name)
            .assert_value();
        let parameter_index = method
            .assert_key("params")
            .as_array()
            .assert_value()
            .iter()
            .position(|parameter| parameter.assert_key("name") == "runtime")
            .assert_value();
        let validator = options.build(&serde_json::json!({
            "$ref": format!("https://protocol.test/openrpc.json#/methods/{method_index}/params/{parameter_index}/schema")
        })).assert_value();
        let mut replacement = serde_json::json!({"kind":"uniform","runtime":{
            "harness":"codex","provider":"openai","model":"replacement",
            "maxConcurrency":65_536,"contextWindow":10_000_000,"maxTokens":1
        }});
        assert!(validator.is_valid(&replacement));
        replacement["runtime"]["maxConcurrency"] = serde_json::json!(65_537);
        assert!(!validator.is_valid(&replacement));
        replacement["runtime"]["maxConcurrency"] = serde_json::json!(1);
        replacement["runtime"]["maxTokens"] = serde_json::json!(0);
        assert!(!validator.is_valid(&replacement));
        for invalid in [serde_json::json!({}), serde_json::json!({"kind":"other"})] {
            assert!(!validator.is_valid(&invalid));
        }
        assert_eq!(
            validator.is_valid(&serde_json::Value::Null),
            method_name == "run/resume"
        );
    }
}

#[tokio::test]
async fn openrpc_recovery_methods_match_the_authoritative_schema() {
    let artifacts = generate_artifacts().await;
    let openrpc = generated_json(&artifacts, "/openrpc.json");
    let schema = generated_json(&artifacts, "/schema.json");
    let definitions = schema.assert_key("$defs");

    for (method_name, params_type, result_type) in [
        (
            "run/checkpoints",
            "RunCheckpointsParams",
            "RunCheckpointsResult",
        ),
        (
            "run/resume_requirements",
            "RunResumeRequirementsParams",
            "RunResumeRequirementsResult",
        ),
        ("run/resume", "RunResumeParams", "RunResumeResult"),
        (
            "run/discard_workspace",
            "RunDiscardWorkspaceParams",
            "RunDiscardWorkspaceResult",
        ),
    ] {
        let method = openrpc
            .assert_key("methods")
            .as_array()
            .assert_value()
            .iter()
            .find(|method| method.assert_key("name") == method_name)
            .assert_value_with(&format!("OpenRPC is missing {method_name}"));
        let parameter_definition = definitions.assert_key(params_type);
        let properties = parameter_definition
            .assert_key("properties")
            .as_object()
            .assert_value();
        let required = parameter_definition
            .assert_key("required")
            .as_array()
            .assert_value();
        let parameters = method.assert_key("params").as_array().assert_value();
        assert_eq!(
            parameters.len(),
            properties.len(),
            "OpenRPC parameter count drifted from {params_type}"
        );
        for (name, property_schema) in properties {
            let parameter = parameters
                .iter()
                .find(|parameter| parameter.assert_key("name") == name)
                .assert_value_with(&format!("OpenRPC {method_name} is missing {name}"));
            assert_eq!(
                parameter.assert_key("required"),
                required.contains(&serde_json::Value::String(name.clone())),
                "OpenRPC required flag drifted for {method_name}.{name}"
            );
            if matches!(
                (method_name, name.as_str()),
                ("run/resume" | "run/resume_requirements", "runtime")
                    | ("run/resume", "answerVectorId")
            ) {
                assert_eq!(
                    parameter.assert_key("schema"),
                    &serde_json::json!({"$ref":format!("schema.json#/$defs/{params_type}/properties/{name}")})
                );
            } else {
                assert_eq!(
                    parameter.assert_key("schema"),
                    property_schema,
                    "OpenRPC schema drifted for {method_name}.{name}"
                );
            }
        }

        let result_reference = method
            .assert_key("result")
            .assert_key("schema")
            .assert_key("$ref")
            .as_str()
            .assert_value();
        assert_eq!(
            result_reference,
            format!("schema.json#/$defs/{result_type}")
        );
        assert!(
            definitions.get(result_type).is_some(),
            "OpenRPC {method_name} result reference is absent from schema.json"
        );
    }
}

#[tokio::test]
async fn openrpc_apply_controls_match_the_authoritative_apply_schema() {
    let artifacts = generate_artifacts().await;
    let openrpc = generated_json(&artifacts, "/openrpc.json");
    let schema = generated_json(&artifacts, "/schema.json");
    let apply = openrpc
        .assert_key("methods")
        .as_array()
        .assert_value()
        .iter()
        .find(|method| method.assert_key("name") == "apply")
        .assert_value();

    for property in ["dryRun", "ifGeneration", "idempotencyKey"] {
        let advertised = apply
            .assert_key("params")
            .as_array()
            .assert_value()
            .iter()
            .find(|parameter| parameter.assert_key("name") == property)
            .assert_value_with(&format!("OpenRPC apply is missing {property}"));
        assert_eq!(
            advertised.assert_key("schema"),
            schema
                .assert_key("$defs")
                .assert_key("ApplyParams")
                .assert_key("properties")
                .assert_key(property),
            "OpenRPC drifted from ApplyParams for {property}"
        );
    }

    let idempotency_schema = apply
        .assert_key("params")
        .as_array()
        .assert_value()
        .iter()
        .find(|parameter| parameter.assert_key("name") == "idempotencyKey")
        .assert_value()
        .assert_key("schema")
        .clone();
    assert!(
        !jsonschema::validator_for(&idempotency_schema)
            .assert_value()
            .is_valid(&serde_json::json!("bad\nkey")),
        "OpenRPC must reject idempotency-key control characters"
    );
}

#[tokio::test]
async fn openrpc_exposes_closed_lifecycle_controls() {
    let artifacts = generate_artifacts().await;
    let openrpc = generated_json(&artifacts, "/openrpc.json");
    let schema = generated_json(&artifacts, "/schema.json");
    for (method_name, required) in [
        ("update", vec!["ifGeneration", "idempotencyKey"]),
        ("stop", vec!["mode", "ifGeneration", "idempotencyKey"]),
    ] {
        let method = openrpc
            .assert_key("methods")
            .as_array()
            .assert_value()
            .iter()
            .find(|method| method.assert_key("name") == method_name)
            .assert_value();
        for name in required {
            assert_eq!(
                method
                    .assert_key("params")
                    .as_array()
                    .assert_value()
                    .iter()
                    .find(|parameter| parameter.assert_key("name") == name)
                    .assert_value()
                    .assert_key("required"),
                true
            );
        }
    }
    let mut update_schema = schema
        .assert_key("$defs")
        .assert_key("UpdateParams")
        .clone();
    update_schema
        .as_object_mut()
        .assert_value()
        .insert("$defs".to_owned(), schema.assert_key("$defs").clone());
    let update_validator = jsonschema::validator_for(&update_schema).assert_value();
    let update_method = openrpc
        .assert_key("methods")
        .as_array()
        .assert_value()
        .iter()
        .find(|method| method.assert_key("name") == "update")
        .assert_value();
    let advertised_update_validator =
        jsonschema::validator_for(update_method.assert_key("x-params-schema")).assert_value();
    let empty_operational_update = serde_json::json!({
        "ifGeneration":1,"idempotencyKey":"empty"
    });
    assert!(!update_validator.is_valid(&empty_operational_update));
    assert!(!advertised_update_validator.is_valid(&empty_operational_update));
    assert!(advertised_update_validator.is_valid(&serde_json::json!({
        "suspended":true,"ifGeneration":1,"idempotencyKey":"suspend"
    })));
    assert!(!update_validator.is_valid(&serde_json::json!({
        "labels":null,"ifGeneration":1,"idempotencyKey":"null"
    })));
    assert!(!update_validator.is_valid(&serde_json::json!({
        "graph":{},"ifGeneration":1,"idempotencyKey":"graph"
    })));
}

#[tokio::test]
async fn schema_is_derived_from_canonical_envelopes_with_required_success_ids() {
    let artifacts = generate_artifacts().await;
    let schema = find_schema(&artifacts);
    let definitions = schema.assert_key("$defs").as_object().assert_value();

    assert!(
        definitions
            .keys()
            .any(|name| name.starts_with("JsonRpcRequest"))
    );
    assert!(
        definitions
            .keys()
            .any(|name| name.starts_with("JsonRpcSuccess"))
    );
    assert!(
        definitions
            .keys()
            .any(|name| name.starts_with("JsonRpcResponse"))
    );
    assert!(
        !definitions
            .keys()
            .any(|name| name.contains("EnvelopeSchema"))
    );

    for definition in definitions
        .iter()
        .filter(|(name, _)| name.starts_with("JsonRpcSuccess"))
        .map(|(_, definition)| definition)
    {
        assert!(
            definition
                .assert_key("required")
                .as_array()
                .assert_value()
                .contains(&serde_json::json!("id"))
        );
        assert_eq!(
            definition
                .assert_key("properties")
                .assert_key("id")
                .assert_key("$ref"),
            "#/$defs/RequestId"
        );
    }

    assert_eq!(
        definitions
            .get("InitializeParams")
            .assert_value()
            .assert_key("properties")
            .assert_key("protocolVersion")
            .assert_key("const"),
        PROTOCOL_VERSION
    );
}

#[tokio::test]
async fn artifact_check_fails_on_byte_drift_and_missing_files() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .assert_value()
        .as_nanos();
    let workspace = std::env::temp_dir().join(format!(
        "openengine-cluster-artifact-test-{}-{unique}",
        std::process::id()
    ));
    write_artifacts(&workspace).await.assert_value();

    let schema = workspace.join("protocol/openengine-cluster/v1/schema.json");
    fs::write(&schema, b"drift\n").assert_value();
    assert!(matches!(
        check_artifacts(&workspace).await,
        Err(ArtifactError::Drift(path)) if path == schema
    ));

    fs::remove_file(&schema).assert_value();
    assert!(matches!(
        check_artifacts(&workspace).await,
        Err(ArtifactError::Missing(path)) if path == schema
    ));
    fs::remove_dir_all(workspace).assert_value();
}

use openengine_cluster_testkit::assertions::{AssertValue, JsonAt};
