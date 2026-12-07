use super::*;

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
        dialect: super::ProviderSchemaDialect::Standard,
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

/// Asserts no run of at least eight characters from the credential survives in `text`.
fn assert_no_credential_fragment(text: &str, credential: &str) {
    let characters = credential.chars().collect::<Vec<_>>();
    for length in 8..=characters.len() {
        for start in 0..=characters.len() - length {
            let fragment = characters[start..start + length].iter().collect::<String>();
            assert!(
                !text.contains(&fragment),
                "leaked {length} characters of a credential: {fragment}"
            );
        }
    }
}

async fn receipt_for_rejected_replies(body: &str, token: &str) -> (String, Value) {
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
        let correction = super::resolve_agent_response(&contract, body)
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
    let correction = super::resolve_agent_response(&contract, body)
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
    let parsed: Value = serde_json::from_str(
        receipt
            .strip_prefix("review_receipt ")
            .expect("the receipt is announced with its prefix"),
    )
    .assert_value();
    (receipt, parsed)
}

/// A rejected reply that echoes a lane credential is redacted before the attempt detail is stored
/// or the receipt is emitted, while the named reason and provider byte counts stay unchanged.
#[tokio::test]
async fn a_rejected_reply_is_redacted_in_the_receipt() {
    let token = "Zr7Qm2Lx9Vt4Bc8Nw5Hk1Pj6Sd3Fg0Aa7Bb2Cc5";
    let straddling = format!("{}\"{token}\"", "a".repeat(1010));
    let past_cut = format!("{}\"{token}\"", "a".repeat(1100));
    let bodies = [
        (format!("{{\"response\":\"{token}\""), true),
        (straddling, true),
        (past_cut, false),
    ];
    for (body, redaction_visible) in bodies {
        let (receipt, parsed) = receipt_for_rejected_replies(&body, token).await;
        assert_no_credential_fragment(&receipt, token);
        let review_receipt = &parsed["reviewReceipt"];
        assert_eq!(review_receipt["reason"], json!(review::EMPTY_REASON));
        assert_eq!(review_receipt["attempts"], json!(3));
        let records = review_receipt["records"].as_array().assert_value();
        assert_eq!(records.len(), 3);
        for record in records {
            let detail = record["detail"].as_str().assert_value();
            assert_no_credential_fragment(detail, token);
            if redaction_visible {
                assert!(detail.contains("[REDACTED]"), "{detail}");
            }
            assert_eq!(record["reason"], json!(review::EMPTY_REASON));
            assert_eq!(record["finalMessageBytes"], json!(body.len()));
        }
    }
}

/// The exhausted-correction notice is redacted against the lane's credentials and bounded, even
/// when the turn is not a bounded review.
#[tokio::test]
async fn exhausted_correction_log_is_redacted() {
    let token = "Zr7Qm2Lx9Vt4Bc8Nw5Hk1Pj6Sd3Fg0Aa7Bb2Cc5";
    let body = json!({
        "response": {
            "output": { "body": "reviewed" },
            "signals": serde_json::Map::from_iter([
                ("verdict".to_owned(), json!("rejected")),
                (token.to_owned(), json!("accepted")),
            ]),
            "diagnostic": { "message": "x" }
        }
    })
    .to_string();
    let contract = bounded_review_contract();
    for reviewed in [true, false] {
        let (_cancel, control, mut durable) =
            crate::native_v2_runner::test_support::control_with_capacity(8);
        let mut state = if reviewed {
            AgentResponseState::new_review(
                contract.clone(),
                &json!({"diff": "small"}),
                "Review the change.".to_owned(),
                super::ReviewProvenance {
                    head_revision: Some("0123456789abcdef".to_owned()),
                    workspace: None,
                    redactions: vec![token.to_owned()],
                },
            )
        } else {
            AgentResponseState::new_plain("Do the work.".to_owned(), vec![token.to_owned()])
        };
        for attempt in 0..3 {
            let correction = super::resolve_agent_response(&contract, &body)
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
        let mut texts = Vec::new();
        let expected = if reviewed { 3 } else { 1 };
        for _ in 0..expected {
            match durable.recv().await.assert_value() {
                crate::native_v2_runner::DurableNodeEvent::Output { output, .. } => {
                    assert_eq!(output.stream, LiveOutputStream::System);
                    texts.push(output.text);
                }
                other => panic!("expected a system notice: {other:?}"),
            }
        }
        let text = texts.last().assert_value();
        assert_no_credential_fragment(text, token);
        assert!(text.contains("[REDACTED]"), "{text}");
        assert!(
            text.len() <= crate::native_v2_capsule::provider_process::text::LIVE_LINE_BYTES,
            "{} bytes",
            text.len()
        );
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

    let prompt = review::verdict_only_prompt(review::VerdictOnlyRequest {
        contract: &contract,
        error: &NodeResponseError::new("output was truncated".to_owned()),
        attempt: review::ReviewAttempt::VerdictOnly,
        reason: review::LENGTH_REASON,
        dialect: ProviderSchemaDialect::Standard,
    });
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
