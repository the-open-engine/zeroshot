use super::*;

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
