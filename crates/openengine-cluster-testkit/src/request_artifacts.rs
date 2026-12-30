//! Request examples are generated with the rest of the protocol contract.
use crate::artifacts::{Artifact, json_artifact};
use openengine_cluster_protocol::{
    InboxListResult, InboxShowResult, RunResumeParams, RunStatus, RunVector,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

fn typed_artifact<T: DeserializeOwned + Serialize>(path: String, value: Value) -> Artifact {
    let typed: T =
        serde_json::from_value(value).expect("request fixture must use the public contract");
    json_artifact(
        path,
        serde_json::to_value(typed).expect("request fixture serialization"),
    )
}
pub(crate) fn artifacts() -> Vec<Artifact> {
    let root = "protocol/openengine-cluster/v1/fixtures/native_v2_observation";
    let values: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/request-values.json"))
            .expect("selected issue fixture");
    let request = json!({"id":"request-1","text":"Ready to continue?","values":values,"signals":{"decision":["approved","rejected"]},"output":{"kind":"record","fields":{"feedback":{"required":true,"type":{"kind":"string"}}}},"expiresAt":1763510400000u64});
    vec![
        typed_artifact::<InboxShowResult>(
            format!("{root}/inbox-show-with-files.json"),
            json!({"runId":"run-1","node":"approval","createdAt":1762905600000u64,
            "state":"pending","request":{
                "artifacts":{"report":{"kind":"managed","target":"direct-target",
                    "address":{"scope":{"kind":"run","runId":"run-1"},"path":"publications/publication-1/report"}}},
                "id":request["id"],"text":request["text"],"values":request["values"],"signals":request["signals"],"output":request["output"],"expiresAt":request["expiresAt"]
            }}),
        ),
        typed_artifact::<InboxShowResult>(
            format!("{root}/answered-request.json"),
            json!({"runId":"run-1","node":"approval","createdAt":1762905600000u64,
                "state":"answered","request":request,
                "answer":{"signals":{"decision":"approved"},"output":{"feedback":""}},
                "answeredBy":{"kind":"service","displayName":"Review service"},"answeredAt":1762905600001u64}),
        ),
        json_artifact(
            format!("{root}/private-request-discovery.json"),
            serde_json::to_value(
                openengine_cluster_protocol::TargetDiscoveryDocument::direct(
                    openengine_cluster_protocol::TargetAuthentication::None,
                )
                .with_run_suspension()
                .with_request_ask()
                .with_request_ids()
                .with_request_inbox(),
            )
            .expect("inbox discovery serialization"),
        ),
        json_artifact(
            format!("{root}/request-discovery.json"),
            serde_json::to_value(
                openengine_cluster_protocol::TargetDiscoveryDocument::direct(
                    openengine_cluster_protocol::TargetAuthentication::None,
                )
                .with_run_suspension()
                .with_request_ask()
                .with_request_ids(),
            )
            .expect("discovery serialization"),
        ),
        typed_artifact::<RunResumeParams>(
            format!("{root}/request-resume.json"),
            json!({"runId":"run-1","from":{"kind":"answer","requestId":"request-1","signals":{"decision":"approved"},"output":{"feedback":""}}}),
        ),
        typed_artifact::<InboxListResult>(
            format!("{root}/inbox-page.json"),
            json!({"requests":[{"runId":"run-1","requestId":"request-1","node":"approval","createdAt":1762905600000u64,"expiresAt":1763510400000u64,"state":"pending"}],"nextAfter":"run-1"}),
        ),
        typed_artifact::<RunStatus>(
            format!("{root}/suspended-request.json"),
            json!({"phase":"suspended","reason":"request","node":"approval","createdAt":1762905600000u64,"request":request,"metadata":{}}),
        ),
        typed_artifact::<RunVector>(
            format!("{root}/request-vector.json"),
            json!({"id":"request-1","kind":"request","runId":"run-1","node":"approval","createdAt":1762905600000u64,"text":request["text"],"values":request["values"],"signals":request["signals"],"output":request["output"],"expiresAt":request["expiresAt"]}),
        ),
        typed_artifact::<RunVector>(
            format!("{root}/answer-vector.json"),
            json!({"id":"answer-1","kind":"answer","runId":"run-1","createdAt":1762905600001u64,"requestId":"request-1","answeredBy":{"kind":"service","displayName":"Review service"},"answeredAt":1762905600001u64,"answer":{"signals":{"decision":"approved"},"output":{"feedback":""}}}),
        ),
        typed_artifact::<RunVector>(
            format!("{root}/expiry-vector.json"),
            json!({"id":"expiry-1","kind":"expiry","runId":"run-1","createdAt":1763510400000u64,"requestId":"request-1"}),
        ),
    ]
}

#[cfg(test)]
#[path = "request_artifacts_tests.rs"]
mod tests;
