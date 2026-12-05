use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::json;

use super::*;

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
fn workspace_and_verifier_guidance_are_runtime_owned() {
    let instructions = NodeInstructions::new("Assess a custom project's behavior.").assert_value();
    let input = json!({"task":"custom review"});
    let verifier = NodeResponseContract::Verifier {
        output: PayloadType::Null,
        signals: BTreeMap::new(),
        diagnostic: PayloadType::Null,
    };
    let prompt = render_agent_prompt(&instructions, &input, &verifier).assert_value();
    assert!(prompt.contains(instructions.as_str()));
    assert!(!prompt.contains("Runtime-owned workspace setup guidance:"));
    assert!(prompt.contains("Do not run setup or dependency-install commands"));
    assert!(prompt.contains("rewrite the checkout or shared dependencies"));
    assert!(prompt.contains("other nodes may run concurrently"));
    assert!(prompt.contains("Do not modify reviewed material"));
    assert!(prompt.contains("create artifacts"));
    assert!(prompt.contains("missing prerequisites, incomplete builds and failed checks"));
    assert!(prompt.contains("with command evidence"));
    assert!(prompt.contains("Follow authored instructions when deciding the verdict"));
    assert!(!prompt.contains("rejected"));
    assert!(!prompt.contains("blocked"));
    assert!(prompt.contains(&input.to_string()));
    assert!(prompt.contains(&serde_json::to_string(&verifier).assert_value()));
    let worker = render_agent_prompt(&instructions, &input, &worker_contract()).assert_value();
    assert!(worker.contains("Runtime-owned workspace setup guidance:"));
    assert!(worker.contains("manifest/lockfile dependencies in the checkout"));
    assert!(worker.contains("Wait for setup to finish and check exit status"));
    assert!(worker.contains("Homes are session-local"));
    assert!(
        worker.contains("Prepare required dependencies and candidate binaries in shared paths")
    );
    assert!(worker.contains("report the paths/settings fresh reviewers need"));
    assert!(worker.contains("`$ZEROSHOT_TOOLS/bin`"));
    assert!(worker.contains("`/tmp` (possibly `noexec`)"));
    assert!(!worker.contains("Runtime-owned verifier guidance:"));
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
        "Runtime-owned workspace setup guidance:\n",
        "Follow repository setup using manifest/lockfile dependencies in the checkout; ",
        "do not use an ad hoc unpinned list. Wait for setup to finish and check exit ",
        "status. Leave ignored dependencies there. Homes are session-local. Prepare required ",
        "dependencies and candidate binaries in shared paths, and report the paths/settings fresh ",
        "reviewers need. Put standalone tools under an executable user path: use ",
        "`$ZEROSHOT_TOOLS/bin` when provided (shared by all nodes), otherwise `$HOME/.local/bin`. ",
        "Do not install tools in `/tmp` (possibly `noexec`).\n",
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

    let missing = validate_signals(&contract_signals(&contract), &BTreeMap::new(), false)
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
        false,
    )
    .err()
    .assert_value();
    assert!(extra.to_string().contains("undeclared field future"));

    let bounded = NodeResponseError::new("é".repeat(MAX_RESPONSE_ERROR_BYTES));
    assert!(bounded.to_string().len() <= MAX_RESPONSE_ERROR_BYTES);
    assert!(bounded.to_string().ends_with("..."));
}

fn review_verifier_contract() -> NodeResponseContract {
    NodeResponseContract::Verifier {
        output: PayloadType::Null,
        signals: BTreeMap::from([(
            FieldName::new("verdict").assert_value(),
            NonEmptyEnumSet::new(vec![
                EnumLabel::new("accepted").assert_value(),
                EnumLabel::new("rejected").assert_value(),
            ])
            .assert_value(),
        )]),
        diagnostic: compact_review_diagnostic(),
    }
}

/// The compact verdict diagnostic: an overall message, optional flat findings and the optional
/// per-criterion array that marks a bounded review contract.
fn compact_review_diagnostic() -> PayloadType {
    let mut fields = json!({
        "message": { "type": { "kind": "string" }, "required": true },
        "verdict": { "type": { "kind": "string" }, "required": false },
        "findings": {
            "type": {
                "kind": "array",
                "items": {
                    "kind": "record",
                    "fields": {
                        "summary": { "type": { "kind": "string" }, "required": true },
                        "location": { "type": { "kind": "string" }, "required": false }
                    }
                }
            },
            "required": false
        }
    });
    fields.as_object_mut().assert_value().insert(
        "criteria".to_owned(),
        json!({
            "type": {
                "kind": "array",
                "items": {
                    "kind": "record",
                    "fields": {
                        "id": { "type": { "kind": "string" }, "required": true },
                        "pass": { "type": { "kind": "boolean" }, "required": true },
                        "reason": { "type": { "kind": "string" }, "required": true }
                    }
                }
            },
            "required": false
        }),
    );
    serde_json::from_value(json!({ "kind": "record", "fields": fields })).assert_value()
}

fn resolve_review_response(
    contract: &NodeResponseContract,
    response: &str,
    dialect: ProviderSchemaDialect,
) -> Result<AgentResponse, NodeRunnerError> {
    resolve_agent_response_with_schema(contract, response, dialect, None)
}

fn review_diagnostic() -> PayloadType {
    serde_json::from_value(json!({
        "kind": "record",
        "fields": {
            "message": { "type": { "kind": "string" }, "required": true },
            "verdict": { "type": { "kind": "string" }, "required": false },
            "findings": {
                "type": {
                    "kind": "array",
                    "items": {
                        "kind": "record",
                        "fields": {
                            "summary": { "type": { "kind": "string" }, "required": true },
                            "location": { "type": { "kind": "string" }, "required": false }
                        }
                    }
                },
                "required": false
            }
        }
    }))
    .assert_value()
}

fn review_response(findings: Value) -> String {
    json!({"response": {
        "output": null,
        "signals": {"verdict": "rejected"},
        "diagnostic": {"message": "repair the checkout flow", "findings": findings}
    }})
    .to_string()
}

fn finding(summary: String) -> Value {
    json!({"summary": summary, "location": "src/checkout.rs:12"})
}

#[test]
fn an_oversized_review_verdict_is_corrected_on_the_count_then_accepted() {
    let contract = review_verifier_contract();
    let twenty = review_response(Value::Array(
        (0..20)
            .map(|index| finding(format!("finding {index}")))
            .collect(),
    ));
    let correction =
        resolve_review_response(&contract, &twenty, ProviderSchemaDialect::Standard).assert_value();
    let AgentResponse::Correction {
        prompt, diagnostic, ..
    } = correction
    else {
        panic!("a 20-finding verdict must request one correction");
    };
    assert!(diagnostic.to_string().contains("has 20 items"));
    assert!(diagnostic.to_string().contains("maximum is 8 findings"));
    assert!(prompt.contains("findings"));
    assert!(prompt.contains("maximum is 8"));

    let eight = review_response(Value::Array(
        (0..8)
            .map(|index| finding(format!("finding {index}")))
            .collect(),
    ));
    assert!(matches!(
        resolve_review_response(&contract, &eight, ProviderSchemaDialect::Standard).assert_value(),
        AgentResponse::Complete(WorkerOutcome::Verifier { .. })
    ));
}

#[test]
fn an_overlong_review_field_is_rejected_by_name() {
    let contract = review_verifier_contract();
    let response = review_response(Value::Array(vec![finding("x".repeat(401))]));
    let correction = resolve_review_response(&contract, &response, ProviderSchemaDialect::Standard)
        .assert_value();
    let AgentResponse::Correction { diagnostic, .. } = correction else {
        panic!("an overlong summary must request a correction");
    };
    assert!(diagnostic.to_string().contains("findings[0].summary"));
    assert!(diagnostic.to_string().contains("maximum is 400"));

    let long_verdict = json!({"response": {
        "output": null,
        "signals": {"verdict": "rejected"},
        "diagnostic": {"message": "repair", "verdict": "v".repeat(65)}
    }})
    .to_string();
    let correction =
        resolve_review_response(&contract, &long_verdict, ProviderSchemaDialect::Standard)
            .assert_value();
    let AgentResponse::Correction { diagnostic, .. } = correction else {
        panic!("an overlong verdict must request a correction");
    };
    assert!(diagnostic.to_string().contains("diagnostic.verdict"));
}

#[test]
fn a_review_schema_states_the_bounds_and_output_budget() {
    let contract = review_verifier_contract();
    let schema = contract.provider_schema(ProviderSchemaDialect::Standard);
    let findings =
        &schema["properties"]["response"]["properties"]["diagnostic"]["properties"]["findings"];
    assert_eq!(findings["maxItems"], 8);
    assert_eq!(findings["items"]["properties"]["summary"]["maxLength"], 400);
    let instructions = NodeInstructions::new("Review the change.").assert_value();
    let prompt = render_agent_prompt_with_schema(
        &instructions,
        &Value::Null,
        &contract,
        ProviderSchemaDialect::Standard,
    )
    .assert_value();
    assert!(prompt.contains("Review verdict shape"));
    assert!(prompt.contains("At most 8 findings"));
    assert!(prompt.contains("at most 400 characters"));

    let strict = contract.provider_schema(ProviderSchemaDialect::OpenAiStrict);
    let strict_json = serde_json::to_string(&strict).assert_value();
    assert!(!strict_json.contains("maxItems"));
    assert!(!strict_json.contains("maxLength"));
    let strict_signals = &strict["properties"]["response"]["properties"]["signals"];
    assert!(strict_signals["properties"].get("truncated").is_none());
    assert!(
        !strict_signals["required"]
            .as_array()
            .assert_value()
            .iter()
            .any(|name| name == "truncated")
    );

    let limited = render_agent_prompt_with_schema_and_budget(AgentPromptRequest {
        instructions: &instructions,
        input: &Value::Null,
        response: &contract,
        dialect: ProviderSchemaDialect::Standard,
        max_output_tokens: Some(512),
    })
    .assert_value();
    assert!(limited.contains("The provider output limit is 512 tokens"));
}

/// The `truncated` labels a bounded review contract publishes: present or absent, and otherwise the
/// named outcome the reviewer turned out to have.
fn truncated_signal_set() -> NonEmptyEnumSet {
    let mut labels = vec![EnumLabel::new("false").assert_value()];
    labels.extend(
        review::UNREADABLE_REASONS
            .iter()
            .map(|reason| EnumLabel::new(*reason).assert_value()),
    );
    NonEmptyEnumSet::new(labels).assert_value()
}

#[test]
fn a_truncated_review_builds_a_valid_truncated_signal_outcome() {
    let mut contract = review_verifier_contract();
    let NodeResponseContract::Verifier { signals, .. } = &mut contract else {
        unreachable!("test contract is a verifier")
    };
    signals.insert(
        FieldName::new("truncated").assert_value(),
        truncated_signal_set(),
    );
    let outcome = contract
        .truncated_outcome(
            "Pi stopped at its output limit after receiving 1296 bytes",
            review::LENGTH_REASON,
        )
        .assert_value();
    let WorkerOutcome::Verifier {
        output,
        signals,
        diagnostic,
        ..
    } = outcome
    else {
        panic!("a review verifier must build a verifier outcome");
    };
    assert_eq!(output, json!({}));
    assert_eq!(
        signals
            .get(&FieldName::new("truncated").assert_value())
            .assert_value()
            .as_str(),
        review::LENGTH_REASON
    );
    assert_eq!(
        signals
            .get(&FieldName::new("verdict").assert_value())
            .assert_value()
            .as_str(),
        "rejected"
    );
    assert!(
        diagnostic["message"]
            .as_str()
            .assert_value()
            .contains("1296 bytes")
    );
}

fn review_contract_with_truncated_signal() -> NodeResponseContract {
    let mut contract = review_verifier_contract();
    let NodeResponseContract::Verifier { signals, .. } = &mut contract else {
        unreachable!("test contract is a verifier")
    };
    signals.insert(
        FieldName::new("truncated").assert_value(),
        truncated_signal_set(),
    );
    contract
}

#[test]
fn an_ordinary_review_verdict_does_not_need_the_optional_truncated_signal() {
    let contract = review_contract_with_truncated_signal();
    let response = json!({"response": {
        "output": null,
        "signals": {"verdict": "accepted"},
        "diagnostic": {"message": "the change meets the request"}
    }})
    .to_string();
    assert!(matches!(
        resolve_review_response(&contract, &response, ProviderSchemaDialect::Standard)
            .assert_value(),
        AgentResponse::Complete(WorkerOutcome::Verifier { .. })
    ));
    let schema = contract.provider_schema(ProviderSchemaDialect::Standard);
    let required = schema["properties"]["response"]["properties"]["signals"]["required"]
        .as_array()
        .assert_value();
    assert!(!required.iter().any(|name| name == "truncated"));
}

#[test]
fn a_message_and_findings_over_the_combined_cap_keep_the_verdict_and_shorten_feedback() {
    let contract = review_verifier_contract();
    let response = json!({"response": {
        "output": null,
        "signals": {"verdict": "rejected"},
        "diagnostic": {
            "message": "m".repeat(4_000),
            "findings": (0..8)
                .map(|index| json!({
                    "summary": format!("{index}{}", "s".repeat(399)),
                    "location": "src/checkout.rs:12"
                }))
                .collect::<Vec<_>>()
        }
    }})
    .to_string();
    let AgentResponse::Complete(WorkerOutcome::Verifier {
        signals,
        diagnostic,
        ..
    }) = resolve_review_response(&contract, &response, ProviderSchemaDialect::Standard)
        .assert_value()
    else {
        panic!("a full finding set must not invalidate a successful verdict");
    };
    assert_eq!(
        signals.get(&FieldName::new("verdict").assert_value()),
        Some(&EnumLabel::new("rejected").assert_value())
    );
    let message = diagnostic["message"].as_str().assert_value();
    assert_eq!(message.chars().count(), review::MAX_REVIEW_MESSAGE_CHARS);
    assert!(message.ends_with("..."));
}

#[test]
fn an_overlong_review_message_is_rejected_by_name() {
    let contract = review_verifier_contract();
    let response = json!({"response": {
        "output": null,
        "signals": {"verdict": "rejected"},
        "diagnostic": {"message": "x".repeat(4_001)}
    }})
    .to_string();
    let correction = resolve_review_response(&contract, &response, ProviderSchemaDialect::Standard)
        .assert_value();
    let AgentResponse::Correction { diagnostic, .. } = correction else {
        panic!("an overlong message must request a correction");
    };
    assert!(diagnostic.to_string().contains("diagnostic.message"));
    assert!(diagnostic.to_string().contains("maximum is 4000"));
}

#[test]
fn structured_findings_are_merged_into_the_feedback_message() {
    let contract = review_verifier_contract();
    let response = json!({"response": {
        "output": null,
        "signals": {"verdict": "rejected"},
        "diagnostic": {
            "message": "repair the checkout flow",
            "findings": [{"summary": "missing empty-cart check", "location": "src/checkout.rs:12"}]
        }
    }})
    .to_string();
    let AgentResponse::Complete(WorkerOutcome::Verifier { diagnostic, .. }) =
        resolve_review_response(&contract, &response, ProviderSchemaDialect::Standard)
            .assert_value()
    else {
        panic!("an ordinary verdict must parse");
    };
    let message = diagnostic["message"].as_str().assert_value();
    assert!(message.contains("repair the checkout flow"), "{message}");
    assert!(message.contains("missing empty-cart check"), "{message}");
    assert!(message.contains("src/checkout.rs:12"), "{message}");
}

#[test]
fn an_ordinary_good_review_verdict_still_parses_unchanged() {
    let contract = review_verifier_contract();
    let response = review_response(Value::Array(vec![finding("one issue".to_owned())]));
    let AgentResponse::Complete(WorkerOutcome::Verifier {
        signals,
        diagnostic,
        ..
    }) = resolve_review_response(&contract, &response, ProviderSchemaDialect::Standard)
        .assert_value()
    else {
        panic!("an ordinary verdict must still parse");
    };
    assert_eq!(
        signals
            .get(&FieldName::new("verdict").assert_value())
            .assert_value()
            .as_str(),
        "rejected"
    );
    assert_eq!(diagnostic["findings"][0]["summary"], "one issue");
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

    let AgentResponse::Correction { diagnostic, .. } = resolve_agent_response_with_schema(
        &verifier_contract(),
        truncated,
        ProviderSchemaDialect::Standard,
        None,
    )
    .assert_value() else {
        panic!("an unterminated envelope must request a correction");
    };
    assert!(diagnostic.is_truncated());
    assert!(
        diagnostic
            .rejected()
            .is_some_and(|rejected| rejected.contains("looks good"))
    );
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
        let tool = render_agent_prompt_with_delivery(AgentMessagePromptRequest {
            instructions: &instructions,
            input: &input,
            response: &contract,
            delivery: ResponseDelivery::StructuredOutput,
            max_output_tokens: None,
        })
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
            let AgentResponse::Correction {
                prompt, diagnostic, ..
            } = resolve_agent_response_with_delivery(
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

fn bounded_review_contract() -> NodeResponseContract {
    let mut contract = review_verifier_contract();
    if let NodeResponseContract::Verifier {
        output,
        signals,
        diagnostic,
    } = &mut contract
    {
        *output = serde_json::from_value(json!({
            "kind": "record",
            "fields": {
                "body": { "type": { "kind": "string" }, "required": true }
            }
        }))
        .assert_value();
        signals.insert(
            FieldName::new(review::TRUNCATED_FIELD).assert_value(),
            truncated_signal_set(),
        );
        *diagnostic = serde_json::from_value(json!({
            "kind": "record",
            "fields": {
                "message": { "type": { "kind": "string" }, "required": true },
                "criteria": {
                    "type": {
                        "kind": "array",
                        "items": {
                            "kind": "record",
                            "fields": {
                                "id": { "type": { "kind": "string" }, "required": true },
                                "pass": { "type": { "kind": "boolean" }, "required": true },
                                "reason": { "type": { "kind": "string" }, "required": true }
                            }
                        }
                    },
                    "required": false
                }
            }
        }))
        .assert_value();
    }
    contract
}

#[test]
fn a_verdict_that_never_closed_is_unfinished_and_a_shape_fault_is_not() {
    for detail in [
        "the final response is not valid JSON: EOF while parsing an object",
        "the final response is not valid JSON: unexpected end of input",
        "provider response ended before its closing brace",
    ] {
        assert_eq!(
            review::failure_reason(detail),
            review::UNFINISHED_REASON,
            "{detail}"
        );
    }
    for detail in [
        "response.criteria[0].reason is 900 characters; the maximum is 240",
        "response.diagnostic must be a record",
        "response.diagnostic is missing required field message",
        "response.diagnostic contains undeclared field criteria",
        "signals is missing required field verdict",
        "signals contains undeclared field retries",
        "signals.verdict contains undeclared label maybe",
    ] {
        assert_eq!(
            review::failure_reason(detail),
            review::INVALID_REASON,
            "{detail}"
        );
    }
    for reason in [
        review::LENGTH_REASON,
        review::EMPTY_REASON,
        review::UNFINISHED_REASON,
    ] {
        assert!(review::is_unreadable(reason), "{reason}");
    }
    assert!(!review::is_unreadable(review::INVALID_REASON));
}

#[test]
fn findings_only_guidance_never_asks_for_acceptance_criteria() {
    let guidance = review::guidance(&review_diagnostic(), None);
    assert!(guidance.contains("bounded message and findings"));
    assert!(!guidance.contains("{id, pass, reason}"));
    assert!(!guidance.contains("output limit"));

    let criteria = bounded_review_contract();
    let NodeResponseContract::Verifier { diagnostic, .. } = &criteria else {
        panic!("expected a verifier contract");
    };
    let guidance = review::guidance(diagnostic, Some(64));
    assert!(guidance.contains("{id, pass, reason}"));
    assert!(
        guidance.contains("The provider output limit is 64 tokens"),
        "a compact declared limit is policy guidance, never a hidden floor"
    );
}

#[test]
fn a_reviewer_keeps_exactly_the_declared_output_ceiling() {
    let contract = bounded_review_contract();
    assert_eq!(
        contract.effective_max_output_tokens(None),
        None,
        "an unconfigured reviewer keeps the provider's own default"
    );
    assert_eq!(
        contract.effective_max_output_tokens(Some(32_000)),
        Some(32_000),
        "a configured maxTokens is used unchanged"
    );
    assert_eq!(
        contract.effective_max_output_tokens(Some(64)),
        Some(64),
        "a small declared ceiling is never raised or refused"
    );
}

#[test]
fn criteria_volumes_ids_and_reasons_are_capped_on_the_compact_verdict() {
    let contract = bounded_review_contract();
    let response = |criteria: serde_json::Value| {
        json!({
            "output": {"body": "done"},
            "signals": {"verdict": "rejected", "truncated": "false"},
            "diagnostic": {"message": "requirements missing", "criteria": criteria}
        })
    };
    let criterion = |id: String, reason: String| json!({"id": id, "pass": false, "reason": reason});
    let too_many = (0..=review::MAX_REVIEW_CRITERIA)
        .map(|index| criterion(format!("c{index}"), "missing behavior".to_owned()))
        .collect::<Vec<_>>();
    let error = contract
        .parse_agent_value(response(json!(too_many)))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains(&format!(
            "the maximum is {} criteria",
            review::MAX_REVIEW_CRITERIA
        )),
        "{error}"
    );
    let long_id = contract
        .parse_agent_value(response(json!([criterion(
            "i".repeat(review::MAX_REVIEW_CRITERION_ID_CHARS + 1),
            "missing behavior".to_owned(),
        )])))
        .unwrap_err()
        .to_string();
    assert!(
        long_id.contains(&format!(
            "the maximum is {}",
            review::MAX_REVIEW_CRITERION_ID_CHARS
        )),
        "{long_id}"
    );
    let long_reason = contract
        .parse_agent_value(response(json!([criterion(
            "c1".to_owned(),
            "r".repeat(review::MAX_REVIEW_CRITERION_REASON_CHARS + 1),
        )])))
        .unwrap_err()
        .to_string();
    assert!(
        long_reason.contains(&format!(
            "the maximum is {}",
            review::MAX_REVIEW_CRITERION_REASON_CHARS
        )),
        "{long_reason}"
    );
}

#[test]
fn a_compact_verdict_carries_every_criterion_reason_into_feedback() {
    let mut value = json!({
        "message": "requirements failed",
        "criteria": [
            {"id": "c1", "pass": false, "reason": "missing retry on timeout"},
            {"id": "c2", "pass": true, "reason": "delivered head stays available"}
        ]
    });
    review::merge_findings_into_message(&mut value, "diagnostic").assert_value();
    let message = value["message"].as_str().assert_value();
    assert!(
        message.contains("[fail] c1: missing retry on timeout"),
        "{message}"
    );
    assert!(
        message.contains("[pass] c2: delivered head stays available"),
        "{message}"
    );
}

#[test]
fn a_full_set_of_criterion_reasons_is_merged_within_the_message_cap() {
    let criteria = (0..review::MAX_REVIEW_CRITERIA)
        .map(|index| {
            json!({
                "id": format!("criterion-{index}"),
                "pass": false,
                "reason": format!("{} {index}", "missing required behavior".repeat(6))
            })
        })
        .collect::<Vec<_>>();
    let mut value = json!({"message": "requirements failed", "criteria": criteria});
    review::merge_findings_into_message(&mut value, "diagnostic").assert_value();
    let message = value["message"].as_str().assert_value();
    assert_eq!(message.chars().count(), review::MAX_REVIEW_MESSAGE_CHARS);
    assert!(message.ends_with("..."));
    assert!(message.contains("criterion-0"));
}

#[test]
fn a_placeholder_verdict_message_never_passes_review_validation() {
    let error = review::validate_review_value(
        "response.diagnostic",
        &json!({"message": "<overall reason>"}),
    )
    .unwrap_err();
    assert!(error.contains("placeholder"), "{error}");
    review::validate_review_value("response.diagnostic", &json!({"message": "actual reason"}))
        .assert_value();
}

#[test]
fn only_the_compact_verdict_is_capped_and_specialist_findings_survive() {
    let contract = NodeResponseContract::Verifier {
        output: serde_json::from_value(json!({
            "kind": "record",
            "fields": {
                "findings": {
                    "type": {
                        "kind": "array",
                        "items": {
                            "kind": "record",
                            "fields": {
                                "summary": { "type": { "kind": "string" }, "required": true },
                                "location": { "type": { "kind": "string" }, "required": false }
                            }
                        }
                    },
                    "required": true
                }
            }
        }))
        .assert_value(),
        signals: BTreeMap::from([(
            FieldName::new("verdict").assert_value(),
            NonEmptyEnumSet::new(vec![
                EnumLabel::new("accepted").assert_value(),
                EnumLabel::new("rejected").assert_value(),
            ])
            .assert_value(),
        )]),
        diagnostic: PayloadType::Null,
    };
    let findings = (0..12)
        .map(|index| finding(format!("finding {index}")))
        .collect::<Vec<_>>();
    let outcome = contract
        .parse_agent_value(json!({
            "output": { "findings": findings },
            "signals": { "verdict": "rejected" },
            "diagnostic": null
        }))
        .assert_value();
    contract.validate_outcome(&outcome).assert_value();
}

#[test]
fn a_synthesized_truncated_verdict_passes_contract_validation() {
    let mut contract = review_verifier_contract();
    assert_eq!(
        match &contract {
            NodeResponseContract::Verifier { output, .. } => output,
            NodeResponseContract::Worker { .. } => panic!("test contract is a verifier"),
        },
        &PayloadType::Null,
        "a review verifier declares no output of its own"
    );
    if let NodeResponseContract::Verifier { signals, .. } = &mut contract {
        signals.insert(
            FieldName::new(review::TRUNCATED_FIELD).assert_value(),
            truncated_signal_set(),
        );
    }
    // The exemption is exactly as narrow as the synthesized verdict: any other substituted output
    // is still revalidated against the declared null output and rejected.
    let substituted = WorkerOutcome::Verifier {
        output: json!({}),
        artifacts: Vec::new(),
        signals: BTreeMap::from([(
            FieldName::new(review::TRUNCATED_FIELD).assert_value(),
            EnumLabel::new(review::EMPTY_REASON).assert_value(),
        )]),
        diagnostic: json!({"message": "the review output was rejected"}),
    };
    assert!(
        contract.validate_outcome(&substituted).is_err(),
        "an ordinary substituted empty output is not this verifier's output"
    );
    let outcome = contract
        .truncated_outcome(
            &format!(
                "{}{}",
                review::TRUNCATION_OUTCOME_PREFIX,
                review::EMPTY_REASON
            ),
            review::EMPTY_REASON,
        )
        .expect("a bounded review contract keeps its head as a truncated verdict");
    contract.validate_outcome(&outcome).assert_value();
    let WorkerOutcome::Verifier {
        output, signals, ..
    } = &outcome
    else {
        panic!("a truncated review must stay a verifier outcome");
    };
    assert!(!output.is_null());
    assert_eq!(
        signals.get(&FieldName::new(review::TRUNCATED_FIELD).assert_value()),
        Some(&EnumLabel::new(review::EMPTY_REASON).assert_value()),
        "the terminal signal names the same outcome as the receipt"
    );
}

/// A saved graph may predate the named outcomes and offer only `["false", "true"]`. The
/// synthesized verdict must carry the label that graph's own truncation guard reads instead of a
/// name it never declares.
#[test]
fn a_saved_contract_without_named_outcomes_uses_its_own_truncation_label() {
    let mut contract = review_verifier_contract();
    let NodeResponseContract::Verifier { signals, .. } = &mut contract else {
        unreachable!("test contract is a verifier")
    };
    signals.insert(
        FieldName::new(review::TRUNCATED_FIELD).assert_value(),
        NonEmptyEnumSet::new(vec![
            EnumLabel::new("false").assert_value(),
            EnumLabel::new("true").assert_value(),
        ])
        .assert_value(),
    );
    let outcome = contract
        .truncated_outcome(
            &format!(
                "{}{}",
                review::TRUNCATION_OUTCOME_PREFIX,
                review::EMPTY_REASON
            ),
            review::EMPTY_REASON,
        )
        .assert_value();
    let WorkerOutcome::Verifier { signals, .. } = &outcome else {
        panic!("a bounded review must build a verifier outcome")
    };
    assert_eq!(
        signals.get(&FieldName::new(review::TRUNCATED_FIELD).assert_value()),
        Some(&EnumLabel::new("true").assert_value()),
        "the saved graph's own truncated label is kept"
    );
    contract.validate_outcome(&outcome).assert_value();
}

/// A contract with no `truncated` signal cannot report a kept head. It settles malformed and must
/// not log a receipt for an outcome it never delivered.
#[tokio::test]
async fn a_review_contract_without_a_truncation_signal_logs_no_receipt() {
    let contract = review_verifier_contract();
    let (_cancel, control, mut durable) =
        crate::native_v2_runner::test_support::control_with_capacity(8);
    let mut state = AgentResponseState::new_review(
        contract.clone(),
        &json!({"diff": "x"}),
        "Review the change.".to_owned(),
        super::ReviewProvenance {
            head_revision: Some("0123456789abcdef".to_owned()),
            workspace: None,
            redactions: Vec::new(),
        },
    );
    for attempt in 0..3 {
        let correction = super::resolve_agent_response(&contract, "")
            .assert_value()
            .with_evidence(super::TurnEvidence::default());
        let outcome = state
            .accept("fixture", &control, correction)
            .await
            .assert_value();
        if attempt < 2 {
            assert!(outcome.is_none(), "a correction is not a settlement");
        } else {
            assert_eq!(outcome.assert_value(), WorkerOutcome::malformed());
        }
    }
    for _ in 0..2 {
        match durable.recv().await.assert_value() {
            crate::native_v2_runner::DurableNodeEvent::Output { output, .. } => {
                assert_eq!(output.stream, LiveOutputStream::System);
            }
            other => panic!("expected a review attempt notice: {other:?}"),
        }
    }
    match durable.recv().await.assert_value() {
        crate::native_v2_runner::DurableNodeEvent::Output { output, .. } => {
            assert_eq!(output.stream, LiveOutputStream::System);
            assert!(
                output.text.contains("final output remained malformed"),
                "{}",
                output.text
            );
        }
        other => panic!("expected the malformed settlement notice: {other:?}"),
    }
}

/// Each unreadable turn is reported under its own name, keeps the reviewed head as a truncated
/// verdict, and carries that attempt's provider evidence into the receipt.
#[tokio::test]
async fn each_named_review_outcome_keeps_the_head_and_reports_its_evidence() {
    let contract = bounded_review_contract();
    let cases = [
        (
            "",
            super::TurnEvidence {
                stop_reason: Some("length".to_owned()),
                output_tokens: Some(TokenCount::new(64).assert_value()),
                reasoning_tokens: Some(TokenCount::new(9).assert_value()),
                final_message_bytes: 0,
                envelope_fault: Some(super::EnvelopeFault::Unterminated),
                ..super::TurnEvidence::default()
            },
            review::LENGTH_REASON,
        ),
        (
            "",
            super::TurnEvidence {
                stop_reason: Some("end".to_owned()),
                envelope_fault: Some(super::EnvelopeFault::Empty),
                ..super::TurnEvidence::default()
            },
            review::EMPTY_REASON,
        ),
        (
            "{\"response\":",
            super::TurnEvidence {
                stop_reason: Some("end".to_owned()),
                envelope_fault: Some(super::EnvelopeFault::Unterminated),
                ..super::TurnEvidence::default()
            },
            review::UNFINISHED_REASON,
        ),
        (
            "{\"response\":{\"findings\":[",
            // Claude Code spells its output-limit stop `max_tokens`. A cut that is also an
            // unterminated document must still be receipted as a length outcome, not unfinished.
            super::TurnEvidence {
                stop_reason: Some("max_tokens".to_owned()),
                output_tokens: Some(TokenCount::new(64).assert_value()),
                ..super::TurnEvidence::default()
            },
            review::LENGTH_REASON,
        ),
        (
            "{\"response\":",
            // A lane that reports the named outcome itself is believed over the heuristics, so a
            // length cut is named as such even when no stop reason survives the transport.
            super::TurnEvidence {
                outcome: super::TurnOutcome::Length,
                ..super::TurnEvidence::default()
            },
            review::LENGTH_REASON,
        ),
    ];
    for (response, evidence, expected) in cases {
        let (_cancel, control, mut durable) =
            crate::native_v2_runner::test_support::control_with_capacity(8);
        let mut state = AgentResponseState::new_review(
            contract.clone(),
            &json!({"diff": "x".repeat(40_000)}),
            "Review the change.".to_owned(),
            super::ReviewProvenance {
                head_revision: Some("0123456789abcdef".to_owned()),
                workspace: None,
                redactions: Vec::new(),
            },
        );
        let correction = super::resolve_agent_response(&contract, response)
            .assert_value()
            .with_evidence(evidence.clone());
        // The re-ask names the reason and asks for the verdict only.
        assert!(
            state
                .accept("fixture", &control, correction)
                .await
                .assert_value()
                .is_none()
        );
        let notice = state.prompt().to_owned();
        assert!(notice.contains(expected), "{notice}");
        assert!(notice.contains("verdict-only"), "{notice}");
        assert!(notice.contains(review::reason_phrase(expected)), "{notice}");

        let correction = super::resolve_agent_response(&contract, response)
            .assert_value()
            .with_evidence(evidence.clone());
        assert!(
            state
                .accept("fixture", &control, correction)
                .await
                .assert_value()
                .is_none()
        );

        let correction = super::resolve_agent_response(&contract, response)
            .assert_value()
            .with_evidence(evidence.clone());
        let outcome = state
            .accept("fixture", &control, correction)
            .await
            .assert_value()
            .assert_value();
        let WorkerOutcome::Verifier {
            output,
            signals,
            diagnostic,
            ..
        } = &outcome
        else {
            panic!("an unreadable review must keep a verifier outcome: {expected}");
        };
        assert!(!output.is_null(), "{expected}");
        assert_eq!(
            signals.get(&FieldName::new(review::TRUNCATED_FIELD).assert_value()),
            Some(&EnumLabel::new(expected).assert_value()),
            "{expected}"
        );
        let message = diagnostic["message"].as_str().assert_value();
        assert!(
            message.starts_with(review::TRUNCATION_OUTCOME_PREFIX),
            "{message}"
        );
        assert!(message.contains(expected), "{message}");

        // The receipt names every attempt's reason and provider evidence.
        for _ in 0..2 {
            match durable.recv().await.assert_value() {
                crate::native_v2_runner::DurableNodeEvent::Output { output, .. } => {
                    assert_eq!(output.stream, LiveOutputStream::System);
                }
                other => panic!("expected a review attempt notice: {other:?}"),
            }
        }
        let receipt = match durable.recv().await.assert_value() {
            crate::native_v2_runner::DurableNodeEvent::Output { output, .. } => {
                assert_eq!(output.stream, LiveOutputStream::Output);
                output
                    .text
                    .strip_prefix("review_receipt ")
                    .assert_value()
                    .to_owned()
            }
            other => panic!("expected the review receipt: {other:?}"),
        };
        let receipt: Value = serde_json::from_str(&receipt).assert_value();
        let review_receipt = &receipt["reviewReceipt"];
        assert_eq!(review_receipt["headRevision"], json!("0123456789abcdef"));
        assert_eq!(review_receipt["headSource"], json!("reviewScope"));
        assert_eq!(review_receipt["reason"], json!(expected));
        assert_eq!(review_receipt["attempts"], json!(3));
        assert_eq!(
            (0..3)
                .map(|index| review_receipt["records"][index]["attempt"].clone())
                .collect::<Vec<_>>(),
            vec![json!(1), json!(2), json!(3)],
            "{expected}"
        );
        assert_eq!(review_receipt["records"][2]["reason"], json!(expected));
        assert_eq!(
            review_receipt["records"][2]["stopReason"],
            json!(evidence.stop_reason.clone())
        );
        assert_eq!(
            review_receipt["records"][2]["outputTokens"],
            json!(evidence.output_tokens)
        );
        assert_eq!(
            review_receipt["records"][2]["reasoningTokens"],
            json!(evidence.reasoning_tokens)
        );
        assert_eq!(
            review_receipt["records"][2]["finalMessageBytes"],
            json!(response.len())
        );
    }
}

/// Both native spellings of an output-limit stop are one outcome, matched case-insensitively, so a
/// receipt or terminal reason never depends on which lane ran the review.
#[test]
fn output_limit_stop_reasons_are_normalized_across_lanes() {
    for stop in [
        "length",
        "Length",
        "max_tokens",
        "MAX_TOKENS",
        " max_tokens ",
    ] {
        assert_eq!(
            super::TurnOutcome::from_stop_reason(Some(stop)),
            super::TurnOutcome::Length,
            "{stop}"
        );
    }
    for stop in [
        None,
        Some("end_turn"),
        Some("stop"),
        Some("tool_use"),
        Some(""),
    ] {
        assert_eq!(
            super::TurnOutcome::from_stop_reason(stop),
            super::TurnOutcome::Complete,
            "{stop:?}"
        );
    }
}

/// A lane that forwards only the native stop reason still names an output-limit cut, so Claude's
/// `max_tokens` reaches the same length outcome Pi reaches from its own terminal.
#[test]
fn a_lane_reporting_only_max_tokens_names_a_length_cut() {
    let correction =
        super::resolve_agent_response(&bounded_review_contract(), "{\"response\":{\"findings\":[")
            .assert_value()
            .with_evidence(super::TurnEvidence {
                stop_reason: Some("max_tokens".to_owned()),
                ..super::TurnEvidence::default()
            });
    let super::AgentResponse::Correction { evidence, .. } = correction else {
        panic!("a cut reply must ask for a correction");
    };
    assert_eq!(evidence.outcome, super::TurnOutcome::Length);
    assert_eq!(
        super::review_rejection(&NodeResponseError::new("cut".to_owned()), &evidence, &[]).0,
        review::LENGTH_REASON
    );
}

/// Provider-reported final-message bytes replace the size measured from the judged reply, while a
/// lane that reports none keeps that measured size.
#[test]
fn provider_final_message_bytes_win_only_when_reported() {
    let correction = |bytes: usize| super::AgentResponse::Correction {
        prompt: String::new(),
        diagnostic: super::NodeResponseError::new("unreadable verdict".to_owned()),
        evidence: super::TurnEvidence {
            final_message_bytes: bytes,
            ..super::TurnEvidence::default()
        },
    };
    let bytes = |response: super::AgentResponse| match response {
        super::AgentResponse::Correction { evidence, .. } => evidence.final_message_bytes,
        super::AgentResponse::Complete(_) => panic!("a correction stays a correction"),
    };
    assert_eq!(
        bytes(correction(7).with_evidence(super::TurnEvidence::default())),
        7
    );
    assert_eq!(
        bytes(correction(7).with_evidence(super::TurnEvidence {
            final_message_bytes: 42,
            ..super::TurnEvidence::default()
        })),
        42
    );
}

/// A run that supplies no host-authored review provenance still reports its named outcome and every
/// attempt. The receipt names the head as unavailable instead of inventing a revision, and says the
/// reviewer verified the head its own workspace held.
#[tokio::test]
async fn a_review_without_provenance_reports_the_head_as_unavailable() {
    let contract = bounded_review_contract();
    let (_cancel, control, mut durable) =
        crate::native_v2_runner::test_support::control_with_capacity(8);
    let mut state = AgentResponseState::new_review(
        contract.clone(),
        &json!({"diff": "small"}),
        "Review the change.".to_owned(),
        super::ReviewProvenance {
            head_revision: None,
            workspace: None,
            redactions: Vec::new(),
        },
    );
    let evidence = super::TurnEvidence {
        outcome: super::TurnOutcome::Empty,
        ..super::TurnEvidence::default()
    };
    for _ in 0..2 {
        let correction = super::resolve_agent_response(&contract, "")
            .assert_value()
            .with_evidence(evidence.clone());
        assert!(
            state
                .accept("fixture", &control, correction)
                .await
                .assert_value()
                .is_none()
        );
    }
    let correction = super::resolve_agent_response(&contract, "")
        .assert_value()
        .with_evidence(evidence);
    let outcome = state
        .accept("fixture", &control, correction)
        .await
        .assert_value()
        .assert_value();
    let WorkerOutcome::Verifier { signals, .. } = &outcome else {
        panic!("an unreadable review keeps a verifier outcome");
    };
    assert_eq!(
        signals.get(&FieldName::new(review::TRUNCATED_FIELD).assert_value()),
        Some(&EnumLabel::new(review::EMPTY_REASON).assert_value())
    );
    for _ in 0..2 {
        durable.recv().await.assert_value();
    }
    let receipt = match durable.recv().await.assert_value() {
        crate::native_v2_runner::DurableNodeEvent::Output { output, .. } => output.text,
        other => panic!("expected the review receipt: {other:?}"),
    };
    let receipt: Value = serde_json::from_str(
        receipt
            .strip_prefix("review_receipt ")
            .expect("the receipt is announced with its prefix"),
    )
    .assert_value();
    let review_receipt = &receipt["reviewReceipt"];
    assert_eq!(review_receipt["headRevision"], json!(null));
    assert_eq!(review_receipt["headSource"], json!("workspace"));
    assert_eq!(review_receipt["reason"], json!(review::EMPTY_REASON));
    assert_eq!(review_receipt["attempts"], json!(3));
}

/// A plain task with a committed checkout names the revision the reviewer actually read, not a
/// delivery revision: the receipt is written before delivery can manufacture its own commit.
#[tokio::test]
async fn a_review_without_a_declared_scope_names_the_workspace_head() {
    use crate::native_v2_candidate::test_support::{TestGitRepository, git_output};

    let repository = TestGitRepository::candidate();
    let expected = git_output(
        &repository.workspace,
        &["rev-parse", "--verify", "HEAD^{commit}"],
    );
    let contract = bounded_review_contract();
    let (_cancel, control, mut durable) =
        crate::native_v2_runner::test_support::control_with_capacity(8);
    let mut state = AgentResponseState::new_review(
        contract.clone(),
        &json!({"diff": "small"}),
        "Review the change.".to_owned(),
        super::ReviewProvenance {
            head_revision: None,
            workspace: Some(&repository.workspace),
            redactions: Vec::new(),
        },
    );
    let evidence = super::TurnEvidence {
        outcome: super::TurnOutcome::Empty,
        ..super::TurnEvidence::default()
    };
    for _ in 0..2 {
        let correction = super::resolve_agent_response(&contract, "")
            .assert_value()
            .with_evidence(evidence.clone());
        assert!(
            state
                .accept("fixture", &control, correction)
                .await
                .assert_value()
                .is_none()
        );
    }
    let correction = super::resolve_agent_response(&contract, "")
        .assert_value()
        .with_evidence(evidence);
    state
        .accept("fixture", &control, correction)
        .await
        .assert_value()
        .assert_value();
    for _ in 0..2 {
        durable.recv().await.assert_value();
    }
    let receipt = match durable.recv().await.assert_value() {
        crate::native_v2_runner::DurableNodeEvent::Output { output, .. } => output.text,
        other => panic!("expected the review receipt: {other:?}"),
    };
    let receipt: Value = serde_json::from_str(
        receipt
            .strip_prefix("review_receipt ")
            .expect("the receipt is announced with its prefix"),
    )
    .assert_value();
    let review_receipt = &receipt["reviewReceipt"];
    assert_eq!(review_receipt["headRevision"], json!(expected));
    assert_eq!(review_receipt["headSource"], json!("workspace"));
    assert_eq!(review_receipt["reason"], json!(review::EMPTY_REASON));
}

/// An unborn checkout has no commit to name; the receipt still reports the workspace source and
/// the run still fails with its named review outcome.
#[tokio::test]
async fn a_review_of_an_unborn_checkout_reports_no_head() {
    use crate::native_v2_candidate::test_support::{TestDirectory, git};

    let directory = TestDirectory::new("unborn-review");
    git(directory.path(), &["init"]);
    let contract = bounded_review_contract();
    let (_cancel, control, mut durable) =
        crate::native_v2_runner::test_support::control_with_capacity(8);
    let mut state = AgentResponseState::new_review(
        contract.clone(),
        &json!({"diff": "small"}),
        "Review the change.".to_owned(),
        super::ReviewProvenance {
            head_revision: None,
            workspace: Some(directory.path()),
            redactions: Vec::new(),
        },
    );
    let evidence = super::TurnEvidence {
        outcome: super::TurnOutcome::Empty,
        ..super::TurnEvidence::default()
    };
    for _ in 0..2 {
        let correction = super::resolve_agent_response(&contract, "")
            .assert_value()
            .with_evidence(evidence.clone());
        assert!(
            state
                .accept("fixture", &control, correction)
                .await
                .assert_value()
                .is_none()
        );
    }
    let correction = super::resolve_agent_response(&contract, "")
        .assert_value()
        .with_evidence(evidence);
    let outcome = state
        .accept("fixture", &control, correction)
        .await
        .assert_value()
        .assert_value();
    assert!(matches!(outcome, WorkerOutcome::Verifier { .. }));
    for _ in 0..2 {
        durable.recv().await.assert_value();
    }
    let receipt = match durable.recv().await.assert_value() {
        crate::native_v2_runner::DurableNodeEvent::Output { output, .. } => output.text,
        other => panic!("expected the review receipt: {other:?}"),
    };
    let receipt: Value = serde_json::from_str(
        receipt
            .strip_prefix("review_receipt ")
            .expect("the receipt is announced with its prefix"),
    )
    .assert_value();
    let review_receipt = &receipt["reviewReceipt"];
    assert_eq!(review_receipt["headRevision"], json!(null));
    assert_eq!(review_receipt["headSource"], json!("workspace"));
    assert_eq!(review_receipt["reason"], json!(review::EMPTY_REASON));
}

/// A rejected reply that echoes a lane credential is redacted before the attempt detail is stored
/// or the receipt is emitted, while the named reason and provider byte counts stay unchanged.
#[tokio::test]
async fn a_rejected_reply_is_redacted_in_the_receipt() {
    let token = "sk-live-rejected-reply-token-0123456789";
    let body = format!("{{\"response\":\"{token}\"");
    let contract = bounded_review_contract();
    let (_cancel, control, mut durable) =
        crate::native_v2_runner::test_support::control_with_capacity(8);
    let mut state = AgentResponseState::new_review(
        contract.clone(),
        &json!({"diff": "small"}),
        "Review the change.".to_owned(),
        super::ReviewProvenance {
            head_revision: Some("0123456789abcdef".to_owned()),
            workspace: None,
            redactions: vec![token.to_owned()],
        },
    );
    let evidence = super::TurnEvidence {
        outcome: super::TurnOutcome::Empty,
        ..super::TurnEvidence::default()
    };
    for _ in 0..2 {
        let correction = super::resolve_agent_response(&contract, &body)
            .assert_value()
            .with_evidence(evidence.clone());
        assert!(
            state
                .accept("fixture", &control, correction)
                .await
                .assert_value()
                .is_none()
        );
    }
    let correction = super::resolve_agent_response(&contract, &body)
        .assert_value()
        .with_evidence(evidence);
    state
        .accept("fixture", &control, correction)
        .await
        .assert_value()
        .assert_value();
    for _ in 0..2 {
        durable.recv().await.assert_value();
    }
    let receipt = match durable.recv().await.assert_value() {
        crate::native_v2_runner::DurableNodeEvent::Output { output, .. } => output.text,
        other => panic!("expected the review receipt: {other:?}"),
    };
    assert!(
        !receipt.contains(token),
        "the emitted receipt leaked a token"
    );
    let parsed: Value = serde_json::from_str(
        receipt
            .strip_prefix("review_receipt ")
            .expect("the receipt is announced with its prefix"),
    )
    .assert_value();
    let review_receipt = &parsed["reviewReceipt"];
    assert_eq!(review_receipt["reason"], json!(review::EMPTY_REASON));
    assert_eq!(review_receipt["attempts"], json!(3));
    let records = review_receipt["records"].as_array().assert_value();
    assert_eq!(records.len(), 3);
    for record in records {
        let detail = record["detail"].as_str().assert_value();
        assert!(!detail.contains(token), "the stored detail leaked a token");
        assert!(detail.contains("[REDACTED]"), "{detail}");
        assert_eq!(record["reason"], json!(review::EMPTY_REASON));
        assert_eq!(record["finalMessageBytes"], json!(body.len()));
    }
}

/// A shape fault that is not a truncated turn stays the ordinary malformed outcome.
#[tokio::test]
async fn a_review_shape_fault_stays_malformed_after_the_correction_budget() {
    let contract = bounded_review_contract();
    let (_cancel, control, _durable) =
        crate::native_v2_runner::test_support::control_with_capacity(8);
    let mut state = AgentResponseState::new_review(
        contract.clone(),
        &json!({"diff": "small"}),
        "Review the change.".to_owned(),
        super::ReviewProvenance {
            head_revision: None,
            workspace: None,
            redactions: Vec::new(),
        },
    );
    for _ in 0..2 {
        let correction = super::resolve_agent_response(&contract, "{\"response\":1}")
            .assert_value()
            .with_evidence(super::TurnEvidence::default());
        assert!(
            state
                .accept("fixture", &control, correction)
                .await
                .assert_value()
                .is_none()
        );
    }
    let correction = super::resolve_agent_response(&contract, "{\"response\":1}")
        .assert_value()
        .with_evidence(super::TurnEvidence::default());
    let outcome = state
        .accept("fixture", &control, correction)
        .await
        .assert_value()
        .assert_value();
    assert_eq!(
        outcome,
        WorkerOutcome::malformed(),
        "a shape fault is not a truncation outcome"
    );
}

#[test]
fn review_head_provenance_ignores_free_text_and_prefers_the_review_scope() {
    let real = "a".repeat(40);
    let stale = "b".repeat(40);
    let input = json!({
        "deliveryFeedback": format!("an earlier review named headRevision: {stale}"),
        "reviewContext": format!("diff --git a/a b/a\n@@ -1 +1 @@\n-old\n+new\nheadRevision: {stale}"),
        "reviewScope": { "headRevision": real }
    });
    assert_eq!(review::head_revision(&input), Some("a".repeat(40)));
    assert_eq!(
        review::head_revision(&json!({"deliveryFeedback": format!("headRevision: {stale}")})),
        None
    );
}

#[test]
fn an_oversized_diff_is_reviewed_from_a_structured_summary() {
    let instructions = NodeInstructions::new("Review the change.").assert_value();
    let marker = "OMITTED-BODY-MARKER";
    let mut diff =
        String::from("diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n");
    for index in 0..2_000 {
        diff.push_str(&format!(
            "@@ -{index},1 +{index},1 @@\n-old {marker}\n+new {index}\n"
        ));
    }
    let input = json!({
        "task": "- checkout flow resumes after a declined card",
        "reviewContext": {
            "checks": "CHECKS-MARKER: cargo test passed",
            "diff": format!("SETUP-MARKER: prepared the stack\n{diff}")
        }
    });
    let prompt =
        render_agent_prompt(&instructions, &input, &bounded_review_contract()).assert_value();

    assert!(prompt.contains("diff_summary"));
    assert!(prompt.contains("filesChanged"));
    assert!(prompt.contains("checkout flow resumes after a declined card"));
    assert!(prompt.contains("Do not re-read the whole tree"));
    assert!(prompt.contains("CHECKS-MARKER"));
    assert!(prompt.contains("SETUP-MARKER"));
    assert!(!prompt.contains(marker));
}

#[test]
fn an_exhausted_review_ladder_keeps_the_head_and_never_nulls_the_output() {
    let contract = bounded_review_contract();
    let state = AgentResponseState::new_review(
        contract.clone(),
        &json!({"diff": "x".repeat(200_000)}),
        "full input".to_owned(),
        super::ReviewProvenance {
            head_revision: Some("0123456789abcdef".to_owned()),
            workspace: None,
            redactions: Vec::new(),
        },
    );
    assert!(state.review.is_some());
    assert_eq!(
        review::attempt_after(1, review::INVALID_REASON),
        review::ReviewAttempt::ReducedInput
    );
    assert_eq!(
        review::attempt_after(2, review::INVALID_REASON),
        review::ReviewAttempt::VerdictOnly
    );
    assert_eq!(
        review::attempt_after(1, review::LENGTH_REASON),
        review::ReviewAttempt::VerdictOnly,
        "a turn cut at the output limit is re-asked for the verdict only"
    );

    let outcome = contract
        .truncated_outcome(
            &format!(
                "{}{}",
                review::TRUNCATION_OUTCOME_PREFIX,
                review::UNFINISHED_REASON
            ),
            review::UNFINISHED_REASON,
        )
        .expect("a bounded review contract keeps its head as a truncated verdict");
    let WorkerOutcome::Verifier {
        output,
        signals,
        diagnostic,
        ..
    } = &outcome
    else {
        panic!("a truncated review must stay a verifier outcome");
    };
    assert!(!output.is_null());
    assert_eq!(
        signals.get(&FieldName::new(review::TRUNCATED_FIELD).assert_value()),
        Some(&EnumLabel::new(review::UNFINISHED_REASON).assert_value())
    );
    assert!(
        diagnostic.to_string().contains(review::UNFINISHED_REASON),
        "{diagnostic}"
    );
    assert!(
        diagnostic["message"]
            .as_str()
            .is_some_and(|message| message.starts_with(review::TRUNCATION_OUTCOME_PREFIX)),
        "{diagnostic}"
    );

    let records = [review::AttemptRecord::new(
        1,
        review::LENGTH_REASON,
        &TurnEvidence::default(),
        "first attempt".to_owned(),
    )];
    let receipt = review::truncation_receipt(
        Some("0123456789abcdef".to_owned()),
        "reviewScope",
        review::LENGTH_REASON,
        &records,
    );
    assert_eq!(
        receipt["reviewReceipt"]["headRevision"],
        json!("0123456789abcdef")
    );
    assert_eq!(
        receipt["reviewReceipt"]["reason"],
        json!(review::LENGTH_REASON)
    );
    assert_eq!(receipt["reviewReceipt"]["attempts"], json!(1));
    assert_eq!(
        receipt["reviewReceipt"]["records"][0]["reason"],
        json!(review::LENGTH_REASON)
    );
    assert_eq!(
        receipt["reviewReceipt"]["records"][0]["finalMessageBytes"],
        json!(0)
    );

    let prompt = review::verdict_only_prompt(
        &contract,
        &NodeResponseError::new("output was truncated".to_owned()),
        review::ReviewAttempt::VerdictOnly,
        review::LENGTH_REASON,
    );
    assert!(prompt.contains("\"criteria\""));
    assert!(prompt.contains("\"id\""));
    assert!(prompt.contains("never quote a diff"));
    assert!(prompt.contains("stopped at the provider output limit"));

    let notice = review_attempt_notice(
        "fixture",
        1,
        review::ReviewAttempt::VerdictOnly,
        review::LENGTH_REASON,
    );
    assert!(notice.contains("review attempt 1 of 3"));
    assert!(notice.contains("verdict-only"));
    assert!(notice.contains(review::LENGTH_REASON));
}
