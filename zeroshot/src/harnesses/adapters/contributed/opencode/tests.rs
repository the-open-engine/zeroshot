use openengine_cluster_testkit::fixture::run_size;
use std::collections::BTreeMap;
use std::sync::Arc;

use openengine_cluster_protocol::{HarnessConfiguration, NodeName};
use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::{Value, json};

use super::*;
use crate::native_v2_runner::RetryHint;
#[cfg(unix)]
use crate::execution::process::ProcessSessionCommand;
use crate::execution::SessionScope;
use crate::native_v2_capsule::provider_process::turn::ProviderTranscript;
use crate::native_v2_capsule::provider_process::{ProviderProcessFailure, ProviderProcessFailureKind};

#[cfg(unix)]
fn node_command() -> std::process::Command {
    let executable = crate::execution::platform::find_executable(
        "node",
        &BTreeMap::from([("PATH".to_owned(), std::env::var("PATH").assert_value())]),
        &std::env::current_dir().assert_value(),
    )
    .expect("Node.js must be installed on the test PATH");
    let mut command = std::process::Command::new(executable);
    command.env_clear();
    command
}

#[cfg(unix)]
pub(super) const LOADS_PLUGINS: &str = r#"for plugin in $(printf '%s' "$OPENCODE_CONFIG_CONTENT" | grep -o 'zeroshot-plugins/[^/"]*/' | cut -d/ -f2); do mkdir -p "$TMPDIR/zeroshot-plugins"; : > "$TMPDIR/zeroshot-plugins/$plugin.loaded"; done"#;

#[cfg(unix)]
pub(super) fn owned_plugin(command: &ProcessSessionCommand, id: &str) -> String {
    let config: Value =
        serde_json::from_str(&command.environment["OPENCODE_CONFIG_CONTENT"]).assert_value();
    let suffix = format!("/zeroshot-plugins/{id}/");
    let matches = config["plugins"]
        .as_array()
        .assert_value()
        .iter()
        .filter_map(Value::as_str)
        .filter(|url| url.ends_with(&suffix))
        .collect::<Vec<_>>();
    assert_eq!(
        matches.len(),
        1,
        "expected exactly one owned plugin for {id}"
    );
    matches.into_iter().next().assert_value().to_owned()
}

#[cfg(unix)]
pub(super) const PLUGIN_SETUP: &str = r#"const {default:plugin} = await import(new URL('index.js', process.argv[1]));
const hooks = {};
const ctx = {location:{directory:process.argv[2]}, tool:{transform: async (fn) => fn({remove:()=>{}}), hook: async (name, fn) => { hooks['tool.' + name] = fn; }}, session:{hook: async (name, fn) => { hooks['session.' + name] = fn; }}};
await plugin.setup(ctx);"#;

pub(super) fn invocation(fields: &[(&str, &str)]) -> DriverInvocation {
    crate::harnesses::adapters::contributed::test_support::invocation(
        "opencode",
        fields,
        Arc::new(OpenCodeSession {
            core: ProviderSessionCore::new(),
            id: Mutex::new(None),
            login: Mutex::default(),
        }),
    )
}

fn event(kind: &str, id: &str, message: &str) -> Value {
    json!({"type":kind,"sessionID":"ses_fixture","part":{"id":id,"messageID":message}})
}

fn text_event(id: &str, message: &str, answer: &str) -> Value {
    let mut event = event("text", id, message);
    event["part"]["text"] = json!(answer);
    event
}

fn finish_event(id: &str, message: &str, reason: &str) -> Value {
    let mut event = event("step_finish", id, message);
    event["part"]["reason"] = json!(reason);
    event["part"]["tokens"] =
        json!({"input":11,"output":7,"reasoning":0,"cache":{"read":3,"write":2}});
    event
}

fn push(transcript: &mut transcript::OpenCodeTranscript, event: &Value) {
    let mut bytes = serde_json::to_vec(event).assert_value();
    bytes.push(b'\n');
    transcript.push(&bytes);
}

#[test]
fn native_usage_accumulates_steps_and_deduplicates_part_updates() {
    let mut transcript = transcript::OpenCodeTranscript::new(None, vec![]);
    let first = finish_event("f1", "m1", "tool-calls");
    push(&mut transcript, &first);
    push(&mut transcript, &first);
    push(
        &mut transcript,
        &text_event("t2", "m2", "{\"response\":null}"),
    );
    push(&mut transcript, &finish_event("f2", "m2", "stop"));
    assert!(transcript.is_success());
    let usage = transcript.token_usage().assert_value();
    assert_eq!(usage.input_tokens.get(), 22);
    assert_eq!(usage.output_tokens.get(), 14);
    assert_eq!(usage.cache_read_input_tokens.assert_value().get(), 6);
    assert_eq!(usage.cache_creation_input_tokens.assert_value().get(), 4);
    match transcript.finish(None).assert_value() {
        ProviderAttempt::Complete(result) => assert_eq!(result.message, "{\"response\":null}"),
        ProviderAttempt::Failed(_) => panic!("complete native step must settle successfully"),
    }
}

#[test]
fn malformed_usage_never_restores_an_earlier_partial_total() {
    let mut transcript = transcript::OpenCodeTranscript::new(None, vec![]);
    push(&mut transcript, &finish_event("f1", "m1", "tool-calls"));
    let mut malformed = finish_event("f2", "m2", "tool-calls");
    malformed["part"]["tokens"]["input"] = json!(-1);
    push(&mut transcript, &malformed);
    push(&mut transcript, &finish_event("f3", "m3", "stop"));
    assert!(transcript.token_usage().is_none());
}

#[test]
fn a_damaged_record_makes_later_usage_incomplete() {
    let mut transcript = transcript::OpenCodeTranscript::new(None, vec![]);
    push(&mut transcript, &finish_event("f1", "m1", "tool-calls"));
    transcript.push(b"{damaged-native-event}\n");
    push(&mut transcript, &text_event("t2", "m2", "done"));
    push(&mut transcript, &finish_event("f2", "m2", "stop"));
    assert!(transcript.is_success());
    assert!(transcript.token_usage().is_none());
}

#[test]
fn reasoning_tokens_are_counted_and_overflow_is_unknown() {
    for (reasoning, expected) in [
        (5, Some(12)),
        (openengine_cluster_protocol::MAX_SAFE_GENERATION, None),
    ] {
        let mut transcript = transcript::OpenCodeTranscript::new(None, vec![]);
        let mut finish = finish_event("f1", "m1", "stop");
        finish["part"]["tokens"]["reasoning"] = json!(reasoning);
        push(&mut transcript, &finish);
        assert_eq!(
            transcript
                .token_usage()
                .map(|usage| usage.output_tokens.get()),
            expected
        );
    }
}

#[test]
fn inline_jsonc_header_values_are_redacted_individually() {
    let environment = BTreeMap::from([(
        "OPENCODE_CONFIG_CONTENT".to_owned(),
        r#"{"providers":{"anthropic":{"settings":{"headers":{
            // Header values must also be redacted in native JSONC configurations.
            "x-api-key":"header-secret","x-custom-auth":"custom-secret",
        }}}}}"#
            .to_owned(),
    )]);
    let secrets = command::configuration_secrets(&environment);
    assert!(secrets.contains(&"header-secret".to_owned()));
    assert!(secrets.contains(&"custom-secret".to_owned()));
    let mut transcript = transcript::OpenCodeTranscript::new(None, secrets);
    push(
        &mut transcript,
        &json!({"type":"error","sessionID":"ses_fixture","error":{"data":{"message":"header-secret custom-secret"}}}),
    );
    match transcript.finish(None).assert_value() {
        ProviderAttempt::Failed(failure) => {
            assert!(!failure.diagnostic.contains("header-secret"));
            assert!(!failure.diagnostic.contains("custom-secret"));
        }
        ProviderAttempt::Complete(_) => panic!("native error cannot succeed"),
    }
}

#[test]
fn unknown_events_cannot_change_the_bound_session() {
    let mut transcript =
        transcript::OpenCodeTranscript::new(Some("ses_fixture".to_owned()), vec![]);
    push(
        &mut transcript,
        &json!({"type":"future_event","sessionID":false}),
    );
    push(&mut transcript, &text_event("t1", "m1", "done"));
    push(&mut transcript, &finish_event("f1", "m1", "stop"));
    assert!(transcript.is_success());
}

#[test]
fn a_changed_session_or_late_native_error_refuses_an_answer() {
    for changed in [true, false] {
        let mut transcript =
            transcript::OpenCodeTranscript::new(None, vec!["hidden-key".to_owned()]);
        push(&mut transcript, &text_event("t1", "m1", "done"));
        push(&mut transcript, &finish_event("f1", "m1", "stop"));
        let mut failure = json!({"type":"error","sessionID":"ses_fixture","error":{"data":{"message":"hidden-key rejected"}}});
        if changed {
            failure["sessionID"] = json!("ses_other");
        }
        push(&mut transcript, &failure);
        assert!(!transcript.is_success());
        match transcript.finish(None).assert_value() {
            ProviderAttempt::Failed(failure) => assert!(!failure.diagnostic.contains("hidden-key")),
            ProviderAttempt::Complete(_) => panic!("native failure must win over earlier answer"),
        }
    }
}

#[test]
fn final_record_without_a_newline_still_settles() {
    let mut transcript = transcript::OpenCodeTranscript::new(None, vec![]);
    push(&mut transcript, &text_event("t1", "m1", "done"));
    transcript.push(&serde_json::to_vec(&finish_event("f1", "m1", "stop")).assert_value());
    transcript.finish_stream();
    assert!(transcript.is_success());
}

fn tool_event(id: &str, message: &str) -> Value {
    let mut event = event("tool_use", id, message);
    event["part"]["tool"] = json!("shell");
    event
}

/// OpenCode 2.x `run` output for a tool turn: the answer step never reports its finish.
fn unfinished_tool_turn() -> transcript::OpenCodeTranscript {
    let mut transcript = transcript::OpenCodeTranscript::new(None, vec![]);
    push(&mut transcript, &event("step_start", "s1", "m1"));
    push(&mut transcript, &tool_event("u1", "m1"));
    push(&mut transcript, &finish_event("f1", "m1", "tool-calls"));
    push(&mut transcript, &event("step_start", "s2", "m2"));
    push(
        &mut transcript,
        &text_event("t2", "m2", "{\"response\":\"done\"}"),
    );
    transcript
}

fn clean_stderr() -> Option<ProviderProcessFailure> {
    Some(ProviderProcessFailure {
        kind: ProviderProcessFailureKind::Stderr,
        detail: "native notice".to_owned(),
    })
}

#[test]
fn answer_step_after_tools_without_its_final_step_fails() {
    for process_failure in [None, clean_stderr()] {
        let transcript = unfinished_tool_turn();
        assert!(!transcript.is_success());
        assert!(transcript.token_usage().is_none());
        assert!(
            matches!(
                transcript.finish(process_failure).assert_value(),
                ProviderAttempt::Failed(_)
            ),
            "an answer step without its final step must fail"
        );
    }
}

#[test]
fn reported_answer_step_after_tools_keeps_complete_usage() {
    let mut transcript = unfinished_tool_turn();
    push(&mut transcript, &finish_event("f2", "m2", "stop"));
    assert!(transcript.is_success());
    assert_eq!(
        transcript.token_usage().assert_value().input_tokens.get(),
        22
    );
}

#[test]
fn unfinished_steps_still_fail() {
    let failed_exit = Some(ProviderProcessFailure {
        kind: ProviderProcessFailureKind::Completion,
        detail: "exit status 1".to_owned(),
    });
    let mut cases = vec![("nonzero exit", unfinished_tool_turn(), failed_exit)];

    let mut native_error = unfinished_tool_turn();
    push(
        &mut native_error,
        &json!({"type":"error","sessionID":"ses_fixture","error":{"type":"provider.unknown","message":"connection reset"}}),
    );
    cases.push(("native error", native_error, None));

    let mut tools_in_final_step = unfinished_tool_turn();
    push(&mut tools_in_final_step, &tool_event("u2", "m2"));
    cases.push(("tools in the final step", tools_in_final_step, None));

    let mut no_tool_step = transcript::OpenCodeTranscript::new(None, vec![]);
    push(&mut no_tool_step, &event("step_start", "s1", "m1"));
    push(&mut no_tool_step, &text_event("t1", "m1", "partial"));
    cases.push(("no earlier tool step", no_tool_step, None));

    let mut no_answer = transcript::OpenCodeTranscript::new(None, vec![]);
    push(&mut no_answer, &finish_event("f1", "m1", "tool-calls"));
    push(&mut no_answer, &event("step_start", "s2", "m2"));
    cases.push(("no answer text", no_answer, None));

    for (case, transcript, process_failure) in cases {
        assert!(
            matches!(
                transcript.finish(process_failure).assert_value(),
                ProviderAttempt::Failed(_)
            ),
            "{case}"
        );
    }
}

#[test]
fn contributed_registration_is_available_only_in_the_local_catalog() {
    let lane = crate::native_v2_contract::RuntimeLane::new("opencode", "anthropic").assert_value();
    assert!(
        crate::harnesses::HarnessRegistry::local()
            .descriptor(&lane)
            .is_ok()
    );
    assert!(
        crate::harnesses::HarnessRegistry::core()
            .descriptor(&lane)
            .is_err()
    );
}

#[test]
fn declared_launch_controls_cannot_restore_native_managed_authority() {
    for name in [
        "OPENCODE_TEST_MANAGED_CONFIG_DIR",
        "opencode_test_managed_config_dir",
        "OPENCODE_CONFIG",
        "OPENCODE_PURE",
        "OPENCODE_PERMISSION",
        "ProgramData",
        "pRoGrAmDaTa",
        "HOME",
        "USERPROFILE",
    ] {
        assert!(
            command::validate_connection_name(name, false).is_err(),
            "{name}"
        );
        assert!(
            command::validate_connection_name(name, true).is_err(),
            "{name}"
        );
    }
    for name in [
        "openai_api_key",
        "OpenAI_Base_Url",
        "copilot_github_token",
        "Aws_Secret_Access_Key",
        "Path",
        "tmpdir",
        "userprofile",
        "xDg_Config_Home",
    ] {
        assert!(
            command::validate_connection_name(name, true).is_err(),
            "{name}"
        );
    }
    for name in ["OPENAI_API_KEY", "ANTHROPIC_BASE_URL", "CUSTOM_CONTEXT"] {
        command::validate_connection_name(name, true).assert_value();
        command::validate_connection_name(name, false).assert_value();
    }
}

#[test]
fn contained_contribution_derives_explicit_auth_without_native_login_reuse() {
    use crate::native_v2_candidate::{ProviderAccessPlacement, materialize_provider_access};
    let lane = crate::native_v2_contract::RuntimeLane::new("opencode", "openai").assert_value();
    let binding = crate::native_v2_runner::test_support::binding(SessionScope::Execution);
    let mut runtime = crate::native_v2_contract::RuntimePlan::new(
        lane,
        run_size("medium"),
        BTreeMap::from([(NodeName::new("worker").assert_value(), binding)]),
    );
    materialize_provider_access(&mut runtime, ProviderAccessPlacement::Contained).assert_value();
    let fields: Vec<_> = runtime
        .connection_requirements()
        .into_values()
        .flatten()
        .map(|field| field.to_string())
        .collect();
    assert_eq!(fields, vec!["OPENAI_API_KEY"]);
    assert!(
        crate::native_v2_hosting::materialize_contained_provider_access(&mut runtime).is_err(),
        "the default hosted factory must still refuse contributions"
    );
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[path = "tests/checkpoint.rs"]
mod checkpoint;

#[cfg(unix)]
mod process;

#[cfg(unix)]
#[path = "tests/native_authority.rs"]
mod native_authority;

#[cfg(unix)]
#[path = "tests/auth.rs"]
mod auth;

#[cfg(unix)]
#[path = "tests/providers.rs"]
mod providers;

#[cfg(unix)]
#[path = "tests/github.rs"]
mod github;

#[cfg(unix)]
#[path = "tests/store.rs"]
mod store;

#[cfg(unix)]
#[path = "tests/oauth_renewal.rs"]
mod oauth_renewal;

#[cfg(unix)]
#[path = "tests/plugin.rs"]
mod plugin;

#[cfg(unix)]
#[path = "tests/session_tools.rs"]
mod session_tools;

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[path = "tests/lifecycle.rs"]
mod lifecycle;

#[test]
fn native_authentication_and_model_errors_preserve_machine_classification() {
    for (error, model_text) in [
        (
            json!({"type":"provider.auth","message":"bad key","status":401,
                "response":{"body":"{\"error\": {\"message\": \"bad key\", \"type\": \"invalid_request_error\", \"code\": \"invalid_api_key\"}}"}}),
            None,
        ),
        (json!({"type":"provider.auth","message":"denied"}), None),
        (
            json!({"type":"provider.invalid-request","message":"The model does not exist","status":404,
                "response":{"body":"{\"error\": {\"message\": \"The model does not exist\", \"type\": \"invalid_request_error\", \"code\": \"model_not_found\"}}"}}),
            Some("The model does not exist"),
        ),
        (
            json!({"type":"provider.no-route","message":"Model unavailable: probe/nomodel"}),
            Some("probe/nomodel"),
        ),
    ] {
        let mut transcript = transcript::OpenCodeTranscript::new(None, vec![]);
        push(
            &mut transcript,
            &json!({"type":"error","sessionID":"ses_fixture","error":error}),
        );
        let result = transcript.finish(None);
        if let Some(model_text) = model_text {
            assert!(
                matches!(result, Err(NodeRunnerError::ModelUnavailable(detail)) if detail.contains(model_text)),
                "{error}"
            );
        } else {
            assert!(
                matches!(result, Err(NodeRunnerError::AuthenticationRequired(_))),
                "{error}"
            );
        }
    }
}

#[test]
fn unclassified_native_errors_and_cut_streams_remain_crashes() {
    for error in [
        json!({"type":"some-future-error","message":"remote unavailable"}),
        json!({"type":"provider.unknown","message":"connection reset"}),
    ] {
        let mut transcript = transcript::OpenCodeTranscript::new(None, vec![]);
        push(
            &mut transcript,
            &json!({"type":"error","sessionID":"ses_fixture","error":error}),
        );
        assert!(matches!(
            transcript.finish(None),
            Ok(ProviderAttempt::Failed(_))
        ));
    }
}

#[test]
fn node_options_cannot_set_runtime_owned_controls_under_their_opencode_2_names() {
    for name in [
        "plugin",
        "plugins",
        "provider",
        "providers",
        "agent",
        "agents",
        "command",
        "commands",
    ] {
        let config = HarnessConfiguration::new(json!({"options": {name: ["file:///node-plugin"]}}))
            .assert_value();
        assert!(native_config::validate(&config).is_err(), "{name}");
    }
}

#[test]
fn user_arguments_cannot_choose_the_server() {
    for args in [
        ["--standalone"].as_slice(),
        ["--server", "http://x"].as_slice(),
        ["--worktree"].as_slice(),
    ] {
        let config = HarnessConfiguration::new(json!({"args": args})).assert_value();
        assert!(native_config::validate(&config).is_err(), "{args:?}");
    }
}

fn provider_error(status: u16, delay: Value, body: Value) -> Value {
    json!({"type":"error","sessionID":"ses_fixture","error":{
        "type":"provider.unknown","status":status,
        "retryAfterMs":delay,"response":{"body":json!({"error":body}).to_string()}
    }})
}

fn retry_evidence(event: &Value) -> RetryHint {
    let mut transcript = transcript::OpenCodeTranscript::new(None, vec![]);
    push(&mut transcript, event);
    match transcript.finish(None) {
        Ok(ProviderAttempt::Failed(failure)) => {
            assert_eq!(failure.session_id.as_deref(), Some("ses_fixture"));
            failure.hint.assert_value()
        }
        Err(NodeRunnerError::ProviderFailure(RetryHint::Permanent, _)) => RetryHint::Permanent,
        _ => panic!("expected native provider evidence"),
    }
}

#[test]
fn structured_provider_errors_honor_native_retry_advice_and_hard_limits() {
    for (kind, expected) in [
        ("rate-limit", RetryHint::Throttled),
        ("transport", RetryHint::Transient),
        ("timeout", RetryHint::Transient),
        ("internal", RetryHint::Transient),
        ("no-route", RetryHint::Permanent),
        ("go-limit", RetryHint::Permanent),
        ("chatgpt-limit", RetryHint::Permanent),
        ("quota", RetryHint::Permanent),
    ] {
        let event = json!({"type":"error","sessionID":"ses_fixture","error":{
            "type":format!("provider.{kind}"),"retryAfterMs":-1}});
        assert_eq!(retry_evidence(&event), expected, "{kind}");
    }
    let mut event = provider_error(429, json!(1250), Value::Null);
    assert_eq!(
        retry_evidence(&event),
        RetryHint::After(std::time::Duration::from_millis(1250))
    );
    event["error"]["type"] = json!("provider.quota");
    assert_eq!(retry_evidence(&event), RetryHint::Permanent);
    for body in [
        json!({"code":"insufficient_quota"}),
        json!({"type":"billing_error"}),
    ] {
        assert_eq!(
            retry_evidence(&provider_error(429, json!(10), body)),
            RetryHint::Permanent
        );
    }
}

#[test]
fn only_explicit_in_flight_budget_errors_can_retry_a_payment_rejection() {
    let in_flight = json!({"metadata":{"limit_source":"openrouter_in_flight_budget",
        "reason":"in_flight_budget_exhausted"}});
    assert_eq!(
        retry_evidence(&provider_error(402, Value::Null, in_flight.clone())),
        RetryHint::Throttled
    );
    assert_eq!(
        retry_evidence(&provider_error(402, json!(10000), in_flight)),
        RetryHint::After(std::time::Duration::from_secs(10))
    );
    for status in [400, 402, 403, 404] {
        assert_eq!(
            retry_evidence(&provider_error(status, json!(1000), Value::Null)),
            RetryHint::Permanent
        );
    }
}

#[test]
fn incomplete_input_and_ambiguous_streams_never_authorize_recovery() {
    let error = provider_error(429, Value::Null, Value::Null);
    let mut transcript = transcript::OpenCodeTranscript::new(None, vec![]);
    push(&mut transcript, &error);
    let incomplete = ProviderProcessFailure {
        kind: ProviderProcessFailureKind::IncompleteInput,
        detail: "short write".into(),
    };
    assert!(matches!(
        transcript.finish(Some(incomplete)),
        Err(NodeRunnerError::ProviderFailure(RetryHint::Permanent, _))
    ));
    for late in [error.clone(), text_event("t", "m", "late")] {
        let mut transcript = transcript::OpenCodeTranscript::new(None, vec![]);
        push(&mut transcript, &error);
        push(&mut transcript, &late);
        assert!(matches!(
            transcript.finish(None),
            Err(NodeRunnerError::ProviderFailure(RetryHint::Permanent, _))
        ));
    }
    let mut transcript = transcript::OpenCodeTranscript::new(None, vec![]);
    let mut tool = tool_event("u", "m");
    tool["part"]["state"]["error"] = error;
    push(&mut transcript, &tool);
    assert!(
        matches!(transcript.finish(None),Ok(ProviderAttempt::Failed(failure)) if failure.hint.is_none())
    );
}

#[test]
fn native_retry_notices_do_not_end_the_turn_or_authorize_an_external_retry() {
    let mut transcript = transcript::OpenCodeTranscript::new(None, vec![]);
    push(
        &mut transcript,
        &json!({"type":"retry","sessionID":"ses_fixture","attempt":1,
        "error":{"type":"provider.unknown","status":429}}),
    );
    push(&mut transcript, &text_event("t", "m", "ok"));
    push(&mut transcript, &finish_event("f", "m", "stop"));
    assert!(
        matches!(transcript.finish(None), Ok(ProviderAttempt::Complete(result)) if result.message == "ok")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn native_throttle_resumes_the_reported_session_with_only_a_continuation() {
    use crate::native_v2_candidate::test_support::TestDirectory;
    let directory = TestDirectory::new("opencode-scripted-throttle");
    let source = process::script(r#"{"response":null}"#).replace("cat >/dev/null", r#"cat > prompt
if [ ! -f attempted ]; then
    touch attempted
    printf '%s\n' '{"type":"error","sessionID":"ses_fixture","error":{"type":"provider.rate-limit","status":429,"retryAfterMs":1000}}'
    exit 1
fi
test "$(cat prompt)" = Continue || exit 2
case "$*" in *"--session ses_fixture"*) ;; *) exit 3 ;; esac"#);
    let adapter = process::adapter(&directory, &source);
    process::run(&adapter, invocation(&[])).await.assert_value();
}
