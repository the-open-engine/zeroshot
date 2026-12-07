use openengine_cluster_testkit::fixture::run_size;
use super::*;
use crate::native_v2_contract::{
    ClaudeProvider, CodexProvider, DeclaredConnections, DeclaredEnvironment,
    EnvironmentVariableName, GIT_DELIVERY_PR_WORKER_REF, ResolvedSource, RunTitle, SessionScope,
};
use crate::native_v2_delivery::{DeliveryMode, GITHUB_TOKEN_ENV};
use crate::native_v2_delivery::contract::{delivery_result_schema, delivery_signal_labels};
use openengine_cluster_protocol::{
    IdempotencyKey, MAX_MODEL_CONTEXT_WINDOW, MAX_MODEL_MAX_TOKENS, ReasoningEffort,
};
use serde_json::{json, Value};

#[path = "tests/workspaces.rs"]
mod workspaces;

fn groups_with_builtin(state: Value, builtin: Value) -> [Value; 2] {
    let inner = json!({"kind":"seq","name":"inner","state":state,"children":[builtin],"promotedStatePaths":[]});
    [
        json!({"kind":"par","name":"parallel","state":state,"branches":[inner.clone()],"join":{"kind":"all"},"promotedStatePaths":[]}),
        json!({"kind":"map","name":"mapped","state":state,"body":inner,"over":{"source":"state","path":["items"]},"maxItems":10,"promotedStatePaths":[]}),
    ]
}

fn null_verifier(name: &str, worker: &str) -> Value {
    let mut node = null_executable("verifier", name, worker);
    let fields = node.as_object_mut().assert_value_with("verifier fixture");
    fields.insert(
        "signals".to_owned(),
        json!({"verdict":["accepted","rejected"]}),
    );
    fields.insert("diagnostic".to_owned(), json!({"kind":"null"}));
    node
}

fn null_step(name: &str, worker: &str) -> Value {
    null_executable("step", name, worker)
}

fn null_executable(kind: &str, name: &str, worker: &str) -> Value {
    json!({
        "kind":kind, "name":name, "worker":worker,
        "instructions": authored_instructions(worker),
        "input":{"kind":"null"}, "output":{"kind":"null"},
        "inputBindings":[], "writeBindings":[], "timeoutMs":1000, "attempts":1
    })
}

fn authored_instructions(worker: &str) -> Value {
    if worker.starts_with("builtin.git-delivery") {
        Value::Null
    } else {
        json!("Exercise this agent node.")
    }
}

fn delivery_verifier(name: &str, mode: DeliveryMode) -> Value {
    let output = delivery_result_schema(mode).assert_value();
    let labels = delivery_signal_labels(mode).assert_value();
    json!({
        "kind":"verifier", "name":name, "worker":mode.worker_ref(),
        "input":{"kind":"null"},
        "output":output,
        "inputBindings":[], "writeBindings":[], "timeoutMs":1000, "attempts":1,
        "signals":{"delivery":labels},
        "diagnostic":crate::native_v2_delivery::delivery_diagnostic_schema().assert_value()
    })
}

fn succeed(name: &str) -> Value {
    json!({"kind":"succeed","name":name,"output":{"kind":"null"},"bindings":[]})
}

fn graph(children: Vec<Value>) -> GraphSpec {
    serde_json::from_value(json!({
        "profile":"openengine.graph.full/v1",
        "initialInput":{"kind":"record","fields":{
            "items":{"type":{"kind":"array","items":{"kind":"null"}},"required":true}
        }},
        "policy":{"policy":"policy.native-v2@1","default":"deny"},
        "root":{"kind":"seq","name":"root","state":{"kind":"record","fields":{
            "items":{"type":{"kind":"array","items":{"kind":"null"}},"required":true}
        }},"children":children,"promotedStatePaths":[]}
    }))
    .assert_value()
}

fn binding(model: &str, effort: Option<ReasoningEffort>) -> NodeRuntimeBinding {
    NodeRuntimeBinding::Agent {
        lane: None,
        model: crate::worker_catalog::ModelId::new(model).assert_value(),
        effort,
        harness_config: None,
        context_window: None,
        max_tokens: None,
        session_scope: SessionScope::Execution,
        connections: DeclaredConnections::empty(),
    }
}

fn binding_with_environment(names: impl IntoIterator<Item = String>) -> NodeRuntimeBinding {
    NodeRuntimeBinding::Agent {
        lane: None,
        model: crate::worker_catalog::ModelId::new("claude-sonnet-5").assert_value(),
        effort: None,
        harness_config: None,
        context_window: None,
        max_tokens: None,
        session_scope: SessionScope::Execution,
        connections: DeclaredConnections::single(
            "test",
            DeclaredEnvironment::new(
                names
                    .into_iter()
                    .map(|name| EnvironmentVariableName::new(name).assert_value()),
            )
            .assert_value(),
        )
        .assert_value(),
    }
}

fn delivery_binding() -> NodeRuntimeBinding {
    NodeRuntimeBinding::GitDelivery {
        connections: DeclaredConnections::empty(),
        pull_request_feedback: Default::default(),
    }
}

fn resolved_source() -> ResolvedSource {
    serde_json::from_str(
        r#"{
            "repository": "open-engine/zeroshot",
            "branch": "main",
            "revision": "0123456789abcdef0123456789abcdef01234567"
        }"#,
    )
    .assert_value()
}

fn submission(graph: GraphSpec, nodes: BTreeMap<NodeName, NodeRuntimeBinding>) -> RunSubmission {
    RunSubmission {
        profile_name: None,
        environment_name: None,
        workspace: None,
        context_sources: Vec::new(),
        environment: None,
        title: RunTitle::new("Admission test").assert_value(),
        graph,
        initial_input: json!({"items":[null]}),
        runtime: RuntimePlan::new(
            openengine_cluster_protocol::RuntimeLane::new(
                "claude",
                (ClaudeProvider::Anthropic).name(),
            )
            .assert_value(),
            run_size("medium"),
            nodes,
        ),
        source: Some(resolved_source()),
        submission_key: IdempotencyKey::new("admission-test").assert_value(),
    }
}

fn named(name: &str) -> NodeName {
    NodeName::new(name).assert_value()
}

#[tokio::test]
async fn admits_authored_loop_and_parallel_verifiers_without_defaulting_effort() {
    let graph = graph(vec![
        json!({
            "kind":"loop","name":"retry","state":{"kind":"record","fields":{
                "items":{"type":{"kind":"array","items":{"kind":"null"}},"required":true}
            }},
            "body":null_verifier("loopVerify", "verify.same@1"),
            "until":{
                "kind":"in",
                "value":{"name":"loopVerify","source":"signal","field":"verdict"},
                "labels":["accepted"]
            },
            "maxIterations":2,"promotedStatePaths":[]
        }),
        json!({
            "kind":"par","name":"checks","state":{"kind":"record","fields":{
                "items":{"type":{"kind":"array","items":{"kind":"null"}},"required":true}
            }},
            "branches":[
                null_verifier("left", "verify.same@1"),
                null_verifier("right", "verify.same@1")
            ],
            "promotedStatePaths":[],"join":{"kind":"all"}
        }),
        succeed("done"),
    ]);
    let nodes = ["loopVerify", "left", "right"]
        .map(|name| (named(name), binding("claude-sonnet-5", None)))
        .into_iter()
        .collect();

    let admitted = NativeV2Admission
        .admit(submission(graph, nodes))
        .await
        .assert_value();

    for binding in admitted.runtime.nodes().values() {
        let effort = match binding {
            NodeRuntimeBinding::Agent { effort, .. } => Some(effort),
            NodeRuntimeBinding::Request {}
            | NodeRuntimeBinding::Script { .. }
            | NodeRuntimeBinding::Decision { .. }
            | NodeRuntimeBinding::GitDelivery { .. }
            | NodeRuntimeBinding::IssueDelivery { .. }
            | NodeRuntimeBinding::CommentDelivery { .. } => None,
        };
        let effort = effort.assert_value_with("fixture has only agent bindings");
        assert_eq!(*effort, None);
    }
}

#[tokio::test]
async fn rejects_non_full_profile_and_invalid_actual_input() {
    let base = graph(vec![succeed("done")]);
    let mut wrong_profile = base.clone();
    wrong_profile.profile = GraphProfile::SingleWorker;
    assert_eq!(
        NativeV2Admission
            .admit(submission(wrong_profile, BTreeMap::new()))
            .await,
        Err(NativeV2AdmissionError::UnsupportedGraphProfile)
    );

    let mut invalid = submission(base, BTreeMap::new());
    invalid.initial_input = json!({"items":"not-an-array"});
    assert!(matches!(
        NativeV2Admission.admit(invalid).await,
        Err(NativeV2AdmissionError::InitialInput(_))
    ));
}

#[tokio::test]
async fn bounds_attempts_and_rejects_runtime_coverage_errors() {
    for attempts in 1..=MAX_AGENT_VERIFIER_ATTEMPTS + 1 {
        let mut verifier = null_verifier("verify", "verify.work@1");
        *verifier.get_mut("attempts").assert_value() = json!(attempts);
        let verifier_graph = graph(vec![verifier, succeed("done")]);
        let verifier_nodes = BTreeMap::from([(named("verify"), binding("claude-sonnet-5", None))]);
        let admission = NativeV2Admission
            .admit(submission(verifier_graph, verifier_nodes))
            .await;
        if attempts <= MAX_AGENT_VERIFIER_ATTEMPTS {
            admission.assert_value();
        } else {
            assert!(matches!(
                admission,
                Err(NativeV2AdmissionError::Attempts { .. })
            ));
        }
    }

    let mut value = null_step("work", "agent.work@1");
    *value.get_mut("attempts").assert_value() = json!(MAX_AGENT_VERIFIER_ATTEMPTS);
    let attempts_graph = graph(vec![value, succeed("done")]);
    let nodes = BTreeMap::from([(named("work"), binding("claude-sonnet-5", None))]);
    assert!(matches!(
        NativeV2Admission
            .admit(submission(attempts_graph, nodes))
            .await,
        Err(NativeV2AdmissionError::Attempts { .. })
    ));

    let mut delivery = delivery_verifier("deliver", DeliveryMode::PullRequest);
    *delivery.get_mut("attempts").assert_value() = json!(MAX_AGENT_VERIFIER_ATTEMPTS);
    let delivery_graph = graph(vec![delivery, succeed("done")]);
    let delivery_nodes = BTreeMap::from([(named("deliver"), delivery_binding())]);
    assert!(matches!(
        NativeV2Admission
            .admit(submission(delivery_graph, delivery_nodes))
            .await,
        Err(NativeV2AdmissionError::Attempts { .. })
    ));

    let graph = graph(vec![null_step("work", "agent.work@1"), succeed("done")]);
    assert!(matches!(
        NativeV2Admission
            .admit(submission(graph.clone(), BTreeMap::new()))
            .await,
        Err(NativeV2AdmissionError::MissingRuntimeBinding { .. })
    ));
    let nodes = BTreeMap::from([
        (named("work"), binding("claude-sonnet-5", None)),
        (named("ghost"), binding("claude-sonnet-5", None)),
    ]);
    assert!(matches!(
        NativeV2Admission.admit(submission(graph, nodes)).await,
        Err(NativeV2AdmissionError::UnexpectedRuntimeBinding { .. })
    ));
}

#[tokio::test]
async fn enforces_authored_instructions_by_runtime_role() {
    let mut agent = null_step("work", "agent.work@1");
    agent
        .as_object_mut()
        .assert_value_with("step fixture")
        .remove("instructions");
    let missing = graph(vec![agent, succeed("done")]);
    assert_eq!(
        NativeV2Admission
            .admit(submission(
                missing,
                BTreeMap::from([(named("work"), binding("claude-sonnet-5", None))]),
            ))
            .await,
        Err(NativeV2AdmissionError::MissingAgentInstructions {
            node: named("work")
        })
    );

    let mut delivery = delivery_verifier("deliver", DeliveryMode::PullRequest);
    delivery
        .as_object_mut()
        .assert_value_with("delivery fixture")
        .insert("instructions".to_owned(), json!("Open a pull request."));
    let authored_delivery = graph(vec![delivery, succeed("done")]);
    assert_eq!(
        NativeV2Admission
            .admit(submission(
                authored_delivery,
                BTreeMap::from([(named("deliver"), delivery_binding())]),
            ))
            .await,
        Err(NativeV2AdmissionError::DeliveryInstructionsForbidden {
            node: named("deliver")
        })
    );
}

#[tokio::test]
async fn rejects_run_wide_declared_environment_union_over_limit() {
    let graph = graph(vec![
        null_step("first", "agent.first@1"),
        null_step("second", "agent.second@1"),
        succeed("done"),
    ]);
    let nodes = BTreeMap::from([
        (
            named("first"),
            binding_with_environment((0..32).map(|index| format!("ENV_{index}"))),
        ),
        (
            named("second"),
            binding_with_environment((32..65).map(|index| format!("ENV_{index}"))),
        ),
    ]);

    assert_eq!(
        NativeV2Admission.admit(submission(graph, nodes)).await,
        Err(NativeV2AdmissionError::DeclaredEnvironmentTooLarge { found: 65 })
    );
}

#[tokio::test]
async fn rejects_inconsistent_worker_reuse() {
    let graph = graph(vec![
        null_step("first", "agent.shared@1"),
        null_verifier("second", "agent.shared@1"),
        succeed("done"),
    ]);
    let nodes = BTreeMap::from([
        (named("first"), binding("claude-sonnet-5", None)),
        (named("second"), binding("claude-sonnet-5", None)),
    ]);
    assert!(matches!(
        NativeV2Admission.admit(submission(graph, nodes)).await,
        Err(NativeV2AdmissionError::InconsistentWorkerReuse { .. })
    ));
}

#[tokio::test]
async fn admits_bedrock_for_both_harnesses_and_preserves_provider_owned_models() {
    let graph = graph(vec![null_step("work", "agent.work@1"), succeed("done")]);
    let codex_runtime = RunSubmission {
        profile_name: None,
        environment_name: None,
        workspace: None,
        context_sources: Vec::new(),
        environment: None,
        title: RunTitle::new("Opaque Codex model").assert_value(),
        graph: graph.clone(),
        initial_input: json!({"items":[null]}),
        runtime: RuntimePlan::new(
            openengine_cluster_protocol::RuntimeLane::new("codex", (CodexProvider::Bedrock).name())
                .assert_value(),
            run_size("small"),
            BTreeMap::from([(
                named("work"),
                binding("provider/future-model", Some(ReasoningEffort::Max)),
            )]),
        ),
        source: Some(resolved_source()),
        submission_key: IdempotencyKey::new("opaque-codex-model").assert_value(),
    };
    let admitted = NativeV2Admission.admit(codex_runtime).await.assert_value();
    assert_eq!(admitted.runtime.harness.as_str(), "codex");
    assert_eq!(admitted.runtime.provider.as_str(), "bedrock");
    assert!(matches!(
        admitted.runtime.nodes().get(&named("work")),
        Some(NodeRuntimeBinding::Agent { model, effort: Some(ReasoningEffort::Max), .. })
            if model.as_str() == "provider/future-model"
    ));

    let mut claude_runtime = submission(
        graph,
        BTreeMap::from([(
            named("work"),
            binding("claude-haiku-4-5", Some(ReasoningEffort::Low)),
        )]),
    );
    assert_eq!(claude_runtime.runtime.harness.as_str(), "claude");
    claude_runtime.runtime.provider = ClaudeProvider::Bedrock.into();
    let admitted = NativeV2Admission.admit(claude_runtime).await.assert_value();
    assert_eq!(admitted.runtime.harness.as_str(), "claude");
    assert_eq!(admitted.runtime.provider.as_str(), "bedrock");
    assert!(matches!(
        admitted.runtime.nodes().get(&named("work")),
        Some(NodeRuntimeBinding::Agent { model, effort: Some(ReasoningEffort::Low), .. })
            if model.as_str() == "claude-haiku-4-5"
    ));
}

#[tokio::test]
async fn admits_parallel_writers_mixed_parallelism_and_writer_maps() {
    let par = |left, right| {
        graph(vec![
            json!({
                "kind":"par","name":"parallel","state":{"kind":"record","fields":{
                    "items":{"type":{"kind":"array","items":{"kind":"null"}},"required":true}
                }},"branches":[left,right],"promotedStatePaths":[],"join":{"kind":"all"}
            }),
            succeed("done"),
        ])
    };
    let workers = par(
        null_step("left", "agent.left@1"),
        null_step("right", "agent.right@1"),
    );
    let nodes = BTreeMap::from([
        (named("left"), binding("claude-sonnet-5", None)),
        (named("right"), binding("claude-sonnet-5", None)),
    ]);
    assert_concurrent_admission(submission(workers, nodes), DeliveryPolicy::Optional).await;

    let mixed = par(
        null_step("writer", "agent.writer@1"),
        null_verifier("reader", "verify.reader@1"),
    );
    let nodes = BTreeMap::from([
        (named("writer"), binding("claude-sonnet-5", None)),
        (named("reader"), binding("claude-sonnet-5", None)),
    ]);
    assert_concurrent_admission(submission(mixed, nodes), DeliveryPolicy::Optional).await;

    let mapped = graph(vec![
        json!({
            "kind":"map","name":"each","state":{"kind":"record","fields":{
                "items":{"type":{"kind":"array","items":{"kind":"null"}},"required":true}
            }},"body":null_step("mapped", "agent.mapped@1"),
            "over":{"source":"state","path":["items"]},"maxItems":2,"promotedStatePaths":[]
        }),
        succeed("done"),
    ]);
    let nodes = BTreeMap::from([(named("mapped"), binding("claude-sonnet-5", None))]);
    let mut request = submission(mapped, nodes);
    request.initial_input = json!({"items":[null,null]});
    assert_concurrent_admission(request, DeliveryPolicy::Optional).await;
}

async fn assert_concurrent_admission(request: RunSubmission, policy: DeliveryPolicy) {
    NativeV2Admission
        .validate_profile(&request.graph, &request.runtime, policy)
        .await
        .assert_value_with("concurrent reusable profile");
    NativeV2Admission
        .validate_intent(&submission_intent(&request), policy)
        .await
        .assert_value_with("concurrent source-neutral intent");
    let expected_graph = request.graph.root.clone();
    let expected_input = request.initial_input.clone();
    let admitted = NativeV2Admission
        .admit_with_policy(request, policy)
        .await
        .assert_value_with("concurrent submission");
    assert_eq!(admitted.graph.root, expected_graph);
    assert_eq!(admitted.initial_input, expected_input);
}

#[tokio::test]
async fn delegates_remaining_graph_language_errors_to_production_verifier() {
    let graph = graph(vec![
        json!({
            "kind":"loop","name":"never","state":{"kind":"record","fields":{
                "items":{"type":{"kind":"array","items":{"kind":"null"}},"required":true}
            }},"body":null_verifier("verify", "verify.loop@1"),
            "until":{"kind":"all","guards":[
                {"kind":"in","value":{"name":"verify","source":"signal","field":"verdict"},"labels":["accepted"]},
                {"kind":"not","guard":{
                    "kind":"in",
                    "value":{"name":"verify","source":"signal","field":"verdict"},
                    "labels":["accepted"]
                }}
            ]},"maxIterations":2,"promotedStatePaths":[]
        }),
        succeed("done"),
    ]);
    let nodes = BTreeMap::from([(named("verify"), binding("claude-sonnet-5", None))]);
    assert!(matches!(
        NativeV2Admission.admit(submission(graph, nodes)).await,
        Err(NativeV2AdmissionError::GraphVerification(
            VerificationError::Rejected { .. }
        ))
    ));
}

use openengine_cluster_testkit::assertions::{AssertValue};

#[path = "tests/delivery.rs"]
mod delivery;

#[path = "tests/concurrency.rs"]
mod concurrency;

fn submission_intent(request: &RunSubmission) -> RunSubmissionIntent {
    RunSubmissionIntent {
        profile_name: None,
        environment_name: None,
        workspace: None,
        environment: request.environment.clone(),
        title: request.title.clone(),
        graph: request.graph.clone(),
        initial_input: request.initial_input.clone(),
        runtime: request.runtime.clone(),
        branch: None,
        submission_key: request.submission_key.clone(),
    }
}

#[tokio::test]
async fn environment_name_limit_counts_distinct_names_across_nodes_hooks_and_variables() {
    for extra_variable in [false, true] {
        let mut request = submission(
            graph(vec![null_step("work", "agent.work@1"), succeed("done")]),
            BTreeMap::from([(
                named("work"),
                binding_with_environment((0..60).map(|index| format!("ENV_{index}"))),
            )]),
        );
        let mut definition = json!({
            "connections": {"registry": ["PACKAGE_TOKEN", "PACKAGE_URL"]},
            "variables": {"ENV_0": "same name", "PUBLIC_ONE": "one", "PUBLIC_TWO": "two"}
        });
        if extra_variable {
            definition["variables"]["PUBLIC_THREE"] = json!("over limit");
        }
        request.environment = Some(serde_json::from_value(definition).assert_value());
        let expected = if extra_variable {
            Err(NativeV2AdmissionError::DeclaredEnvironmentTooLarge { found: 65 })
        } else {
            Ok(())
        };
        NativeV2Admission
            .validate_profile(&request.graph, &request.runtime, DeliveryPolicy::Optional)
            .await
            .assert_value();
        assert_eq!(
            NativeV2Admission
                .validate_intent(&submission_intent(&request), DeliveryPolicy::Optional)
                .await,
            expected
        );
        assert_eq!(NativeV2Admission.admit(request).await.map(|_| ()), expected);
    }
}

#[tokio::test]
async fn rejects_invalid_caller_declared_model_limits_at_admission() {
    fn test_graph() -> GraphSpec {
        graph(vec![null_step("work", "agent.work@1"), succeed("done")])
    }

    fn with_limits(context_window: Option<u32>, max_tokens: Option<u32>) -> NodeRuntimeBinding {
        let mut binding = binding("claude-sonnet-5", None);
        let NodeRuntimeBinding::Agent {
            context_window: binding_context_window,
            max_tokens: binding_max_tokens,
            ..
        } = &mut binding
        else {
            unreachable!("fixture only builds agent bindings")
        };
        *binding_context_window = context_window;
        *binding_max_tokens = max_tokens;
        binding
    }

    for (field, context_window, max_tokens) in [
        ("contextWindow", Some(0), None),
        ("contextWindow", Some(MAX_MODEL_CONTEXT_WINDOW + 1), None),
        ("maxTokens", None, Some(0)),
        ("maxTokens", None, Some(MAX_MODEL_MAX_TOKENS + 1)),
    ] {
        let error = NativeV2Admission
            .admit(submission(
                test_graph(),
                BTreeMap::from([(named("work"), with_limits(context_window, max_tokens))]),
            ))
            .await
            .unwrap_err();
        assert!(
            matches!(
                &error,
                NativeV2AdmissionError::InvalidRuntimeBinding { node, detail }
                    if node == &named("work")
                        && detail.contains(field)
                        && detail.contains("1..=10000000")
            ),
            "{field}: {error:?}"
        );
    }

    NativeV2Admission
        .admit(submission(
            test_graph(),
            BTreeMap::from([(named("work"), with_limits(Some(1_000_000), Some(32_000)))]),
        ))
        .await
        .assert_value();
}

#[tokio::test]
async fn a_reviewer_keeps_any_declared_output_ceiling() {
    fn review_verifier() -> Value {
        json!({
            "kind":"verifier", "name":"reviewer", "worker":"builtin.agent.reviewer@1",
            "instructions": authored_instructions("builtin.agent.reviewer@1"),
            "input":{"kind":"null"}, "output":{"kind":"null"},
            "inputBindings":[], "writeBindings":[], "timeoutMs":1000, "attempts":1,
            "signals":{"verdict":["accepted","rejected"]},
            "diagnostic":{"kind":"record","fields":{
                "message":{"type":{"kind":"string"},"required":true},
                "criteria":{"type":{"kind":"array","items":{"kind":"record","fields":{
                    "id":{"type":{"kind":"string"},"required":true},
                    "pass":{"type":{"kind":"boolean"},"required":true},
                    "reason":{"type":{"kind":"string"},"required":true}
                }}},"required":false}
            }}
        })
    }

    fn with_max_tokens(max_tokens: u32) -> NodeRuntimeBinding {
        let mut binding = binding("claude-sonnet-5", None);
        let NodeRuntimeBinding::Agent {
            max_tokens: binding_max_tokens,
            ..
        } = &mut binding
        else {
            unreachable!("fixture only builds agent bindings")
        };
        *binding_max_tokens = Some(max_tokens);
        binding
    }

    let nodes = |max_tokens| {
        BTreeMap::from([
            (named("work"), binding("claude-sonnet-5", None)),
            (named("reviewer"), with_max_tokens(max_tokens)),
        ])
    };
    let graph = || {
        graph(vec![
            null_step("work", "agent.work@1"),
            review_verifier(),
            succeed("done"),
        ])
    };

    // Admission never refuses a caller-declared output ceiling, however small: the reviewer
    // reports the outcome it actually got, and the graph decides what that outcome means.
    for declared in [1, 64, 4_864, 32_000] {
        let admitted = NativeV2Admission
            .admit(submission(graph(), nodes(declared)))
            .await
            .assert_value();
        let NodeRuntimeBinding::Agent {
            max_tokens: Some(max_tokens),
            ..
        } = admitted
            .runtime
            .nodes()
            .get(&named("reviewer"))
            .expect("the reviewer keeps its binding")
        else {
            panic!("the reviewer keeps its declared agent limit")
        };
        assert_eq!(*max_tokens, declared);
    }
}

#[path = "tests/comments.rs"]
mod comments;

#[tokio::test]
async fn host_selected_harness_registry_controls_profiles_intents_and_run_admission() {
    use crate::harnesses::{HarnessDescriptor, HarnessRegistration, HarnessRegistry, HarnessSource};
    let mut registry = HarnessRegistry::core();
    registry
        .register(HarnessRegistration {
            cli_version: None,
            descriptor: HarnessDescriptor {
                id: "fixture-contribution",
                label: "Fixture contribution",
                providers: &["private-provider"],
                executable: "must-not-launch",
                source: HarnessSource::Contributed,
            },
            build: |_, _| panic!("pure admission must not construct a harness"),
            access: |_| panic!("pure admission must not resolve provider credentials"),
            normalize_local: |_, _| panic!("pure admission must not inspect local configuration"),
            validate_config: |_| Ok(()),
        })
        .assert_value();
    let mut request = submission(
        graph(vec![null_step("work", "agent.work@1"), succeed("done")]),
        BTreeMap::from([(named("work"), binding("opaque-model", None))]),
    );
    request.runtime.harness =
        openengine_cluster_protocol::HarnessId::new("fixture-contribution").assert_value();
    request.runtime.provider =
        openengine_cluster_protocol::ProviderId::new("private-provider").assert_value();
    let context = NativeV2AdmissionContext::new(&registry, DeliveryPolicy::Optional);
    NativeV2Admission
        .validate_profile_with_context(&request.graph, &request.runtime, context)
        .await
        .assert_value();
    let intent = RunSubmissionIntent::from(&request);
    NativeV2Admission
        .validate_intent_with_context(&intent, context)
        .await
        .assert_value();
    let admitted = NativeV2Admission
        .admit_with_context(request.clone(), context)
        .await
        .assert_value();
    let mut effective_runtime = request.runtime.clone();
    effective_runtime.max_concurrency =
        Some(openengine_cluster_protocol::PositiveInteger::new(64).assert_value());
    assert_eq!(admitted.runtime, effective_runtime);
    assert!(matches!(
        NativeV2Admission.admit(request.clone()).await,
        Err(NativeV2AdmissionError::InvalidRuntime(_))
    ));
    let core = HarnessRegistry::core();
    assert!(matches!(
        NativeV2Admission
            .admit_with_context(
                request,
                NativeV2AdmissionContext::new(&core, DeliveryPolicy::Optional)
            )
            .await,
        Err(NativeV2AdmissionError::InvalidRuntime(_))
    ));
}

#[path = "tests/source_access.rs"]
mod source_access;

#[tokio::test]
async fn scripts_accept_steps_and_verifiers_without_instructions() {
    let script: NodeRuntimeBinding =
        serde_json::from_value(json!({"kind":"script", "command":["python3"]})).assert_value();
    for mut node in [
        null_step("work", "app.work@1"),
        null_verifier("work", "app.work@1"),
    ] {
        node.as_object_mut().assert_value().remove("instructions");
        let request = submission(
            graph(vec![node, succeed("done")]),
            BTreeMap::from([(named("work"), script.clone())]),
        );
        NativeV2Admission
            .validate_profile(&request.graph, &request.runtime, DeliveryPolicy::Optional)
            .await
            .assert_value();
        NativeV2Admission
            .validate_intent(&submission_intent(&request), DeliveryPolicy::Optional)
            .await
            .assert_value();
        NativeV2Admission.admit(request).await.assert_value();
    }
}

#[tokio::test]
async fn scripts_reject_instructions_on_steps_and_verifiers() {
    let script: NodeRuntimeBinding =
        serde_json::from_value(json!({"kind":"script", "command":["python3"]})).assert_value();
    for node in [
        null_step("work", "app.work@1"),
        null_verifier("work", "app.work@1"),
    ] {
        let request = submission(
            graph(vec![node, succeed("done")]),
            BTreeMap::from([(named("work"), script.clone())]),
        );
        assert!(matches!(
            NativeV2Admission
                .validate_profile(&request.graph, &request.runtime, DeliveryPolicy::Optional)
                .await,
            Err(NativeV2AdmissionError::InvalidRuntimeBinding { .. })
        ));
        assert!(matches!(
            NativeV2Admission.admit(request).await,
            Err(NativeV2AdmissionError::InvalidRuntimeBinding { .. })
        ));
    }
}

#[path = "tests/wait.rs"]
mod wait_tests;

#[path = "tests/join_regressions.rs"]
mod join_regressions;

#[path = "tests/loop_limits.rs"]
mod input_loop_limits;

#[path = "tests/requests.rs"]
mod requests;

#[path = "tests/context.rs"]
mod context;
#[path = "tests/networks.rs"]
mod networks_tests;

#[path = "tests/issues.rs"]
mod issues;
