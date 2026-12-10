use super::*;
use crate::native_v2_cli::NativeV2CliBackend;

#[tokio::test]
async fn named_steer_keeps_the_original_run_and_rejects_a_foreign_receipt() {
    for reply_run in ["run-contract", "wrong-run"] {
        let (client_write, server_read) = tokio::io::duplex(8192);
        let (mut server_write, client_read) = tokio::io::duplex(8192);
        let backend = NamedTargetCliBackend::new(StubConnector {
            transport: Arc::new(NdjsonTransport::new(client_read, client_write)),
            hosted_status: Some(status("admitted")),
            status_reads: Mutex::default(),
            answer_files: None,
        });
        let peer = tokio::spawn(async move {
            let mut read = BufReader::new(server_read);
            let request = read_operation(&mut read, &mut server_write).await;
            let receipt = json!({"runId":reply_run,
                "steer":{"id":"direction-1","mode":"once","node":"reviewer","createdAt":1,
                "textBytes":5,"excerpt":"pause","receivedExecutions":0,"executions":[]}});
            let response = json!({"jsonrpc":"2.0","id":request["id"],"result":receipt});
            server_write
                .write_all(format!("{response}\n").as_bytes())
                .await
                .assert_value();
            request
        });
        let result = backend
            .run_steer(
                Some("prod"),
                openengine_cluster_protocol::RunSteerParams {
                    run_id: RunId::new("run-contract"),
                    part_id: None,
                    text: "pause".into(),
                    node: Some(
                        openengine_cluster_protocol::NodeName::new("reviewer").assert_value(),
                    ),
                    mode: openengine_cluster_protocol::SteeringMode::Once,
                },
            )
            .await;
        let rpc = peer.await.assert_value();
        assert_eq!(rpc["method"], "run/steer");
        assert_eq!(
            rpc["params"],
            json!({"runId":"run-contract", "node":"reviewer","mode":"once","text":"pause"})
        );
        assert_eq!(
            backend
                .connector
                .status_reads
                .lock()
                .assert_value()
                .as_slice(),
            &[(
                "prod".into(),
                RunStatusParams::new(RunId::new("run-contract"))
            )]
        );
        if reply_run == "run-contract" {
            let receipt = serde_json::to_value(result.assert_value()).assert_value();
            assert_eq!(receipt["runId"], "run-contract");
            assert!(receipt.get("partId").is_none());
        } else {
            assert!(matches!(
                result.assert_error(),
                NativeV2CliError::Protocol(_)
            ));
        }
    }
}

#[tokio::test]
async fn queued_suspend_sends_no_capsule_action() {
    let backend = NamedTargetCliBackend::new(StubConnector::new(Some(status("queued"))));
    let result = backend
        .run_suspend(
            Some("prod"),
            RunStatusParams::new(RunId::new("run-contract")),
        )
        .await;
    assert!(
        matches!(result, Err(NativeV2CliError::Remote {code, ..}) if code == "invalid_request")
    );
    assert!(
        backend
            .connector
            .transport
            .requests
            .lock()
            .assert_value()
            .is_empty()
    );
}
