//! Hosted HTTP pagination is additive; direct OECP and released fixtures stay frozen.
use openengine_cluster_protocol::*;
use schemars::{JsonSchema, schema_for};
use serde_json::json;

use crate::artifacts::{Artifact, json_artifact};

#[derive(JsonSchema)]
pub struct HostedRunListPageSchema {
    pub discovery: TargetHostedRunListPageDiscovery,
    pub response: HostedRunListPageResult,
}

pub(crate) fn artifacts() -> Vec<Artifact> {
    let run_id = RunId::new("01900000-0000-7000-8000-000000000001");
    let page = HostedRunListPageResult {
        runs: vec![HostedRunStatusResult {
            run_id: run_id.clone(),
            part_id: run_id.clone(),
            current_part_id: run_id,
            title: RunTitle::new("Inspect checkout").unwrap(),
            source: None,
            workspace: Some(serde_json::from_value(json!({"placement":"managed"})).unwrap()),
            context_sources: vec![],
            size: RunSize::new("medium").unwrap(),
            at_cursor: Cursor::new("hosted:opaque"),
            status: HostedRunStatus::queued(),
            delivery_status: None,
            controller: None,
            workspace_recovery: Default::default(),
            steering: Default::default(),
        }],
        next_cursor: Some("opaque_cursor-1".into()),
    };
    page.validate(&Default::default()).unwrap();
    let root = "protocol/openengine-cluster/v1";
    vec![
        json_artifact(
            format!("{root}/hosted-run-list-page.schema.json"),
            serde_json::to_value(schema_for!(HostedRunListPageSchema)).unwrap(),
        ),
        json_artifact(
            format!("{root}/fixtures/hosted-run-list-page.json"),
            json!({
                "discovery":TargetHostedRunListPageDiscovery {
                    kind:HOSTED_RUN_LIST_PAGE_KIND.into(), route:HOSTED_RUN_LIST_PAGE_ROUTE.into()
                },
                "response":page,
                "final_response":HostedRunListPageResult { runs:page.runs.clone(), next_cursor:None },
                "default_limit":HOSTED_RUN_LIST_DEFAULT_LIMIT,
                "maximum_limit":HOSTED_RUN_LIST_MAX_LIMIT,
                "cursor_limit_bytes":HOSTED_RUN_LIST_MAX_CURSOR_BYTES,
                "query_limit_bytes":HOSTED_RUN_LIST_MAX_QUERY_BYTES,
                "response_limit_bytes":HOSTED_RUN_LIST_MAX_RESPONSE_BYTES
            }),
        ),
    ]
}

#[cfg(test)]
#[path = "hosted_run_list_artifacts_tests.rs"]
mod tests;
