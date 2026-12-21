//! The adapter driving a scripted `agy` through the registry, as a run composes it.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use openengine_cluster_protocol::{PayloadType, WorkerOutcome};
use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::{Value, json};

use crate::active_memory::hooks::{ActiveMemoryHooks, ActiveMemorySource, HookQuery};
use crate::harnesses::{HarnessAdapter, HarnessBuildContext, HarnessHost, HarnessRegistry};
use crate::native_v2_candidate::test_support::{NodeRequestFixture, TestDirectory, environment_name};
use crate::native_v2_capsule::provider_process::LocalHarnessEnvironment;
use crate::native_v2_contract::{NodeInstanceId, NodeRuntimeBinding, RuntimeLane};
use crate::native_v2_runner::test_support::control;
use crate::native_v2_runner::{
    DriverInvocation, LiveOutput, NodeResponseContract, NodeRole, NodeRunnerError, NodeSession,
};

const INSTRUCTIONS: &str = "Exercise the Antigravity adapter.";

fn init() -> Value {
    opened("c-1")
}

fn opened(conversation: &str) -> Value {
    json!({"event":"init","conversation_id":conversation,"init":{}})
}

fn tool(index: u64, state: &str, name: &str) -> Value {
    json!({"event":"step_update","step_update":{"step_index":index,"step_type":"tool",
           "state":state,"tool_name":name,"tool_info":{"parameters":{"CommandLine":"make"}}}})
}

/// Antigravity's report of the `finish` tool, through which a structured answer arrives.
fn finish() -> Value {
    json!({"event":"step_update","step_update":{"step_type":"finish","state":"DONE"}})
}

fn answer(status: &str, response: Value) -> Value {
    json!({"event":"result","result":{"conversation_id":"c-1","status":status,
           "response":"", "structured_output":{"response":response}, "error":"provider said no"}})
}

struct Fixture {
    directory: TestDirectory,
    adapter: HarnessAdapter,
}

impl Fixture {
    /// A local adapter whose executable follows `plan`, one entry per launch.
    fn new(plan: Value, memory: Option<Arc<ActiveMemoryHooks>>) -> Self {
        Self::in_home(plan, memory, true)
    }

    /// `user_home` false gives Antigravity a home of the run's own, as a target does.
    fn in_home(plan: Value, memory: Option<Arc<ActiveMemoryHooks>>, user_home: bool) -> Self {
        let directory = TestDirectory::new("antigravity-adapter");
        for name in ["workspace", "runtime", "user"] {
            std::fs::create_dir_all(directory.child(name)).assert_value();
        }
        std::fs::write(directory.child("workspace/plan.json"), plan.to_string()).assert_value();
        let executable = directory.write_executable(
            "agy",
            &openengine_cluster_testkit::fixture::python3_script(include_str!("tests/agy.py")),
        );
        let adapter = HarnessRegistry::core()
            .configure(HarnessBuildContext {
                lane: RuntimeLane::new("antigravity", "google").assert_value(),
                workspace: directory.child("workspace"),
                runtime_home: directory.child("runtime"),
                executable,
                prefix_arguments: Vec::new(),
                search_path: "/usr/bin:/bin".to_owned(),
                base_environment: BTreeMap::new(),
                host: HarnessHost::Local {
                    home: user_home.then(|| directory.child("user")),
                    environment: LocalHarnessEnvironment::new(BTreeMap::from([(
                        "GEMINI_API_KEY".to_owned(),
                        "ambient".to_owned(),
                    )])),
                },
            })
            .assert_value()
            .build(memory)
            .assert_value();
        Self { directory, adapter }
    }

    async fn session(&self) -> Arc<dyn NodeSession> {
        let prototype = invocation(Arc::new(Unopened), 1, &[]);
        self.adapter
            .sessions
            .open(&prototype.node, &prototype.environment)
            .await
            .assert_value()
    }

    async fn run(
        &self,
        invocation: DriverInvocation,
    ) -> (Result<WorkerOutcome, NodeRunnerError>, Vec<LiveOutput>) {
        let (_cancel, control, mut durable) = control();
        let drain = tokio::spawn(async move {
            let mut seen = Vec::new();
            while let Ok(output) = durable.recv_output().await {
                seen.push(output);
            }
            seen
        });
        let outcome = tokio::time::timeout(
            Duration::from_secs(60),
            self.adapter.driver.run(invocation, control),
        )
        .await
        .assert_value_with("a scripted Antigravity turn must finish");
        (outcome, drain.await.assert_value())
    }

    fn launches(&self) -> Vec<Value> {
        self.directory
            .read("workspace/launches.jsonl")
            .lines()
            .map(|line| serde_json::from_str(line).assert_value())
            .collect()
    }

    fn user_settings(&self, settings: &str) {
        let directory = self.directory.child("user/.gemini/antigravity-cli");
        std::fs::create_dir_all(&directory).assert_value();
        std::fs::write(directory.join("settings.json"), settings).assert_value();
    }
}

fn invocation(
    session: Arc<dyn NodeSession>,
    execution: u64,
    declared: &[(&str, &str)],
) -> DriverInvocation {
    let names: Vec<_> = declared.iter().map(|(name, _)| *name).collect();
    let connections = if names.is_empty() {
        json!({})
    } else {
        json!({"google": names})
    };
    let binding: NodeRuntimeBinding = serde_json::from_value(json!({
        "kind":"agent", "model":"provider-model", "effort":"high",
        "sessionScope":"node_instance", "connections":connections,
    }))
    .assert_value();
    let request = NodeRequestFixture {
        run_id: "run-antigravity",
        node: "worker",
        node_instance: 1,
        execution,
        worker: "agent.worker@1",
        instructions: INSTRUCTIONS,
        input: Value::Null,
        binding,
        environment: declared
            .iter()
            .map(|(name, value)| (environment_name(name), (*value).to_owned()))
            .collect(),
    }
    .into_request();
    DriverInvocation {
        file_roots: Vec::new(),
        dispatch: Default::default(),
        host_context: None,
        node: request.invocation,
        role: NodeRole::Worker,
        response: NodeResponseContract::Worker {
            output: PayloadType::Null,
        },
        environment: request.environment,
        session,
        provider_session_slot: NodeInstanceId::new(1).assert_value(),
        provider_home_slot: NodeInstanceId::new(1).assert_value(),
        auxiliary: false,
    }
}

fn has(launch: &Value, argument: &str) -> bool {
    launch["argv"]
        .as_array()
        .assert_value()
        .iter()
        .any(|value| value == argument)
}

fn after<'a>(launch: &'a Value, argument: &str) -> &'a Value {
    let argv = launch["argv"].as_array().assert_value();
    let at = argv.iter().position(|value| value == argument);
    &argv[at.assert_value_with(argument) + 1]
}

#[tokio::test]
async fn a_rejected_answer_is_corrected_in_the_conversation_the_first_turn_opened() {
    let fixture = Fixture::new(
        json!([
            {"turns": [[init(), finish(), answer("SUCCESS", json!("not null"))]],
             "env": ["HOME", "GEMINI_API_KEY"]},
            {"turns": [[init(), finish(), answer("SUCCESS", Value::Null)]]},
        ]),
        None,
    );
    let session = fixture.session().await;
    let (outcome, seen) = fixture.run(invocation(session.clone(), 1, &[])).await;
    assert!(
        matches!(outcome, Ok(WorkerOutcome::Verified { .. })),
        "{outcome:?}"
    );
    assert!(
        seen.iter()
            .any(|output| output.text.contains("requesting correction"))
    );

    let launches = fixture.launches();
    let [first, correction] = launches.as_slice() else {
        panic!("one launch per turn: {launches:?}");
    };
    assert_eq!(after(first, "--input-format"), "stream-json");
    assert_eq!(after(first, "--output-format"), "stream-json");
    assert_eq!(after(first, "--model"), "provider-model");
    assert_eq!(after(first, "--effort"), "high");
    let schema: Value =
        serde_json::from_str(after(first, "--json-schema").as_str().assert_value()).assert_value();
    assert_eq!(schema["properties"]["response"]["type"], "null");
    // The user has saved no policy and the node names none, so the turn may do everything.
    assert!(has(first, "--dangerously-skip-permissions"));
    // Without a declared key Antigravity runs as its user set it up.
    assert!(!has(first, "--settings") && !has(first, "--conversation"));
    assert_eq!(
        first["env"]["HOME"],
        fixture.directory.child("user").to_str().assert_value()
    );
    assert_eq!(first["env"]["GEMINI_API_KEY"], "ambient");
    let prompt = first["stdin"][0]["message"]["content"]
        .as_str()
        .assert_value();
    assert_eq!(first["stdin"][0]["event"], "user");
    assert!(prompt.contains(INSTRUCTIONS));
    assert_eq!(first["closed"], true);
    assert_eq!(after(correction, "--conversation"), "c-1");

    // A later visit of the node instance continues the same conversation.
    std::fs::write(
        fixture.directory.child("workspace/plan.json"),
        json!([{}, {}, {"turns": [[init(), finish(), answer("SUCCESS", Value::Null)]]}])
            .to_string(),
    )
    .assert_value();
    let (outcome, _) = fixture.run(invocation(session, 2, &[])).await;
    assert!(outcome.is_ok(), "{outcome:?}");
    assert_eq!(after(&fixture.launches()[2], "--conversation"), "c-1");
}

#[tokio::test]
async fn a_changed_conversation_fails_the_node_instead_of_splitting_its_session() {
    let fixture = Fixture::new(
        json!([
            {"turns": [[init(), finish(), answer("SUCCESS", json!("not null"))]]},
            {"turns": [[opened("c-2"), finish(), answer("SUCCESS", Value::Null)]]},
        ]),
        None,
    );
    let (outcome, _) = fixture
        .run(invocation(fixture.session().await, 1, &[]))
        .await;
    let Err(NodeRunnerError::ProviderFailure(
        crate::native_v2_runner::RetryHint::Permanent,
        detail,
    )) = outcome
    else {
        panic!("expected the conversation check to fail, got {outcome:?}");
    };
    assert!(detail.contains("conversation"), "{detail}");
    assert_eq!(fixture.launches().len(), 2);
}

#[tokio::test]
async fn a_nodes_native_arguments_are_its_policy_and_join_the_runtimes_session_settings() {
    let fixture = Fixture::new(
        json!([{"turns": [[init(), finish(), answer("SUCCESS", Value::Null)]],
                "env": ["GEMINI_API_KEY", "AGY_CLI_DISABLE_AUTO_UPDATE"]}]),
        None,
    );
    let mut invocation = invocation(
        fixture.session().await,
        1,
        &[("GEMINI_API_KEY", "declared")],
    );
    let NodeRuntimeBinding::Agent { harness_config, .. } = &mut invocation.node.binding else {
        panic!("the fixture binds an agent");
    };
    // Antigravity would read this single-dash spelling as a second `--settings`.
    *harness_config = Some(
        serde_json::from_value(json!({"args": [r#"-settings={"agentMode":"plan"}"#, "-sandbox"]}))
            .assert_value(),
    );
    let (outcome, _) = fixture.run(invocation).await;
    assert!(outcome.is_ok(), "{outcome:?}");
    let launch = &fixture.launches()[0];
    let argv = launch["argv"].as_array().assert_value();
    assert_eq!(
        argv[0],
        r#"--settings={"agentMode":"plan","modelProvider":"gemini"}"#
    );
    assert_eq!(argv[1], "--sandbox");
    assert_eq!(
        argv.iter()
            .filter(|value| value.as_str().assert_value().contains("settings"))
            .count(),
        1
    );
    assert!(!has(launch, "--dangerously-skip-permissions"));
    assert_eq!(launch["env"]["GEMINI_API_KEY"], "declared");
    assert_eq!(launch["env"]["AGY_CLI_DISABLE_AUTO_UPDATE"], "true");
    // The API selection is the session's alone: nothing is saved for the user.
    assert!(!fixture.directory.child("user/.gemini").exists());
}

#[tokio::test]
async fn the_users_own_policy_keeps_the_permission_grant_out() {
    for (settings, notice) in [(r#"{"toolPermission":"strict"}"#, false), ("{", true)] {
        let fixture = Fixture::new(
            json!([{"turns": [[init(), finish(), answer("SUCCESS", Value::Null)]]}]),
            None,
        );
        fixture.user_settings(settings);
        let (outcome, seen) = fixture
            .run(invocation(fixture.session().await, 1, &[]))
            .await;
        assert!(outcome.is_ok(), "{outcome:?}");
        assert!(!has(
            &fixture.launches()[0],
            "--dangerously-skip-permissions"
        ));
        let reported = seen.iter().any(|output| {
            output
                .text
                .contains("Could not inspect Antigravity permission settings")
        });
        assert_eq!(reported, notice, "{settings}: {seen:?}");
    }
}

#[tokio::test]
async fn a_turn_that_ends_at_a_denied_call_fails_the_node_without_another_attempt() {
    // The structured output is an earlier turn's, as Antigravity repeats it.
    let mut denied = answer("SUCCESS", Value::Null);
    denied["result"]["denied_actions"] = json!([{"action":"command","display_name":"Bash"}]);
    let fixture = Fixture::new(
        json!([{"turns": [[init(), tool(2, "DONE", "run_command"), denied]]}]),
        None,
    );
    fixture.user_settings(r#"{"toolPermission":"strict"}"#);
    let (outcome, _) = fixture
        .run(invocation(fixture.session().await, 1, &[]))
        .await;
    let Err(NodeRunnerError::DriverDetail(detail)) = outcome else {
        panic!("expected the denial to fail the node, got {outcome:?}");
    };
    assert!(detail.contains("Antigravity denied Bash"), "{detail}");
    assert_eq!(fixture.launches().len(), 1);
}

struct Lesson;

impl ActiveMemorySource for Lesson {
    fn tool_context(&self, query: &HookQuery) -> String {
        assert_eq!(query.tool_input["CommandLine"], "make");
        format!("<lesson>after {}</lesson>", query.tool_name)
    }
    fn graph_context(&self, _: &str, _: &str) -> String {
        String::new()
    }
}

#[tokio::test]
async fn the_lessons_of_a_turn_start_one_further_turn_whose_result_is_the_answer() {
    let taken =
        json!({"event":"step_update","step_update":{"step_type":"user_input","state":"DONE"}});
    let fixture = Fixture::new(
        json!([{"turns": [
            [
                init(),
                tool(2, "ACTIVE", "run_command"),
                tool(2, "DONE", "run_command"),
                tool(4, "DONE", "view_file"),
                finish(), answer("SUCCESS", json!("before the lessons")),
            ],
            [taken, finish(), answer("SUCCESS", Value::Null)],
        ]}]),
        Some(Arc::new(
            ActiveMemoryHooks::new(Arc::new(Lesson)).assert_value(),
        )),
    );
    let (outcome, seen) = fixture
        .run(invocation(fixture.session().await, 1, &[]))
        .await;
    // The first turn's answer does not fit the contract: only the later turn's can be accepted.
    assert!(
        matches!(outcome, Ok(WorkerOutcome::Verified { .. })),
        "{outcome:?}"
    );
    let launches = fixture.launches();
    assert_eq!(
        launches.len(),
        1,
        "the message joins the running process: {launches:?}"
    );
    // Antigravity takes a message only when the turn has ended, so its lessons share one.
    assert_eq!(
        launches[0]["stdin"].as_array().assert_value()[1..],
        [json!({"event":"user","message":{"content":
            "<lesson>after run_command</lesson>\n\n<lesson>after view_file</lesson>"}})]
    );
    assert_eq!(launches[0]["closed"], true);
    assert!(seen.iter().any(|output| {
        output
            .text
            .starts_with("Antigravity tool call: run_command")
    }));
    // The user's own Antigravity configuration takes no hook.
    assert!(!fixture.directory.child("user/.gemini").exists());
}

#[tokio::test]
async fn a_home_of_the_runs_own_takes_the_hook_that_feeds_each_model_call() {
    let taken =
        json!({"event":"step_update","step_update":{"step_type":"user_input","state":"DONE"}});
    let fixture = Fixture::in_home(
        json!([{"turns": [
            [init(), tool(2, "ACTIVE", "run_command"), finish(), answer("SUCCESS", Value::Null)],
            [taken, finish(), answer("SUCCESS", Value::Null)],
        ], "env": ["HOME"], "home": [".gemini/config/hooks.json", "active-memory-capability.json"]}]),
        Some(Arc::new(
            ActiveMemoryHooks::new(Arc::new(Lesson)).assert_value(),
        )),
        false,
    );
    let (outcome, _) = fixture
        .run(invocation(fixture.session().await, 1, &[]))
        .await;
    assert!(outcome.is_ok(), "{outcome:?}");
    let launch = &fixture.launches()[0];
    let home = std::path::Path::new(launch["env"]["HOME"].as_str().assert_value());
    assert!(home.starts_with(fixture.directory.child("runtime")));
    let hooks: Value = serde_json::from_str(
        launch["home"][".gemini/config/hooks.json"]
            .as_str()
            .assert_value(),
    )
    .assert_value();
    let command = hooks["zeroshot"]["PreInvocation"][0]["command"]
        .as_str()
        .assert_value();
    assert!(command.contains("__active-memory-hook"), "{command}");
    let capability = home.join("active-memory-capability.json");
    assert!(
        command.contains(capability.to_str().assert_value()),
        "{command}"
    );
    assert!(launch["home"]["active-memory-capability.json"].is_string());
    // This Antigravity runs no hook: what no model call took arrives when the turn has ended.
    assert_eq!(
        launch["stdin"].as_array().assert_value()[1..],
        [json!({"event":"user","message":{"content":"<lesson>after run_command</lesson>"}})]
    );
}

#[tokio::test]
async fn a_failed_turn_reports_antigravitys_error_and_its_own_classification() {
    let quota = r#"AGY_ERROR: {"status":"RESOURCE_EXHAUSTED","error_code":429,"retryable":false}"#;
    let fixture = Fixture::new(
        json!([{"turns": [[init(), answer("ERROR", Value::Null)]],
                "stderr": format!("error: provider said no\n{quota}\n"), "exit": 3}]),
        None,
    );
    let (outcome, _) = fixture
        .run(invocation(fixture.session().await, 1, &[]))
        .await;
    let Err(NodeRunnerError::QuotaExhausted(detail)) = outcome else {
        panic!("expected the provider's quota rejection, got {outcome:?}");
    };
    assert!(detail.contains("provider said no"), "{detail}");
}

#[tokio::test]
async fn a_process_that_ends_without_a_result_fails_the_turn_instead_of_holding_it() {
    // Antigravity was stopped or crashed: no result will ever close the turn's stdin.
    let fixture = Fixture::new(
        json!([{"turns": [[init()]], "crash": true, "exit": 3}]),
        None,
    );
    let (outcome, _) = fixture
        .run(invocation(fixture.session().await, 1, &[]))
        .await;
    let Err(NodeRunnerError::DriverDetail(detail)) = outcome else {
        panic!("expected a provider failure, got {outcome:?}");
    };
    assert!(detail.contains("status 3"), "{detail}");
}

#[tokio::test]
async fn a_prompt_antigravity_would_cut_fails_the_node_before_it_starts() {
    let fixture = Fixture::new(json!([]), None);
    let mut invocation = invocation(fixture.session().await, 1, &[]);
    invocation.node.instructions = Some(
        openengine_cluster_protocol::NodeInstructions::new("x".repeat(200_000)).assert_value(),
    );
    let (outcome, _) = fixture.run(invocation).await;
    let Err(NodeRunnerError::DriverDetail(detail)) = outcome else {
        panic!("expected the prompt to be refused, got {outcome:?}");
    };
    assert!(
        detail.contains("keeps only the first 191985 bytes"),
        "{detail}"
    );
    assert!(!fixture.directory.child("workspace/launches.jsonl").exists());
}

struct Unopened;

#[async_trait::async_trait]
impl NodeSession for Unopened {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    async fn is_live(&self) -> bool {
        true
    }
    async fn close(&self) {}
}

#[cfg(target_os = "linux")]
#[test]
fn root_hook_files_belong_to_the_home_owner_and_never_follow_a_link() {
    use std::os::unix::fs::MetadataExt;
    let root = tempfile::tempdir().assert_value();
    let home = root.path().join("home");
    std::fs::create_dir(&home).assert_value();
    // The same test runs as root in the hosted boundary lane.
    // SAFETY: geteuid only reads the calling process's effective identity.
    if unsafe { libc::geteuid() } == 0 {
        std::os::unix::fs::chown(&home, Some(65_534), Some(65_534)).assert_value();
    }
    let capability = home.join("active-memory-capability.json");
    super::install_hook(&home, &capability).assert_value();
    let owner = std::fs::metadata(&home).assert_value();
    for path in [".gemini", ".gemini/config", ".gemini/config/hooks.json"] {
        let metadata = std::fs::symlink_metadata(home.join(path)).assert_value();
        assert_eq!(
            (metadata.uid(), metadata.gid()),
            (owner.uid(), owner.gid()),
            "{path}"
        );
    }
    // A link the agent left in place of the configuration directory is refused.
    std::fs::remove_dir_all(home.join(".gemini/config")).assert_value();
    std::os::unix::fs::symlink(root.path(), home.join(".gemini/config")).assert_value();
    assert!(super::install_hook(&home, &capability).is_err());
    assert!(!root.path().join("hooks.json").exists());
}

#[tokio::test]
async fn retryable_resource_exhaustion_resumes_the_exact_conversation() {
    let fixture = Fixture::new(
        json!([
            {"turns": [[init(), answer("ERROR", Value::Null)]],
             "stderr": "AGY_ERROR: {\"status\":\"RESOURCE_EXHAUSTED\",\"retryable\":true}\n", "exit": 3},
            {"turns": [[init(), finish(), answer("SUCCESS", Value::Null)]]}
        ]),
        None,
    );
    let (outcome, _) = fixture
        .run(invocation(fixture.session().await, 1, &[]))
        .await;
    assert!(outcome.is_ok(), "{outcome:?}");
    let launches = fixture.launches();
    assert_eq!(launches.len(), 2);
    assert_eq!(after(&launches[1], "--conversation"), "c-1");
    assert_eq!(launches[1]["stdin"][0]["message"]["content"], "Continue");
}
