use super::*;
use openengine_cluster_protocol::{RunCheckpoint, PositiveInteger, VectorId};
use openengine_cluster_server::Dispatcher;

async fn wire(controller: Arc<NativeV2PlatformController>, params: Value) -> Value {
    let dispatcher = Dispatcher::from_shared(controller, ConnectionContext::default());
    let initialized: Value = serde_json::from_str(
        &dispatcher
            .dispatch(
                &json!({
                    "jsonrpc":"2.0", "id":"init", "method":"initialize",
                    "params":{"protocolVersion":openengine_cluster_protocol::PROTOCOL_VERSION}
                })
                .to_string(),
            )
            .await,
    )
    .assert_value();
    assert!(initialized.get("error").is_none(), "{initialized}");
    serde_json::from_str(
        &dispatcher
            .dispatch(
                &json!({
                    "jsonrpc":"2.0", "id":"resume", "method":"run/resume", "params":params
                })
                .to_string(),
            )
            .await,
    )
    .assert_value()
}

fn checkpoint(name: &str, sequence: u64) -> RunCheckpoint {
    RunCheckpoint {
        checkpoint_id: CheckpointId::new(name).assert_value(),
        sequence: PositiveInteger::new(sequence).assert_value(),
        node: NodeName::new("worker").assert_value(),
        map_indices: vec![],
        loop_iterations: vec![],
        created_at: UnixTimestampMillis::new(sequence).assert_value(),
    }
}

#[tokio::test]
async fn public_failed_resume_selects_the_newest_eligible_checkpoint_or_requires_restart() {
    for available in [false, true] {
        for selection in [None, Some("checkpoint"), Some("restart")] {
            if !available && selection == Some("checkpoint") {
                continue;
            }
            let (ledger, _, runtime) = runtime_parts(Arc::new(FakeDriver::new(Behavior::Complete)));
            let (source, before_failure) = failed_source(&ledger, "public-failed").await;
            let boundary = in_part(&source, &before_failure);
            let mut host = RewindHost::new(runtime, move |_, id| {
                if id.as_str() == "unavailable" {
                    Err(
                        std::io::Error::new(std::io::ErrorKind::NotFound, "checkpoint retired")
                            .into(),
                    )
                } else {
                    Ok(boundary.clone())
                }
            });
            if available {
                Arc::get_mut(&mut host).unwrap().inventory = vec![
                    checkpoint("older", 1),
                    checkpoint("newest", 2),
                    checkpoint("unavailable", 3),
                ];
            }
            let controller = Arc::new(hosted(&ledger, host.clone()).await);
            let mut params = serde_json::to_value(resume_params(&source)).assert_value();
            if let Some(kind) = selection {
                params["from"] = if kind == "checkpoint" {
                    json!({"kind":"checkpoint","checkpointId":"older"})
                } else {
                    json!({"kind":"restart"})
                };
            }
            let result = wire(controller.clone(), params).await;
            if !available && selection.is_none() {
                let message = result["error"]["message"].as_str().unwrap();
                assert!(
                    message.contains("no eligible surviving entry checkpoints"),
                    "{result}"
                );
                assert!(
                    message.contains(&format!("zeroshot resume {} --restart", source.as_str()))
                );
                assert!(host.reserved().is_empty());
                assert_eq!(ledger.list().await.assert_value().len(), 1);
            } else {
                assert_eq!(result["result"], json!({"runId":source}), "{result}");
                let reservation = host.reserved().pop().unwrap();
                let expected = match selection {
                    Some("restart") => CheckpointRestoreSelection::Latest,
                    Some("checkpoint") => CheckpointRestoreSelection::Checkpoint {
                        checkpoint_id: CheckpointId::new("older").assert_value(),
                    },
                    _ => CheckpointRestoreSelection::Checkpoint {
                        checkpoint_id: CheckpointId::new("newest").assert_value(),
                    },
                };
                assert_eq!(reservation.2, expected);
                assert!(!reservation.3, "default recovery keeps current files");
                controller.wait_runtime_settled(&reservation.1).await;
                let (id, through, _) = receipt(&ledger, &reservation.1).await;
                assert_eq!(
                    id,
                    match expected {
                        CheckpointRestoreSelection::Checkpoint { checkpoint_id } =>
                            Some(checkpoint_id),
                        _ => None,
                    }
                );
                assert_eq!(
                    through,
                    Some(if selection == Some("restart") {
                        start_of(&source)
                    } else {
                        in_part(&source, &before_failure)
                    })
                );
            }
            assert_eq!(
                host.checkpoint_reads.load(Ordering::SeqCst),
                if selection.is_some() {
                    0
                } else if available {
                    3
                } else {
                    1
                }
            );
        }
    }
}

#[tokio::test]
async fn public_resume_after_handoff_suggests_the_original_run_and_named_question() {
    let (ledger, _, runtime) = runtime_parts(Arc::new(FakeDriver::new(Behavior::Complete)));
    let source = suspended_source(&ledger, "hint-source").await;
    let child = started(&ledger, "hint-child").await;
    let question = VectorId::new("named-question").assert_value();
    ledger
        .append(
            &child,
            vec![
                crate::v2_run_ledger::vector_event(
                    &child,
                    RunVectorContent::Continuation {
                        resumed_from: source.clone(),
                        checkpoint_id: None,
                        history_through: None,
                    },
                )
                .assert_value(),
                RunEvent::Suspended {
                    suspension: RunSuspension::Request {
                        node: NodeName::new("approval").assert_value(),
                        created_at: UnixTimestampMillis::new(1).assert_value(),
                        request: Box::new(openengine_cluster_protocol::RunRequest {
                            values: Default::default(),
                            id: question.clone(),
                            artifacts: Default::default(),
                            text: "Approve?".into(),
                            signals: serde_json::from_value(json!({"RUN_ID":["approved"]}))
                                .assert_value(),
                            output: serde_json::from_value(json!({
                                "kind":"record", "fields":{
                                    "RUN_ID":{"required":true,"type":{"kind":"string"}}
                                }
                            }))
                            .assert_value(),
                            expires_at: UnixTimestampMillis::new(4_000_000_000_000).assert_value(),
                        }),
                    },
                },
            ],
        )
        .await
        .assert_value();
    let host = RewindHost::new(runtime, no_checkpoints);
    host.reserved.lock().unwrap().push((
        source.clone(),
        child.clone(),
        CheckpointRestoreSelection::Continue,
        false,
    ));
    let controller = Arc::new(hosted(&ledger, host).await);
    let result = wire(controller.clone(), json!({"runId":source})).await;
    let message = result["error"]["message"].as_str().unwrap();
    assert!(
        message.contains(&format!(
            "zeroshot answer {} --request-id {} --input FILE",
            source.as_str(),
            question.as_str()
        )),
        "{result}"
    );
    assert!(!result.to_string().contains(child.as_str()), "{result}");
    // RUN_ID is also a legal authored field name, not a placeholder in validation errors.
    for signals in [json!({}), json!({"RUN_ID":"approved"})] {
        let result = wire(
            controller.clone(),
            json!({
                "runId":source, "from":{
                    "kind":"answer", "requestId":question, "signals":signals, "output":{}
                }
            }),
        )
        .await;
        let message = result["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("RUN_ID") && message.contains("required"),
            "{result}"
        );
        assert!(!message.contains(source.as_str()), "{result}");
        assert!(!message.contains(child.as_str()), "{result}");
    }
    assert_eq!(ledger.list().await.assert_value().len(), 2);
    let alias = wire(controller, json!({"runId":child})).await;
    assert!(alias.get("error").is_some(), "{alias}");
}
