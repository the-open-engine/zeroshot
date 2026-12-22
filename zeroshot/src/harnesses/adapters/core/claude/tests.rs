#![cfg(unix)]

use openengine_cluster_testkit::fixture::run_size;
#[path = "tests/backpressure.rs"]
mod backpressure;
#[path = "tests/command.rs"]
mod command;
#[path = "tests/correction.rs"]
mod correction;
#[path = "tests/environment.rs"]
mod environment;
#[path = "tests/final_result.rs"]
mod final_result;
#[path = "tests/limits.rs"]
mod limits;
#[path = "tests/local_identity.rs"]
mod local_identity;
#[path = "tests/mixed_usage.rs"]
mod mixed_usage;
#[path = "tests/permission_denials.rs"]
mod permission_denials;
#[path = "tests/permission_inspection.rs"]
mod permission_inspection;
#[path = "tests/redaction.rs"]
mod redaction;
#[path = "tests/steering.rs"]
mod steering;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use openengine_cluster_protocol::{
    EnumLabel, FieldName, GraphSpec, IdempotencyKey, NodeName, RunTitle, WorkerOutcome,
};
use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::{json, Value};

use super::command::{
    ANTHROPIC_KEY, AWS_BEARER_TOKEN_BEDROCK, AWS_REGION, OPENROUTER_BASE_URL, OPENROUTER_KEY,
};
use super::{ClaudeAdapter, ClaudeAdapterConfig, ClaudeAdapterConfigError, ClaudeProcessEnvironment};
use crate::execution::{SessionScope, process::HostedProcessPool};
use crate::native_v2_capsule::provider_process::LocalHarnessEnvironment;
use crate::native_v2_candidate::test_support::{
    NodeRequestFixture, TestDirectory, admit, environment_name, full_graph, success_node,
};
use crate::native_v2_contract::{
    ClaudeProvider, DeclaredConnections, DeclaredEnvironment, NodeRuntimeBinding, RunSubmission,
    RuntimePlan, TokenUsageDelta,
};
use crate::native_v2_runner::{
    AttachReceiveError, NativeNodeRunner, NodeRunRequest, NodeRunner, NodeRunnerError,
    ResolvedEnvironment,
};
use crate::worker_catalog::{self, ReasoningEffort};

/// The text of a prompt a fake Claude captured. Like the real CLI with stream-json input, a
/// fake reads its prompt as the first line on stdin, which stays open while the turn runs.
fn prompt_text(captured: &str) -> String {
    let record: Value =
        serde_json::from_str(captured.lines().next().unwrap_or_default()).assert_value();
    assert_eq!(record["type"], "user");
    assert_eq!(record["message"]["role"], "user");
    record["message"]["content"][0]["text"]
        .as_str()
        .assert_value()
        .to_owned()
}

fn assert_tool_delivery(prompt: &str) {
    assert!(prompt.contains(concat!(
        "Submit the final answer exactly once using the session-provided ",
        "StructuredOutput tool."
    )));
    assert!(prompt.contains("Do not also write the final answer as a text message."));
    for conflict in [
        "Return only JSON",
        "Return a corrected provider response only",
        "Start the reply with the opening brace",
        "The reply began with text",
    ] {
        assert!(!prompt.contains(conflict), "{conflict}");
    }
}

fn adapter_configuration(
    provider: ClaudeProvider,
    executable: &str,
    native_environment: BTreeMap<String, String>,
) -> ClaudeAdapterConfig {
    ClaudeAdapterConfig {
        provider,
        executable: executable.to_owned(),
        prefix_arguments: Vec::new(),
        workspace: PathBuf::from("/workspace"),
        runtime_home: PathBuf::from("/runtime"),
        local_user_home: Some(PathBuf::from("/user")),
        native_environment: LocalHarnessEnvironment::new(native_environment),
        base_environment: ClaudeProcessEnvironment::new(BTreeMap::from([
            ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
            ("TERM".to_owned(), "dumb".to_owned()),
        ]))
        .assert_value(),
        process_pool: HostedProcessPool::new(10_002, 10_002, 20_000).assert_value(),
    }
}

#[test]
fn coverage_contract_claude_configuration_redacts_values_and_rejects_invalid_launch_inputs() {
    let environment = ClaudeProcessEnvironment::new(BTreeMap::from([(
        "PATH".to_owned(),
        "secret-search-path".to_owned(),
    )]))
    .assert_value();
    let debug = format!("{environment:?}");
    assert!(debug.contains("PATH"));
    assert!(!debug.contains("secret-search-path"));
    assert!(matches!(
        ClaudeProcessEnvironment::new(BTreeMap::from([(
            "SECRET".to_owned(),
            "value".to_owned(),
        )])),
        Err(crate::native_v2_capsule::ProcessEnvironmentError::NonMinimalEnvironment(name)) if name == "SECRET"
    ));
    assert!(matches!(
        ClaudeProcessEnvironment::new(BTreeMap::from([(
            "PATH".to_owned(),
            "bad\0value".to_owned(),
        )])),
        Err(crate::native_v2_capsule::ProcessEnvironmentError::InvalidEnvironment)
    ));
    assert!(matches!(
        ClaudeAdapter::new_local(adapter_configuration(
            ClaudeProvider::Anthropic,
            "",
            BTreeMap::new(),
        )),
        Err(ClaudeAdapterConfigError::EmptyExecutable)
    ));
}

#[test]
fn coverage_contract_claude_local_configuration_preserves_only_provider_compatible_selectors() {
    let native = BTreeMap::from([
        ("ANTHROPIC_API_KEY".to_owned(), "ambient-key".to_owned()),
        ("CLAUDE_CODE_USE_BEDROCK".to_owned(), "selector".to_owned()),
        ("CLAUDE_CODE_USE_FOUNDRY".to_owned(), "1".to_owned()),
        (
            "ANTHROPIC_FOUNDRY_API_KEY".to_owned(),
            "ambient-foundry-key".to_owned(),
        ),
        (
            "ANTHROPIC_FOUNDRY_RESOURCE".to_owned(),
            "ambient-resource".to_owned(),
        ),
        (
            "ANTHROPIC_BASE_URL".to_owned(),
            "https://native.invalid".to_owned(),
        ),
        ("HTTPS_PROXY".to_owned(), "https://proxy.invalid".to_owned()),
    ]);
    let anthropic = ClaudeAdapter::new_local(adapter_configuration(
        ClaudeProvider::Anthropic,
        "claude",
        native.clone(),
    ))
    .assert_value();
    assert_eq!(
        anthropic.local_environment.get("ANTHROPIC_API_KEY"),
        Some(&"ambient-key".to_owned())
    );
    assert!(
        anthropic
            .local_environment
            .contains_key("CLAUDE_CODE_USE_BEDROCK")
    );
    for name in [
        "CLAUDE_CODE_USE_FOUNDRY",
        "ANTHROPIC_FOUNDRY_API_KEY",
        "ANTHROPIC_FOUNDRY_RESOURCE",
    ] {
        assert!(anthropic.local_environment.contains_key(name), "{name}");
    }

    let foundry = ClaudeAdapter::new_local(adapter_configuration(
        ClaudeProvider::Foundry,
        "claude",
        native.clone(),
    ))
    .assert_value();
    assert!(
        !foundry
            .local_environment
            .keys()
            .any(|name| name.starts_with("ANTHROPIC_FOUNDRY_")
                || name.starts_with("CLAUDE_CODE_USE_")
                || name == "ANTHROPIC_API_KEY")
    );

    let openrouter = ClaudeAdapter::new_local(adapter_configuration(
        ClaudeProvider::OpenRouter,
        "claude",
        native,
    ))
    .assert_value();
    assert!(
        !openrouter
            .local_environment
            .contains_key("ANTHROPIC_API_KEY")
    );
    assert!(
        !openrouter
            .local_environment
            .contains_key("CLAUDE_CODE_USE_BEDROCK")
    );
    assert!(
        openrouter
            .local_environment
            .contains_key("ANTHROPIC_BASE_URL")
    );
    assert!(openrouter.local_environment.contains_key("HTTPS_PROXY"));

    let hosted = ClaudeAdapter::new(adapter_configuration(
        ClaudeProvider::Anthropic,
        "claude",
        BTreeMap::from([("ANTHROPIC_API_KEY".to_owned(), "secret".to_owned())]),
    ))
    .assert_value();
    assert!(hosted.local_environment.is_empty());
    assert!(hosted.local_user_home.is_none());
}

#[test]
fn coverage_contract_claude_declared_auth_wins_and_reserved_or_invalid_paths_fail_closed() {
    let adapter = ClaudeAdapter::new_local(adapter_configuration(
        ClaudeProvider::Anthropic,
        "claude",
        BTreeMap::from([("ANTHROPIC_API_KEY".to_owned(), "ambient".to_owned())]),
    ))
    .assert_value();
    let declared = agent_binding(
        "claude-provider-model",
        None,
        SessionScope::Execution,
        &["ANTHROPIC_API_KEY"],
    );
    let resolved = ResolvedEnvironment::exact(
        &declared,
        BTreeMap::from([(environment_name("ANTHROPIC_API_KEY"), "declared".to_owned())]),
    )
    .assert_value();
    let environment = adapter
        .process_environment(&resolved, Path::new("/runtime"))
        .assert_value();
    assert_eq!(
        environment.get("ANTHROPIC_API_KEY").map(String::as_str),
        Some("declared")
    );
    assert!(
        adapter
            .process_environment(&resolved, Path::new(""))
            .is_err()
    );

    let reserved = agent_binding(
        "claude-provider-model",
        None,
        SessionScope::Execution,
        &["HOME"],
    );
    let reserved = ResolvedEnvironment::exact(
        &reserved,
        BTreeMap::from([(environment_name("HOME"), "declared-home".to_owned())]),
    )
    .assert_value();
    let error = adapter
        .process_environment(&reserved, Path::new("/runtime"))
        .err()
        .assert_value();
    assert!(error.to_string().contains("reserved process configuration"));
}

fn agent_binding(
    model: &str,
    effort: Option<ReasoningEffort>,
    scope: SessionScope,
    environment: &[&str],
) -> NodeRuntimeBinding {
    let connections = if environment.is_empty() {
        DeclaredConnections::empty()
    } else {
        DeclaredConnections::single(
            "provider",
            DeclaredEnvironment::new(environment.iter().map(|name| environment_name(name)))
                .assert_value(),
        )
        .assert_value()
    };
    NodeRuntimeBinding::Agent {
        lane: None,
        model: worker_catalog::ModelId::new(model).assert_value(),
        effort,
        harness_config: None,
        mcp: Default::default(),
        context_window: None,
        max_tokens: None,
        session_scope: scope,
        connections,
    }
}

fn graph(verifier: bool) -> GraphSpec {
    let executable = if verifier {
        json!({
            "kind":"verifier", "name":"agent", "worker":"agent.claude@1",
            "instructions":"Exercise the Claude adapter.",
            "input":{"kind":"null"}, "output":{"kind":"null"},
            "inputBindings":[], "writeBindings":[], "timeoutMs":60000, "attempts":1,
            "signals":{"verdict":["accepted","rejected"]}, "diagnostic":{"kind":"null"}
        })
    } else {
        json!({
            "kind":"step", "name":"agent", "worker":"agent.claude@1",
            "instructions":"Exercise the Claude adapter.",
            "input":{"kind":"null"}, "output":{"kind":"string"},
            "inputBindings":[], "writeBindings":[], "timeoutMs":60000, "attempts":1
        })
    };
    full_graph(vec![executable, success_node()])
}

async fn runner(
    workspace: &TestDirectory,
    provider: ClaudeProvider,
    binding: NodeRuntimeBinding,
    verifier: bool,
) -> NativeNodeRunner {
    runner_with_command(
        workspace,
        TestRunnerConfig {
            provider,
            binding,
            graph: graph(verifier),
            command: TestProviderCommand {
                executable: "/bin/sh".to_owned(),
                prefix_arguments: vec![
                    workspace
                        .path()
                        .join("fake-claude.sh")
                        .to_string_lossy()
                        .into_owned(),
                ],
                base_environment: BTreeMap::new(),
            },
        },
    )
    .await
}

struct TestProviderCommand {
    executable: String,
    prefix_arguments: Vec<String>,
    base_environment: BTreeMap<String, String>,
}

struct TestRunnerConfig {
    provider: ClaudeProvider,
    binding: NodeRuntimeBinding,
    graph: GraphSpec,
    command: TestProviderCommand,
}

async fn admitted_claude(
    provider: ClaudeProvider,
    binding: NodeRuntimeBinding,
    verifier: bool,
) -> crate::native_v2_contract::AdmittedRun {
    admitted_claude_graph(provider, binding, graph(verifier)).await
}

async fn admitted_claude_graph(
    provider: ClaudeProvider,
    binding: NodeRuntimeBinding,
    graph: GraphSpec,
) -> crate::native_v2_contract::AdmittedRun {
    let runtime = RuntimePlan::new(
        openengine_cluster_protocol::RuntimeLane::new("claude", (provider).name()).assert_value(),
        run_size("medium"),
        BTreeMap::from([(NodeName::new("agent").assert_value(), binding)]),
    );
    admit(RunSubmission {
        profile_name: None,
        environment_name: None,
        workspace: None,
        context_sources: Vec::new(),
        environment: None,
        title: RunTitle::new("Claude adapter test").assert_value(),
        graph,
        initial_input: Value::Null,
        runtime,
        source: serde_json::from_value(json!({
            "repository": "open-engine/zeroshot",
            "branch": "main",
            "revision": "0123456789abcdef0123456789abcdef01234567"
        }))
        .assert_value(),
        submission_key: IdempotencyKey::new("claude-test").assert_value(),
    })
    .await
}

async fn runner_with_command(
    workspace: &TestDirectory,
    configuration: TestRunnerConfig,
) -> NativeNodeRunner {
    let TestRunnerConfig {
        provider,
        binding,
        graph,
        command,
    } = configuration;
    let admitted = admitted_claude_graph(provider, binding, graph).await;
    let mut base_environment = BTreeMap::from([
        (
            "HOME".to_owned(),
            workspace.path().to_string_lossy().into_owned(),
        ),
        ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
    ]);
    base_environment.extend(command.base_environment);
    let base_environment = ClaudeProcessEnvironment::new(base_environment).assert_value();
    let adapter = Arc::new(
        ClaudeAdapter::new_for_test(ClaudeAdapterConfig {
            provider,
            executable: command.executable,
            prefix_arguments: command.prefix_arguments,
            workspace: workspace.path().to_owned(),
            runtime_home: workspace.path().to_owned(),
            local_user_home: None,
            native_environment: Default::default(),
            base_environment,
            process_pool: HostedProcessPool::new(10_002, 10_002, 20_000).assert_value(),
        })
        .assert_value(),
    );
    NativeNodeRunner::new(&admitted, adapter.clone(), adapter).assert_value()
}

fn request(binding: NodeRuntimeBinding, execution: u64, values: &[(&str, &str)]) -> NodeRunRequest {
    let environment = values
        .iter()
        .map(|(name, value)| (environment_name(name), (*value).to_owned()))
        .collect::<BTreeMap<_, _>>();
    NodeRequestFixture {
        run_id: "claude-run",
        node: "agent",
        node_instance: 1,
        execution,
        worker: "agent.claude@1",
        instructions: "Exercise the Claude adapter.",
        input: Value::String("perform the node task".to_owned()),
        binding,
        environment,
    }
    .into_request()
}

async fn anthropic_runner(
    workspace: &TestDirectory,
    model: &str,
    effort: Option<ReasoningEffort>,
    scope: SessionScope,
) -> (NativeNodeRunner, NodeRuntimeBinding) {
    let binding = agent_binding(model, effort, scope, &[ANTHROPIC_KEY]);
    let runtime = runner(workspace, ClaudeProvider::Anthropic, binding.clone(), false).await;
    (runtime, binding)
}

async fn start_anthropic(
    workspace: &TestDirectory,
    model: &str,
    effort: Option<ReasoningEffort>,
) -> crate::native_v2_runner::NodeHandle {
    let (runtime, binding) =
        anthropic_runner(workspace, model, effort, SessionScope::Execution).await;
    runtime
        .start(request(binding, 1, &[(ANTHROPIC_KEY, "anthropic-fake")]))
        .await
        .assert_value()
}

fn assert_token_usage(usage: Option<TokenUsageDelta>, expected: [u64; 4]) {
    let usage = usage.assert_value();
    assert_eq!(usage.input_tokens.get(), expected[0]);
    assert_eq!(usage.output_tokens.get(), expected[1]);
    assert_eq!(
        usage.cache_read_input_tokens.assert_value().get(),
        expected[2]
    );
    assert_eq!(
        usage.cache_creation_input_tokens.assert_value().get(),
        expected[3]
    );
}

async fn cancel_and_assert_reaped(
    mut handle: crate::native_v2_runner::NodeHandle,
    workspace: &TestDirectory,
    child_pid: u32,
) {
    handle.cancel();
    assert_eq!(handle.completion().await, Err(NodeRunnerError::Cancelled));
    let process = format!("/proc/{child_pid}");
    tokio::time::timeout(Duration::from_secs(5), async {
        while Path::new(&process).exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .assert_value_with("provider child remained alive after cancellation");
    assert!(!workspace.child("survivor.txt").exists());
}

async fn complete_two_turns(runner: &NativeNodeRunner, binding: &NodeRuntimeBinding) {
    for execution in [1, 2] {
        complete_turn(runner, binding, execution).await;
    }
}

async fn complete_turn(
    runner: &NativeNodeRunner,
    binding: &NodeRuntimeBinding,
    execution: u64,
) -> WorkerOutcome {
    runner
        .start(request(
            binding.clone(),
            execution,
            &[(ANTHROPIC_KEY, "anthropic-fake")],
        ))
        .await
        .assert_value()
        .completion()
        .await
        .assert_value()
        .outcome
}

async fn two_turn_workspace(
    label: &str,
    model: &str,
    effort: ReasoningEffort,
    scope: SessionScope,
) -> TestDirectory {
    let workspace = TestDirectory::new(label);
    write_claude_script(&workspace, SUCCESS_SCRIPT);
    let binding = agent_binding(model, Some(effort), scope, &[ANTHROPIC_KEY]);
    let runner = runner(
        &workspace,
        ClaudeProvider::Anthropic,
        binding.clone(),
        false,
    )
    .await;
    complete_two_turns(&runner, &binding).await;
    let homes = workspace.read("homes.txt");
    assert!(
        homes
            .lines()
            .all(|home| Path::new(home).exists() == (scope == SessionScope::NodeInstance))
    );
    let scratches = workspace.read("scratches.txt");
    crate::native_v2_candidate::test_support::assert_removed_directories(
        &scratches.lines().collect::<Vec<_>>(),
        2,
    );
    runner
        .close_run(&openengine_cluster_protocol::RunId::new("claude-run"))
        .await;
    assert!(homes.lines().all(|home| !Path::new(home).exists()));
    workspace
}

/// Writes the scripted Claude Code, which answers the adapter's version check as 2.1.318 does.
fn write_claude_script(workspace: &TestDirectory, script: &str) {
    workspace.write(
        "fake-claude.sh",
        &format!(
            "if [ \"$*\" = --version ]; then printf '%s\\n' '2.1.318 (Claude Code)'; exit 0; fi\n{script}"
        ),
    );
}

async fn assert_version_output(output: &mut crate::native_v2_runner::DurableOutput) {
    let version = output.recv_output().await.assert_value();
    assert_eq!(
        version.stream,
        crate::native_v2_runner::LiveOutputStream::System
    );
    assert_eq!(version.text, "Claude Code version: 2.1.318");
    assert!(version.diagnostic.is_none());
}

fn assert_resumed_session(arguments: &str) {
    assert!(arguments.lines().any(|line| line == "--resume"));
    assert!(arguments.lines().any(|line| line == "session-1"));
}

const SUCCESS_SCRIPT: &str = r#"
set -eu
target=initial
previous=
for argument in "$@"; do
  if [ "$previous" = "--resume" ]; then target=resumed; fi
  previous=$argument
done
: > "$target.args"
for argument in "$@"; do printf '%s\n' "$argument" >> "$target.args"; done
head -n 1 > "$target.prompt"
printf '%s\n' "${ANTHROPIC_API_KEY-unset}" > anthropic-key.txt
printf '%s\n' "${ANTHROPIC_AUTH_TOKEN-unset}" > anthropic-token.txt
printf '%s\n' "${ANTHROPIC_BASE_URL-unset}" > anthropic-base-url.txt
printf '%s\n' "${OPENROUTER_API_KEY-unset}" > openrouter-key.txt
printf '%s\n' "${AWS_BEARER_TOKEN_BEDROCK-unset}" > bedrock-key.txt
printf '%s\n' "${AWS_REGION-unset}" > aws-region.txt
printf '%s\n' "${CLAUDE_CODE_USE_BEDROCK-unset}" > use-bedrock.txt
printf '%s\n' "${ANTHROPIC_FOUNDRY_API_KEY-unset}" > foundry-key.txt
printf '%s\n' "${ANTHROPIC_FOUNDRY_RESOURCE-unset}" > foundry-resource.txt
printf '%s\n' "${AZURE_FOUNDRY_API_KEY-unset}" > azure-foundry-key.txt
printf '%s\n' "${CLAUDE_CODE_USE_FOUNDRY-unset}" > use-foundry.txt
printf '%s\n' "${UNDECLARED_AMBIENT_SENTINEL-unset}" > ambient.txt
printf '%s\n' "$HOME" >> homes.txt
printf '%s\n' "$TMPDIR" >> scratches.txt
printf '%s\n' '{"type":"system","subtype":"init","session_id":"session-1"}'
printf '%s%s\n' \
  '{"type":"stream_event","event":{"type":"content_block_delta",' \
  '"delta":{"type":"text_delta","text":"visible sentinel-secret"}}}'
if [ "${CORRECT_OUTPUT-false}" = true ] && [ "$target" = initial ]; then
  result=done
else
  result='{\"response\":\"done\"}'
fi
printf '%s%s%s%s%s\n' \
  '{"type":"result","subtype":"success","is_error":false,"result":"' \
  "$result" \
  '","session_id":"session-1","usage":{"input_tokens":11,"output_tokens":4,' \
  '"cache_read_input_tokens":6,"cache_creation_input_tokens":2},"model_usage_since_last_result":' \
  '{"model":{"inputTokens":11,"outputTokens":4,"cacheReadInputTokens":6,"cacheCreationInputTokens":2}}}'
"#;

#[tokio::test]
async fn node_instance_scope_resumes_the_exact_claude_session() {
    let workspace = two_turn_workspace(
        "claude-resume",
        "claude-opus-5",
        ReasoningEffort::High,
        SessionScope::NodeInstance,
    )
    .await;
    assert!(workspace.child("initial.args").exists());
    let resumed = workspace.read("resumed.args");
    assert_resumed_session(&resumed);
    assert!(resumed.lines().any(|line| line == "high"));
    let homes = workspace
        .read("homes.txt")
        .lines()
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    assert_eq!(homes.len(), 1);
    assert!(
        homes
            .iter()
            .all(|home| home.ends_with("writer-node-instance-1"))
    );
}

#[tokio::test]
async fn execution_scope_never_resumes_a_prior_turn() {
    let workspace = two_turn_workspace(
        "claude-execution",
        "claude-sonnet-5",
        ReasoningEffort::Max,
        SessionScope::Execution,
    )
    .await;
    assert!(workspace.child("initial.args").exists());
    assert!(!workspace.child("resumed.args").exists());
    let homes = workspace
        .read("homes.txt")
        .lines()
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    assert_eq!(homes.len(), 2);
    assert!(
        homes
            .iter()
            .any(|home| home.ends_with("writer-execution-1"))
    );
    assert!(
        homes
            .iter()
            .any(|home| home.ends_with("writer-execution-2"))
    );
}

#[tokio::test]
async fn verifier_result_is_normalized_to_the_closed_worker_outcome() {
    let workspace = TestDirectory::new("claude-verifier");
    write_claude_script(
        &workspace,
        r#"
set -eu
printf '%s\n' "$ZEROSHOT_NODE_KIND" "$ZEROSHOT_NODE_ITERATION" > verifier.context
head -n 1 > verifier.prompt
printf '%s\n' "$@" > verifier.args
printf '%s\n' '{"type":"system","subtype":"init","session_id":"verifier-session"}'
printf '%s%s%s%s\n' \
  '{"type":"result","subtype":"success","is_error":false,' \
  '"result":"ignored","structured_output":{"response":{"output":null,' \
  '"signals":{"verdict":"accepted"},' \
  '"diagnostic":null}}}'
"#,
    );
    let binding = agent_binding(
        "claude-fable-5",
        Some(ReasoningEffort::Xhigh),
        SessionScope::Execution,
        &[ANTHROPIC_KEY],
    );
    let runner = runner(&workspace, ClaudeProvider::Anthropic, binding.clone(), true).await;
    let completion = runner
        .start(request(binding, 1, &[(ANTHROPIC_KEY, "anthropic-fake")]))
        .await
        .assert_value()
        .completion()
        .await
        .assert_value();
    assert_eq!(
        completion.outcome,
        WorkerOutcome::Verifier {
            output: Value::Null,
            signals: BTreeMap::from([(
                FieldName::new("verdict").assert_value(),
                EnumLabel::new("accepted").assert_value(),
            )]),
            diagnostic: Value::Null,
            artifacts: Vec::new(),
        }
    );
    assert!(
        prompt_text(&workspace.read("verifier.prompt"))
            .contains("Runtime-owned verifier guidance:")
    );
    assert_eq!(workspace.read("verifier.context"), "verifier\n0\n");
    assert_tool_delivery(&prompt_text(&workspace.read("verifier.prompt")));
    let arguments = workspace.read("verifier.args");
    assert!(!arguments.contains("--permission-mode"));
    assert!(!arguments.contains("--tools"));
    assert!(!arguments.contains("--setting-sources"));
    assert!(arguments.contains("--dangerously-skip-permissions"));
    assert!(
        prompt_text(&workspace.read("verifier.prompt"))
            .contains("\"signals\":{\"verdict\":[\"accepted\",\"rejected\"]}")
    );
}

#[tokio::test]
async fn cancellation_reaps_the_script_and_its_child_before_completion() {
    let workspace = TestDirectory::new("claude-cancel");
    write_claude_script(
        &workspace,
        r#"
set -eu
head -n 1 >/dev/null
(sleep 30; printf survived > survivor.txt) &
printf '%s' "$!" > child.pid
printf '%s%s\n' \
  '{"type":"stream_event","event":{"type":"content_block_delta",' \
  '"delta":{"type":"text_delta","text":"started"}}}'
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_stop","index":0}}'
wait
"#,
    );
    let mut handle = start_anthropic(&workspace, "claude-haiku-4-5", None).await;
    let mut attach = handle.take_initial_output().assert_value();
    assert_version_output(&mut attach).await;
    assert_eq!(attach.recv_output().await.assert_value().text, "started");
    let child_pid: u32 = workspace.read("child.pid").parse().assert_value();
    cancel_and_assert_reaped(handle, &workspace, child_pid).await;
}

#[tokio::test]
async fn cancellation_records_text_held_back_before_its_block_ended() {
    let workspace = TestDirectory::new("claude-cancel-pending");
    write_claude_script(
        &workspace,
        r#"
set -eu
head -n 1 >/dev/null
printf '%s%s\n' \
  '{"type":"stream_event","event":{"type":"content_block_delta",' \
  '"delta":{"type":"text_delta","text":"ready\npartial reply"}}}'
exec sleep 30
"#,
    );
    let mut handle = start_anthropic(&workspace, "claude-haiku-4-5", None).await;
    let mut attach = handle.take_initial_output().assert_value();
    assert_version_output(&mut attach).await;
    assert_eq!(attach.recv_output().await.assert_value().text, "ready\n");

    handle.cancel();
    assert_eq!(handle.completion().await, Err(NodeRunnerError::Cancelled));
    let held_back = tokio::time::timeout(Duration::from_secs(5), attach.recv_output())
        .await
        .assert_value()
        .assert_value();
    assert_eq!(
        held_back.stream,
        crate::native_v2_runner::LiveOutputStream::Output
    );
    assert_eq!(held_back.text, "partial reply");
}

#[path = "tests/failure.rs"]
mod failure;

#[tokio::test]
async fn dispatch_metadata_reaches_claude_corrections() {
    use crate::native_v2_candidate::test_support::{
        CAPTURE_EXECUTION_ENVIRONMENT, assert_execution_environment,
    };
    use crate::native_v2_runner::NodeDispatchMetadata;
    let workspace = TestDirectory::new("claude-dispatch-metadata");
    write_claude_script(
        &workspace,
        &format!("{CAPTURE_EXECUTION_ENVIRONMENT}\n{SUCCESS_SCRIPT}"),
    );
    let binding = agent_binding(
        "opaque-model",
        None,
        SessionScope::Execution,
        &[ANTHROPIC_KEY, "CORRECT_OUTPUT", "ZEROSHOT_NODE_ITERATION"],
    );
    let runner = runner(
        &workspace,
        ClaudeProvider::Anthropic,
        binding.clone(),
        false,
    )
    .await;
    let mut visit = request(
        binding,
        1,
        &[
            (ANTHROPIC_KEY, "fake"),
            ("CORRECT_OUTPUT", "true"),
            ("ZEROSHOT_NODE_ITERATION", "999"),
        ],
    );
    visit.dispatch = NodeDispatchMetadata {
        attempt: 2,
        iteration: 3,
    };
    runner
        .start(visit.clone())
        .await
        .assert_value()
        .completion()
        .await
        .assert_value();
    let capture = workspace.read("execution-context");
    let entries = capture.lines().collect::<Vec<_>>();
    assert_eq!(entries.len(), 14);
    for chunk in entries.chunks_exact(7) {
        assert_execution_environment(
            &(chunk.join("\n") + "\n"),
            &visit.invocation.reference,
            visit.dispatch,
            "step",
        );
    }
}

#[path = "tests/verifier_evidence.rs"]
mod verifier_evidence;

#[path = "tests/versions.rs"]
mod versions;
