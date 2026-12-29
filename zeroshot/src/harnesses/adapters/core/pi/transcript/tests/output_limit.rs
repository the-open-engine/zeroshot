use super::*;
use crate::native_v2_runner::RetryHint;

#[test]
fn length_stops_never_supply_an_answer_regardless_of_content_or_prior_answers() {
    for content in [
        None,
        Some(json!([])),
        Some(json!([{"type":"text","text":""}])),
        Some(json!([{"type":"text","text":"{\"response\":"}])),
        Some(json!([{"type":"text","text":"still working"}])),
        Some(json!([{"type":"text","text":"{\"response\":null}"}])),
    ] {
        for prior_answer in [false, true] {
            let mut event = json!({"type":"message_end","message":{
                "role":"assistant","stopReason":"length",
                "usage":{"input":3,"output":5}}});
            if let Some(content) = &content {
                event["message"]["content"] = content.clone();
            }
            for chunk_size in [1, 97] {
                let mut transcript = PiTranscript::new(Vec::new());
                transcript.push(format!("{}\n", header("length-session")).as_bytes());
                if prior_answer {
                    let mut earlier = assistant("{\"response\":null}");
                    earlier["message"]["usage"] = json!({"input":1,"output":2});
                    transcript.push(format!("{earlier}\n").as_bytes());
                }
                // Also exercise an unterminated final JSONL record.
                for chunk in event.to_string().as_bytes().chunks(chunk_size) {
                    transcript.push(chunk);
                }
                transcript.finish_stream();
                assert!(!transcript.is_success(), "{event}");
                assert!(
                    transcript
                        .failure_diagnostic(None)
                        .unwrap()
                        .contains("output token limit")
                );
                let usage = transcript.token_usage().unwrap();
                assert_eq!(usage.input_tokens.get(), if prior_answer { 4 } else { 3 });
                assert_eq!(usage.output_tokens.get(), if prior_answer { 7 } else { 5 });
                let super::super::PiAttempt::Failed(failure) = transcript.finish(None).unwrap()
                else {
                    panic!("a length stop must fail: {event}");
                };
                assert_eq!(failure.hint, Some(RetryHint::Unclassified));
                assert_eq!(failure.session_id.as_deref(), Some("length-session"));
                assert!(failure.diagnostic.contains("output token limit"));
            }
        }
    }
}

#[test]
fn a_later_complete_answer_supersedes_length_but_incomplete_input_disables_retry() {
    let length = json!({"type":"message_end","message":{
        "role":"assistant","stopReason":"length","content":[]}});
    let mut transcript = PiTranscript::new(Vec::new());
    transcript.push(format!("{length}\n{}\n", assistant("new complete answer")).as_bytes());
    let super::super::PiAttempt::Complete(result) = transcript.finish(None).unwrap() else {
        panic!("the later complete answer is authoritative");
    };
    assert_eq!(result.message, "new complete answer");

    let mut transcript = PiTranscript::new(Vec::new());
    transcript.push(format!("{length}\n").as_bytes());
    let super::super::PiAttempt::Failed(failure) = transcript
        .finish(Some(ProviderProcessFailure {
            kind: ProviderProcessFailureKind::IncompleteInput,
            detail: "provider process input failed".into(),
        }))
        .unwrap()
    else {
        panic!("incomplete input cannot continue");
    };
    assert_eq!(failure.hint, None);
    assert!(failure.diagnostic.contains("output token limit"));
    assert!(failure.diagnostic.contains("provider process input failed"));
}
