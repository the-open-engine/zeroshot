use std::process::{Command, Output};

use openengine_cluster_testkit::assertions::{AssertValue, JsonAt};
use zeroshot_engine::native_v2_contract::{ReasoningEffort, SessionScope};
use zeroshot_engine::native_v2_cli::{ERROR_FORMAT_ENV, JSON_ERROR_FORMAT};

macro_rules! exhaustive_values {
    ($type:ty => [$($variant:path),+ $(,)?]) => {{
        let values = [$($variant),+];
        let exhaustive = |value: $type| match value {
            $($variant => ()),+
        };
        for value in values {
            exhaustive(value);
        }
        values
    }};
}

const HELP_PATHS: &[&[&str]] = &[
    &[],
    &["update"],
    &["memory"],
    &["memory", "list"],
    &["memory", "init"],
    &["target"],
    &["target", "add"],
    &["target", "login"],
    &["target", "sizes"],
    &["target", "serve"],
    &["connection"],
    &["connection", "list"],
    &["connection", "set"],
    &["connection", "delete"],
    &["template"],
    &["template", "list"],
    &["template", "show"],
    &["schema"],
    &["schema", "graph"],
    &["schema", "runtime"],
    &["run"],
    &["list"],
    &["status"],
    &["history"],
    &["watch"],
    &["logs"],
    &["attach"],
    &["force-stop"],
    &["steer"],
    &["resume"],
    &["checkpoints"],
    &["export-workspace"],
    &["discard-workspace"],
    &["answer"],
    &["inbox"],
    &["inbox", "list"],
    &["inbox", "show"],
];

#[test]
fn short_and_long_help_cover_the_complete_public_command_tree() {
    for path in HELP_PATHS {
        for flag in ["-h", "--help"] {
            let mut arguments = path.to_vec();
            arguments.push(flag);
            assert_help(&arguments, path);
        }
    }
}

#[test]
fn help_subcommand_reaches_every_group_and_operational_command() {
    for path in HELP_PATHS.iter().copied().filter(|path| !path.is_empty()) {
        let arguments = std::iter::once("help")
            .chain(path.iter().copied())
            .collect::<Vec<_>>();
        assert_help(&arguments, path);
    }
}

#[test]
fn schema_help_explains_formats_and_admission_boundary() {
    let schema = successful_stdout(&["schema", "--help"]);
    assert_prose(
        &schema,
        &[
            "offline json schema",
            "output is json in terminals and when redirected",
            "does not replace admission checks",
        ],
    );
    let graph = successful_stdout(&["schema", "graph", "--help"]);
    assert_prose(&graph, &["--graph", "does not replace admission checks"]);
    let runtime = successful_stdout(&["schema", "runtime", "--help"]);
    assert_prose(
        &runtime,
        &[
            "exact runtime accepted by --runtime-config",
            "separate from the --uniform-runtime-config format",
            "does not replace admission checks",
        ],
    );
}

#[test]
fn history_help_explains_bounded_read_only_local_inspection() {
    let help = successful_stdout(&["history", "--help"]);
    assert_prose(
        &help,
        &[
            "one bounded page",
            "without starting or recovering a controller",
            "local runs only",
            "--after",
            "nextcursor unchanged",
            "--definition",
            "frozen admitted",
        ],
    );
    assert!(!help.contains("--part"));
}

#[test]
fn request_help_addresses_questions_and_retained_answers() {
    let show = successful_stdout(&["inbox", "show", "--help"]);
    assert_prose(&show, &["accepted answer and answerer", "--request-id"]);
    let answer = successful_stdout(&["answer", "--help"]);
    assert_prose(&answer, &["request id", "retry the same answer safely"]);
    for help in [show, answer] {
        for retired in ["successor", "observed-part", "--part", "hosted recovery v2"] {
            assert!(!help.contains(retired), "{help}");
        }
    }
}

#[test]
fn recovery_help_distinguishes_restart_from_checkpoint_continuation() {
    let resume = successful_stdout(&["resume", "--help"]);
    assert_prose(
        &resume,
        &[
            "keeping its public id and current workspace",
            "newest surviving entry checkpoint",
            "selected node can run again",
            "--from-checkpoint",
            "--restart to begin at the original graph entry",
            "graph selection keeps the exact current workspace by default",
            "--discard-workspace-changes to restore the selected checkpoint's files",
            "original prepared files with --restart",
            "requests need an answer",
        ],
    );
    let checkpoints = successful_stdout(&["checkpoints", "--help"]);
    assert_prose(
        &checkpoints,
        &["one page", "--after", "--limit", "1 to 100"],
    );
}

#[test]
fn help_explains_runtime_configuration() {
    let run = successful_stdout(&["run", "--help"]);
    assert_prose(
        &run,
        &[
            "runtime configuration",
            r#""harness": "codex""#,
            r#""provider": "openrouter""#,
            r#""connections": {"openrouter": ["openrouter_api_key"]}"#,
            "each connection key maps to the exact environment variable names required by that node",
            "never put values in this file",
            "zeroshot template show template",
            "omit the template-owned delivery binding",
        ],
    );

    let efforts = serialized_names(&exhaustive_values!(ReasoningEffort => [
        ReasoningEffort::Low,
        ReasoningEffort::Medium,
        ReasoningEffort::High,
        ReasoningEffort::Xhigh,
        ReasoningEffort::Max,
    ]));
    let session_scopes = serialized_names(&exhaustive_values!(SessionScope => [
        SessionScope::Execution,
        SessionScope::NodeInstance,
    ]));
    let contract_prose = [
        "the host's adapter registry admits supported harness/provider pairs.".to_owned(),
        "see the harness adapters documentation for available pairs.".to_owned(),
        concat!(
            "gateway connections require gateway_base_url and gateway_api_key. codex uses ",
            "responses and claude uses messages. pi, copilot, opencode, and hermes gateway lanes also carry gateway_api, ",
            "which names the protocol as openai-responses, openai-completions, or ",
            "anthropic-messages. ",
            "declaring anthropic_base_url with anthropic_api_key sends the pi/anthropic lane ",
            "to a caller-owned anthropic messages endpoint."
        )
        .to_owned(),
        "known-incompatible harness/provider pairs include codex/anthropic and claude/openai.".to_owned(),
        concat!(
            "pi has no permission control of its own, so its contained runs rely on the ",
            "disposable capsule rather than a bypass argument."
        )
        .to_owned(),
        "use the provider's model id.".to_owned(),
        "opencode's <provider>/<model> locator".to_owned(),
        "zeroshot does not maintain or validate provider model catalogs.".to_owned(),
        "size identifiers are target-owned strings.".to_owned(),
        "zeroshot target sizes name".to_owned(),
        format!(
            "optional fields are effort ({} when supported), sessionscope ({}), and connections.",
            prose_list(efforts, "or"),
            prose_list(session_scopes, "or")
        ),
    ];
    for expected in &contract_prose {
        assert_prose(&run, &[expected]);
    }
}

#[test]
fn help_explains_connection_storage_and_recovery() {
    let connection = successful_stdout(&["connection", "--help"]);
    assert_prose(
        &connection,
        &[
            "runtime declares a connection key",
            "exact environment fields it needs",
            "never secret values",
            "creates or replaces a complete static connection",
            "organization scope requires a hosted target",
            "target-managed dynamic kinds",
            "connection_unavailable",
            "same target and scope",
            "zeroshot connection set openrouter --field openrouter_api_key",
        ],
    );

    let set = successful_stdout(&["connection", "set", "--help"]);
    assert_prose(
        &set,
        &[
            "prompt without echo",
            "repeat it for every required field",
            "one non-empty json object",
            "replaces the complete stored static connection",
            "existing fields not supplied are removed",
            "do not put secret values in shell arguments",
        ],
    );
}

#[test]
fn help_explains_delivery_authentication_and_local_run_safety() {
    let run = successful_stdout(&["run", "--help"]);
    assert_prose(
        &run,
        &[
            "local runs use --cwd or the invoking folder",
            "local workspaces must not overlap zeroshot state",
            "--cwd",
            "--source-connection",
            "credential-free https/ssh git url",
            "foreground run follows ndjson events until completion",
            "-d, --detach",
            "return after submission",
            "ctrl-c before the submission attempt begins cancels the command",
            "once it begins, ctrl-c waits for the receipt and then detaches",
            "during observation, ctrl-c detaches without stopping the run",
            "--ship",
            "materialize merge delivery for the software-change template",
            "named repository runs require a committed git source",
            "execute without a git source",
            "issue and comment delivery can use destination connections",
            "--copy-workspace freezes that folder's contents",
            "named targets always use managed placement",
            "pr/merge also require a supported forge",
            "named connection for git checkout and push",
            "https uses git_username and git_password",
            "ssh uses git_ssh_private_key and git_ssh_known_hosts",
        ],
    );

    let run_short = successful_stdout(&["run", "-h"]);
    assert_prose(
        &run_short,
        &[
            "--target",
            "if omitted, run locally",
            "--cwd",
            "--source-connection",
        ],
    );

    let target_add = successful_stdout(&["target", "add", "--help"]);
    assert_prose(
        &target_add,
        &[
            "--direct",
            "unauthenticated direct access",
            "hosted authentication",
        ],
    );

    let target_serve_short = successful_stdout(&["target", "serve", "-h"]);
    assert_prose(
        &target_serve_short,
        &["serve an unauthenticated direct target"],
    );

    let target_serve_long = successful_stdout(&["target", "serve", "--help"]);
    assert_prose(
        &target_serve_long,
        &[
            "serve an unauthenticated direct target",
            "connect an outbound registered runner",
            "--connect",
            "--enrollment-file",
            "--contained",
            "direct mode is unauthenticated",
            "only on trusted networks",
        ],
    );

    assert_prose(
        &target_serve_long,
        &["--listen", "--public-origin", "--storage"],
    );
    assert!(!target_serve_long.contains("bootstrap"));
}

#[test]
fn help_explains_stack_delivery_and_the_seven_day_queue_deadline() {
    let stack = successful_stdout(&["stack", "--help"]);
    assert_prose(
        &stack,
        &[
            "\"schema\": \"zeroshot.stack/v1\"",
            "`delivery` is required",
            "merge each run merges into the base branch",
            "stacked_pull_requests each run opens a pull request against the branch of the run before it",
            "in dependency order with ties broken by run name",
            "`zeroshot stack validate` prints that order",
            "queue deadline is the earlier of `expiresat` and seven days after `readyat`",
            "`expiresat` must be in the future and no more than seven days away",
        ],
    );
    assert!(!normalized(&stack).contains("24 hours"));
    assert!(!normalized(&stack).contains("merge-plan"));
    assert!(!invoke(&["plan", "--help"]).status.success());
}

#[test]
fn help_and_version_aliases_remain_available() {
    for arguments in [
        [].as_slice(),
        ["-h"].as_slice(),
        ["--help"].as_slice(),
        ["help"].as_slice(),
    ] {
        let help = successful_stdout(arguments);
        assert_prose(&help, &["usage: zeroshot", "commands:"]);
    }

    let version = successful_stdout(&["--version"]);
    assert_eq!(successful_stdout(&["-V"]), version);
    assert_eq!(successful_stdout(&["version"]), version);
    assert!(
        version.trim().starts_with("zeroshot "),
        "unexpected version output: {version:?}"
    );
}

#[test]
fn update_help_explains_the_verified_in_place_release_flow() {
    let update = successful_stdout(&["update", "--help"]);
    assert_prose(
        &update,
        &[
            "newest canonical release",
            "managed agent skill",
            "user-edited skills are preserved",
            "zeroshot_skip_skills=1",
            "usage: zeroshot update",
        ],
    );
}

#[test]
fn typos_report_a_suggestion_and_contextual_usage() {
    assert_contextual_error(
        &["rum"],
        "some similar subcommands exist: 'run', 'resume'",
        "usage: zeroshot [command]",
    );
    assert_contextual_error(
        &["target", "logn"],
        "a similar subcommand exists: 'login'",
        "usage: zeroshot target <command>",
    );
    assert_contextual_error(
        &["run", "--titel", "audit"],
        "a similar argument exists: '--title'",
        "usage: zeroshot run",
    );
}

#[test]
fn sdk_error_mode_emits_one_stable_native_diagnostic() {
    let output = Command::new(env!("CARGO_BIN_EXE_zeroshot"))
        .args(["template", "show", "definitely-not-a-template"])
        .env(ERROR_FORMAT_ENV, JSON_ERROR_FORMAT)
        .output()
        .assert_value_with("zeroshot command should be invocable");
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let value: serde_json::Value =
        serde_json::from_slice(&output.stderr).assert_value_with("structured SDK diagnostic");
    assert_eq!(value.assert_key("schema"), "zeroshot.error/v1");
    assert_eq!(value.assert_key("kind"), "invalid_request");
    assert_eq!(value.assert_key("code"), "template.unknown");
    assert!(value.assert_key("message").as_str().is_some_and(|message| {
        message.contains("definitely-not-a-template") && message.contains("single-worker")
    }));
}

fn assert_help(arguments: &[&str], path: &[&str]) {
    let output = invoke(arguments);
    assert!(
        output.status.success(),
        "help command {arguments:?} failed\nstdout:\n{}\nstderr:\n{}",
        utf8(&output.stdout),
        utf8(&output.stderr)
    );
    let stdout = utf8(&output.stdout);
    let expected_usage = if path.is_empty() {
        "Usage: zeroshot".to_owned()
    } else {
        format!("Usage: zeroshot {}", path.join(" "))
    };
    assert!(
        stdout.contains(&expected_usage),
        "help command {arguments:?} did not show contextual usage {expected_usage:?}\nstdout:\n{stdout}"
    );
    assert!(
        output.stderr.is_empty(),
        "help command {arguments:?} unexpectedly wrote stderr:\n{}",
        utf8(&output.stderr)
    );
}

fn assert_contextual_error(arguments: &[&str], suggestion: &str, usage: &str) {
    let output = invoke(arguments);
    assert!(
        !output.status.success(),
        "invalid command {arguments:?} unexpectedly succeeded\nstdout:\n{}\nstderr:\n{}",
        utf8(&output.stdout),
        utf8(&output.stderr)
    );
    let stderr = normalized(&utf8(&output.stderr));
    assert!(
        stderr.contains(suggestion),
        "invalid command {arguments:?} did not suggest {suggestion:?}\nstderr:\n{stderr}"
    );
    assert!(
        stderr.contains(usage),
        "invalid command {arguments:?} did not show contextual usage {usage:?}\nstderr:\n{stderr}"
    );
}

fn assert_prose(output: &str, expected: &[&str]) {
    let output = normalized(output);
    for phrase in expected {
        assert!(
            output.contains(phrase),
            "help did not contain {phrase:?}\nnormalized output:\n{output}"
        );
    }
}

fn successful_stdout(arguments: &[&str]) -> String {
    let output = invoke(arguments);
    assert!(
        output.status.success(),
        "command {arguments:?} failed\nstdout:\n{}\nstderr:\n{}",
        utf8(&output.stdout),
        utf8(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "command {arguments:?} unexpectedly wrote stderr:\n{}",
        utf8(&output.stderr)
    );
    utf8(&output.stdout)
}

fn invoke(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_zeroshot"))
        .args(arguments)
        .output()
        .assert_value_with("zeroshot command should be invocable")
}

fn utf8(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).assert_value_with("zeroshot output should be valid UTF-8")
}

fn normalized(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn serialized_names<T: serde::Serialize>(values: &[T]) -> Vec<String> {
    values
        .iter()
        .map(|value| {
            serde_json::to_value(value)
                .assert_value()
                .as_str()
                .assert_value()
                .to_owned()
        })
        .collect()
}

fn prose_list(values: impl IntoIterator<Item = String>, conjunction: &str) -> String {
    let mut values = values.into_iter().collect::<Vec<_>>();
    let last = values.pop().assert_value();
    match values.as_slice() {
        [] => last,
        [only] => format!("{only} {conjunction} {last}"),
        _ => format!("{}, {conjunction} {last}", values.join(", ")),
    }
}
