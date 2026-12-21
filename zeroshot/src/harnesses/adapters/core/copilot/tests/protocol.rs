use super::*;

#[tokio::test]
async fn protocol_negotiation_rejects_bad_results_before_starting_a_session() {
    for (result, reason) in [
        (json!({"protocolVersion": 2}), "received protocol 2"),
        (json!({"protocolVersion": 5}), "received protocol 5"),
        (json!({}), "protocolVersion is missing"),
        (
            json!({"protocolVersion": null}),
            "protocolVersion is malformed",
        ),
        (
            json!({"protocolVersion": "3"}),
            "protocolVersion is malformed",
        ),
        (
            json!({"protocolVersion": 3.0}),
            "protocolVersion is malformed",
        ),
        (
            json!({"protocolVersion": 3.5}),
            "protocolVersion is malformed",
        ),
        (
            json!({"protocolVersion": "untrusted-response-secret\n"}),
            "protocolVersion is malformed",
        ),
        (json!(null), "connect result is malformed"),
        (
            json!([{"protocolVersion": 3}]),
            "connect result is malformed",
        ),
    ] {
        let fixture = Fixture::with_values(
            "connect_reply_fixture",
            BTreeMap::from([("PROTOCOL_RESULT".to_owned(), result.to_string())]),
        )
        .await;
        let (events, outcome) = complete(fixture.start(1).await).await;
        let Err(NodeRunnerError::DriverDetail(error)) = outcome else {
            panic!("expected protocol detail: {outcome:?}");
        };
        assert!(error.contains(reason), "{error}");
        assert!(error.contains("requires RPC protocol 3 or 4"), "{error}");
        assert!(error.contains("@github/copilot@1.0.129"), "{error}");
        assert!(error_output(&events).is_empty());
        assert!(!format!("{events:?} {error}").contains("untrusted-response-secret"));
        assert!(!format!("{events:?} {error}").contains("gho_fake-secret"));
        let capture = fixture.capture();
        assert_eq!(method_count(&capture, "connect"), 1);
        for method in ["session.create", "session.resume", "session.send"] {
            assert_eq!(method_count(&capture, method), 0);
        }
    }
}

#[tokio::test]
async fn protocol_negotiation_retains_transport_failure_diagnostics() {
    for (mode, detail) in [
        ("protocol_eof", "Copilot exited before replying to connect"),
        (
            "protocol_truncated",
            "Copilot RPC stream ended inside a message",
        ),
    ] {
        let fixture = Fixture::new(mode).await;
        let (events, outcome) = complete(fixture.start(1).await).await;
        let Err(NodeRunnerError::DriverDetail(error)) = outcome else {
            panic!("expected transport detail: {outcome:?}");
        };
        assert!(error.contains(detail), "{error}");
        assert!(!error.contains("requires RPC protocol 3 or 4"), "{error}");
        assert!(error_output(&events).is_empty());
        assert!(!format!("{events:?} {error}").contains("gho_fake-secret"));
        assert_eq!(method_count(&fixture.capture(), "session.create"), 0);
        assert_eq!(method_count(&fixture.capture(), "session.send"), 0);
    }
}
