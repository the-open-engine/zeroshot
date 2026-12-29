use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::json;

use super::*;

#[path = "tests/review_responses.rs"]
mod review_responses;

fn worker_contract() -> NodeResponseContract {
    NodeResponseContract::Worker {
        output: serde_json::from_value(json!({
            "kind": "record",
            "fields": {
                "answer": { "type": { "kind": "integer" }, "required": true }
            }
        }))
        .assert_value(),
    }
}

#[test]
fn both_roles_get_shared_guidance_once_and_only_their_own_instructions() {
    let instructions = NodeInstructions::new("Assess a custom project's behavior.").assert_value();
    let input = json!({"task":"custom review"});
    let verifier = NodeResponseContract::Verifier {
        output: PayloadType::Null,
        signals: BTreeMap::new(),
        diagnostic: PayloadType::Null,
    };
    for contract in [verifier, worker_contract()] {
        let native = render_agent_prompt(&instructions, &input, &contract).assert_value();
        assert!(native.contains(&serde_json::to_string(&contract).assert_value()));
        let schema = render_agent_prompt_with_schema(
            &instructions,
            &input,
            &contract,
            ProviderSchemaDialect::Standard,
        )
        .assert_value();
        for prompt in [native, schema] {
            assert!(prompt.contains(instructions.as_str()));
            assert!(prompt.contains(&input.to_string()));
            assert_eq!(prompt.matches("Check for compatible tools").count(), 1);
            assert!(prompt.contains("`$ZEROSHOT_TOOLS/bin`"));
            assert!(prompt.contains("supports concurrent access"));
            assert!(prompt.contains("verified Git-ignored paths"));
            assert!(prompt.contains("Check resource usage before heavy work"));
            let is_verifier = matches!(contract, NodeResponseContract::Verifier { .. });
            assert_eq!(
                prompt.contains("Runtime-owned verifier guidance:"),
                is_verifier
            );
            assert_eq!(
                prompt.contains("Runtime-owned worker guidance:"),
                !is_verifier
            );
            assert_eq!(prompt.contains("fix it and run the checks"), is_verifier);
            assert_eq!(
                prompt.contains("Use separate paths or service instances"),
                is_verifier
            );
            assert_eq!(
                prompt.contains("Keep reviewed material intact"),
                is_verifier
            );
            assert_eq!(
                prompt.contains("prerequisites downstream nodes need"),
                !is_verifier
            );
            assert!(!prompt.contains("rejected"));
            assert!(!prompt.contains("blocked"));
        }
    }
}

#[test]
fn schema_rendering_shows_the_provider_schema_and_never_the_contract() {
    let instructions = NodeInstructions::new("Change the workspace.").assert_value();
    let input = json!({"task":"change the workspace"});
    let contract = worker_contract();
    let schema = contract.provider_schema(ProviderSchemaDialect::Standard);
    let schema_json = serde_json::to_string(&schema).assert_value();

    let prompt = render_agent_prompt_with_schema(
        &instructions,
        &input,
        &contract,
        ProviderSchemaDialect::Standard,
    )
    .assert_value();
    assert!(prompt.contains(instructions.as_str()));
    assert!(prompt.contains(&input.to_string()));
    assert!(prompt.contains("Runtime-owned response schema:"));
    assert!(prompt.contains(&schema_json));
    assert!(!prompt.contains("Runtime-owned response contract:"));
    assert!(!prompt.contains("\"kind\":\"worker\""));
    assert!(prompt.contains("never return the schema itself"));

    let error = NodeResponseError::new("output is not an integer".to_owned());
    let correction = render_agent_correction_with_schema(
        &contract,
        &error,
        None,
        ProviderSchemaDialect::Standard,
    )
    .assert_value();
    assert!(correction.contains("output is not an integer"));
    assert!(correction.contains("Response schema:"));
    assert!(correction.contains(&schema_json));
    assert!(!correction.contains("Response contract:"));
    assert!(!correction.contains("\"kind\":\"worker\""));
}

#[test]
fn schema_rendering_reflects_the_selected_dialect() {
    let instructions = NodeInstructions::new("Change the workspace.").assert_value();
    // An optional integer field distinguishes the dialects: strict mode requires the field and
    // admits an explicit null, while the neutral dialect leaves it optional.
    let contract = NodeResponseContract::Worker {
        output: serde_json::from_value(json!({
            "kind": "record",
            "fields": {
                "answer": { "type": { "kind": "integer" }, "required": true },
                "note": { "type": { "kind": "integer" }, "required": false }
            }
        }))
        .assert_value(),
    };
    let strict = render_agent_prompt_with_schema(
        &instructions,
        &Value::Null,
        &contract,
        ProviderSchemaDialect::OpenAiStrict,
    )
    .assert_value();
    let neutral = render_agent_prompt_with_schema(
        &instructions,
        &Value::Null,
        &contract,
        ProviderSchemaDialect::Standard,
    )
    .assert_value();
    assert_ne!(strict, neutral);
    assert!(
        strict.contains(
            &serde_json::to_string(&contract.provider_schema(ProviderSchemaDialect::OpenAiStrict))
                .assert_value()
        )
    );
    assert!(
        neutral.contains(
            &serde_json::to_string(&contract.provider_schema(ProviderSchemaDialect::Standard))
                .assert_value()
        )
    );
}

#[test]
fn schema_resolution_correction_carries_the_schema_instead_of_the_contract() {
    let contract = worker_contract();
    let response = resolve_agent_response_with_schema(
        &contract,
        "not json",
        ProviderSchemaDialect::Standard,
        None,
    )
    .assert_value();
    match response {
        AgentResponse::Correction { prompt, .. } => {
            assert!(prompt.contains("Response schema:"));
            assert!(!prompt.contains("\"kind\":\"worker\""));
        }
        AgentResponse::Complete(_) => panic!("malformed JSON must request a correction"),
    }
}

#[test]
fn dialect_resolution_keeps_the_contract_correction_for_native_schema_lanes() {
    let contract = worker_contract();
    let response = resolve_agent_response_with_dialect(
        &contract,
        "not json",
        ProviderSchemaDialect::OpenAiStrict,
        None,
    )
    .assert_value();
    match response {
        AgentResponse::Correction { prompt, .. } => {
            assert!(prompt.contains("Response contract:"));
            assert!(prompt.contains("\"kind\":\"worker\""));
        }
        AgentResponse::Complete(_) => panic!("malformed JSON must request a correction"),
    }
}

#[test]
fn native_schema_lanes_keep_the_contract_prompt_byte_for_byte() {
    // `render_agent_prompt` remains the renderer for Codex and Copilot (including the GitHub
    // lane). Claude selects native tool delivery; the Pi schema renderer is additive. This prompt stays
    // byte-identical; any drift in the shared renderer fails this exact comparison rather than a
    // substring probe.
    let instructions = NodeInstructions::new("Change the workspace.").assert_value();
    let input = json!({"task":"change the workspace"});
    let contract = worker_contract();
    let prompt = render_agent_prompt(&instructions, &input, &contract).assert_value();
    let expected = concat!(
        "Execute this graph node using the shared workspace.\n",
        "Authored instructions:\n",
        "Change the workspace.\n",
        "Runtime-owned workspace guidance:\n",
        "Other nodes may run concurrently. Check for compatible tools, dependencies, build outputs, ",
        "and images before downloading, installing, or rebuilding. Reuse them when they match the ",
        "current inputs.\n\n",
        "When available, use `$ZEROSHOT_TOOLS` for reusable files outside the workspace, including ",
        "standalone libraries, SDKs, downloaded assets, and build caches. Put standalone executables ",
        "in `$ZEROSHOT_TOOLS/bin`. Otherwise, use an executable user path such as `$HOME/.local/bin`. ",
        "Avoid installing executables in `/tmp`, which may be `noexec`.\n\n",
        "Use separate paths for different tool versions. Share writable caches only when the tool ",
        "supports concurrent access. Keep reviewed material in the workspace. Store generated files ",
        "needed after checkpoint restore in the workspace too, using verified Git-ignored paths in ",
        "Git checkouts.\n\n",
        "Check resource usage before heavy work and limit parallelism. If resources run low, remove ",
        "your own obsolete, reproducible outputs and retry with lower resource settings. Preserve ",
        "files and services other nodes need.\n",
        "Runtime-owned worker guidance:\n",
        "Follow the repository's documented setup using its manifests and lockfiles. Confirm ",
        "setup succeeds and leave dependencies where the repository expects them. Prepare ",
        "the builds and other prerequisites downstream nodes need. Provide their paths, ",
        "relevant settings, and source state.\n",
        "Input JSON:\n",
        "{\"task\":\"change the workspace\"}\n",
        "Runtime-owned response contract:\n",
        "{\"kind\":\"worker\",\"output\":{\"kind\":\"record\",\"fields\":{\"answer\":{\"type\":{\"kind\":\"integer\"},\"required\":true}}}}\n",
        "The response contract describes the required type; never return the contract itself. ",
        "Return only JSON with no Markdown or commentary. The provider response must be exactly ",
        "an object with one field named response. For a worker, response contains the output ",
        "value; an output contract of {\"kind\":\"null\"} requires the literal null inside ",
        "{\"response\":null}. For a verifier, response contains exactly an object with output, ",
        "signals, and diagnostic; every signal must use one of its declared labels."
    );
    assert_eq!(prompt, expected);
    assert!(!prompt.contains("Runtime-owned response schema:"));
}

#[test]
fn agent_response_reports_mechanical_json_and_payload_errors() {
    let contract = worker_contract();
    let malformed = contract
        .parse_agent_response("not json")
        .err()
        .assert_value();
    assert!(
        malformed
            .to_string()
            .starts_with("final response is not valid JSON:")
    );

    assert_eq!(
        contract.parse_agent_response(r#"{"answer":"wrong"}"#),
        Err(NodeResponseError::new(
            "output $.answer must be a integer".to_owned()
        ))
    );
    assert!(matches!(
        contract.parse_agent_response(r#"{"answer":42}"#).assert_value(),
        WorkerOutcome::Verified { output, .. } if output == json!({"answer": 42})
    ));
}

#[test]
fn provider_schema_closes_the_transport_and_preserves_optional_fields() {
    let contract = NodeResponseContract::Worker {
        output: serde_json::from_value(json!({
            "kind": "record",
            "fields": {
                "answer": { "type": { "kind": "integer" }, "required": true },
                "notes": {
                    "type": {
                        "kind": "array",
                        "items": { "kind": "enum", "values": ["ripe", "fresh"] }
                    },
                    "required": false
                }
            }
        }))
        .assert_value(),
    };

    assert_eq!(
        contract.provider_schema(ProviderSchemaDialect::Standard),
        json!({
            "type": "object",
            "properties": {
                "response": {
                    "type": "object",
                    "properties": {
                        "answer": { "type": "integer" },
                        "notes": {
                            "type": "array",
                            "items": {
                                "type": "string",
                                "enum": ["fresh", "ripe"]
                            }
                        }
                    },
                    "required": ["answer"],
                    "additionalProperties": false
                }
            },
            "required": ["response"],
            "additionalProperties": false
        })
    );
}

#[test]
fn provider_schema_covers_every_payload_kind_and_the_verifier_shape() {
    for (payload, expected) in [
        (PayloadType::Null, json!({"type":"null"})),
        (PayloadType::Boolean, json!({"type":"boolean"})),
        (PayloadType::Integer, json!({"type":"integer"})),
        (PayloadType::Number, json!({"type":"number"})),
        (PayloadType::String, json!({"type":"string"})),
    ] {
        let contract = NodeResponseContract::Worker { output: payload };
        assert_eq!(
            contract
                .provider_schema(ProviderSchemaDialect::Standard)
                .pointer("/properties/response")
                .assert_value(),
            &expected
        );
    }

    let verifier = NodeResponseContract::Verifier {
        output: PayloadType::Null,
        signals: BTreeMap::from([(
            FieldName::new("verdict").assert_value(),
            NonEmptyEnumSet::new(vec![
                EnumLabel::new("rejected").assert_value(),
                EnumLabel::new("accepted").assert_value(),
            ])
            .assert_value(),
        )]),
        diagnostic: PayloadType::Boolean,
    };
    let schema = verifier.provider_schema(ProviderSchemaDialect::Standard);
    let response = schema.pointer("/properties/response").assert_value();
    assert_eq!(
        response.pointer("/required").assert_value(),
        &json!(["diagnostic", "output", "signals"])
    );
    assert_eq!(
        response.pointer("/properties/output").assert_value(),
        &json!({"type":"null"})
    );
    assert_eq!(
        response
            .pointer("/properties/signals/properties/verdict")
            .assert_value(),
        &json!({"type":"string", "enum":["accepted", "rejected"]})
    );
    assert_eq!(
        response.pointer("/properties/diagnostic").assert_value(),
        &json!({"type":"boolean"})
    );
}

#[test]
fn openai_schema_requires_every_field_and_normalizes_optional_nulls() {
    let contract = NodeResponseContract::Worker {
        output: serde_json::from_value(json!({
            "kind": "record",
            "fields": {
                "required": { "type": { "kind": "boolean" }, "required": true },
                "optional": { "type": { "kind": "string" }, "required": false }
            }
        }))
        .assert_value(),
    };

    let schema = contract.provider_schema(ProviderSchemaDialect::OpenAiStrict);
    assert_eq!(
        schema
            .pointer("/properties/response/required")
            .assert_value(),
        &json!(["optional", "required"])
    );
    assert_eq!(
        schema
            .pointer("/properties/response/properties/optional")
            .assert_value(),
        &json!({ "anyOf": [{ "type": "string" }, { "type": "null" }] })
    );
    assert!(matches!(
        resolve_agent_response_with_dialect(
            &contract,
            r#"{"response":{"required":true,"optional":null}}"#,
            ProviderSchemaDialect::OpenAiStrict,
         None,)
        .assert_value(),
        AgentResponse::Complete(WorkerOutcome::Verified { output, .. })
            if output == json!({"required": true})
    ));
}

#[test]
fn openai_normalizes_optional_nulls_recursively() {
    let contract = NodeResponseContract::Worker {
        output: serde_json::from_value(json!({
            "kind": "record",
            "fields": {
                "items": {
                    "type": {
                        "kind": "array",
                        "items": {
                            "kind": "record",
                            "fields": {
                                "note": { "type": { "kind": "string" }, "required": false }
                            }
                        }
                    },
                    "required": true
                }
            }
        }))
        .assert_value(),
    };

    assert!(matches!(
        resolve_agent_response_with_dialect(
            &contract,
            r#"{"response":{"items":[{"note":null},{"note":"kept"}]}}"#,
            ProviderSchemaDialect::OpenAiStrict,
         None,)
        .assert_value(),
        AgentResponse::Complete(WorkerOutcome::Verified { output, .. })
            if output == json!({"items": [{}, {"note": "kept"}]})
    ));
}

#[test]
fn openai_distinguishes_optional_null_values_from_omission() {
    let contract = NodeResponseContract::Worker {
        output: serde_json::from_value(json!({
            "kind": "record",
            "fields": {
                "nothing": { "type": { "kind": "null" }, "required": false }
            }
        }))
        .assert_value(),
    };

    let schema = contract.provider_schema(ProviderSchemaDialect::OpenAiStrict);
    assert_eq!(
        schema
            .pointer("/properties/response/properties/nothing")
            .assert_value(),
        &json!({
            "anyOf": [
                { "type": "null" },
                {
                    "type": "string",
                    "enum": [OPENAI_OPTIONAL_NULL_OMISSION],
                    "description": "Use this sentinel when the optional field is omitted."
                }
            ]
        })
    );
    assert!(matches!(
        resolve_agent_response_with_dialect(
            &contract,
            r#"{"response":{"nothing":null}}"#,
            ProviderSchemaDialect::OpenAiStrict,
         None,)
        .assert_value(),
        AgentResponse::Complete(WorkerOutcome::Verified { output, .. })
            if output == json!({"nothing": null})
    ));

    let omitted = serde_json::to_string(&json!({
        "response": { "nothing": OPENAI_OPTIONAL_NULL_OMISSION }
    }))
    .assert_value();
    assert!(matches!(
        resolve_agent_response_with_dialect(
            &contract,
            &omitted,
            ProviderSchemaDialect::OpenAiStrict,
         None,)
        .assert_value(),
        AgentResponse::Complete(WorkerOutcome::Verified { output, .. })
            if output == json!({})
    ));
}

#[test]
fn provider_envelope_is_unwrapped_before_authoritative_validation() {
    let contract = worker_contract();
    assert!(matches!(
        resolve_agent_response(&contract, r#"{"response":{"answer":42}}"#).assert_value(),
        AgentResponse::Complete(WorkerOutcome::Verified { output, .. })
            if output == json!({"answer": 42})
    ));
    assert!(matches!(
        resolve_agent_response(&contract, r#"{"answer":42}"#).assert_value(),
        AgentResponse::Correction { .. }
    ));
    assert!(matches!(
        resolve_agent_response(&contract, r#"{"response":{"answer":42},"extra":true}"#)
            .assert_value(),
        AgentResponse::Correction { .. }
    ));
}

#[test]
fn verifier_response_requires_an_object_while_worker_arrays_remain_valid() {
    let contract = verifier_contract();
    let envelope: Value = serde_json::from_str(&valid_verifier_envelope()).assert_value();
    let verifier = envelope["response"].clone();
    assert!(matches!(
        contract.parse_agent_value(verifier.clone()).assert_value(),
        WorkerOutcome::Verifier { .. }
    ));
    let positional = json!([
        verifier["output"],
        verifier["signals"],
        verifier["diagnostic"]
    ]);
    assert!(contract.parse_agent_value(positional.clone()).is_err());
    assert!(matches!(
        resolve_agent_response(&contract, &json!({"response":positional}).to_string())
            .assert_value(),
        AgentResponse::Correction { .. }
    ));

    let worker = NodeResponseContract::Worker {
        output: PayloadType::Array {
            items: Box::new(PayloadType::String),
        },
    };
    let array = json!(["plain", "step", "output"]);
    assert!(matches!(
        worker.parse_agent_value(array.clone()).assert_value(),
        WorkerOutcome::Verified { output, .. } if output == array
    ));
}

#[test]
fn coverage_contract_verifier_response_errors_are_bounded_and_identify_signal_contract_violations()
{
    let verdict = FieldName::new("verdict").assert_value();
    let accepted = EnumLabel::new("accepted").assert_value();
    let contract = NodeResponseContract::Verifier {
        output: PayloadType::Null,
        signals: BTreeMap::from([(
            verdict.clone(),
            NonEmptyEnumSet::new(vec![accepted.clone()]).assert_value(),
        )]),
        diagnostic: PayloadType::String,
    };

    let malformed = contract
        .parse_agent_response(r#"{"output":null}"#)
        .err()
        .assert_value();
    assert!(
        malformed
            .to_string()
            .contains("exactly output, signals, and diagnostic")
    );
    assert!(
        contract
            .validate_agent_outcome(&WorkerOutcome::Verified {
                output: Value::Null,
                artifacts: Vec::new(),
            })
            .is_err()
    );

    let missing = validate_signals(&contract_signals(&contract), &BTreeMap::new())
        .err()
        .assert_value();
    assert!(
        missing
            .to_string()
            .contains("missing required field verdict")
    );
    let extra = validate_signals(
        &contract_signals(&contract),
        &BTreeMap::from([
            (verdict, accepted),
            (
                FieldName::new("future").assert_value(),
                EnumLabel::new("unknown").assert_value(),
            ),
        ]),
    )
    .err()
    .assert_value();
    assert!(extra.to_string().contains("undeclared field future"));

    let bounded = NodeResponseError::new("é".repeat(MAX_RESPONSE_ERROR_BYTES));
    assert!(bounded.to_string().len() <= MAX_RESPONSE_ERROR_BYTES);
    assert!(bounded.to_string().ends_with("..."));
}

fn contract_signals(contract: &NodeResponseContract) -> BTreeMap<FieldName, NonEmptyEnumSet> {
    let NodeResponseContract::Verifier { signals, .. } = contract else {
        unreachable!("test contract is a verifier")
    };
    signals.clone()
}

const VERIFIER_SKELETON: &str = concat!(
    r#"{"response":{"output":{"note"?:<integer>,"summary":<string>},"#,
    r#""signals":{"verdict":<one of "approved", "rejected">},"diagnostic":<string>}}"#
);

const STRICT_VERIFIER_SKELETON: &str = concat!(
    r#"{"response":{"output":{"note":<integer> or null,"summary":<string>},"#,
    r#""signals":{"verdict":<one of "approved", "rejected">},"diagnostic":<string>}}"#
);

fn verifier_contract() -> NodeResponseContract {
    NodeResponseContract::Verifier {
        output: serde_json::from_value(json!({
            "kind": "record",
            "fields": {
                "summary": { "type": { "kind": "string" }, "required": true },
                "note": { "type": { "kind": "integer" }, "required": false }
            }
        }))
        .assert_value(),
        signals: BTreeMap::from([(
            FieldName::new("verdict").assert_value(),
            NonEmptyEnumSet::new(vec![
                EnumLabel::new("approved").assert_value(),
                EnumLabel::new("rejected").assert_value(),
            ])
            .assert_value(),
        )]),
        diagnostic: serde_json::from_value(json!({ "kind": "string" })).assert_value(),
    }
}

fn valid_verifier_envelope() -> String {
    json!({
        "response": {
            "output": { "summary": "looks good" },
            "signals": { "verdict": "approved" },
            "diagnostic": "checked"
        }
    })
    .to_string()
}

fn correction_prompt(contract: &NodeResponseContract, response: &str) -> String {
    match resolve_agent_response_with_schema(
        contract,
        response,
        ProviderSchemaDialect::Standard,
        None,
    )
    .assert_value()
    {
        AgentResponse::Correction { prompt, .. } => prompt,
        AgentResponse::Complete(_) => panic!("rejected response must request a correction"),
    }
}

#[test]
fn response_skeleton_renders_the_verifier_envelope() {
    assert_eq!(
        response_skeleton(&verifier_contract(), ProviderSchemaDialect::Standard).assert_value(),
        VERIFIER_SKELETON
    );
}

#[test]
fn response_skeleton_renders_every_payload_kind() {
    let contract = NodeResponseContract::Worker {
        output: serde_json::from_value(json!({
            "kind": "record",
            "fields": {
                "nothing": { "type": { "kind": "null" }, "required": true },
                "flag": { "type": { "kind": "boolean" }, "required": true },
                "count": { "type": { "kind": "integer" }, "required": true },
                "ratio": { "type": { "kind": "number" }, "required": true },
                "text": { "type": { "kind": "string" }, "required": true },
                "names": {
                    "type": {
                        "kind": "array",
                        "items": { "kind": "string" }
                    },
                    "required": true
                },
                "state": {
                    "type": { "kind": "enum", "values": ["fresh", "ripe"] },
                    "required": true
                },
                "nested": {
                    "type": {
                        "kind": "record",
                        "fields": {
                            "note": { "type": { "kind": "string" }, "required": false }
                        }
                    },
                    "required": true
                }
            }
        }))
        .assert_value(),
    };
    assert_eq!(
        response_skeleton(&contract, ProviderSchemaDialect::Standard).assert_value(),
        concat!(
            r#"{"response":{"count":<integer>,"flag":<boolean>,"names":[<string>,...],"#,
            r#""nested":{"note"?:<string>},"nothing":null,"ratio":<number>,"#,
            r#""state":<one of "fresh", "ripe">,"text":<string>}}"#
        )
    );
    assert_eq!(
        response_skeleton(&worker_contract(), ProviderSchemaDialect::Standard).assert_value(),
        r#"{"response":{"answer":<integer>}}"#
    );
}

#[test]
fn strict_skeleton_writes_every_optional_field_with_its_omission_value() {
    assert_eq!(
        response_skeleton(&verifier_contract(), ProviderSchemaDialect::OpenAiStrict).assert_value(),
        STRICT_VERIFIER_SKELETON
    );
}

#[test]
fn strict_skeleton_uses_the_sentinel_for_optional_null_fields() {
    let contract = NodeResponseContract::Worker {
        output: serde_json::from_value(json!({
            "kind": "record",
            "fields": {
                "gap": { "type": { "kind": "null" }, "required": false },
                "n": { "type": { "kind": "integer" }, "required": true }
            }
        }))
        .assert_value(),
    };
    assert_eq!(
        response_skeleton(&contract, ProviderSchemaDialect::OpenAiStrict).assert_value(),
        r#"{"response":{"gap":null or "__zeroshot_omitted_optional_null__","n":<integer>}}"#
    );
    assert_eq!(
        response_skeleton(&contract, ProviderSchemaDialect::Standard).assert_value(),
        r#"{"response":{"gap"?:null,"n":<integer>}}"#
    );
}

#[test]
fn strict_schema_correction_shows_the_strict_shape() {
    let response = format!("Here is my review:\n{}", valid_verifier_envelope());
    let AgentResponse::Correction { prompt, .. } = resolve_agent_response_with_schema(
        &verifier_contract(),
        &response,
        ProviderSchemaDialect::OpenAiStrict,
        None,
    )
    .assert_value() else {
        panic!("rejected response must request a correction");
    };
    assert!(prompt.contains(STRICT_VERIFIER_SKELETON));
    assert!(prompt.contains(STRICT_EXPECTED_SHAPE_HEADER));
    assert!(!prompt.contains("\"note\"?"));
}

#[test]
fn contract_correction_keeps_the_standard_shape_for_strict_lanes() {
    let response = format!("Here is my review:\n{}", valid_verifier_envelope());
    let AgentResponse::Correction { prompt, .. } = resolve_agent_response_with_dialect(
        &verifier_contract(),
        &response,
        ProviderSchemaDialect::OpenAiStrict,
        None,
    )
    .assert_value() else {
        panic!("rejected response must request a correction");
    };
    assert!(prompt.contains("\"note\"?:<integer>"));
    assert!(prompt.contains(EXPECTED_SHAPE_HEADER));
}

#[test]
fn skeleton_with_placeholders_is_not_accepted() {
    let skeleton =
        response_skeleton(&verifier_contract(), ProviderSchemaDialect::Standard).assert_value();
    assert!(serde_json::from_str::<Value>(&skeleton).is_err());
    assert!(matches!(
        resolve_agent_response_with_schema(
            &verifier_contract(),
            &skeleton,
            ProviderSchemaDialect::Standard,
            None
        )
        .assert_value(),
        AgentResponse::Correction { .. }
    ));
}

#[test]
fn correction_names_text_before_the_object() {
    let response = format!("Here is my review:\n{}", valid_verifier_envelope());
    let prompt = correction_prompt(&verifier_contract(), &response);
    assert!(prompt.contains("Problem:"));
    assert!(prompt.contains(EnvelopeFault::LeadingText.problem()));
    assert!(prompt.contains(VERIFIER_SKELETON));
}

#[test]
fn correction_names_an_unterminated_object() {
    let envelope = valid_verifier_envelope();
    let truncated = envelope.strip_suffix('}').assert_value();
    let prompt = correction_prompt(&verifier_contract(), truncated);
    assert!(prompt.contains("Problem:"));
    assert!(prompt.contains(EnvelopeFault::Unterminated.problem()));
}

#[test]
fn correction_names_content_after_the_object() {
    let envelope = valid_verifier_envelope();
    let prompt = correction_prompt(&verifier_contract(), &format!("{envelope}{envelope}"));
    assert!(prompt.contains("Problem:"));
    assert!(prompt.contains(EnvelopeFault::TrailingContent.problem()));
}

#[test]
fn correction_names_an_empty_reply() {
    let prompt = correction_prompt(&verifier_contract(), "  \n");
    assert!(prompt.contains("Problem:"));
    assert!(prompt.contains(EnvelopeFault::Empty.problem()));
}

#[test]
fn payload_errors_carry_the_shape_but_no_envelope_problem() {
    let response = json!({
        "response": {
            "output": { "summary": "looks good" },
            "signals": { "verdict": "maybe" },
            "diagnostic": "checked"
        }
    })
    .to_string();
    let prompt = correction_prompt(&verifier_contract(), &response);
    assert!(prompt.contains(VERIFIER_SKELETON));
    assert!(!prompt.contains("Problem:"));
}

#[test]
fn correction_guidance_stays_out_of_the_diagnostic() {
    let response = format!("Here is my review:\n{}", valid_verifier_envelope());
    let AgentResponse::Correction { diagnostic, .. } = resolve_agent_response_with_schema(
        &verifier_contract(),
        &response,
        ProviderSchemaDialect::Standard,
        None,
    )
    .assert_value() else {
        panic!("rejected response must request a correction");
    };
    assert!(
        diagnostic
            .to_string()
            .starts_with("provider response must be exactly an object containing response:")
    );
    assert!(!diagnostic.to_string().contains("Problem:"));
    assert!(!diagnostic.to_string().contains("Expected shape"));
}

#[test]
fn contract_correction_carries_the_same_guidance() {
    let response = format!("Here is my review:\n{}", valid_verifier_envelope());
    let AgentResponse::Correction { prompt, .. } =
        resolve_agent_response(&verifier_contract(), &response).assert_value()
    else {
        panic!("rejected response must request a correction");
    };
    assert!(prompt.contains("Response contract:"));
    assert!(prompt.contains("Problem:"));
    assert!(prompt.contains(VERIFIER_SKELETON));
}

#[test]
fn envelope_fault_classifies_known_faults() {
    assert_eq!(envelope_fault(""), Some(EnvelopeFault::Empty));
    assert_eq!(envelope_fault("ok {}"), Some(EnvelopeFault::LeadingText));
    assert_eq!(
        envelope_fault("{\"response\":{"),
        Some(EnvelopeFault::Unterminated)
    );
    assert_eq!(
        envelope_fault("{} {}"),
        Some(EnvelopeFault::TrailingContent)
    );
    assert_eq!(envelope_fault("{\"other\":1}"), None);
}

#[test]
fn tool_delivery_preserves_worker_null_and_verifier_contracts() {
    let instructions = NodeInstructions::new("Complete the task.").assert_value();
    let input = json!({"task":"review"});
    let cases = [
        (worker_contract(), json!({"answer":42})),
        (
            NodeResponseContract::Worker {
                output: PayloadType::Null,
            },
            Value::Null,
        ),
        (
            verifier_contract(),
            json!({
                "output":{"summary":"checked"},
                "signals":{"verdict":"approved"},
                "diagnostic":"checked"
            }),
        ),
    ];
    for (contract, valid) in cases {
        let message = render_agent_prompt(&instructions, &input, &contract).assert_value();
        let tool = render_agent_prompt_with_delivery(
            &instructions,
            &input,
            &contract,
            ResponseDelivery::StructuredOutput,
        )
        .assert_value();
        // Authored instructions, runtime guidance, input and the contract precede delivery wording.
        let boundary = "The response contract describes the required type;";
        assert_eq!(
            message.split_once(boundary).assert_value().0,
            tool.split_once(boundary).assert_value().0
        );
        assert!(tool.contains("using the session-provided StructuredOutput tool"));
        assert!(tool.contains("exactly once"));
        assert!(tool.contains("Do not also write the final answer as a text message"));
        assert!(!tool.contains("Return only JSON"));
        assert!(tool.contains("one field named response"));
        assert!(tool.contains("For a verifier, response contains exactly an object with output"));
        let contract_json = serde_json::to_string(&contract).assert_value();
        assert!(tool.contains(&contract_json));
        for invalid in ["", "prefix {}", "{", "{} {}", r#"{"response":false}"#] {
            let AgentResponse::Correction { prompt, diagnostic } =
                resolve_agent_response_with_delivery(
                    &contract,
                    invalid,
                    ResponseDelivery::StructuredOutput,
                    None,
                )
                .assert_value()
            else {
                panic!("invalid response must be corrected");
            };
            let AgentResponse::Correction {
                diagnostic: original,
                ..
            } = resolve_agent_response(&contract, invalid).assert_value()
            else {
                panic!("invalid response must be corrected");
            };
            assert_eq!(diagnostic.to_string(), original.to_string());
            assert!(prompt.contains(&contract_json));
            assert!(prompt.contains("using the session-provided StructuredOutput tool"));
            assert!(prompt.contains("exactly once"));
            assert!(prompt.contains("Do not also write the final answer as a text message"));
            assert!(!prompt.contains("Start the reply"));
            assert!(!prompt.contains("Return a corrected provider response only"));
            assert!(!prompt.contains("Expected shape"));
            assert!(!prompt.contains("The reply began with text"));
        }
        let envelope = json!({"response":valid}).to_string();
        let AgentResponse::Complete(actual) = resolve_agent_response_with_delivery(
            &contract,
            &envelope,
            ResponseDelivery::StructuredOutput,
            None,
        )
        .assert_value() else {
            panic!("valid response must complete");
        };
        let AgentResponse::Complete(expected) =
            resolve_agent_response(&contract, &envelope).assert_value()
        else {
            panic!("valid response must complete");
        };
        assert_eq!(actual, expected);
        // Selecting Claude's delivery never changes subsequent text-lane invocations.
        assert_eq!(
            render_agent_prompt(&instructions, &input, &contract).assert_value(),
            message
        );
    }
}

#[test]
fn nested_worker_and_verifier_filepaths_validate_without_publishing_plain_strings() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir(temp.path().join("tree")).unwrap();
    std::fs::write(temp.path().join("tree/file"), "current").unwrap();
    let output: PayloadType = serde_json::from_value(json!({"kind":"record","fields":{
        "paths":{"required":true,"type":{"kind":"array","items":{"kind":"filepath"}}},
        "text":{"required":true,"type":{"kind":"string"}}
    }}))
    .unwrap();
    let worker = NodeResponseContract::Worker {
        output: output.clone(),
    };
    let value = json!({"paths":["tree","tree/file"],"text":"missing"});
    let outcome = worker.parse_agent_value(value).unwrap();
    worker
        .validate_filepaths(&outcome, temp.path().into())
        .unwrap();
    let verifier = NodeResponseContract::Verifier {
        output,
        signals: Default::default(),
        diagnostic: PayloadType::Filepath,
    };
    let value =
        json!({"output":{"paths":["tree/file"],"text":"missing"},"signals":{},"diagnostic":"tree"});
    let outcome = verifier.parse_agent_value(value).unwrap();
    verifier
        .validate_filepaths(&outcome, temp.path().into())
        .unwrap();
    std::fs::remove_file(temp.path().join("tree/file")).unwrap();
    let error = verifier
        .validate_filepaths(&outcome, temp.path().into())
        .unwrap_err();
    assert!(error.to_string().contains("paths[0]"));
}

#[test]
fn accepted_input_filepaths_are_confined_to_host_owned_roots() {
    let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let workspace = temp.path().join("workspace");
    let inputs = temp.path().join("inputs");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::create_dir(&inputs).unwrap();
    std::fs::write(inputs.join("data.csv"), "accepted").unwrap();
    let foreign = temp.path().join("foreign");
    std::fs::write(&foreign, "outside").unwrap();
    let contract = NodeResponseContract::Worker {
        output: PayloadType::Filepath,
    };
    let roots = vec![inputs.clone()];
    let context = FilepathContext {
        workspace: &workspace,
        inputs: &roots,
    };
    let outcome = contract
        .parse_agent_value(json!(inputs.join("data.csv")))
        .unwrap();
    contract.validate_filepaths(&outcome, context).unwrap();
    assert!(
        contract
            .validate_filepaths(&outcome, workspace.as_path().into())
            .is_err()
    );
    for path in [foreign.clone(), inputs.join("../foreign")] {
        let outcome = contract.parse_agent_value(json!(path)).unwrap();
        assert!(contract.validate_filepaths(&outcome, context).is_err());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&foreign, inputs.join("escape")).unwrap();
        let outcome = contract
            .parse_agent_value(json!(inputs.join("escape")))
            .unwrap();
        assert!(contract.validate_filepaths(&outcome, context).is_err());
        std::fs::rename(&inputs, temp.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(temp.path().join("moved"), &inputs).unwrap();
        assert!(contract.validate_filepaths(&outcome, context).is_err());
    }
}
