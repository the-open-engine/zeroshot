#[path = "support/assert_value.rs"]
mod assert_value;

#[path = "support/json_insert.rs"]
mod json_insert;

#[path = "support/json_read.rs"]
mod json_read;

#[path = "native_v2_run/steering_nodes.rs"]
mod steering_nodes;

use assert_value::AssertValue;
use openengine_cluster_protocol::{
    ClaudeProvider, CodexProvider, NodeName, ResolvedSource, RunId, RunListParams, RunListResult,
    RunSize, RunResumeParams, RunStatus, RunStatusResult, RunSubmitParams, RunSubmitResult,
    RunTitle, RuntimeLane, SourceBranchId, SourceRepositoryId, SourceRevisionId,
};
use serde_json::{json, Value};

const LANE_SUBMISSION: &str = include_str!("fixtures/native-v2-lane-submission.json");

fn graph() -> Value {
    serde_json::from_str(
        r#"{
            "profile":"openengine.graph.full/v1",
            "initialInput":{"kind":"null"},
            "policy":{"policy":"policy.native-v2@1","default":"deny"},
            "root":{"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}
        }"#,
    )
    .assert_value()
}

fn submission() -> Value {
    json!({
        "title": "Protocol contract",
        "graph": graph(),
        "initialInput": null,
        "runtime": {
            "harness": "codex",
            "provider": "openai",
            "size": "small",
            "nodes": {}
        },
        "source": {
            "repository": "open-engine/zeroshot",
            "branch": "main",
            "revision": "0123456789abcdef0123456789abcdef01234567"
        },
        "submissionKey": "submission-1"
    })
}

#[test]
fn submit_is_closed_secret_free_and_requires_actual_initial_input() {
    let wire = json!({
        "runId": "run-1",
        "submission": submission()
    });
    let params: RunSubmitParams = serde_json::from_value(wire.clone()).assert_value();
    assert_eq!(serde_json::to_value(params).assert_value(), wire);

    let mut missing_input = wire.clone();
    missing_input
        .pointer_mut("/submission")
        .assert_value()
        .as_object_mut()
        .assert_value()
        .remove("initialInput");
    assert!(serde_json::from_value::<RunSubmitParams>(missing_input).is_err());

    let mut unknown = wire;
    json_insert::json_insert(&mut unknown, "/submission", "credential", json!("secret"));
    assert!(serde_json::from_value::<RunSubmitParams>(unknown).is_err());
}

#[test]
fn lane_submission_fixture_round_trips_with_per_node_lanes() {
    let wire: Value = serde_json::from_str(LANE_SUBMISSION).assert_value();
    let params: RunSubmitParams = serde_json::from_value(wire.clone()).assert_value();
    let runtime = &params.submission.runtime;
    let codex = RuntimeLane::new("codex", "openai").assert_value();
    let claude = RuntimeLane::new("claude", "anthropic").assert_value();
    let effective_lane = |node: &str| {
        let binding = runtime
            .nodes()
            .get(&NodeName::new(node).assert_value())
            .assert_value();
        runtime.effective_lane(binding)
    };

    assert_eq!(runtime.lane(), codex);
    assert_eq!(effective_lane("worker"), Some(codex));
    assert_eq!(effective_lane("acceptance"), Some(claude));
    assert!(runtime.has_lane_overrides());
    assert_eq!(serde_json::to_value(&params).assert_value(), wire);
}

#[test]
fn resolved_source_has_one_unambiguous_wire_shape() {
    let source = json!({
        "repository": "open-engine/zeroshot",
        "branch": "main",
        "revision": "0123456789abcdef0123456789abcdef01234567"
    });
    let resolved: ResolvedSource = serde_json::from_value(source.clone()).assert_value();
    assert_eq!(serde_json::to_value(resolved).assert_value(), source);
    assert!(
        serde_json::from_value::<ResolvedSource>(json!({
            "repository": "open-engine/zeroshot",
            "targetBranch": "main",
            "baseRevision": "0123456789abcdef0123456789abcdef01234567"
        }))
        .is_err()
    );
}

#[test]
fn resolved_source_identifiers_enforce_git_and_host_boundaries() {
    let repository =
        SourceRepositoryId::new(format!("{}/{}", "a".repeat(100), "b".repeat(100))).assert_value();
    assert_eq!(repository.as_str().len(), 201);
    assert_eq!(repository.to_string(), repository.as_str());
    for valid in ["opaque:id", "nested/team/project", "owner name/repository"] {
        assert!(SourceRepositoryId::new(valid).is_ok());
    }
    for invalid in ["", "repository\n", "repository\u{85}"] {
        assert!(
            SourceRepositoryId::new(invalid).is_err(),
            "accepted repository {invalid:?}"
        );
    }
    assert!(SourceRepositoryId::new("a".repeat(256)).is_err());

    let branch = SourceBranchId::new("feature/coverage-v2").assert_value();
    assert_eq!(branch.as_str(), "feature/coverage-v2");
    for invalid in [
        "",
        "-main",
        "main.",
        "main/",
        "main.lock",
        "a..b",
        "a@{b",
        "a:b",
        "a b",
    ] {
        assert!(
            SourceBranchId::new(invalid).is_err(),
            "accepted branch {invalid:?}"
        );
    }
    assert!(SourceBranchId::new("a".repeat(256)).is_err());

    let revision = SourceRevisionId::new("0123456789abcdef0123456789abcdef01234567").assert_value();
    assert_eq!(revision.as_str().len(), 40);
    assert!(SourceRevisionId::new("a".repeat(64)).is_ok());
    assert!(SourceRevisionId::new("a".repeat(63)).is_err());
    assert!(SourceRevisionId::new("A".repeat(40)).is_err());
    assert!(SourceRevisionId::new("a".repeat(39)).is_err());
}

#[test]
fn target_size_identifiers_round_trip_without_aliases_or_a_global_catalog() {
    for id in [
        "tiny",
        "standard",
        "medium",
        "gpu",
        "custom-big-box",
        "GPU.X.48",
    ] {
        let size: RunSize = serde_json::from_value(json!(id)).assert_value();
        assert_eq!(size.as_str(), id);
        assert_eq!(serde_json::to_value(size).assert_value(), json!(id));
    }
}

#[test]
fn both_harness_provider_enums_round_trip_bedrock() {
    assert_eq!(
        serde_json::to_value(CodexProvider::Bedrock).assert_value(),
        json!("bedrock")
    );
    assert_eq!(
        serde_json::from_value::<CodexProvider>(json!("bedrock")).assert_value(),
        CodexProvider::Bedrock
    );
    assert_eq!(
        serde_json::to_value(ClaudeProvider::Bedrock).assert_value(),
        json!("bedrock")
    );
    assert_eq!(
        serde_json::from_value::<ClaudeProvider>(json!("bedrock")).assert_value(),
        ClaudeProvider::Bedrock
    );
}

#[test]
fn both_harness_provider_enums_round_trip_foundry() {
    assert_eq!(
        serde_json::to_value(CodexProvider::Foundry).assert_value(),
        json!("foundry")
    );
    assert_eq!(
        serde_json::from_value::<CodexProvider>(json!("foundry")).assert_value(),
        CodexProvider::Foundry
    );
    assert_eq!(
        serde_json::to_value(ClaudeProvider::Foundry).assert_value(),
        json!("foundry")
    );
    assert_eq!(
        serde_json::from_value::<ClaudeProvider>(json!("foundry")).assert_value(),
        ClaudeProvider::Foundry
    );
}

#[test]
fn submit_rejects_removed_ship_and_inventory_is_closed() {
    let mut wire = json!({ "runId": "run-1", "submission": submission() });
    json_insert::json_insert(&mut wire, "", "ship", json!(false));
    assert!(serde_json::from_value::<RunSubmitParams>(wire).is_err());

    assert!(serde_json::from_value::<RunListParams>(json!({})).is_ok());
    assert!(serde_json::from_value::<RunListParams>(json!({ "cursor": "v2:1" })).is_err());
}

#[test]
fn submit_and_list_results_expose_only_public_run_identity_and_status() {
    let run_id = RunId::new("run-1");
    assert_eq!(
        serde_json::to_value(RunSubmitResult {
            current_part_id: run_id.clone(),
            run_id: run_id.clone()
        })
        .assert_value(),
        json!({ "runId": "run-1", "currentPartId":"run-1" })
    );

    let result = RunListResult {
        runs: vec![RunStatusResult {
            workspace: None,
            part_id: run_id.clone(),
            current_part_id: run_id.clone(),
            steering: Default::default(),
            context_sources: Vec::new(),
            run_id,
            title: RunTitle::new("Protocol contract").assert_value(),
            source: Some(openengine_cluster_testkit::native_v2_source_fixture()),
            size: RunSize::new("small").assert_value(),
            at_cursor: openengine_cluster_protocol::Cursor::new("v2:1"),
            status: RunStatus::Admitted {},
            controller: None,
            workspace_recovery: Default::default(),
        }],
    };
    let wire = serde_json::to_value(result).assert_value();
    assert_eq!(
        json_read::json_at(&wire, "/runs/0/runId")
            .as_str()
            .assert_value(),
        "run-1"
    );
    assert!(wire.to_string().find("capsule").is_none());
}

#[test]
fn resume_debug_exposes_connection_names_but_redacts_credentials() {
    let resume: RunResumeParams = serde_json::from_value(json!({
        "runId": "run-1",
        "partId":"run-1",
        "successorPartId": "run-2",
        "connections": {
            "provider": {"API_KEY": "connection-secret"}
        },
        "githubToken": "github-secret"
    }))
    .assert_value();

    let diagnostic = format!("{resume:?}");
    assert!(diagnostic.contains("provider"));
    assert!(diagnostic.contains("[REDACTED]"));
    assert!(!diagnostic.contains("connection-secret"));
    assert!(!diagnostic.contains("github-secret"));
}

#[test]
fn run_size_schema_accepts_future_ids_and_rejects_malformed_identifiers() {
    let schema = serde_json::to_value(schemars::schema_for!(RunSize)).assert_value();
    let validator = jsonschema::validator_for(&schema).assert_value();
    assert_eq!(schema["type"], "string");
    assert!(schema.get("enum").is_none());
    for valid in ["xxxl", "future-size-2027", "gpu_t4", "gpu"] {
        assert!(validator.is_valid(&json!(valid)));
        assert!(serde_json::from_value::<RunSize>(json!(valid)).is_ok());
    }
    for invalid in [String::new(), "x".repeat(129), "bad\nsize".to_owned()] {
        assert!(!validator.is_valid(&json!(invalid)));
        assert!(serde_json::from_value::<RunSize>(json!(invalid)).is_err());
    }
}

#[test]
fn run_size_length_matches_unicode_character_limits_in_schema_and_rust() {
    let schema = serde_json::to_value(schemars::schema_for!(RunSize)).assert_value();
    let validator = jsonschema::validator_for(&schema).assert_value();
    for (id, valid) in [
        ("é".repeat(65), true),
        ("é".repeat(128), true),
        ("🚀".repeat(128), true),
        ("é".repeat(129), false),
        ("🚀".repeat(129), false),
    ] {
        let value = json!(id);
        assert_eq!(validator.is_valid(&value), valid);
        assert_eq!(RunSize::new(id).is_ok(), valid);
        assert_eq!(serde_json::from_value::<RunSize>(value).is_ok(), valid);
    }
}

#[test]
fn vector_record_round_trips_and_rejects_invalid_page_limits() {
    for value in [
        serde_json::json!({"id":"vector-1","kind":"suspend_request","runId":"run-1","createdAt":1762905600000_u64}),
        serde_json::json!({"id":"vector-2","kind":"suspension","runId":"run-1","createdAt":1762905600000_u64,"reason":"command","node":"review"}),
        serde_json::json!({"id":"vector-3","kind":"continuation","runId":"run-2","createdAt":1762905600000_u64,"resumedFrom":"run-1"}),
        serde_json::json!({"id":"vector-4","kind":"wait","runId":"run-2","createdAt":1762905600000_u64,"node":"cooldown","dueAt":1762992000000_u64}),
    ] {
        let vector: openengine_cluster_protocol::RunVector =
            serde_json::from_value(value.clone()).assert_value();
        assert_eq!(serde_json::to_value(vector).assert_value(), value);
    }
    for limit in [0, 101] {
        assert!(
            serde_json::from_value::<openengine_cluster_protocol::RunVectorsParams>(
                serde_json::json!({"runId":"run-1","limit":limit})
            )
            .is_err()
        );
    }
}

#[test]
fn hundred_worst_case_vector_summaries_fit_hosted_response_bound() {
    use openengine_cluster_protocol::*;
    let vector = RunVector {
        id: VectorId::new("v".repeat(64)).assert_value(),
        run_id: RunId::new("r".repeat(64)),
        created_at: UnixTimestampMillis::new(MAX_SAFE_GENERATION).assert_value(),
        content: RunVectorContent::Suspension {
            reason: VectorSuspensionReason::Command,
            node: NodeName::new("n".repeat(128)).assert_value(),
        },
    };
    let result = RunVectorsResult {
        part_id: RunId::new("r".repeat(64)),
        run_id: RunId::new("r".repeat(64)),
        vectors: vec![vector.into(); 100],
        next_after: Some(VectorId::new("v".repeat(64)).assert_value()),
    };
    assert!(serde_json::to_vec(&result).assert_value().len() < 64 * 1024);
}

#[test]
fn vector_identity_bounds_match_the_generated_schema() {
    use openengine_cluster_protocol::RunVector;
    let schema = serde_json::to_value(schemars::schema_for!(RunVector)).assert_value();
    let validator = jsonschema::validator_for(&schema).assert_value();
    let original = json!({"id":"entry", "kind":"continuation", "runId":"run", "resumedFrom":"prior", "createdAt":1});
    for field in ["id", "runId", "resumedFrom"] {
        for (identity, valid) in [
            ("x".repeat(64), true),
            ("x".repeat(65), false),
            (String::new(), false),
            ("line\nbreak".into(), false),
        ] {
            let mut value = original.clone();
            value[field] = json!(identity);
            assert_eq!(validator.is_valid(&value), valid, "{field}: {value}");
            assert_eq!(serde_json::from_value::<RunVector>(value).is_ok(), valid);
        }
    }
}

#[test]
fn request_answers_and_vectors_round_trip() {
    use openengine_cluster_protocol::{RunResumeFrom, RunVector, RunVectorSummary};
    let answer = json!({"kind":"answer","signals":{"decision":"rejected"},"output":{"feedback":"Fix the empty case."}});
    let selection: RunResumeFrom = serde_json::from_value(answer.clone()).assert_value();
    assert_eq!(serde_json::to_value(selection).assert_value(), answer);
    for content in [
        json!({"kind":"request","node":"approval","text":"Approve?","signals":{"decision":["approved","rejected"]},"output":{"kind":"record","fields":{}},"expiresAt":2000}),
        json!({"kind":"answer","requestId":"question","answer":{"signals":{"decision":"approved"},"output":{}}}),
        json!({"kind":"expiry","requestId":"question"}),
    ] {
        let mut value = content;
        let fields = value.as_object_mut().assert_value();
        fields.insert("id".to_owned(), json!("entry"));
        fields.insert("runId".to_owned(), json!("run"));
        fields.insert("createdAt".to_owned(), json!(1000));
        let entry: RunVector = serde_json::from_value(value.clone()).assert_value();
        assert_eq!(serde_json::to_value(&entry).assert_value(), value);
        let summary = serde_json::to_value(RunVectorSummary::from(entry)).assert_value();
        for key in ["text", "signals", "output", "answer"] {
            assert!(summary.get(key).is_none());
        }
    }
}
#[test]
fn hundred_maximum_inbox_rows_fit_the_hosted_response_limit() {
    use openengine_cluster_protocol::{
        InboxEntry, InboxListResult, NodeName, RequestState, UnixTimestampMillis,
    };
    let row = InboxEntry {
        request_id: Some(openengine_cluster_protocol::VectorId::new("q".repeat(64)).assert_value()),
        part_id: RunId::new("r".repeat(64)),
        run_id: RunId::new("r".repeat(64)),
        node: NodeName::new("n".repeat(128)).assert_value(),
        created_at: UnixTimestampMillis::new(openengine_cluster_protocol::MAX_SAFE_GENERATION)
            .assert_value(),
        expires_at: UnixTimestampMillis::new(openengine_cluster_protocol::MAX_SAFE_GENERATION)
            .assert_value(),
        state: RequestState::Expired,
    };
    let page = InboxListResult {
        requests: vec![row; 100],
        next_after: Some(RunId::new("r".repeat(64))),
    };
    let bytes = serde_json::to_vec(&page).assert_value();
    assert!(bytes.len() < 65536);
    assert_eq!(
        serde_json::from_slice::<InboxListResult>(&bytes).assert_value(),
        page
    );
}

#[test]
fn empty_context_lists_preserve_existing_requests_and_environments() {
    let expected = submission();
    let mut value = expected.clone();
    value["contextSources"] = json!([]);
    let decoded: openengine_cluster_protocol::RunSubmission =
        serde_json::from_value(value).assert_value();
    assert!(decoded.context_sources.is_empty());
    assert_eq!(serde_json::to_value(decoded).assert_value(), expected);
    for value in [json!({}), json!({"contextRepositories":[]})] {
        let environment: openengine_cluster_protocol::RuntimeEnvironment =
            serde_json::from_value(value).assert_value();
        assert!(environment.context_repositories.is_empty());
        assert_eq!(serde_json::to_value(environment).assert_value(), json!({}));
    }
}

#[test]
fn launch_name_snapshots_are_bounded_optional_display_text() {
    use openengine_cluster_protocol::{RunLaunchName, RunSubmission};
    for name in ["local-profile", "Production environment", "環境"] {
        assert_eq!(RunLaunchName::new(name).unwrap().as_str(), name);
    }
    for name in [
        "".to_owned(),
        "x".repeat(129),
        "環".repeat(43),
        "line\nbreak".into(),
    ] {
        assert!(RunLaunchName::new(name).is_err());
    }
    // Closed submissions stay closed; adding snapshots does not admit arbitrary metadata.
    let schema = schemars::schema_for!(RunSubmission);
    let wire = serde_json::to_value(schema).unwrap();
    assert_eq!(wire["additionalProperties"], false);
    for field in ["profileName", "environmentName"] {
        assert!(wire["properties"].get(field).is_some());
        assert!(
            !wire["required"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!(field))
        );
    }
}
