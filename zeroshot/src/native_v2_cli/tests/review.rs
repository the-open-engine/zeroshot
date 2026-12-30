use super::*;
use crate::native_v2_cli::execution::{CliExecutionContext, execute_native_v2_cli_with_context};

#[path = "review/forge.rs"]
mod forge;

#[test]
fn review_url_input_and_default_comment_delivery_are_unambiguous() {
    let command = parse_native_v2_args(args(&[
        "run",
        "--title",
        "Review",
        "--task-from",
        "https://github.com/acme/project/pull/42",
        "--template",
        "issue-review",
        "--uniform-runtime-config",
        "runtime.json",
    ]))
    .assert_value();
    let NativeV2CliCommand::Run(command) = command else {
        panic!("expected run");
    };
    assert_eq!(
        command.input,
        RunInput::TaskFrom {
            url: "https://github.com/acme/project/pull/42".into(),
            input: None,
            connection: None
        }
    );
    let mut flags = vec![
        "run",
        "--title",
        "Review",
        "--task-from",
        "https://github.com/acme/project/pull/42",
        "--template",
        "issue-review",
        "--uniform-runtime-config",
        "runtime.json",
    ];
    flags.extend(["--input", "input.json"]);
    assert!(parse_native_v2_args(args(&flags)).is_ok());
    assert!(
        parse_native_v2_args(args(&[
            "template",
            "show",
            "software-change",
            "--delivery",
            "comment"
        ]))
        .is_err()
    );
    assert!(parse_native_v2_args(args(&["template", "show", "issue-review", "--pr"])).is_err());
}

#[test]
fn review_defaults_to_comment_for_run_profile_creation_and_template_export() {
    for (overrides, expected) in [
        (vec![], TemplateDelivery::Comment),
        (vec!["--delivery", "comment"], TemplateDelivery::Comment),
        (vec!["--delivery", "none"], TemplateDelivery::None),
    ] {
        assert_template_delivery("issue-review", &overrides, expected);
        if expected != TemplateDelivery::None {
            for template in ["pr-review", "code-review", "code-review-focused"] {
                assert_template_delivery(template, &overrides, expected);
            }
        }
    }
    for template in ["single-worker", "auto-research"] {
        assert!(matches!(
            parse_native_v2_args(args(&["template", "show", template])).assert_value(),
            NativeV2CliCommand::TemplateShow {
                delivery: TemplateDelivery::None,
                ..
            }
        ));
    }
}

#[test]
fn software_change_defaults_to_pr_and_keeps_all_explicit_delivery_modes() {
    for (overrides, expected) in [
        (vec![], TemplateDelivery::PullRequest),
        (vec!["--pr"], TemplateDelivery::PullRequest),
        (
            vec!["--delivery", "pull_request"],
            TemplateDelivery::PullRequest,
        ),
        (vec!["--delivery", "none"], TemplateDelivery::None),
        (vec!["--push"], TemplateDelivery::Push),
        (vec!["--delivery", "push"], TemplateDelivery::Push),
        (vec!["--ship"], TemplateDelivery::Merge),
        (vec!["--delivery", "merge"], TemplateDelivery::Merge),
    ] {
        assert_template_delivery("software-change", &overrides, expected);
    }
}

fn assert_template_delivery(template: &str, overrides: &[&str], expected: TemplateDelivery) {
    for mut flags in [
        vec!["template", "show", template],
        vec![
            "run",
            "--title",
            "Change",
            "--input",
            "input.json",
            "--template",
            template,
            "--uniform-runtime-config",
            "runtime.json",
        ],
        vec![
            "profile",
            "set",
            "example",
            "--template",
            template,
            "--uniform-runtime-config",
            "runtime.json",
        ],
    ] {
        flags.extend(overrides.iter().copied());
        let actual = match parse_native_v2_args(args(&flags)).assert_value() {
            NativeV2CliCommand::TemplateShow { delivery, .. } => delivery,
            NativeV2CliCommand::Run(command) => {
                let RunSelection::Inline { graph, .. } = command.selection else {
                    panic!("expected inline template");
                };
                graph_delivery(graph)
            }
            NativeV2CliCommand::ProfileSet(command) => graph_delivery(command.graph),
            _ => panic!("expected template selection"),
        };
        assert_eq!(actual, expected, "{flags:?}");
    }
}

fn graph_delivery(graph: RunGraph) -> TemplateDelivery {
    let RunGraph::Template { delivery, .. } = graph else {
        panic!("expected template graph");
    };
    delivery
}

fn remote_review_command(directory: &std::path::Path) -> NativeV2CliCommand {
    let runtime = directory.join("runtime.json");
    std::fs::write(
        &runtime,
        json!({"harness":"codex","provider":"openai","size":"small","model":"opaque-model"})
            .to_string(),
    )
    .assert_value();
    parse_native_v2_args(args(&[
        "run",
        "--title",
        "Review",
        "--target",
        "platform",
        "--cwd",
        directory.to_str().assert_value(),
        "--task-from",
        "https://github.com/acme/project/issues/42",
        "--template",
        "issue-review",
        "--uniform-runtime-config",
        runtime.to_str().assert_value(),
        "--detach",
    ]))
    .assert_value()
}

#[tokio::test]
async fn remote_review_resolves_context_and_source_without_a_client_git_checkout() {
    let directory = tempfile::tempdir().assert_value();
    let command = remote_review_command(directory.path());
    let prepared = prepared_review_fixture();
    let backend = FakeBackend::with_review(prepared.clone());
    let environment = |name: &str| {
        matches!(name, "OPENAI_API_KEY" | "GH_TOKEN")
            .then(|| OsString::from("test-only-credential"))
    };
    let mut output = Vec::new();
    let outcome = execute_native_v2_cli_with_context(
        command,
        &CliExecutionContext::new(&backend, &environment),
        &mut NeverDetach,
        &mut output,
    )
    .await
    .assert_value();
    assert_eq!(outcome, CliOutcome::Detached);
    assert!(!output.is_empty());
    let calls = backend.calls();
    assert!(matches!(
        &calls[0],
        Call::ResolveReview { target: Some(target), github_token: None, .. } if target == "platform"
    ));
    let Call::Submit { input, runtime, .. } = &calls[1] else {
        panic!("expected prepared submission");
    };
    assert_eq!(input, &prepared.initial_input);
    assert!(matches!(
        runtime
            .nodes()
            .get(&openengine_cluster_protocol::NodeName::new("deliver").assert_value()),
        Some(openengine_cluster_protocol::NodeRuntimeBinding::CommentDelivery { .. })
    ));
}

#[tokio::test]
async fn named_review_resolution_receives_the_shell_gh_token_only_on_opt_in() {
    let directory = tempfile::tempdir().assert_value();
    let environment = |name: &str| {
        matches!(name, "OPENAI_API_KEY" | "GH_TOKEN")
            .then(|| OsString::from("test-only-credential"))
    };
    for validate_only in [false, true] {
        let mut command = remote_review_command(directory.path());
        let NativeV2CliCommand::Run(run) = &mut command else {
            panic!("expected run");
        };
        run.forward_github_token = true;
        run.validate_only = validate_only;
        let backend = FakeBackend::with_review(prepared_review_fixture());
        execute_native_v2_cli_with_context(
            command,
            &CliExecutionContext::new(&backend, &environment),
            &mut NeverDetach,
            &mut Vec::new(),
        )
        .await
        .assert_value();
        assert!(matches!(
            &backend.calls()[0],
            Call::ResolveReview { github_token: Some(token), .. } if token == "test-only-credential"
        ));
    }

    let mut command = remote_review_command(directory.path());
    let NativeV2CliCommand::Run(run) = &mut command else {
        panic!("expected run");
    };
    run.forward_github_token = true;
    let backend = FakeBackend::with_review(prepared_review_fixture());
    let without_token =
        |name: &str| (name == "OPENAI_API_KEY").then(|| OsString::from("test-only-credential"));
    let error = execute_native_v2_cli_with_context(
        command,
        &CliExecutionContext::new(&backend, &without_token),
        &mut NeverDetach,
        &mut Vec::new(),
    )
    .await
    .assert_error();
    assert!(
        error
            .to_string()
            .contains("--forward-gh-token requires GH_TOKEN")
    );
    assert!(backend.calls().is_empty());
}

#[tokio::test]
async fn review_submission_reuses_environment_captured_before_metadata_resolution() {
    let directory = tempfile::tempdir().assert_value();
    let path = directory.path().join("environment.json");
    let expected: openengine_cluster_protocol::RuntimeEnvironment =
        serde_json::from_value(json!({"variables":{"MODE":"captured"}})).assert_value();
    std::fs::write(&path, serde_json::to_vec(&expected).assert_value()).assert_value();
    let mut command = remote_review_command(directory.path());
    let NativeV2CliCommand::Run(run) = &mut command else {
        panic!("expected run");
    };
    run.environment = Some(RunEnvironmentInput::File(path.clone()));
    let changed = json!({"variables":{"MODE":"changed-during-resolution"}});
    let backend = FakeBackend::with_review(prepared_review_fixture())
        .with_review_file_change(path.clone(), changed.to_string());
    let environment = |name: &str| {
        matches!(name, "OPENAI_API_KEY" | "GH_TOKEN")
            .then(|| OsString::from("test-only-credential"))
    };
    execute_native_v2_cli_with_context(
        command,
        &CliExecutionContext::new(&backend, &environment),
        &mut NeverDetach,
        &mut Vec::new(),
    )
    .await
    .assert_value();
    assert_eq!(
        serde_json::from_slice::<Value>(&std::fs::read(path).assert_value()).assert_value(),
        changed
    );
    let calls = backend.calls();
    let Call::Submit { environment, .. } = &calls[1] else {
        panic!("expected prepared submission");
    };
    assert_eq!(environment.as_deref(), Some(&expected));
}

#[tokio::test]
async fn task_from_accepts_a_custom_profile_requiring_complete_pr_scope() {
    let directory = tempfile::tempdir().assert_value();
    let runtime = directory.path().join("runtime.json");
    std::fs::write(
        &runtime,
        json!({"harness":"codex","provider":"openai","model":"opaque-model"}).to_string(),
    )
    .assert_value();
    let mut graph = serde_json::to_value(
        BuiltinGraphTemplate::IssueReview
            .materialize(TemplateDelivery::Comment)
            .assert_value(),
    )
    .assert_value();
    for field in graph["initialInput"]["fields"]["context"]["type"]["fields"]["reviewScope"]["type"]
        ["fields"]
        .as_object_mut()
        .assert_value()
        .values_mut()
    {
        field["required"] = json!(true);
    }
    let graph_path = directory.path().join("graph.json");
    std::fs::write(&graph_path, graph.to_string()).assert_value();
    let command = parse_native_v2_args(args(&[
        "run",
        "--title",
        "Review",
        "--target",
        "platform",
        "--task-from",
        "https://github.com/acme/project/pull/42",
        "--graph",
        graph_path.to_str().assert_value(),
        "--uniform-runtime-config",
        runtime.to_str().assert_value(),
        "--detach",
    ]))
    .assert_value();
    let mut prepared = prepared_review_fixture();
    prepared.initial_input["url"] = json!("https://github.com/acme/project/pull/42");
    prepared.initial_input["context"]["reviewScope"] = json!({
        "baseRepository":"acme/project", "baseBranch":"main", "baseRevision":"b".repeat(40),
        "headRepository":"acme/project", "headBranch":"feature", "headRevision":"a".repeat(40),
    });
    let backend = FakeBackend::with_review(prepared.clone());
    let environment = |name: &str| {
        matches!(name, "OPENAI_API_KEY" | "GH_TOKEN")
            .then(|| OsString::from("test-only-credential"))
    };
    let mut output = Vec::new();
    execute_native_v2_cli_with_context(
        command,
        &CliExecutionContext::new(&backend, &environment),
        &mut NeverDetach,
        &mut output,
    )
    .await
    .assert_value();
    assert!(
        backend
            .calls()
            .iter()
            .any(|call| matches!(call,Call::Submit {input,..} if input==&prepared.initial_input))
    );
}

#[test]
fn pr_templates_require_comment_delivery_for_exact_comparison_preparation() {
    for template in ["pr-review", "code-review", "code-review-focused"] {
        assert!(
            parse_native_v2_args(args(&["template", "show", template, "--delivery", "none"]))
                .is_err()
        );
    }
}

fn task_from_command(directory: &std::path::Path, url: &str, extra: &[&str]) -> NativeV2CliCommand {
    let runtime = directory.join("runtime.json");
    std::fs::write(
        &runtime,
        json!({"harness":"codex","provider":"openai","size":"small","model":"opaque-model"})
            .to_string(),
    )
    .assert_value();
    let mut flags = vec![
        "run",
        "--title",
        "Change",
        "--target",
        "platform",
        "--task-from",
        url,
        "--uniform-runtime-config",
        runtime.to_str().assert_value(),
        "--detach",
    ];
    flags.extend(extra);
    parse_native_v2_args(args(&flags)).assert_value()
}

async fn execute_task_from(
    command: NativeV2CliCommand,
    backend: &FakeBackend,
) -> Result<CliOutcome, NativeV2CliError> {
    let environment = |name: &str| {
        matches!(name, "OPENAI_API_KEY" | "GH_TOKEN")
            .then(|| OsString::from("test-only-credential"))
    };
    execute_native_v2_cli_with_context(
        command,
        &CliExecutionContext::new(backend, &environment),
        &mut NeverDetach,
        &mut Vec::new(),
    )
    .await
}

#[test]
fn task_from_canonicalizes_resource_urls_before_dispatch() {
    for (url, canonical) in [
        (
            "https://github.com/acme/api/pull/123/files?view=parallel#diff-file",
            "https://github.com/acme/api/pull/123",
        ),
        (
            "https://acme.atlassian.net/jira/software/c/projects/PAY/issues/pay-412",
            "https://acme.atlassian.net/browse/PAY-412",
        ),
        (
            "https://linear.app/acme/issue/eng-42/add-a-parser",
            "https://linear.app/acme/issue/ENG-42",
        ),
        (
            "https://gitlab.com/acme/subgroup/api/-/issues/1?query=1#note",
            "https://gitlab.com/acme/subgroup/api/-/issues/1",
        ),
    ] {
        let directory = tempfile::tempdir().assert_value();
        let NativeV2CliCommand::Run(run) = task_from_command(
            directory.path(),
            url,
            &["--repository", "acme/api", "--template", "software-change"],
        ) else {
            panic!("expected run");
        };
        assert_eq!(
            run.input,
            RunInput::TaskFrom {
                url: canonical.to_owned(),
                input: None,
                connection: None
            }
        );
    }
    let NativeV2CliCommand::Run(run) = task_from_command(
        tempfile::tempdir().assert_value().path(),
        "https://jira.acme.com/browse/PAY-412",
        &[
            "--task-connection",
            "jira-site",
            "--template",
            "single-worker",
        ],
    ) else {
        panic!("expected run")
    };
    assert!(matches!(
        run.input,
        RunInput::TaskFrom {
            connection: Some(_),
            ..
        }
    ));
}

#[tokio::test]
async fn github_issue_drives_a_change_under_the_usual_source_rules() {
    let directory = tempfile::tempdir().assert_value();
    let command = task_from_command(
        directory.path(),
        "https://github.com/acme/project/issues/42",
        &[
            "--repository",
            "acme/web",
            "--branch",
            "main",
            "--revision",
            "0123456789abcdef0123456789abcdef01234567",
            "--template",
            "software-change",
            "--pr",
        ],
    );
    let backend = FakeBackend::with_review(prepared_review_fixture());
    assert_eq!(
        execute_task_from(command, &backend).await.assert_value(),
        CliOutcome::Detached
    );
    let calls = backend.calls();
    let Call::ResolveReview { request, .. } = &calls[0] else {
        panic!("expected target task resolution");
    };
    assert_eq!(
        (request.branch.as_ref(), request.revision.as_ref()),
        (None, None),
        "change sources follow the usual rules"
    );
    let Call::Submit { input, .. } = &calls[1] else {
        panic!("expected submission");
    };
    let url = "https://github.com/acme/project/issues/42";
    assert_eq!(
        input,
        &json!({
            "task": crate::issue_tracker::read::github_task("Proposal", "Assess this", url).assert_value(),
            "issueNumber": url,
        })
    );
}

#[tokio::test]
async fn tracker_context_and_task_require_the_readers_credential() {
    let directory = tempfile::tempdir().assert_value();
    for template in ["issue-review", "single-worker"] {
        let backend = FakeBackend::default();
        let command = task_from_command(
            directory.path(),
            "https://linear.app/acme/issue/ENG-42",
            &["--template", template, "--repository", "acme/web"],
        );
        let error = execute_task_from(command, &backend)
            .await
            .assert_error()
            .to_string();
        assert!(error.contains("LINEAR_API_KEY is required"), "{error}");
        assert!(backend.calls().is_empty());
    }
}

#[tokio::test]
async fn issue_and_pull_request_project_only_task_for_a_change_in_another_repository() {
    let directory = tempfile::tempdir().assert_value();
    for url in [
        "https://github.com/acme/project/issues/42",
        "https://github.com/acme/project/pull/42",
    ] {
        let mut fixture = prepared_review_fixture();
        fixture.initial_input["url"] = json!(url);
        let backend = FakeBackend::with_review(fixture);
        let command = task_from_command(
            directory.path(),
            url,
            &[
                "--template",
                "single-worker",
                "--repository",
                "acme/web",
                "--branch",
                "main",
                "--revision",
                "0123456789abcdef0123456789abcdef01234567",
            ],
        );
        assert_eq!(
            execute_task_from(command, &backend).await.assert_value(),
            CliOutcome::Detached
        );
        let calls = backend.calls();
        let Call::Submit { input, .. } = &calls[1] else {
            panic!("expected submission")
        };
        assert_eq!(input.as_object().assert_value().len(), 1);
        let task = input["task"].as_str().assert_value();
        assert!(task.contains(url));
        if url.contains("/issues/") {
            assert_eq!(
                task,
                crate::issue_tracker::read::github_task("Proposal", "Assess this", url)
                    .assert_value()
            );
        }
    }
}
