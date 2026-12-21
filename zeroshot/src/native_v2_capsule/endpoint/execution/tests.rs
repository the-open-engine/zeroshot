use openengine_cluster_protocol::{MAX_SAFE_GENERATION, NodeName, RunId, TokenCount};
use openengine_cluster_testkit::assertions::{AssertError, AssertValue};

use super::*;

fn usage(tokens: u64) -> TokenUsageDelta {
    TokenUsageDelta {
        input_tokens: TokenCount::new(tokens).assert_value(),
        output_tokens: TokenCount::new(tokens).assert_value(),
        cache_read_input_tokens: None,
        cache_creation_input_tokens: None,
    }
}

#[test]
fn boundary_contract_usage_overflow_is_incomplete_and_overrides_cancellation() {
    let mut metadata = TerminalMetadata::default();
    metadata.retain(CapsuleNodeEvent::TokenUsage {
        usage: Some(usage(MAX_SAFE_GENERATION)),
    });
    metadata.retain(CapsuleNodeEvent::TokenUsage {
        usage: Some(usage(1)),
    });

    let events = metadata.into_events(Err(NodeRunnerError::Cancelled));
    assert!(matches!(
        events.as_slice(),
        [
            CapsuleNodeEvent::TokenUsage { usage: Some(known) },
            CapsuleNodeEvent::TokenUsage { usage: None },
            CapsuleNodeEvent::Failed {
                failure: CapsuleNodeFailure::ExecutionFailed
            }
        ] if known.input_tokens.get() == MAX_SAFE_GENERATION
    ));
}

#[test]
fn boundary_contract_cleanup_failure_survives_usage_overflow_and_wire_roundtrip() {
    let metadata = TerminalMetadata {
        overflowed: true,
        ..TerminalMetadata::default()
    };
    let events = metadata.into_events(Err(NodeRunnerError::CleanupUnconfirmed));
    let encoded = serde_json::to_string(&events).assert_value();
    let decoded: Vec<CapsuleNodeEvent> = serde_json::from_str(&encoded).assert_value();
    let [CapsuleNodeEvent::Failed { failure }] = decoded.as_slice() else {
        panic!("cleanup failure must survive metadata and serialization");
    };
    assert_eq!(failure.into_runner(), NodeRunnerError::CleanupUnconfirmed);
}

#[test]
fn boundary_contract_usage_reduction_handles_incomplete_optional_and_each_overflow_boundary() {
    let mut metadata = TerminalMetadata::default();
    metadata.retain(CapsuleNodeEvent::Output {
        output: CapsuleOutput {
            stream: CapsuleOutputStream::System,
            text: "ignored".to_owned(),
            diagnostic: None,
        },
        timestamp: UnixTimestampMillis::new(1).assert_value(),
    });
    metadata.retain(CapsuleNodeEvent::TokenUsage { usage: None });
    metadata.retain(CapsuleNodeEvent::TokenUsage {
        usage: Some(usage(2)),
    });
    metadata.retain(CapsuleNodeEvent::TokenUsage {
        usage: Some(usage(3)),
    });
    assert_eq!(metadata.known_usage.assert_value().input_tokens.get(), 5);
    assert!(metadata.incomplete);

    let maximum = TokenCount::new(MAX_SAFE_GENERATION).assert_value();
    let one = TokenCount::new(1).assert_value();
    let base = TokenUsageDelta {
        input_tokens: one,
        output_tokens: maximum,
        cache_read_input_tokens: None,
        cache_creation_input_tokens: None,
    };
    assert!(TokenUsageDelta::checked_add(base, usage(1)).is_none());

    let cache_read = TokenUsageDelta {
        input_tokens: one,
        output_tokens: one,
        cache_read_input_tokens: Some(maximum),
        cache_creation_input_tokens: None,
    };
    let cache_read_increment = TokenUsageDelta {
        cache_read_input_tokens: Some(one),
        ..usage(1)
    };
    assert!(TokenUsageDelta::checked_add(cache_read, cache_read_increment).is_none());

    let cache_create = TokenUsageDelta {
        input_tokens: one,
        output_tokens: one,
        cache_read_input_tokens: None,
        cache_creation_input_tokens: Some(maximum),
    };
    let cache_create_increment = TokenUsageDelta {
        cache_creation_input_tokens: Some(one),
        ..usage(1)
    };
    assert!(TokenUsageDelta::checked_add(cache_create, cache_create_increment).is_none());
    assert_eq!(
        cache_read_increment
            .checked_add(usage(1))
            .assert_value()
            .cache_read_input_tokens,
        None
    );
}

#[tokio::test]
async fn boundary_contract_completion_and_reservation_helpers_fail_closed_without_touching_other_entries()
 {
    let (terminal, receiver) = oneshot::channel();
    send_local_completion(terminal, None, false, TerminalMetadata::default());
    receiver.await.assert_error();

    let (terminal, receiver) = oneshot::channel();
    send_local_completion(
        terminal,
        Some(Err(NodeRunnerError::Cancelled)),
        true,
        TerminalMetadata::default(),
    );
    receiver.await.assert_error();

    let (terminal, receiver) = oneshot::channel();
    send_local_completion(
        terminal,
        Some(Err(NodeRunnerError::SessionLost)),
        false,
        TerminalMetadata::default(),
    );
    assert!(matches!(
        receiver.await.assert_value().as_slice(),
        [CapsuleNodeEvent::Failed {
            failure: CapsuleNodeFailure::SessionLost
        }]
    ));

    let reference = reference();
    let (first_done, first_receiver) = watch::channel(false);
    let (second_done, second_receiver) = watch::channel(false);
    let (first_cancel, _) = watch::channel(false);
    let (second_cancel, _) = watch::channel(false);
    let state = Mutex::new(EndpointState {
        active: vec![
            EndpointExecution {
                delivery_ack: None,
                reference: reference.clone(),
                cancel: first_cancel,
                done: first_receiver,
            },
            EndpointExecution {
                delivery_ack: None,
                reference: reference.clone(),
                cancel: second_cancel,
                done: second_receiver,
            },
        ],
        ..EndpointState::default()
    });
    remove_endpoint_execution(&state, &reference, &first_done).await;
    let state_guard = state.lock().await;
    assert_eq!(state_guard.active.len(), 1);
    assert!(
        state_guard.active[0]
            .done
            .same_channel(&second_done.subscribe())
    );
    drop(state_guard);
    remove_endpoint_execution(&state, &reference, &first_done).await;
    assert_eq!(state.lock().await.active.len(), 1);
}

fn reference() -> ExecutionRef {
    ExecutionRef {
        origin_run_id: None,
        public_run_id: None,
        run_id: RunId::new("run-endpoint-reducer"),
        node: NodeName::new("worker").assert_value(),
        node_instance: crate::native_v2_contract::NodeInstanceId::new(1).assert_value(),
        execution: crate::native_v2_contract::ExecutionId::new(1).assert_value(),
    }
}

#[test]
fn cancellation_error_buffer_is_bounded_and_cleanup_failure_keeps_priority() {
    for (completion, expected) in [
        (
            NodeRunnerError::Cancelled,
            CapsuleNodeFailure::ExecutionFailed,
        ),
        (
            NodeRunnerError::CleanupUnconfirmed,
            CapsuleNodeFailure::CleanupUnconfirmed,
        ),
    ] {
        let mut metadata = TerminalMetadata::default();
        let capacity = crate::native_v2_runner::DURABLE_OUTPUT_CAPACITY;
        for index in 0..=capacity {
            metadata.retain(CapsuleNodeEvent::Output {
                output: CapsuleOutput {
                    stream: CapsuleOutputStream::Error,
                    text: format!("error {index}"),
                    diagnostic: None,
                },
                timestamp: UnixTimestampMillis::new(index as u64 + 1).assert_value(),
            });
        }
        let events = metadata.into_events(Err(completion));
        assert_eq!(events.len(), capacity + 2);
        for (index, event) in events[..capacity].iter().enumerate() {
            assert!(
                matches!(event, CapsuleNodeEvent::Output { output, timestamp }
                if output.text == format!("error {index}") && timestamp.get() == index as u64 + 1)
            );
        }
        assert_eq!(
            diagnostic_kind(&events[capacity]),
            Some(FailureDiagnosticKind::Incomplete)
        );
        assert!(
            matches!(&events[capacity + 1], CapsuleNodeEvent::Failed { failure } if *failure == expected)
        );
    }
}

#[test]
fn canonical_runner_detail_survives_wire_reduction_once() {
    let cause = NodeRunnerError::DriverDetail("underlying provider failure".to_owned());
    let event = CapsuleNodeEvent::Output {
        output: LiveOutput::diagnostic(FailureDiagnosticKind::Failure, cause.to_string()).into(),
        timestamp: UnixTimestampMillis::new(7).assert_value(),
    };
    let mut metadata = TerminalMetadata::default();
    metadata.retain(event.clone());
    let events = metadata.into_events(Err(cause));
    assert_eq!(events.len(), 2);
    assert_eq!(events[0], event);
    assert!(matches!(
        events[1],
        CapsuleNodeEvent::Failed {
            failure: CapsuleNodeFailure::ExecutionFailed
        }
    ));
    let encoded = serde_json::to_string(&events).assert_value();
    assert_eq!(
        serde_json::from_str::<Vec<CapsuleNodeEvent>>(&encoded).assert_value(),
        events
    );
}

#[test]
fn prior_recovered_diagnostic_never_hides_a_different_terminal_detail() {
    let mut metadata = TerminalMetadata::default();
    metadata.retain(CapsuleNodeEvent::Output {
        output: LiveOutput::diagnostic(FailureDiagnosticKind::Failure, "earlier evidence").into(),
        timestamp: UnixTimestampMillis::new(7).assert_value(),
    });
    let events = metadata.into_events(Err(NodeRunnerError::DriverDetail("final cause".to_owned())));
    assert_eq!(events.len(), 3);
    assert!(matches!(&events[1], CapsuleNodeEvent::Output { output, .. }
        if output.diagnostic == Some(FailureDiagnosticKind::Failure) && output.text.contains("final cause")));
}

#[test]
fn capsule_rejects_failure_metadata_on_an_ordinary_output_stream() {
    let output = CapsuleOutput {
        stream: CapsuleOutputStream::System,
        text: "wrong stream".to_owned(),
        diagnostic: Some(FailureDiagnosticKind::Failure),
    };
    assert_eq!(output.into_live(), Err(NodeRunnerError::UnsafeOutput));
}

#[test]
fn dropped_terminal_diagnostic_does_not_suppress_the_final_runner_detail() {
    let mut metadata = TerminalMetadata::default();
    let capacity = crate::native_v2_runner::DURABLE_OUTPUT_CAPACITY;
    for index in 0..capacity {
        metadata.retain(CapsuleNodeEvent::Output {
            output: CapsuleOutput {
                stream: CapsuleOutputStream::Error,
                text: format!("earlier error {index}"),
                diagnostic: None,
            },
            timestamp: UnixTimestampMillis::new(index as u64 + 1).assert_value(),
        });
    }
    let cause = NodeRunnerError::DriverDetail("last useful cause".to_owned());
    metadata.retain(CapsuleNodeEvent::Output {
        output: LiveOutput::diagnostic(FailureDiagnosticKind::Failure, cause.to_string()).into(),
        timestamp: UnixTimestampMillis::new(capacity as u64 + 1).assert_value(),
    });
    let events = metadata.into_events(Err(cause));
    assert_eq!(events.len(), capacity + 3);
    assert_eq!(
        diagnostic_kind(&events[capacity]),
        Some(FailureDiagnosticKind::Incomplete)
    );
    assert!(
        matches!(&events[capacity + 1], CapsuleNodeEvent::Output { output, .. }
        if output.diagnostic == Some(FailureDiagnosticKind::Failure)
            && output.text.contains("last useful cause"))
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, CapsuleNodeEvent::TokenUsage { usage: None }))
    );
}

fn diagnostic_kind(event: &CapsuleNodeEvent) -> Option<FailureDiagnosticKind> {
    match event {
        CapsuleNodeEvent::Output { output, .. } => output.diagnostic,
        _ => None,
    }
}

#[test]
fn verifier_system_evidence_survives_capsule_terminal_buffer_and_wire_validation() {
    let mut output =
        LiveOutput::new(LiveOutputStream::System, "graph-defined verifier result").assert_value();
    output.diagnostic = Some(FailureDiagnosticKind::Verifier);
    let wire = CapsuleOutput::from(output.clone());
    assert_eq!(wire.clone().into_live().assert_value(), output);
    let mut metadata = TerminalMetadata::default();
    metadata.retain(CapsuleNodeEvent::Output {
        output: wire,
        timestamp: UnixTimestampMillis::MIN,
    });
    let events = metadata.into_events(Err(NodeRunnerError::Cancelled));
    assert_eq!(
        diagnostic_kind(&events[0]),
        Some(FailureDiagnosticKind::Verifier)
    );
}

#[test]
fn cancellation_retains_latest_delivery_receipts_before_terminal_failure() {
    let mut metadata = TerminalMetadata::default();
    metadata.retain(CapsuleNodeEvent::DeliveryState {
        state: crate::native_v2_runner::test_support::delivery_checkpoint(
            serde_json::json!({"revision":"old"}),
            1,
        ),
    });
    let latest = crate::native_v2_runner::test_support::delivery_checkpoint(
        serde_json::json!({"revision":"verified", "reply":7}),
        2,
    );
    let progress = crate::native_v2_runner::test_support::delivery_progress();
    let mut old = progress.clone();
    old.head_revision = "a".repeat(40);
    metadata.retain(CapsuleNodeEvent::DeliveryProgress { status: old });
    metadata.retain(CapsuleNodeEvent::DeliveryProgress {
        status: progress.clone(),
    });
    metadata.retain(CapsuleNodeEvent::DeliveryState {
        state: latest.clone(),
    });
    let events = metadata.into_events(Err(NodeRunnerError::Cancelled));
    let encoded = serde_json::to_vec(&events).assert_value();
    let decoded: Vec<CapsuleNodeEvent> = serde_json::from_slice(&encoded).assert_value();
    assert_eq!(
        decoded,
        vec![
            CapsuleNodeEvent::DeliveryProgress { status: progress },
            CapsuleNodeEvent::DeliveryState { state: latest },
            CapsuleNodeEvent::Failed {
                failure: CapsuleNodeFailure::Cancelled
            }
        ]
    );
}
