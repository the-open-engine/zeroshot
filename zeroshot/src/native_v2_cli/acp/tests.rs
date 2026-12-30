use openengine_cluster_testkit::fixture::run_size;
use std::collections::{BTreeMap, BTreeSet};

use acp::Agent as _;
use super::*;
use openengine_cluster_protocol::{
    ClaudeProvider, CodexProvider, CopilotProvider, DeclaredConnections, ModelId, NodeName,
    RecordField, RuntimeLane,
};
use openengine_cluster_testkit::assertions::{AssertError, AssertValue};

use crate::native_v2_cli::{BuiltinGraphTemplate, TemplateDelivery};

#[path = "tests/versions.rs"]
mod versions;

#[test]
fn prompt_requires_exactly_one_nonempty_text_block() {
    assert_eq!(task_from_prompt(vec!["work".into()]).unwrap(), "work");
    assert!(task_from_prompt(Vec::new()).is_err());
    assert!(task_from_prompt(vec!["".into()]).is_err());
    assert!(task_from_prompt(vec!["one".into(), "two".into()]).is_err());
}

#[tokio::test]
async fn launch_names_capture_the_saved_acp_profile() {
    let mut profile = acp_profile(runtime("codex", "node_instance", json!({})));
    profile.name = RunProfileName::new("saved-acp-profile").assert_value();
    profile.runtime.size = Some(run_size("host"));
    let request = submission(&profile, &None, "task", "launch-names").assert_value();
    let admitted = admit_submission(request).await.assert_value();
    assert_eq!(
        admitted.profile_name.as_ref().map(|name| name.as_str()),
        Some("saved-acp-profile")
    );
    assert!(admitted.environment_name.is_none());
}

#[test]
fn terminal_metadata_preserves_raw_output() {
    let run_id = RunId::new("run");
    let output = json!({ "response": "done" });
    let turn = TurnResult::new(
        run_id.clone(),
        TerminalResult::Succeeded {
            output: output.clone(),
        },
        false,
    )
    .unwrap();
    assert_eq!(turn.message.as_deref(), Some("done"));
    assert_eq!(
        turn.meta(),
        Map::from_iter([(
            "zeroshot".to_owned(),
            json!({ "runId": run_id.as_str(), "rawOutput": output })
        )])
    );
}

#[test]
fn failed_turn_reports_recorded_context_and_logs_command_in_its_message() {
    let run_id = RunId::new("run-failed");
    let terminal = serde_json::from_value(json!({
        "status": "failed",
        "reason": "runtime_failed",
        "context": {
            "primary": {"message": "Runtime cleanup failed"},
            "recorded": [{
                "message": "Provider request refused: insufficient credits",
                "execution": {"execution": "v2:execution:1", "node": "writer"},
                "cursor": "v2:4"
            }],
            "verifiers": [{
                "message": "readiness=revise; missing boundary test",
                "execution": {
                    "execution": "v2:execution:2", "node": "assessor", "mapIndices": [1, 2]
                },
                "cursor": "v2:5"
            }],
            "exhaustedLoops": [{
                "node": "refinement", "completedIterations": 3, "mapIndices": [1]
            }],
            "incomplete": true
        }
    }))
    .assert_value();

    let turn = TurnResult::new(run_id.clone(), terminal, false).assert_value();

    assert_eq!(turn.stop_reason, acp::StopReason::EndTurn);
    assert_eq!(
        turn.message.as_deref(),
        Some(
            "run finished unsuccessfully: runtime_failed\nFailure:\n  Runtime cleanup failed\n\
             Recorded failures:\n  writer: Provider request refused: insufficient credits (log v2:4)\n\
             Recorded verifier results:\n  assessor[1][2]: readiness=revise; missing boundary test (log v2:5)\n\
             Loop refinement[1] exhausted after 3 completed iterations\n\
             Additional failure details may be missing; see the full run log.\n\
             Full run log: zeroshot logs run-failed"
        )
    );
    assert_eq!(
        turn.meta(),
        Map::from_iter([(
            "zeroshot".to_owned(),
            json!({"runId": run_id.as_str(), "rawOutput": {"failed": "runtime_failed"}})
        )])
    );
}

#[test]
fn cancellation_while_idle_does_not_poison_the_next_turn() {
    let mut state = SessionState::default();
    assert!(state.cancel_target().is_none());

    let active = state.start_turn().unwrap();
    assert!(!active.cancelled.load(Ordering::Acquire));
}

#[test]
fn close_and_workspace_loss_fence_later_turns() {
    let mut closed = SessionState::default();
    let active = closed.start_turn().unwrap();
    let close_target = closed.close_target().unwrap().unwrap();
    assert!(Arc::ptr_eq(&active, &close_target));
    assert!(closed.start_turn().is_err());

    let mut lost = SessionState::default();
    let active = lost.start_turn().unwrap();
    let loss_target = lost.loss_target().unwrap();
    assert!(Arc::ptr_eq(&active, &loss_target));
    assert!(lost.start_turn().is_err());
}

#[test]
fn acp_materializes_non_native_local_provider_access_before_validation() {
    let mut runtime: RuntimePlan = serde_json::from_value(json!({
        "harness":"codex",
        "provider":"openrouter",
        "size":"medium",
        "nodes":{
            "work":{
                "kind":"agent",
                "model":"provider-owned-model",
                "sessionScope":"node_instance"
            }
        }
    }))
    .assert_value();

    assert!(runtime.connection_requirements().is_empty());
    materialize_acp_provider_access(&mut runtime).assert_value();
    assert_eq!(
        runtime
            .connection_requirements()
            .values()
            .flat_map(|names| names.iter())
            .map(|name| name.as_str())
            .collect::<Vec<_>>(),
        vec!["OPENROUTER_API_KEY"]
    );
}

#[tokio::test]
async fn agent_surface_advertises_its_contract_and_rejects_unsupported_session_inputs() {
    let core = Arc::new(AcpCore::new(
        acp_profile(runtime("codex", "node_instance", json!({}))),
        PathBuf::from("unused-for-rejected-requests"),
    ));
    let (updates, _receiver) = mpsc::unbounded_channel();
    let agent = AcpAgent { core, updates };

    let initialized = agent
        .initialize(acp::InitializeRequest::new(acp::ProtocolVersion::V1))
        .await
        .assert_value();
    assert_eq!(initialized.protocol_version, acp::ProtocolVersion::V1);
    let info = initialized.agent_info.assert_value();
    assert_eq!(info.name, "zeroshot");
    assert_eq!(info.title.as_deref(), Some("Zeroshot"));
    agent
        .authenticate(acp::AuthenticateRequest::new("unused"))
        .await
        .assert_value();

    let error = agent
        .new_session(acp::NewSessionRequest::new("/unused").mcp_servers(vec![
            acp::McpServer::Stdio(acp::McpServerStdio::new("unsupported", "false")),
        ]))
        .await
        .assert_error();
    assert_eq!(error.code, acp::ErrorCode::InvalidParams);
    assert!(error.message.contains("MCP servers"));

    let missing = acp::SessionId::new("missing");
    for error in [
        agent
            .cancel(acp::CancelNotification::new(missing.clone()))
            .await
            .assert_error(),
        agent
            .close_session(acp::CloseSessionRequest::new(missing.clone()))
            .await
            .assert_error(),
        agent
            .prompt(acp::PromptRequest::new(missing, Vec::new()))
            .await
            .assert_error(),
    ] {
        assert_eq!(error.code, acp::ErrorCode::InvalidParams);
    }
}

#[test]
fn a_missing_lane_executable_reaches_the_client_as_invalid_params() {
    let missing = LocalCompositionError::MissingLaneExecutable {
        lane: RuntimeLane::new("claude", (ClaudeProvider::Anthropic).name())
            .expect("valid built-in lane"),
        executable: "claude",
    };
    let error = AcpServeError::MissingLaneExecutable(missing.to_string()).rpc_error();
    assert_eq!(error.code, acp::ErrorCode::InvalidParams);
    assert_eq!(
        error.message,
        "lane claude/anthropic needs the `claude` executable on PATH"
    );
}

fn acp_graph() -> openengine_cluster_protocol::GraphSpec {
    let field = || json!({"type":{"kind":"string"},"required":true});
    let response = || json!({"kind":"record","fields":{"response":field()}});
    let mut graph = serde_json::to_value(
        BuiltinGraphTemplate::SingleWorker
            .materialize(TemplateDelivery::None)
            .assert_value(),
    )
    .assert_value();
    for pointer in ["/root/state/fields", "/root/children/1/state/fields"] {
        graph
            .pointer_mut(pointer)
            .and_then(Value::as_object_mut)
            .expect("single-worker state fields")
            .insert("response".to_owned(), field());
    }
    *graph
        .pointer_mut("/root/children/0/output")
        .expect("single-worker output") = response();
    *graph
        .pointer_mut("/root/children/0/writeBindings")
        .expect("single-worker writes") = json!([{
        "target":["response"],
        "value":{"node":"worker","channel":"out","path":["response"]}
    }]);
    *graph
        .pointer_mut("/root/children/1/otherwise/output")
        .expect("single-worker success output") = response();
    *graph
        .pointer_mut("/root/children/1/otherwise/bindings")
        .expect("single-worker success bindings") = json!([{
        "target":["response"],
        "value":{"source":"state","path":["response"]}
    }]);
    serde_json::from_value(graph).assert_value()
}

fn acp_profile(runtime: RuntimePlan) -> RunProfile {
    RunProfile {
        id: "profile-acp".to_owned(),
        name: RunProfileName::new("acp").assert_value(),
        scope: RunProfileScope::User,
        graph: acp_graph(),
        runtime,
        is_default: false,
    }
}

fn runtime(harness: &str, scope: &str, connections: Value) -> RuntimePlan {
    let binding = NodeRuntimeBinding::Agent {
        lane: None,
        model: ModelId::new("provider-model").assert_value(),
        effort: None,
        harness_config: None,
        mcp: Default::default(),
        context_window: None,
        max_tokens: None,
        session_scope: match scope {
            "node_instance" => SessionScope::NodeInstance,
            _ => SessionScope::Execution,
        },
        connections: serde_json::from_value::<DeclaredConnections>(connections).assert_value(),
    };
    let nodes = BTreeMap::from([(NodeName::new("worker").assert_value(), binding)]);
    match harness {
        "claude" => RuntimePlan::new(
            openengine_cluster_protocol::RuntimeLane::new(
                "claude",
                (ClaudeProvider::Anthropic).name(),
            )
            .assert_value(),
            run_size("small"),
            nodes,
        ),
        "copilot" => RuntimePlan::new(
            openengine_cluster_protocol::RuntimeLane::new(
                "copilot",
                (CopilotProvider::Github).name(),
            )
            .assert_value(),
            run_size("small"),
            nodes,
        ),
        _ => RuntimePlan::new(
            openengine_cluster_protocol::RuntimeLane::new("codex", (CodexProvider::OpenAi).name())
                .assert_value(),
            run_size("small"),
            nodes,
        ),
    }
}

fn two_agent_profile(mut runtime: RuntimePlan, reviewer_lane: Option<RuntimeLane>) -> RunProfile {
    let mut graph = serde_json::to_value(acp_graph()).assert_value();
    let children = graph
        .pointer_mut("/root/children")
        .and_then(Value::as_array_mut)
        .expect("single-worker sequence");
    let mut reviewer = children[0].clone();
    reviewer["name"] = json!("reviewer");
    reviewer["worker"] = json!("agent.reviewer@1");
    reviewer["output"] = json!({"kind":"null"});
    reviewer["writeBindings"] = json!([]);
    children.insert(1, reviewer);

    let worker = NodeName::new("worker").assert_value();
    let mut binding = runtime.nodes()[&worker].clone();
    let NodeRuntimeBinding::Agent { lane, .. } = &mut binding else {
        panic!("the ACP runtime binds worker as an agent");
    };
    *lane = reviewer_lane;
    runtime
        .nodes_mut()
        .insert(NodeName::new("reviewer").assert_value(), binding);
    RunProfile {
        graph: serde_json::from_value(graph).assert_value(),
        ..acp_profile(runtime)
    }
}

fn with_worker_lane(mut runtime: RuntimePlan, lane: RuntimeLane) -> RuntimePlan {
    let worker = NodeName::new("worker").assert_value();
    let Some(NodeRuntimeBinding::Agent {
        lane: worker_lane, ..
    }) = runtime.nodes_mut().get_mut(&worker)
    else {
        panic!("the ACP runtime binds worker as an agent");
    };
    *worker_lane = Some(lane);
    runtime
}

#[tokio::test]
async fn acp_admission_keeps_authored_size_identity_and_pins_the_accepted_host() {
    let mut profile = acp_profile(runtime("codex", "node_instance", json!({})));
    profile.runtime.size = None;
    validate_profile(&profile).await.assert_value();

    let request = submission(&profile, &None, "first task", "omitted-size").assert_value();
    assert!(request.runtime.size().is_none());
    let digest = submission_digest(&request).assert_value();
    let mut explicit = request.clone();
    explicit.runtime.size = Some(run_size("host"));
    let explicit_digest = submission_digest(&explicit).assert_value();
    assert_ne!(digest, explicit_digest);
    let admitted = admit_submission(request.clone()).await.assert_value();
    let explicit_admitted = admit_submission(explicit).await.assert_value();
    assert_eq!(admitted, explicit_admitted);
    assert_eq!(admitted.runtime.size(), Some(&run_size("host")));
    assert!(profile.runtime.size().is_none());

    let ledger = SqliteRunLedger::open_in_memory().assert_value();
    let run_id = new_run_id();
    ledger
        .create_or_get(CreateRun {
            run_id: run_id.clone(),
            submission_key: request.submission_key.clone(),
            submission_digest: digest.clone(),
            admitted,
        })
        .await
        .assert_value();
    let stored = ledger.get(&run_id).await.assert_value().assert_value();
    assert_eq!(stored.submission_digest, digest);
    assert_eq!(stored.snapshot.size, run_size("host"));
    assert_eq!(
        ledger
            .create_or_get(CreateRun {
                run_id: new_run_id(),
                submission_key: request.submission_key,
                submission_digest: explicit_digest,
                admitted: explicit_admitted,
            })
            .await
            .assert_error(),
        RunLedgerError::SubmissionConflict {
            existing_run_id: run_id
        }
    );

    profile.runtime.size = Some(run_size("gpu"));
    let unsupported =
        submission(&profile, &None, "unsupported machine", "unoffered-size").assert_value();
    assert!(matches!(
        admit_submission(unsupported).await,
        Err(NativeV2AdmissionError::InvalidRuntime(_))
    ));
}

#[tokio::test]
async fn acp_profile_validation_checks_every_effective_lane() {
    let claude_worker = with_worker_lane(
        runtime("codex", "node_instance", json!({})),
        RuntimeLane::new("claude", (ClaudeProvider::Anthropic).name())
            .expect("valid built-in lane"),
    );
    validate_profile(&acp_profile(claude_worker))
        .await
        .unwrap_or_else(|error| panic!("a Claude lane on a Codex plan was rejected: {error}"));

    let copilot_worker = with_worker_lane(
        runtime("claude", "node_instance", json!({})),
        RuntimeLane::new("copilot", (CopilotProvider::Github).name()).expect("valid built-in lane"),
    );
    validate_profile(&acp_profile(copilot_worker))
        .await
        .assert_value();
}

#[tokio::test]
async fn acp_profile_validation_accepts_mixed_codex_and_claude_lanes() {
    let codex =
        RuntimeLane::new("codex", (CodexProvider::OpenAi).name()).expect("valid built-in lane");
    let claude = RuntimeLane::new("claude", (ClaudeProvider::Anthropic).name())
        .expect("valid built-in lane");
    let mixed = two_agent_profile(
        runtime("codex", "node_instance", json!({})),
        Some(claude.clone()),
    );
    assert_eq!(
        mixed.runtime.lanes(),
        BTreeSet::from([codex.clone(), claude])
    );
    validate_profile(&mixed)
        .await
        .unwrap_or_else(|error| panic!("a mixed Codex and Claude profile was rejected: {error}"));

    let copilot =
        RuntimeLane::new("copilot", (CopilotProvider::Github).name()).expect("valid built-in lane");
    let with_copilot = two_agent_profile(
        runtime("codex", "node_instance", json!({})),
        Some(copilot.clone()),
    );
    assert_eq!(
        with_copilot.runtime.lanes(),
        BTreeSet::from([copilot, codex])
    );
    validate_profile(&with_copilot).await.assert_value();
}

#[tokio::test]
async fn wave7_cli_contract_acp_profile_validation_rejects_unsupported_shapes() {
    let valid = runtime("codex", "node_instance", json!({}));
    validate_profile(&acp_profile(valid.clone()))
        .await
        .unwrap_or_else(|error| panic!("valid ACP profile was rejected: {error}"));

    let mut graph = serde_json::to_value(acp_graph()).assert_value();
    graph["root"]["children"]
        .as_array_mut()
        .assert_value()
        .pop();
    let no_success = RunProfile {
        graph: serde_json::from_value(graph).assert_value(),
        ..acp_profile(valid.clone())
    };
    assert!(
        validate_profile(&no_success)
            .await
            .assert_error()
            .to_string()
            .contains("at least one success")
    );
    validate_profile(&acp_profile(runtime("copilot", "node_instance", json!({}))))
        .await
        .assert_value();
    assert!(
        validate_profile(&acp_profile(runtime(
            "codex",
            "node_instance",
            json!({"provider":["TOKEN"]})
        )))
        .await
        .assert_error()
        .to_string()
        .contains("connections are not supported")
    );
    assert!(
        validate_profile(&acp_profile(runtime("claude", "execution", json!({}))))
            .await
            .assert_error()
            .to_string()
            .contains("node_instance session scope")
    );

    let map: GraphNode = serde_json::from_value(json!({
        "kind":"map",
        "name":"items",
        "state":{"kind":"record","fields":{
            "items":{"type":{"kind":"array","items":{"kind":"string"}},"required":true}
        }},
        "body":{
            "kind":"succeed",
            "name":"done",
            "output":{"kind":"null"},
            "bindings":[]
        },
        "over":{"source":"state","path":["items"]},
        "maxItems":1,
        "promotedStatePaths":[]
    }))
    .assert_value();
    assert!(
        validate_node(&map, &mut 0)
            .assert_error()
            .to_string()
            .contains("map nodes")
    );
}

#[test]
fn wave7_cli_contract_acp_turns_state_and_payloads_preserve_failure_semantics() {
    let run_id = RunId::new("run-contract");
    let cancelled = TurnResult::new(
        run_id.clone(),
        TerminalResult::Succeeded {
            output: json!({"response":"ignored"}),
        },
        true,
    )
    .assert_value();
    assert_eq!(cancelled.stop_reason, acp::StopReason::Cancelled);
    assert!(cancelled.message.is_none());

    let reason = openengine_cluster_protocol::EnumLabel::new("runtime_failed").assert_value();
    let failed = TurnResult::new(
        run_id,
        TerminalResult::Failed {
            context: None,
            reason: reason.clone(),
        },
        false,
    )
    .assert_value();
    assert_eq!(failed.raw_output, json!({"failed":"runtime_failed"}));
    assert_eq!(
        failed.message.as_deref(),
        Some("Zeroshot run failed: runtime_failed")
    );
    assert_eq!(
        terminal_value(TerminalResult::Failed {
            reason,
            context: None
        }),
        json!({"failed":"runtime_failed"})
    );
    assert!(
        TurnResult::new(
            RunId::new("run-malformed"),
            TerminalResult::Succeeded {
                output: Value::Null
            },
            false,
        )
        .is_err()
    );

    let valid = PayloadType::Record {
        fields: std::collections::BTreeMap::from([(
            FieldName::new("task").assert_value(),
            RecordField {
                value_type: PayloadType::String,
                required: true,
            },
        )]),
    };
    assert!(validate_single_string_record(&valid, "task").is_ok());
    assert!(validate_single_string_record(&PayloadType::Null, "task").is_err());
    assert!(validate_single_string_record(&valid, "missing").is_err());
    assert!(
        validate_task_type(&PayloadType::Null)
            .assert_error()
            .to_string()
            .contains("required task string")
    );
    assert!(
        validate_response_type(&PayloadType::Null)
            .assert_error()
            .to_string()
            .contains("required response string")
    );

    let mut state = SessionState::default();
    let active = state.start_turn().assert_value();
    assert!(state.start_turn().is_err());
    let unrelated = Arc::new(ActiveTurn::new());
    state.finish_turn(&unrelated);
    assert!(state.active.is_some());
    state.finish_turn(&active);
    assert!(state.active.is_none());
    assert!(state.close_target().assert_value().is_none());
    assert!(state.close_target().is_err());
    assert!(state.cancel_target().is_none());
    assert!(state.loss_target().is_none());

    let active = ActiveTurn::new();
    assert!(active.leases_are_intact());
    assert!(!active.cancelled.load(Ordering::Acquire));
    assert!(!active.lost.load(Ordering::Acquire));

    let internal = AcpServeError::Transport("private detail".to_owned()).rpc_error();
    assert_eq!(internal.code, acp::ErrorCode::InternalError);
    assert!(!internal.message.contains("private detail"));
    assert!(matches!(
        prepare_session(Path::new("state"), PathBuf::from("relative")),
        Err(AcpServeError::Request("session cwd must be absolute"))
    ));
}
