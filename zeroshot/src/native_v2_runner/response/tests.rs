use openengine_cluster_protocol::NodeInstructions;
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

#[path = "tests/review_receipts.rs"]
mod review_receipts;
#[path = "tests/review_verdicts.rs"]
mod review_verdicts;
#[path = "tests/schema_and_prompts.rs"]
mod schema_and_prompts;
