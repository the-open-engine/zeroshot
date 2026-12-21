//! Public v1 vectors for independent hosts, generated through the Rust DTOs.
use openengine_cluster_protocol::*;
use schemars::{JsonSchema, schema_for};
use serde_json::json;
use crate::artifacts::{Artifact, json_artifact};

#[derive(JsonSchema)]
pub struct MemoryExportSchema {
    pub request: MemoryExportRequest,
    pub response: MemoryExportResponse,
    pub discovery: TargetMemoryExportDiscovery,
}

pub(crate) fn artifacts() -> Vec<Artifact> {
    let response = MemoryExportResponse {
        format_version: 1,
        lessons: vec![MemoryExportLesson {
            id: "lesson-7".into(),
            revision: 3,
            scope: MemoryExportScope::Graph,
            repository_id: None,
            repository: None,
            graph_hash: Some("a".repeat(64)),
            node_id: Some("review".into()),
            title: "Verify generated files".into(),
            recommendation: "Run the schema check after editing protocol types.".into(),
            created_at: None,
            updated_at: Some(1797465600000),
        }],
    };
    response.validate(&MemoryExportRequest::default()).unwrap();
    let mut qualified = response.clone();
    qualified.lessons[0].repository_id = Some("repo:opaque".into());
    let mut repository = qualified.clone();
    repository.lessons[0].scope = MemoryExportScope::Repository;
    repository.lessons[0].graph_hash = None;
    repository.lessons[0].node_id = None;
    let mut missing_nullable = serde_json::to_value(&response).unwrap();
    missing_nullable["lessons"][0]
        .as_object_mut()
        .unwrap()
        .remove("created_at");
    let mut unsafe_alias = serde_json::to_value(&qualified).unwrap();
    unsafe_alias["lessons"][0]["repository"] = json!("https://secret@github.com/owner/repo");
    let mut wrong_scope = serde_json::to_value(&response).unwrap();
    wrong_scope["lessons"][0]["scope"] = json!("repository");
    let root = "protocol/openengine-cluster/v1";
    vec![
        json_artifact(
            format!("{root}/memory-export.schema.json"),
            serde_json::to_value(schema_for!(MemoryExportSchema)).unwrap(),
        ),
        json_artifact(
            format!("{root}/fixtures/memory-export.json"),
            json!({
                "request": MemoryExportRequest::default(), "response":response,
                "discovery":TargetMemoryExportDiscovery { kind:MEMORY_EXPORT_KIND.into() },
                "valid_requests":[MemoryExportRequest { repository:Some("owner/repo".into()), ..Default::default() },
                    MemoryExportRequest { repository_id:Some("repo:opaque".into()), graph_hash:Some("a".repeat(64)), ..Default::default() }],
                "valid_cases":[
                    {"request":MemoryExportRequest { repository_id:Some("repo:opaque".into()), graph_hash:Some("a".repeat(64)), ..Default::default() }, "response":qualified},
                    {"request":MemoryExportRequest { repository_id:Some("repo:opaque".into()), scope:Some(MemoryExportScope::Repository), ..Default::default() }, "response":repository}
                ],
                "invalid_request_json":["[]","null","{\"scope\":null}","{\"scope\":\"graph\",\"scope\":\"graph\"}","{\"tenant\":\"other\"}","{\"repository\":\"https://github.com/a/b\"}","{\"repository\":\"owner/repo\",\"repository_id\":\"repo:opaque\"}","{\"graph_hash\":\"BAD\"}"],
                "invalid_response_json":["[1,[]]","{\"format_version\":2,\"lessons\":[]}","{\"format_version\":1,\"lessons\":[],\"format_version\":1}",missing_nullable.to_string(),unsafe_alias.to_string(),wrong_scope.to_string()],
                "request_limit_bytes":MAX_MEMORY_EXPORT_REQUEST_BYTES,
                "response_limit_bytes":MAX_MEMORY_EXPORT_RESPONSE_BYTES,
                "lesson_limit":MAX_MEMORY_EXPORT_LESSONS
            }),
        ),
    ]
}

#[cfg(test)]
mod tests;
