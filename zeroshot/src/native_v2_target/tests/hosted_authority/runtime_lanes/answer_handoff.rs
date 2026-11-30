use super::*;
use crate::native_v2_target::{
    NativeV2TargetConnector, TargetRegistry,
    tests::fixtures::{FakeDialer, MemoryRegistry},
};
use std::sync::atomic::{AtomicUsize, Ordering};
use zeroshot_engine::native_v2_cli::{
    NeverDetach, execute_native_v2_cli, oecp::NamedTargetCliBackend, parse_native_v2_args,
};

/// These are gateway HTTP responses. Run the CLI through discovery, status and resume so the
/// operation prefix on hosted errors, physical guards and serialization all take effect.
#[tokio::test]
async fn hosted_addressed_answer_follows_handoff_and_retries_ready_owners() {
    for reason in [None, Some("suspended_continuation_required")] {
        let attempts = AtomicUsize::new(0);
        let polls = AtomicUsize::new(0);
        let target = RecordingTarget::spawn(move |request, origin, tokens| {
            let path = request.path.split('?').next().unwrap();
            match (request.method.as_str(), path) {
                DISCOVERY => {
                    let mut document = hosted_document(origin);
                    document["extensions"]["request_ask"] =
                        json!({"kind":"openengine.request-ask/v1"});
                    document["extensions"]["request_ids"] =
                        json!({"kind":"openengine.request-ids/v1"});
                    ("200 OK", document.to_string())
                }
                ("GET", "/native-v2/runs/logical") => {
                    let step = attempts.load(Ordering::SeqCst);
                    ("200 OK", status(step, &polls).to_string())
                }
                ("POST", "/native-v2/runs/logical/resume") => resume(
                    attempts.fetch_add(1, Ordering::SeqCst),
                    reason,
                    &request.body,
                ),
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
        let mut receipt = Vec::new();
        execute_native_v2_cli(command, &backend, &mut NeverDetach, &mut receipt)
            .await
            .unwrap();
        let posts: Vec<Value> = target
            .stop()
            .iter()
            .filter(|r| r.path.ends_with("/resume"))
            .map(|r| serde_json::from_str(&r.body).unwrap())
            .collect();
        assert_eq!(posts.len(), 4);
        for (index, post) in posts.iter().enumerate() {
            assert_eq!(post["partId"], if index == 0 { "first" } else { "child" });
            assert_eq!(post["partId"] == post["successorPartId"], index < 3);
            assert_eq!(post["from"]["requestId"], "question");
            assert_eq!(post["from"]["output"], answer["output"]);
        }
        assert_eq!(
            serde_json::from_slice::<Value>(&receipt).unwrap()["currentPartId"],
            posts[3]["successorPartId"]
        );
    }
}

fn status(step: usize, polls: &AtomicUsize) -> Value {
    let part = if step == 0 { "first" } else { "child" };
    let status = if step == 1 && polls.fetch_add(1, Ordering::SeqCst) == 0 {
        json!({"phase":"queued"})
    } else if step >= 3 {
        json!({"phase":"suspended","reason":"request","node":"ask","createdAt":1000,
            "request":{"id":"question","text":"File?","signals":{},
                "output":{"kind":"record","fields":{}},"expiresAt":2000}})
    } else {
        json!({"phase":"running","activeExecutions":[]})
    };
    json!({"runId":"logical","currentPartId":part,"partId":part,"title":"Questions","size":"medium","atCursor":"v2:1",
        "workspaceRecovery":{"recoverable":true,"resumedFrom":"parent"},"status":status})
}

fn resume(step: usize, reason: Option<&str>, body: &str) -> (&'static str, String) {
    let (status, body) = match step {
        0 => (
            "409 Conflict",
            json!({"code":"run_conflict","message":"head changed","details":{"currentPartId":"child"}}),
        ),
        1 => (
            "503 Service Unavailable",
            json!({"code":"request_preparing","message":"question is preparing"}),
        ),
        2 => {
            let problem = match reason {
                Some(reason) => {
                    json!({"code":"run_conflict","message":"The workspace is parked","details":{"reason":reason}})
                }
                None => {
                    json!({"code":"run_conflict","message":"request needs a suspended continuation"})
                }
            };
            ("409 Conflict", problem)
        }
        3 => {
            let params: Value = serde_json::from_str(body).unwrap();
            (
                "200 OK",
                json!({"runId":"logical","currentPartId":params["successorPartId"],"resumedFromPartId":"child"}),
            )
        }
        _ => panic!("repeated accepted answer"),
    };
    (status, body.to_string())
}
