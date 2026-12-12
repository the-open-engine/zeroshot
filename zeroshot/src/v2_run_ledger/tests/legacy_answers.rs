use super::*;
use std::sync::Arc;
use openengine_cluster_testkit::assertions::AssertError;
use openengine_cluster_protocol::{
    RequestState, RunVector, RunVectorContent, RunVectorParams, VectorId,
};

#[tokio::test]
async fn sqlite_legacy_file_answers_are_unavailable_while_scalar_and_v5_receipts_stay_exact() {
    for (legacy, file) in [(true, true), (true, false), (false, true)] {
        let directory = tempfile::tempdir().assert_value();
        let path = directory.path().join("retained.sqlite3");
        let run = RunId::new(uuid::Uuid::now_v7().to_string());
        let question = VectorId::new("question").assert_value();
        let answer_id = VectorId::new("answer").assert_value();
        let schema = if file {
            json!({"kind":"filepath"})
        } else {
            json!({"kind":"string"})
        };
        let original =
            json!({"kind":"staged","runId":"upload-attempt","operation":"answer-upload"});
        let output = if legacy {
            json!("/private/worker/hydrated-input")
        } else {
            original.clone()
        };
        let mut answer = json!({"kind":"answer", "requestId":question,
            "answer":{"signals":{}, "output":output}});
        if !legacy {
            answer["answeredBy"] =
                json!({"kind":"unknown","displayName":"Unidentified local caller"});
            answer["answeredAt"] = json!(1000);
        }
        {
            let ledger = SqliteRunLedger::open(&path).assert_value();
            ledger
                .create_or_get(create(run.as_str(), "legacy-answer", 'a'))
                .await
                .assert_value();
            ledger
                .append(
                    &run,
                    vec![
                        RunEvent::RunStarted,
                        RunEvent::Vector {
                            vector: RunVector {
                                id: question.clone(),
                                run_id: run.clone(),
                                created_at: UnixTimestampMillis::new(1).assert_value(),
                                content: serde_json::from_value(
                                    json!({"kind":"request", "artifacts":{},
                        "node":"approval", "text":"Choose a file", "signals":{}, "output":schema,
                        "expiresAt":2000}),
                                )
                                .assert_value(),
                            },
                        },
                        RunEvent::Vector {
                            vector: RunVector {
                                id: answer_id.clone(),
                                run_id: run.clone(),
                                created_at: UnixTimestampMillis::new(2).assert_value(),
                                // The old writer's exact released shape has neither actor nor acceptance time.
                                content: serde_json::from_value(answer).assert_value(),
                            },
                        },
                        RunEvent::Terminal {
                            result: TerminalResult::Succeeded {
                                output: Value::Null,
                            },
                        },
                    ],
                )
                .await
                .assert_value();
        }
        let ledger = Arc::new(SqliteRunLedger::open_read_only(&path).assert_value());
        let detail = super::super::inbox::show_selected(
            ledger.as_ref(),
            &run,
            UnixTimestampMillis::new(3000).assert_value(),
            Some(&question),
        )
        .await
        .assert_value();
        assert_eq!(detail.state, RequestState::Answered);
        assert_eq!(detail.request.id, question);
        assert_eq!(detail.answer_unavailable, legacy && file);
        assert_eq!(detail.answered_at.is_none(), legacy);
        detail.validate_receipt().assert_value();
        let public = super::super::vectors::show(
            ledger.as_ref(),
            RunVectorParams {
                run_id: run.clone(),
                part_id: None,
                id: answer_id.clone(),
            },
        )
        .await
        .assert_value();
        public.content.validate_receipt().assert_value();
        let serialized = serde_json::to_value(&public).assert_value();
        assert_eq!(
            serialized
                .get("answerUnavailable")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            legacy && file
        );
        if legacy && file {
            assert!(detail.answer.is_none());
            assert!(serialized.get("answer").is_none());
            let retry = serde_json::from_value(json!({"kind":"answer", "requestId":question,
                "signals":{}, "output":original}))
            .assert_value();
            assert!(
                crate::native_v2_request::replay_answer(&detail, &retry)
                    .assert_error()
                    .contains("Historical answer is unavailable")
            );
        } else {
            assert_eq!(detail.answer.as_ref().unwrap().output, output);
            assert_eq!(serialized["answer"]["output"], output);
            let retry = serde_json::from_value(json!({"kind":"answer", "requestId":question,
                "signals":{}, "output":output}))
            .assert_value();
            assert!(crate::native_v2_request::replay_answer(&detail, &retry).assert_value());
        }
        let service = crate::native_v2_observability::history::RunHistoryService::with_sources(
            ledger.clone(),
            Default::default(),
            None,
        );
        let page = service.page(&run, None).await.assert_value();
        let history = page
            .events
            .iter()
            .find_map(|event| {
                event
                    .pointer("/event/vector")
                    .filter(|vector| vector["id"] == json!(answer_id))
            })
            .unwrap();
        assert_eq!(
            history, &serialized,
            "named detail, vector and history must agree"
        );
        // Projection never rewrites the private retained value needed by the old runtime.
        let raw = super::super::vectors::by_id(ledger.as_ref(), &run, &answer_id)
            .await
            .assert_value();
        assert!(
            matches!(raw.content, RunVectorContent::Answer { answer: Some(answer), answered_by, answer_unavailable: false, .. }
            if answer.output == output && answered_by.is_none() == legacy)
        );
    }
}
