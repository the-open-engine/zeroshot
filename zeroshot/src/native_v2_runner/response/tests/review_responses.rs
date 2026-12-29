use super::*;
use crate::native_v2_admission::tests::delivery_metadata::{invalid_metadata, response_bounds};

fn contract() -> NodeResponseContract {
    NodeResponseContract::Worker {
        output: serde_json::from_value(json!({"kind":"record","fields":{
            "reviewResponses":{"type":crate::native_v2_delivery::contract::review_responses_schema().unwrap(),"required":true},
            "customContext":{"type":{"kind":"string"},"required":true}
        }})).unwrap(),
    }
}

fn resolve(worker: &str, replies: Value, rendering: CorrectionRendering) -> AgentResponse {
    resolve_agent_response_rendering(
        &contract(),
        &json!({"response":{"reviewResponses":replies,"customContext":"custom graph handoff"}})
            .to_string(),
        rendering,
        Some(AgentResponseContext {
            software_worker: worker == "builtin.agent.software-worker@1",
            filepaths: Path::new(".").into(),
        }),
    )
    .unwrap()
}

#[test]
fn software_review_responses_reuse_delivery_rules_before_accepting_provider_output() {
    let cases = invalid_metadata()
        .into_iter()
        .filter_map(|(label, patch)| {
            patch
                .get("reviewResponses")
                .map(|replies| (label, replies.clone(), false))
        })
        .chain(response_bounds());
    for (label, replies, valid) in cases {
        for rendering in [
            CorrectionRendering::Contract(
                ResponseDelivery::Message,
                ProviderSchemaDialect::Standard,
            ),
            CorrectionRendering::Contract(
                ResponseDelivery::StructuredOutput,
                ProviderSchemaDialect::Standard,
            ),
            CorrectionRendering::Schema(ProviderSchemaDialect::OpenAiStrict),
        ] {
            let result = resolve(
                "builtin.agent.software-worker@1",
                replies.clone(),
                rendering,
            );
            assert_eq!(
                matches!(result, AgentResponse::Complete(_)),
                valid,
                "{label}"
            );
            if let AgentResponse::Correction { prompt, diagnostic } = result {
                assert!(
                    diagnostic.diagnostic().starts_with("reviewResponses"),
                    "{label}: {diagnostic}"
                );
                assert!(prompt.contains("Only reply to actual external conversations"));
                assert!(prompt.contains("reviewResponses: []"));
            }
        }
    }
}

#[test]
fn software_review_responses_name_malformed_fields_without_echoing_values() {
    let valid = json!({"threadId":"SECRET_THREAD","version":"aB09".repeat(16),
        "disposition":"addressed","response":"SECRET_BODY"});
    for (field, value, rule) in [
        ("threadId", json!(12), "must be a string"),
        ("threadId", json!("SECRET\nTHREAD"), "no control characters"),
        (
            "version",
            json!("SECRET_COMMIT"),
            "64 ASCII hexadecimal characters",
        ),
        ("version", json!(12), "must be a string"),
        ("version", Value::Null, "must be a string"),
        ("response", Value::Null, "must be a string"),
        ("response", json!("SECRET\rBODY"), "no control characters"),
        (
            "disposition",
            json!("SECRET_DISPOSITION"),
            "must be addressed or declined",
        ),
    ] {
        let mut reply = valid.clone();
        reply[field] = value;
        let AgentResponse::Correction { prompt, diagnostic } = resolve(
            "builtin.agent.software-worker@1",
            json!([reply]),
            CorrectionRendering::Schema(ProviderSchemaDialect::Standard),
        ) else {
            panic!("accepted invalid {field}")
        };
        for text in [prompt.as_str(), diagnostic.diagnostic()] {
            assert!(
                text.contains(&format!("reviewResponses[0].{field}")),
                "{text}"
            );
            assert!(text.contains(rule), "{text}");
            assert!(!text.contains("SECRET"), "{text}");
        }
    }
    for replies in [json!([]), json!([valid])] {
        assert!(matches!(
            resolve(
                "builtin.agent.software-worker@1",
                replies,
                CorrectionRendering::Schema(ProviderSchemaDialect::Standard)
            ),
            AgentResponse::Complete(_)
        ));
    }
}

#[test]
fn unrelated_workers_keep_their_own_review_responses_contract() {
    let replies = json!([{"threadId":"internal","version":"a".repeat(40),
        "disposition":"declined","response":"Custom worker output."}]);
    for worker in ["custom.worker@1", "builtin.agent.software-worker@2"] {
        assert!(matches!(
            resolve(
                worker,
                replies.clone(),
                CorrectionRendering::Schema(ProviderSchemaDialect::Standard)
            ),
            AgentResponse::Complete(_)
        ));
    }
}

#[test]
fn type_validation_accepts_the_malformed_version_that_delivery_rejects() {
    let replies = json!([{"threadId":"internalFeedback","version":"a".repeat(40),
        "disposition":"addressed","response":"Internal fix verified."}]);
    // These are the unchanged type and delivery validators on either side of the defect.
    contract()
        .parse_agent_response(
            &json!({"reviewResponses":replies,
        "customContext":"handoff"})
            .to_string(),
        )
        .unwrap();
    assert!(
        crate::native_v2_delivery::validate_delivery_input(&json!({
            "title":"fix: guard empty input", "description":"Guard empty input.",
            "reviewResponses":replies,
        }))
        .is_err()
    );
    assert!(matches!(
        resolve(
            "builtin.agent.software-worker@1",
            replies,
            CorrectionRendering::Schema(ProviderSchemaDialect::Standard)
        ),
        AgentResponse::Correction { .. }
    ));
}
