use super::*;
use crate::native_v2_target::{
    NativeV2TargetConnector, TargetRegistry,
    tests::fixtures::{FakeDialer, MemoryRegistry},
};
use std::sync::atomic::{AtomicUsize, Ordering};
use zeroshot_engine::native_v2_cli::{
    NeverDetach, execute_native_v2_cli, oecp::NamedTargetCliBackend, parse_native_v2_args,
};

/// Retry a known refusal with the same named question; the host alone selects its worker.
#[tokio::test]
async fn hosted_v5_answer_retries_keep_the_run_question_and_original_json() {
    let attempts = AtomicUsize::new(0);
    let target = RecordingTarget::spawn(move |request, origin, tokens| {
        match (request.method.as_str(), request.path.as_str()) {
            DISCOVERY => {
                let mut document = hosted_document(origin);
                document["extensions"]["request_ask"] = json!({"kind":"openengine.request-ask/v1"});
                document["extensions"]["request_ids"] = json!({"kind":"openengine.request-ids/v1"});
                document["extensions"]["hosted_workspace_recovery"]["kind"] =
                    json!("openengine.hosted-workspace-recovery/v2");
                ("200 OK", document.to_string())
            }
            ("POST", "/native-v2/runs/logical/resume") => {
                if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                    (
                        "503 Service Unavailable",
                        json!({"code":"request_preparing","message":"question is preparing"})
                            .to_string(),
                    )
                } else {
                    ("200 OK", json!({"runId":"logical"}).to_string())
                }
            }
            _ => hosted_response(request, origin, tokens, false),
        }
    })
    .await;
    let root = temp_root();
    let (record, authority) = authenticated_authority(&root, &target.origin).await;
    let registry = MemoryRegistry::default();
    registry.insert(record).unwrap();
    let backend = NamedTargetCliBackend::new(NativeV2TargetConnector::new(
        registry,
        authority,
        FakeDialer::default(),
    ));
    let answer = json!({"signals":{},"output":{"file":{"kind":"staged","runId":"upload","operation":"answer"}}});
    let file = root.path("answer.json");
    std::fs::write(&file, answer.to_string()).unwrap();
    let mut receipt = Vec::new();
    for attempt in 0..2 {
        let command = parse_native_v2_args(
            [
                "answer",
                "logical",
                "--target",
                "prod",
                "--request-id",
                "question",
                "--input",
                file.to_str().unwrap(),
            ]
            .into_iter()
            .map(std::ffi::OsString::from),
        )
        .unwrap();
        let result = execute_native_v2_cli(command, &backend, &mut NeverDetach, &mut receipt).await;
        if attempt == 0 {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("question is preparing")
            );
        } else {
            result.unwrap();
        }
    }
    assert_eq!(
        serde_json::from_slice::<Value>(&receipt).unwrap(),
        json!({"runId":"logical"})
    );
    let requests = target.stop();
    let posts: Vec<Value> = requests
        .iter()
        .filter(|r| r.path.ends_with("/resume"))
        .map(|r| serde_json::from_str(&r.body).unwrap())
        .collect();
    assert_eq!(posts.len(), 2);
    assert_eq!(posts[0], posts[1]);
    assert_eq!(posts[1]["from"]["requestId"], "question");
    assert_eq!(posts[1]["from"]["output"], answer["output"]);
    assert_eq!(posts[1]["runId"], "logical");
    assert!(posts[1].get("partId").is_none());
    assert!(posts[1].get("successorPartId").is_none());
    assert!(
        requests
            .iter()
            .all(|r| r.method != "GET" || !r.path.contains("/runs/"))
    );
}
