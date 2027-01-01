#[path = "support/assert_value.rs"]
mod assert_value;

#[path = "support/json_read.rs"]
mod json_read;

#[path = "native_v2_observation/wire_contract.rs"]
mod wire_contract;

#[path = "native_v2_observation/checkpoint_opt_out.rs"]
mod checkpoint_opt_out;

#[path = "native_v2_observation/delivery.rs"]
mod delivery;

#[path = "native_v2_observation/profile_imports.rs"]
mod profile_imports;

use assert_value::AssertValue;
use openengine_cluster_protocol::{
    ActiveExecution, Cursor, ExecutionRef, NodeName, RunAttachEventNotification, RunAttachParams,
    RunForceParams, RunForceResult, RunId, RunLogEventNotification, RunLogsParams, RunMetadata,
    RunSize, RunStatus, RunStatusParams, RunStatusResult, RunTitle, RunWatchEventNotification,
    RunWatchParams, ResolvedSource, SubscriptionId, TerminalResult, TokenCount, TokenUsage,
    UnixTimestampMillis, MAX_SAFE_GENERATION,
};
use serde_json::json;

fn title() -> RunTitle {
    RunTitle::new("Repair checkout flow").assert_value()
}

fn source() -> ResolvedSource {
    serde_json::from_slice(
        br#"{
            "repository": "open-engine/zeroshot",
            "branch": "main",
            "revision": "0123456789abcdef0123456789abcdef01234567"
        }"#,
    )
    .assert_value()
}

fn execution(value: &str) -> ExecutionRef {
    ExecutionRef::new(value).assert_value()
}

fn active(execution_ref: &str, node: &str) -> ActiveExecution {
    ActiveExecution {
        provider_retry_at: None,
        started_at: None,
        map_indices: Vec::new(),
        execution: execution(execution_ref),
        node: NodeName::new(node).assert_value(),
    }
}

fn running_status() -> RunStatus {
    RunStatus::Running {
        suspend_requested: false,
        graph_result: None,
        active_executions: vec![
            active("opaque-verifier-a", "verify-a"),
            active("opaque-verifier-b", "verify-b"),
        ],
    }
}

#[test]
fn graph_result_round_trips_only_in_unfinished_started_phases() {
    for phase in ["running", "stopping"] {
        for result in [
            json!({"status":"succeeded","output":{"answer":42}}),
            json!({"status":"failed","reason":"worker_failed","context":{"recorded":[],"incomplete":true}}),
        ] {
            let value = json!({"phase":phase,"activeExecutions":[],"graphResult":result});
            let status: RunStatus = serde_json::from_value(value.clone()).assert_value();
            assert_eq!(serde_json::to_value(status).assert_value(), value);
        }
        let legacy = json!({"phase":phase,"activeExecutions":[]});
        let status: RunStatus = serde_json::from_value(legacy.clone()).assert_value();
        assert_eq!(serde_json::to_value(status).assert_value(), legacy);
    }
    for value in [
        json!({"phase":"admitted","graphResult":{"status":"succeeded","output":null}}),
        json!({"phase":"finished","terminalResult":{"status":"succeeded","output":null},
            "graphResult":{"status":"succeeded","output":null}}),
        json!({"phase":"running","activeExecutions":[],"graphResult":{"status":"failed"}}),
    ] {
        assert!(serde_json::from_value::<RunStatus>(value).is_err());
    }
}

#[test]
fn status_exposes_every_parallel_execution_without_private_identity() {
    let mut result = RunStatusResult {
        delivery_status: None,
        workspace: None,

        steering: Default::default(),
        context_sources: Vec::new(),
        part_id: RunId::new("run-1"),
        current_part_id: RunId::new("run-1"),
        run_id: RunId::new("run-1"),
        title: title(),
        source: Some(source()),
        size: RunSize::new("medium").assert_value(),
        at_cursor: Cursor::new("v2:7"),
        status: running_status(),
        controller: None,
        workspace_recovery: Default::default(),
    };
    let value = serde_json::to_value(&result).assert_value();

    assert_eq!(
        value,
        json!({
            "runId": "run-1",
            "title": "Repair checkout flow",
            "source": {
                "repository": "open-engine/zeroshot",
                "branch": "main",
                "revision": "0123456789abcdef0123456789abcdef01234567"
            },
            "size": "medium",
            "atCursor": "v2:7",
            "status": {
                "phase": "running",
                "activeExecutions": [
                    { "execution": "opaque-verifier-a", "node": "verify-a" },
                    { "execution": "opaque-verifier-b", "node": "verify-b" }
                ]
            }
        })
    );
    let encoded = serde_json::to_string(&value).assert_value();
    let legacy: RunStatusResult = serde_json::from_value(value).assert_value();
    assert!(legacy.context_sources.is_empty());
    result.context_sources = vec![source()];
    let pinned = serde_json::to_value(&result).assert_value();
    assert_eq!(pinned["contextSources"], json!([source()]));
    assert_eq!(
        serde_json::to_value(
            serde_json::from_value::<RunStatusResult>(pinned.clone()).assert_value()
        )
        .assert_value(),
        pinned
    );
    for private_name in ["capsule", "session", "provider", "executionId"] {
        assert!(!encoded.contains(private_name));
    }
    result.workspace_recovery.recoverable = true;
    assert_eq!(
        serde_json::to_value(&result).assert_value()["workspaceRecovery"],
        json!({"recoverable": true})
    );
    assert!(
        serde_json::from_value::<RunStatusResult>(json!({
            "runId": "run-1",
            "title": "Repair checkout flow",
            "source": {
                "repository": "open-engine/zeroshot",
                "branch": "main",
                "revision": "0123456789abcdef0123456789abcdef01234567"
            },
            "size": "medium",
            "atCursor": "v2:7",
            "status": {
                "phase": "running",
                "activeExecutions": [],
                "sessionId": "private"
            }
        }))
        .is_err()
    );
}

#[test]
fn watch_and_logs_use_required_run_id_and_exclusive_resume_cursor() {
    let watch = RunWatchParams {
        part_id: None,
        run_id: RunId::new("run-1"),
        from_cursor: Some(Cursor::new("v2:7")),
    };
    assert_eq!(
        serde_json::to_value(&watch).assert_value(),
        json!({ "runId": "run-1", "fromCursor": "v2:7" })
    );

    let logs = RunLogsParams {
        no_follow: false,
        tail: None,
        through_cursor: None,
        part_id: None,
        run_id: RunId::new("run-1"),
        from_cursor: Some(Cursor::new("v2:7")),
        execution: Some(execution("opaque-verifier-b")),
    };
    assert_eq!(
        serde_json::to_value(&logs).assert_value(),
        json!({
            "runId": "run-1",
            "fromCursor": "v2:7",
            "execution": "opaque-verifier-b"
        })
    );

    assert!(serde_json::from_value::<RunWatchParams>(json!({})).is_err());
    assert!(serde_json::from_value::<RunLogsParams>(json!({ "fromCursor": "v2:7" })).is_err());
}

#[test]
fn token_usage_rejects_counters_that_javascript_cannot_represent_exactly() {
    assert!(TokenCount::new(MAX_SAFE_GENERATION).is_ok());
    assert!(TokenCount::new(MAX_SAFE_GENERATION + 1).is_err());
    assert!(
        serde_json::from_value::<TokenUsage>(json!({
            "inputTokens": MAX_SAFE_GENERATION + 1,
            "outputTokens": 0,
            "complete": true
        }))
        .is_err()
    );
}

#[test]
fn log_timestamps_are_positive_javascript_safe_unix_milliseconds() {
    assert!(UnixTimestampMillis::new(1).is_ok());
    assert!(UnixTimestampMillis::new(MAX_SAFE_GENERATION).is_ok());
    assert!(UnixTimestampMillis::new(0).is_err());
    assert!(UnixTimestampMillis::new(MAX_SAFE_GENERATION + 1).is_err());
    assert!(serde_json::from_value::<UnixTimestampMillis>(json!(0)).is_err());
    assert!(serde_json::from_value::<UnixTimestampMillis>(json!(MAX_SAFE_GENERATION + 1)).is_err());
}

#[test]
fn durable_events_carry_run_and_stable_cursor() {
    let terminal_output = json!({
        "kind": "verification_receipt",
        "summary": "checkout repaired",
        "passed": true
    });
    let watch = RunWatchEventNotification {
        delivery_status: None,
        workspace: None,

        recorded_at: None,
        context_sources: Vec::new(),
        subscription_id: SubscriptionId::new("watch-1"),
        part_id: RunId::new("run-1"),
        run_id: RunId::new("run-1"),
        title: title(),
        source: Some(source()),
        size: RunSize::new("medium").assert_value(),
        cursor: Cursor::new("v2:8"),
        status: RunStatus::Finished {
            terminal_result: TerminalResult::Succeeded {
                output: terminal_output.clone(),
            },
            metadata: RunMetadata {
                artifacts: Default::default(),
                token_usage: Some(TokenUsage {
                    input_tokens: TokenCount::new(17).assert_value(),
                    output_tokens: TokenCount::new(3).assert_value(),
                    cache_read_input_tokens: None,
                    cache_creation_input_tokens: None,
                    complete: false,
                }),
                delivery_receipt: None,
            },
        },
    };
    let value = serde_json::to_value(&watch).assert_value();
    assert_eq!(json_read::json_at(&value, "/cursor"), &json!("v2:8"));
    assert_eq!(
        json_read::json_at(&value, "/title"),
        &json!("Repair checkout flow")
    );
    assert_eq!(json_read::json_at(&value, "/size"), &json!("medium"));
    assert_eq!(
        json_read::json_at(&value, "/status/terminalResult/output"),
        &terminal_output
    );
    assert_eq!(
        json_read::json_at(&value, "/status/metadata/tokenUsage"),
        &json!({
            "inputTokens": 17,
            "outputTokens": 3,
            "complete": false
        })
    );

    let value = json!({
        "subscriptionId": "logs-1",
        "runId": "run-1",
        "cursor": "v2:9",
        "timestamp": 1725000000123_u64,
        "execution": "opaque-verifier-b",
        "record": {
            "level": "info",
            "target": "agent",
            "message": "historical output"
        }
    });
    let log: RunLogEventNotification = serde_json::from_value(value.clone()).assert_value();
    assert_eq!(serde_json::to_value(log).assert_value(), value);
    assert_eq!(json_read::json_at(&value, "/runId"), &json!("run-1"));
    assert_eq!(json_read::json_at(&value, "/cursor"), &json!("v2:9"));
    assert_eq!(
        json_read::json_at(&value, "/timestamp"),
        &json!(1_725_000_000_123_u64)
    );
    assert_eq!(
        json_read::json_at(&value, "/execution"),
        &json!("opaque-verifier-b")
    );
}

#[test]
fn attach_is_live_read_only_and_explicitly_selects_one_execution() {
    let params = RunAttachParams {
        part_id: None,
        run_id: RunId::new("run-1"),
        execution: execution("opaque-verifier-b"),
    };
    assert_eq!(
        serde_json::to_value(&params).assert_value(),
        json!({ "runId": "run-1", "execution": "opaque-verifier-b" })
    );
    assert!(
        serde_json::from_value::<RunAttachParams>(json!({
            "runId": "run-1",
            "execution": "opaque-verifier-b",
            "input": "write to the agent"
        }))
        .is_err()
    );

    let value = json!({
        "subscriptionId": "attach-1",
        "runId": "run-1",
        "execution": "opaque-verifier-b",
        "event": { "type": "output", "text": "live output" }
    });
    let event: RunAttachEventNotification = serde_json::from_value(value.clone()).assert_value();
    assert_eq!(serde_json::to_value(event).assert_value(), value);
    assert_eq!(json_read::json_at(&value, "/runId"), &json!("run-1"));
    assert_eq!(
        json_read::json_at(&value, "/execution"),
        &json!("opaque-verifier-b")
    );
    assert!(value.get("cursor").is_none());
}

#[test]
fn force_is_the_only_stop_shape_and_returns_durable_status() {
    let params = RunForceParams::new(RunId::new("run-1"));
    assert_eq!(
        serde_json::to_value(&params).assert_value(),
        json!({ "runId": "run-1" })
    );
    assert!(
        serde_json::from_value::<RunForceParams>(json!({
            "runId": "run-1",
            "mode": "drain"
        }))
        .is_err()
    );

    let result = RunForceResult {
        workspace: None,

        steering: Default::default(),
        context_sources: Vec::new(),
        part_id: RunId::new("run-1"),
        current_part_id: RunId::new("run-1"),
        run_id: RunId::new("run-1"),
        title: title(),
        source: Some(source()),
        size: RunSize::new("medium").assert_value(),
        at_cursor: Cursor::new("v2:10"),
        delivery_status: None,
        status: RunStatus::Stopping {
            graph_result: None,
            active_executions: vec![active("opaque-verifier-b", "verify-b")],
        },
        controller: None,
        workspace_recovery: Default::default(),
    };
    let value = serde_json::to_value(result).assert_value();
    assert_eq!(
        json_read::json_at(&value, "/status/phase"),
        &json!("stopping")
    );
    assert!(value.get("workspaceRecovery").is_none());
}

#[test]
fn every_operation_rejects_unknown_or_missing_public_run_identity() {
    assert!(serde_json::from_value::<RunStatusParams>(json!({})).is_err());
    assert!(
        serde_json::from_value::<RunStatusParams>(json!({
            "runId": "run-1",
            "capsuleId": "private"
        }))
        .is_err()
    );
}

#[test]
fn controller_availability_is_optional_observation_metadata() {
    use openengine_cluster_protocol::{ControllerObservation, ControllerState};
    for state in [ControllerState::Lost, ControllerState::Unknown] {
        let result = RunStatusResult {
            workspace: None,

            steering: Default::default(),
            context_sources: Vec::new(),
            part_id: RunId::new("run-1"),
            current_part_id: RunId::new("run-1"),
            run_id: RunId::new("run-1"),
            title: title(),
            source: None,
            size: RunSize::new("host").assert_value(),
            at_cursor: Cursor::new("v2:7"),
            status: running_status(),
            workspace_recovery: Default::default(),
            delivery_status: None,
            controller: Some(ControllerObservation {
                state,
                observed_at: UnixTimestampMillis::new(1_794_470_707_000).assert_value(),
            }),
        };
        let value = serde_json::to_value(&result).assert_value();
        let decoded = serde_json::from_value::<RunStatusResult>(value.clone()).assert_value();
        assert_eq!(decoded.controller, result.controller);
        assert_eq!(serde_json::to_value(decoded).assert_value(), value);
        assert!(value.get("partId").is_none());
        assert!(value.get("currentPartId").is_none());
        assert_eq!(value["status"]["phase"], "running");
        assert_eq!(value["controller"]["observedAt"], 1_794_470_707_000_u64);
        let mut invalid = value;
        invalid["controller"]["observedAt"] = json!(0);
        assert!(serde_json::from_value::<RunStatusResult>(invalid).is_err());
    }
}

#[test]
fn suspended_statuses_round_trip_without_terminal_result() {
    for value in [
        json!({"phase":"suspended","reason":"command","node":"review","createdAt":1762905600000_u64,"metadata":{}}),
        json!({"phase":"suspended","reason":"wait","node":"cooldown","createdAt":1762905600000_u64,"wait":{"dueAt":1762992000000_u64},"metadata":{}}),
        json!({"phase":"running","activeExecutions":[],"suspendRequested":true}),
    ] {
        let status: RunStatus = serde_json::from_value(value.clone()).assert_value();
        assert_eq!(serde_json::to_value(status).assert_value(), value);
    }
}

#[test]
fn request_suspension_round_trips_with_its_full_contract() {
    let value = json!({"phase":"suspended","reason":"request","node":"approval","createdAt":1000,
        "request":{"id":"request-1","text":"Approve?","signals":{"decision":["approved","rejected"]},"output":{"kind":"record","fields":{}},"expiresAt":2000},"metadata":{}});
    let status: RunStatus = serde_json::from_value(value.clone()).assert_value();
    assert_eq!(serde_json::to_value(status).assert_value(), value);
    let mut missing = value.clone();
    missing.as_object_mut().assert_value().remove("request");
    assert!(serde_json::from_value::<RunStatus>(missing).is_err());
    let mut wrong = value;
    wrong["reason"] = json!("command");
    assert!(serde_json::from_value::<RunStatus>(wrong).is_err());
}

#[test]
fn observation_recording_times_are_optional_exact_and_shared_with_hosted() {
    for time in [None, Some(1), Some(MAX_SAFE_GENERATION)] {
        let mut active = json!({"execution":"opaque:1", "node":"worker", "mapIndices":[3]});
        let mut watch = json!({
            "subscriptionId":"watch-1", "runId":"run-1", "title":"Timing", "size":"small",
            "cursor":"v2:2", "status":{"phase":"running", "activeExecutions":[]}
        });
        if let Some(time) = time {
            active["startedAt"] = json!(time);
            watch["recordedAt"] = json!(time);
        }
        watch["status"]["activeExecutions"] = json!([active.clone()]);
        let execution: ActiveExecution = serde_json::from_value(active.clone()).assert_value();
        assert_eq!(serde_json::to_value(execution).assert_value(), active);
        let event: RunWatchEventNotification = serde_json::from_value(watch.clone()).assert_value();
        assert_eq!(serde_json::to_value(&event).assert_value(), watch);
        let hosted = openengine_cluster_protocol::HostedRunWatchEventNotification::from(event);
        assert_eq!(serde_json::to_value(hosted).assert_value(), watch);
    }
    for invalid in [
        json!(0),
        json!(-1),
        json!(1.5),
        json!(true),
        json!("1"),
        json!(MAX_SAFE_GENERATION + 1),
    ] {
        assert!(
            serde_json::from_value::<ActiveExecution>(json!({
                "execution":"opaque:1", "node":"worker", "startedAt": invalid
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<RunWatchEventNotification>(json!({
                "subscriptionId":"watch-1", "runId":"run-1", "title":"Timing", "size":"small",
                "cursor":"v2:2", "status":{"phase":"admitted"}, "recordedAt": invalid
            }))
            .is_err()
        );
    }
}

#[test]
fn empty_context_lists_preserve_direct_and_hosted_observation_shapes() {
    use openengine_cluster_protocol::{
        HostedRunForceResult, HostedRunListResult, HostedRunStatusResult,
        HostedRunWatchEventNotification, RunListResult,
    };
    use serde::{Serialize, de::DeserializeOwned};
    use serde_json::Value;

    fn check<T: DeserializeOwned + Serialize>(value: Value) {
        let legacy: T = serde_json::from_value(value.clone()).assert_value();
        assert_eq!(serde_json::to_value(legacy).assert_value(), value);
        let mut explicit_empty = value.clone();
        explicit_empty["contextSources"] = json!([]);
        let decoded: T = serde_json::from_value(explicit_empty).assert_value();
        assert_eq!(serde_json::to_value(decoded).assert_value(), value);
        let mut pinned = value;
        pinned["contextSources"] = json!([source()]);
        let decoded: T = serde_json::from_value(pinned.clone()).assert_value();
        assert_eq!(serde_json::to_value(decoded).assert_value(), pinned);
    }
    let status = json!({
        "runId":"run-compat", "title":"Compatibility", "source":source(),
        "size":"host", "atCursor":"v2:7", "status":{
            "phase":"running", "activeExecutions":[{
                "execution":"work-1", "node":"worker", "startedAt":1725000000123_u64
            }]
        }
    });
    check::<RunStatusResult>(status.clone());
    check::<RunForceResult>(status.clone());
    check::<HostedRunStatusResult>(status.clone());
    check::<HostedRunForceResult>(status.clone());
    for pinned in [false, true] {
        let mut row = status.clone();
        if pinned {
            row["contextSources"] = json!([source()]);
        }
        let list = json!({"runs":[row]});
        let direct: RunListResult = serde_json::from_value(list.clone()).assert_value();
        let hosted: HostedRunListResult = serde_json::from_value(list.clone()).assert_value();
        assert_eq!(serde_json::to_value(direct).assert_value(), list);
        assert_eq!(serde_json::to_value(hosted).assert_value(), list);
    }
    let mut watch = status;
    watch.as_object_mut().assert_value().remove("currentPartId");
    watch.as_object_mut().assert_value().remove("atCursor");
    watch["cursor"] = json!("v2:7");
    watch["subscriptionId"] = json!("watch-compat");
    watch["recordedAt"] = json!(1725000000999_u64);
    check::<RunWatchEventNotification>(watch.clone());
    check::<HostedRunWatchEventNotification>(watch);
}

#[test]
fn logical_publication_status_keeps_the_receipt_and_newest_steers_when_the_physical_status_fits() {
    use openengine_cluster_protocol::{HostedRunStatusResult, MAX_REQUEST_RESPONSE_BYTES};

    let root = "0199f33f-3b44-7d21-9000-000000000031";
    let part = "0199f33f-3b44-7d21-9000-000000000032";
    for workspace in [
        None,
        Some(openengine_cluster_protocol::RunWorkspace {
            placement: openengine_cluster_protocol::WorkspacePlacement::Managed,
            local_directory: Some(format!("/selected/{}", "folder-é/".repeat(200))),
            seeds: Vec::new(),
            copy_root: true,
        }),
    ] {
        let mut physical = publication_with_steers(part);
        physical.workspace = workspace;
        let spare =
            MAX_REQUEST_RESPONSE_BYTES - 8 - serde_json::to_vec(&physical).assert_value().len();
        // Distribute padding across portable file names so every publication and steer remains
        // individually admissible. The qualified cursor alone will use more than the eight bytes left.
        let RunStatus::Finished { metadata, .. } = &mut physical.status else {
            unreachable!()
        };
        let count = metadata.artifacts.len();
        for (index, file) in metadata.artifacts.values_mut().enumerate() {
            let openengine_cluster_protocol::PublishedFile::Managed { address, .. } = file else {
                unreachable!()
            };
            let pad = spare / count + usize::from(index < spare % count);
            let mut remaining = address.path.as_str().len() + pad;
            let mut path = String::new();
            while remaining > 128 {
                let component = if remaining == 129 { 127 } else { 128 };
                path.push_str(&"a".repeat(component));
                path.push('/');
                remaining -= component + 1;
            }
            path.push_str(&"a".repeat(remaining));
            address.path = openengine_cluster_protocol::FilePath::new(path).assert_value();
        }
        assert_eq!(
            serde_json::to_vec(&physical).assert_value().len(),
            MAX_REQUEST_RESPONSE_BYTES - 8
        );
        physical.fit_published_steering().assert_value();
        assert_eq!(physical.steering.steers.len(), 56);
        let mut grouped = physical.clone();
        grouped.run_id = RunId::new(root);
        grouped.at_cursor = Cursor::new(format!("r5.{}", "a".repeat(64)));
        assert!(serde_json::to_vec(&grouped).assert_value().len() > MAX_REQUEST_RESPONSE_BYTES);
        let mut hosted = HostedRunStatusResult::from(grouped.clone());
        grouped.fit_published_steering().assert_value();
        hosted.fit_published_steering().assert_value();

        assert_eq!(grouped.status, physical.status);
        assert_eq!(grouped.steering.steers, physical.steering.steers[1..]);
        assert_eq!(grouped.steering.omitted_steers, 10);
        let serialized = serde_json::to_vec(&grouped).assert_value();
        assert!(serialized.len() <= MAX_REQUEST_RESPONSE_BYTES);
        assert_eq!(serialized, serde_json::to_vec(&hosted).assert_value());
    }
}

fn publication_with_steers(part: &str) -> RunStatusResult {
    let networks: Vec<_> = (0..1000)
        .map(|i| format!("review_{i:05}_{}", "x".repeat(27)))
        .collect();
    let network =
        json!({"networks":networks,"origin":{"node":"work","nodeInstance":1,"execution":"1"}});
    let steers: Vec<_> = (0..56)
        .map(|i| {
            json!({
                "id":format!("steer-{i}"),"mode":"once","network":network,
                "createdAt":1000,"textBytes":1,"excerpt":"x","receivedExecutions":0,"executions":[]
            })
        })
        .collect();
    let files: serde_json::Map<_,_> = (0..3_000).map(|i| {
        let key = format!("f{i:04}");
        let path = format!("final/{key}/{}", "x".repeat(120));
        (key, json!({"kind":"managed","target":"direct-target","address":{"scope":{"kind":"run","runId":part},"path":path}}))
    }).collect();
    serde_json::from_value(json!({
        "runId":part,"atCursor":"v2:1234","title":"Receipt","size":"medium",
        "status":{"phase":"finished","terminalResult":{"status":"succeeded","output":null},"metadata":{"artifacts":files}},
        "steers":steers,"omittedSteers":9
    })).assert_value()
}

#[test]
fn v5_recovery_negotiation_rejects_retired_physical_selectors() {
    for field in ["partId", "currentPartId", "successorPartId"] {
        let mut hosted = json!({"runId":"root", "operationKey":"retry"});
        hosted[field] = json!("private");
        assert!(
            serde_json::from_value::<openengine_cluster_protocol::HostedRunResumeParams>(hosted)
                .is_err()
        );
        let mut requirements = json!({"runId":"root", "runtime":{"kind":"uniform","runtime":{
            "harness":"codex","provider":"openai","model":"fixture"}}});
        // The same runtime is admissible without the retired selector.
        assert!(
            serde_json::from_value::<openengine_cluster_protocol::RunResumeRequirementsParams>(
                requirements.clone()
            )
            .is_ok()
        );
        requirements[field] = json!("private");
        assert!(
            serde_json::from_value::<openengine_cluster_protocol::RunResumeRequirementsParams>(
                requirements
            )
            .is_err()
        );
    }
}

#[test]
fn rust_clients_construct_and_inspect_a_run_using_its_public_identity() {
    use openengine_cluster_protocol::{RunCheckpointsParams, RunSubmitResult};

    let run = RunId::new("public-run");
    let private = RunId::new("internal-execution-identifier");
    let mut logs = RunLogsParams::new(run.clone());
    let watch = RunWatchParams::new(run.clone());
    let checkpoints = RunCheckpointsParams::new(run.clone());
    let receipt = RunSubmitResult {
        run_id: run.clone(),
        current_part_id: private.clone(),
    };
    // Simulate host routing populated before logging a typed request or receipt.
    logs.part_id = Some(private);
    for rendered in [
        format!("{logs:?}"),
        format!("{watch:?}"),
        format!("{checkpoints:?}"),
        format!("{receipt:#?}"),
    ] {
        assert!(rendered.contains(run.as_str()));
        assert!(!rendered.contains("part_id"));
        assert!(!rendered.contains("internal-execution-identifier"));
    }
    assert_eq!(
        serde_json::to_value(logs).assert_value(),
        json!({ "runId": run })
    );
    assert_eq!(
        serde_json::to_value(receipt).assert_value(),
        json!({ "runId": run })
    );
}

#[test]
fn log_selection_is_opt_in_bounded_and_preserves_legacy_requests() {
    let run = RunId::new("run-logs");
    let params = RunLogsParams::new(run.clone());
    assert_eq!(
        serde_json::to_value(&params).unwrap(),
        json!({"runId":"run-logs"})
    );
    for n in [0, 10001, u32::MAX] {
        let mut params = params.clone();
        params.tail = Some(n);
        assert!(params.validate().is_err());
    }
    for n in [1, 20, 10000] {
        let mut selected = params.clone();
        selected.tail = Some(n);
        selected.no_follow = true;
        assert!(selected.validate().is_ok());
        assert!(selected.selects_history());
        assert_eq!(
            serde_json::from_value::<RunLogsParams>(serde_json::to_value(&selected).unwrap())
                .unwrap(),
            selected
        );
    }
}
