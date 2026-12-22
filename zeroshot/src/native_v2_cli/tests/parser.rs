use super::*;

#[test]
fn inbox_private_requests_option_is_only_an_ordinary_named_target_launch_option() {
    for selection in [
        vec!["--profile", "org:child"],
        vec!["--graph", "graph.json", "--runtime-config", "runtime.json"],
    ] {
        let mut args = vec![
            "run",
            "--title",
            "child",
            "--input",
            "input.json",
            "--target",
            "platform",
            "--requests",
            "invoker",
        ];
        args.extend(selection);
        let NativeV2CliCommand::Run(run) =
            parse_native_v2_args(args.into_iter().map(OsString::from)).assert_value()
        else {
            panic!("expected run");
        };
        assert_eq!(
            run.requests,
            Some(openengine_cluster_protocol::RunRequests::Invoker)
        );
    }
    for args in [
        vec![
            "run",
            "--title",
            "child",
            "--input",
            "input.json",
            "--requests",
            "invoker",
        ],
        vec![
            "run",
            "--title",
            "child",
            "--input",
            "input.json",
            "--target",
            "platform",
            "--requests",
            "human",
        ],
        vec![
            "stack",
            "submit",
            "stack.json",
            "--target",
            "platform",
            "--requests",
            "invoker",
        ],
    ] {
        assert!(parse_native_v2_args(args.into_iter().map(OsString::from)).is_err());
    }
}

#[test]
fn parser_exposes_static_help_version_and_update_commands() {
    assert_eq!(
        parse_native_v2_args(args(&["--version"])).assert_value(),
        NativeV2CliCommand::Version
    );
    assert_eq!(
        parse_native_v2_args(args(&["version"])).assert_value(),
        NativeV2CliCommand::Version
    );
    assert_eq!(
        parse_native_v2_args(args(&["update"])).assert_value(),
        NativeV2CliCommand::Update
    );
    assert!(parse_native_v2_args(args(&["--version", "extra"])).is_err());
}

#[test]
fn hosted_list_pagination_preserves_optional_flags_and_target_selection() {
    for target in [None, Some("prod")] {
        let mut arguments = vec!["list"];
        if let Some(target) = target {
            arguments.extend(["--target", target]);
        }
        assert_eq!(
            parse_native_v2_args(args(&arguments)).unwrap(),
            NativeV2CliCommand::List {
                target: target.map(Into::into),
                params: HostedRunListPageParams::default(),
            }
        );
        for cursor in ["opaque_1-Z", "-opaque_1-Z", "-", "--", "--limit"] {
            let mut paged = arguments.clone();
            paged.extend(["--limit", "2", "--cursor", cursor]);
            assert_eq!(
                parse_native_v2_args(args(&paged)).unwrap(),
                NativeV2CliCommand::List {
                    target: target.map(Into::into),
                    params: HostedRunListPageParams {
                        limit: Some(2),
                        cursor: Some(cursor.into())
                    },
                }
            );
        }
    }
    for value in ["0", "51", "4294967296", "-1", "", "1.5"] {
        assert!(parse_native_v2_args(args(&["list", "--limit", value])).is_err());
    }
    for value in ["", "a=", "a+b", "a/b", "é", &"x".repeat(513)] {
        assert!(parse_native_v2_args(args(&["list", "--cursor", value])).is_err());
    }
}

#[test]
fn wave8_cli_contract_parser_connection_and_profile_refusals_preserve_precedence() {
    assert!(matches!(
        parse_native_v2_args(args(&[])).assert_value(),
        NativeV2CliCommand::Help(_)
    ));
    assert!(matches!(
        parse_native_v2_args(args(&["--help"])).assert_value(),
        NativeV2CliCommand::Help(_)
    ));

    assert_parser_refusals(&[
        (
            &[
                "connection",
                "set",
                "provider",
                "--field",
                "TOKEN",
                "--field",
                "TOKEN",
            ],
            "must be unique",
        ),
        (
            &["connection", "set", "provider", "--field", "bad-name"],
            "invalid connection field",
        ),
        (
            &["profile", "list", "--scope", "org"],
            "organization profiles require --target",
        ),
        (
            &[
                "run",
                "--title",
                "Profile",
                "--input",
                "input.json",
                "--profile",
                "reviewer",
                "--graph",
                "graph.json",
            ],
            "--profile cannot be combined",
        ),
    ]);
}

#[test]
fn run_profiles_preserve_explicit_scope_and_unqualified_lookup() {
    for (value, qualifier) in [
        ("reviewer", None),
        ("local:reviewer", Some(ProfileQualifier::Local)),
        ("user:reviewer", Some(ProfileQualifier::User)),
        ("org:reviewer", Some(ProfileQualifier::Org)),
    ] {
        let run = run_command(
            parse_native_v2_args(args(&[
                "run",
                "--title",
                "Profile run",
                "--input",
                "input.json",
                "--profile",
                value,
            ]))
            .assert_value(),
        );
        assert!(matches!(
            run.selection,
            RunSelection::Profile(Some(ProfileReference { qualifier: actual, name }))
                if actual == qualifier && name.as_str() == "reviewer"
        ));
    }

    let error = parse_native_v2_args(args(&[
        "run",
        "--title",
        "Profile run",
        "--input",
        "input.json",
        "--profile",
        "team:reviewer",
    ]))
    .assert_error();
    assert!(error.to_string().contains("profile scope must be"));
}

#[test]
fn wave8_cli_contract_parser_run_and_delivery_refusals_preserve_precedence() {
    assert_parser_refusals(&[
        (
            &[
                "run",
                "--title",
                "Inline",
                "--input",
                "input.json",
                "--graph",
                "graph.json",
            ],
            "inline runs require",
        ),
        (
            &[
                "run",
                "--title",
                "Custom",
                "--input",
                "input.json",
                "--graph",
                "graph.json",
                "--runtime-config",
                "runtime.json",
                "--ship",
            ],
            "delivery flags require --template",
        ),
        (
            &[
                "run",
                "--title",
                "Runtime",
                "--input",
                "input.json",
                "--template",
                "single-worker",
                "--runtime-config",
                "exact.json",
                "--uniform-runtime-config",
                "uniform.json",
            ],
            "exactly one of --runtime-config",
        ),
        (
            &[
                "run",
                "--title",
                "Local",
                "--input",
                "input.json",
                "--profile",
                "reviewer",
                "--branch",
                "feature",
            ],
            "require --target",
        ),
        (
            &["template", "show", "single-worker", "--push"],
            "not supported",
        ),
        (
            &[
                "template",
                "show",
                "software-change",
                "--delivery",
                "future",
            ],
            "unknown template delivery mode",
        ),
        (&["target", "login", "\n"], "target name must be"),
        (&["attach", "run-1", ""], "invalid execution reference"),
    ]);
}

fn assert_parser_refusals(cases: &[(&[&str], &str)]) {
    for (arguments, expected) in cases {
        let error = parse_native_v2_args(args(arguments)).assert_error();
        assert!(
            error.to_string().contains(expected),
            "{arguments:?} returned {error}"
        );
    }
}

#[test]
fn acp_accepts_only_an_explicit_local_profile() {
    assert!(matches!(
        parse_native_v2_args(args(&["acp", "--profile", "local:reviewer"])).assert_value(),
        NativeV2CliCommand::Acp { profile } if profile.as_str() == "reviewer"
    ));
    for profile in ["reviewer", "user:reviewer", "org:reviewer", "local:"] {
        assert!(parse_native_v2_args(args(&["acp", "--profile", profile])).is_err());
    }
}

#[test]
fn ui_defaults_to_local_history_and_accepts_a_named_target() {
    let local = parse_native_v2_args(args(&["ui"])).assert_value();
    assert!(matches!(
        local,
        NativeV2CliCommand::Ui {
            target: None,
            listen
        } if listen == "127.0.0.1:4173".parse().assert_value()
    ));

    let remote = parse_native_v2_args(args(&[
        "ui",
        "--target",
        "docker",
        "--listen",
        "127.0.0.1:4185",
    ]))
    .assert_value();
    assert!(matches!(
        remote,
        NativeV2CliCommand::Ui {
            target: Some(target),
            listen
        } if target == "docker" && listen == "127.0.0.1:4185".parse().assert_value()
    ));

    assert!(parse_native_v2_args(args(&["ui", "--target", ""])).is_err());
}

#[test]
fn parser_exposes_the_closed_hosted_stack_surface() {
    let validate = parse_native_v2_args(args(&["stack", "validate", "stack.json"])).assert_value();
    assert!(matches!(
        validate,
        NativeV2CliCommand::StackValidate { file } if file == Path::new("stack.json")
    ));

    let submit = parse_native_v2_args(args(&[
        "stack",
        "submit",
        "stack.json",
        "--target",
        "prod",
        "--submission-key",
        "stack-retry-1",
        "--detach",
    ]))
    .assert_value();
    let NativeV2CliCommand::StackSubmit(submit) = submit else {
        panic!("expected stack submit command");
    };
    assert_eq!(submit.file, PathBuf::from("stack.json"));
    assert_eq!(submit.target, "prod");
    assert_eq!(submit.submission_key.as_str(), "stack-retry-1");
    assert!(submit.detach);

    for operation in ["status", "watch", "force-stop"] {
        let command =
            parse_native_v2_args(args(&["stack", operation, "stack-7", "--target", "prod"]))
                .assert_value();
        let selector = match (operation, command) {
            ("status", NativeV2CliCommand::StackStatus(selector))
            | ("watch", NativeV2CliCommand::StackWatch(selector))
            | ("force-stop", NativeV2CliCommand::StackForceStop(selector)) => selector,
            (operation, _) => panic!("unexpected command for stack {operation}"),
        };
        assert_eq!(
            selector,
            StackSelector {
                target: "prod".to_owned(),
                stack_id: openengine_cluster_protocol::StackId::new("stack-7"),
            }
        );
    }

    for invalid in [
        &["stack", "submit", "stack.json", "--target", "prod"][..],
        &["stack", "submit", "stack.json", "--submission-key", "key"][..],
        &["stack", "watch", "stack-7"][..],
        &["stack", "status", "", "--target", "prod"][..],
    ] {
        assert!(parse_native_v2_args(args(invalid)).is_err());
    }
}

#[test]
fn parser_no_longer_accepts_the_retired_plan_command() {
    for retired in [
        &["plan", "validate", "plan.json"][..],
        &[
            "plan",
            "submit",
            "plan.json",
            "--target",
            "prod",
            "--submission-key",
            "key",
        ][..],
        &["plan", "status", "plan-7", "--target", "prod"][..],
        &["plan", "watch", "plan-7", "--target", "prod"][..],
        &["plan", "force-stop", "plan-7", "--target", "prod"][..],
    ] {
        assert!(
            parse_native_v2_args(args(retired)).is_err(),
            "{retired:?} must be rejected"
        );
    }
}

#[test]
fn durable_observation_accepts_native_resume_and_execution_filters() {
    let watch = parse_native_v2_args(args(&[
        "watch", "run-7", "--target", "prod", "--after", "cloud:12",
    ]))
    .assert_value();
    let watch = match watch {
        NativeV2CliCommand::Watch(command) => Some(command),
        _ => None,
    }
    .assert_value_with("watch command");
    assert_eq!(watch.run.target.as_deref(), Some("prod"));
    assert_eq!(watch.run.run_id.as_str(), "run-7");
    assert_eq!(watch.after.as_ref().map(Cursor::as_str), Some("cloud:12"));

    let logs = parse_native_v2_args(args(&[
        "logs",
        "run-7",
        "--after",
        "cloud:13",
        "--execution",
        "opaque-worker-2",
    ]))
    .assert_value();
    let logs = match logs {
        NativeV2CliCommand::Logs(command) => Some(command),
        _ => None,
    }
    .assert_value_with("logs command");
    assert_eq!(logs.after.as_ref().map(Cursor::as_str), Some("cloud:13"));
    assert_eq!(
        logs.execution.as_ref().map(ExecutionRef::as_str),
        Some("opaque-worker-2")
    );
}

#[test]
fn parser_exposes_workspace_recovery_commands() {
    let resume =
        parse_native_v2_args(args(&["resume", "run-7", "--target", "docker"])).assert_value();
    assert!(matches!(
        resume,
        NativeV2CliCommand::Resume(RunResumeCommand { api_observed_part: None, api_require_operation_key: false, operation_key: None, runtime: None, run: RunSelector { target, run_id, .. }, from: None, discard_workspace_changes: false, forward_github_token: false })
            if target.as_deref() == Some("docker") && run_id.as_str() == "run-7"
    ));

    let discard = parse_native_v2_args(args(&["discard-workspace", "run-8", "--target", "docker"]))
        .assert_value();
    assert!(matches!(
        discard,
        NativeV2CliCommand::DiscardWorkspace(RunSelector { target, run_id, .. })
            if target.as_deref() == Some("docker") && run_id.as_str() == "run-8"
    ));
}

#[test]
fn checkpoint_selection_and_bounded_listing_preserve_opaque_ids() {
    let resume = parse_native_v2_args(args(&[
        "resume",
        "run-7",
        "--from-checkpoint",
        "entry:opaque-2",
        "--target",
        "docker",
    ]))
    .assert_value();
    assert!(matches!(
        resume,
        NativeV2CliCommand::Resume(RunResumeCommand {
        operation_key: None,
            runtime: None,
            run: RunSelector { target, run_id, .. },
            from: Some(RunResumeFrom::Checkpoint { checkpoint_id }),

            api_observed_part: None,
            api_require_operation_key: false,
            discard_workspace_changes: false,
            forward_github_token: false,
        }) if target.as_deref() == Some("docker")
            && run_id.as_str() == "run-7" && checkpoint_id.as_str() == "entry:opaque-2"
    ));
    // File restoration is independent of graph selection on local and named targets.
    let rollback = parse_native_v2_args(args(&[
        "resume",
        "run-7",
        "--from-checkpoint",
        "entry-2",
        "--discard-workspace-changes",
    ]))
    .assert_value();
    assert!(matches!(
        rollback,
        NativeV2CliCommand::Resume(RunResumeCommand {
            operation_key: None,
            runtime: None,
            run: RunSelector { target: None, .. },
            from: Some(RunResumeFrom::Checkpoint { .. }),
            discard_workspace_changes: true,
            ..
        })
    ));
    assert!(
        parse_native_v2_args(args(&[
            "resume",
            "run-7",
            "--discard-workspace-changes",
            "--target",
            "docker",
        ]))
        .is_ok()
    );
    let listing = parse_native_v2_args(args(&[
        "checkpoints",
        "run-7",
        "--target",
        "docker",
        "--after",
        "entry:opaque-1",
        "--limit",
        "1",
    ]))
    .assert_value();
    assert!(matches!(
        listing,
        NativeV2CliCommand::Checkpoints(RunCheckpointsCommand {
            run: RunSelector { target, run_id, .. }, after: Some(after), limit: Some(1),
        }) if target.as_deref() == Some("docker")
            && run_id.as_str() == "run-7" && after.as_str() == "entry:opaque-1"
    ));
    let local = parse_native_v2_args(args(&["checkpoints", "run-7"])).assert_value();
    assert!(matches!(
        local,
        NativeV2CliCommand::Checkpoints(RunCheckpointsCommand {
            run: RunSelector { target: None, .. },
            after: None,
            limit: None,
        })
    ));
}

#[test]
fn explicit_restart_uses_existing_api_and_conflicts_with_checkpoint_selection() {
    let command = parse_native_v2_args(args(&["resume", "run-7", "--restart"])).assert_value();
    assert!(matches!(
        command,
        NativeV2CliCommand::Resume(RunResumeCommand {
            operation_key: None,
            from: Some(RunResumeFrom::Restart {}),
            ..
        })
    ));
    assert!(
        parse_native_v2_args(args(&[
            "resume",
            "run-7",
            "--restart",
            "--from-checkpoint",
            "entry-1"
        ]))
        .is_err()
    );
    // Legacy interrupted latest restores still require consent to finish the pinned restore.
    assert!(
        parse_native_v2_args(args(&[
            "resume",
            "run-7",
            "--restart",
            "--discard-workspace-changes"
        ]))
        .is_ok()
    );
}

#[test]
fn checkpoint_arguments_reject_invalid_ids_and_out_of_range_pages() {
    let too_long = "x".repeat(257);
    for id in ["", "entry\n2", too_long.as_str()] {
        for (command, flag) in [("resume", "--from-checkpoint"), ("checkpoints", "--after")] {
            assert!(parse_native_v2_args(args(&[command, "run-7", flag, id])).is_err());
        }
    }
    for limit in ["0", "101", "-1", "many"] {
        assert!(parse_native_v2_args(args(&["checkpoints", "run-7", "--limit", limit])).is_err());
    }
    assert!(parse_native_v2_args(args(&["checkpoints", "run-7", "--limit", "100"])).is_ok());
    assert!(parse_native_v2_args(args(&["resume", "run-7", "--after", "entry-1"])).is_err());
}

#[test]
fn explicit_template_delivery_is_parsed_and_validated_by_rust() {
    let shown = parse_native_v2_args(args(&[
        "template",
        "show",
        "software-change",
        "--delivery",
        "merge",
    ]))
    .assert_value();
    assert!(matches!(
        shown,
        NativeV2CliCommand::TemplateShow {
            delivery: TemplateDelivery::Merge,
            ..
        }
    ));

    let error = parse_native_v2_args(args(&[
        "template",
        "show",
        "software-change",
        "--delivery",
        "future-mode",
    ]))
    .assert_error();
    assert!(error.to_string().contains("future-mode"));

    let push = parse_native_v2_args(args(&[
        "run",
        "--title",
        "Repair checkout",
        "--template",
        "software-change",
        "--push",
        "--input",
        "input.json",
        "--runtime-config",
        "runtime.json",
    ]))
    .assert_value();
    assert!(matches!(
        run_command(push).selection,
        crate::native_v2_cli::RunSelection::Inline {
            graph: RunGraph::Template {
                delivery: TemplateDelivery::Push,
                ignore_pr_feedback: false,
                ..
            },
            ..
        }
    ));

    let ignore = parse_native_v2_args(args(&[
        "run",
        "--title",
        "Repair checkout",
        "--template",
        "software-change",
        "--no-pr-feedback",
        "--input",
        "input.json",
        "--runtime-config",
        "runtime.json",
    ]))
    .assert_value();
    assert!(matches!(
        run_command(ignore).selection,
        crate::native_v2_cli::RunSelection::Inline {
            graph: RunGraph::Template {
                delivery: TemplateDelivery::PullRequest,
                ignore_pr_feedback: true,
                ..
            },
            ..
        }
    ));

    let error = parse_native_v2_args(args(&[
        "template",
        "show",
        "software-change",
        "--push",
        "--no-pr-feedback",
    ]))
    .assert_error();
    assert!(
        error
            .to_string()
            .contains("requires pull-request or merge delivery")
    );
}

#[test]
fn parser_is_the_agreed_lean_hosted_surface() {
    let run = parse_native_v2_args(args(&[
        "run",
        "--target",
        "prod",
        "--title",
        "Repair checkout",
        "--graph",
        "graph.json",
        "--input",
        "input.json",
        "--runtime-config",
        "runtime.json",
        "--branch",
        "feature/source-selection",
        "-d",
        "--submission-key",
        "retry-1",
    ]))
    .assert_value();
    let run = run_command(run);
    assert_eq!(run.target.as_deref(), Some("prod"));
    assert_eq!(run.title.as_str(), "Repair checkout");
    assert_eq!(
        run.selection,
        crate::native_v2_cli::RunSelection::Inline {
            graph: RunGraph::File(PathBuf::from("graph.json")),
            runtime: RunRuntime::Exact(PathBuf::from("runtime.json")),
        }
    );
    assert!(!run.validate_only);
    assert_eq!(
        run.branch.as_ref().map(SourceBranchId::as_str),
        Some("feature/source-selection")
    );
    assert!(run.detach);
    assert_eq!(run.submission_key.assert_value().as_str(), "retry-1");

    for unsupported in ["--provider", "--model", "--effort", "--session", "--env"] {
        let error = parse_native_v2_args(args(&[
            "run",
            "--target",
            "prod",
            "--title",
            "Repair checkout",
            "--graph",
            "g.json",
            "--input",
            "i.json",
            "--runtime-config",
            "runtime.json",
            unsupported,
            "value",
        ]))
        .assert_error();
        assert!(matches!(error, NativeV2CliError::Usage(_)));
    }
}

#[test]
fn parser_exposes_the_builtin_templates_and_closed_delivery_choice() {
    assert_eq!(
        parse_native_v2_args(args(&["template", "list"])).assert_value(),
        NativeV2CliCommand::TemplateList
    );
    assert_eq!(
        parse_native_v2_args(args(&["template", "show", "software-change", "--ship"]))
            .assert_value(),
        NativeV2CliCommand::TemplateShow {
            template: BuiltinGraphTemplate::SoftwareChange,
            delivery: TemplateDelivery::Merge,
            json: false,
        }
    );
    assert_eq!(
        parse_native_v2_args(args(&["template", "show", "auto-research", "--push"])).assert_value(),
        NativeV2CliCommand::TemplateShow {
            template: BuiltinGraphTemplate::AutoResearch,
            delivery: TemplateDelivery::Push,
            json: false,
        }
    );
    assert!(parse_native_v2_args(args(&["template", "show", "auto-research", "--pr"])).is_err());

    let run = parse_native_v2_args(args(&[
        "run",
        "--title",
        "Repair checkout",
        "--template",
        "software-change",
        "--pr",
        "--input",
        "input.json",
        "--runtime-config",
        "runtime.json",
    ]))
    .assert_value();
    let run = run_command(run);
    assert_eq!(
        run.selection,
        crate::native_v2_cli::RunSelection::Inline {
            graph: RunGraph::Template {
                template: BuiltinGraphTemplate::SoftwareChange,
                delivery: TemplateDelivery::PullRequest,
                ignore_pr_feedback: false,
            },
            runtime: RunRuntime::Exact(PathBuf::from("runtime.json")),
        }
    );
}

fn run_command(command: NativeV2CliCommand) -> RunCommand {
    match command {
        NativeV2CliCommand::Run(run) => Some(*run),
        _ => None,
    }
    .assert_value_with("run command")
}

#[test]
fn parser_rejects_ambiguous_graph_and_delivery_materialization() {
    let common = [
        "run",
        "--title",
        "Repair checkout",
        "--input",
        "input.json",
        "--runtime-config",
        "runtime.json",
    ];
    for suffix in [
        &["--graph", "graph.json", "--template", "single-worker"][..],
        &["--graph", "graph.json", "--ship"][..],
        &["--template", "single-worker", "--pr"][..],
        &["--template", "software-change", "--pr", "--ship"][..],
    ] {
        let argv = common
            .into_iter()
            .chain(suffix.iter().copied())
            .collect::<Vec<_>>();
        assert!(
            parse_native_v2_args(args(&argv)).is_err(),
            "accepted {argv:?}"
        );
    }
    assert!(parse_native_v2_args(args(&common)).is_err());
}

#[test]
fn branch_override_requires_a_named_target() {
    let error = parse_native_v2_args(args(&[
        "run",
        "--title",
        "Repair checkout",
        "--graph",
        "graph.json",
        "--input",
        "input.json",
        "--runtime-config",
        "runtime.json",
        "--branch",
        "feature",
    ]))
    .assert_error();
    assert!(
        matches!(error, NativeV2CliError::Usage(message) if message.contains("require --target"))
    );
}

#[test]
fn branch_selectors_are_validated_before_target_contact() {
    let argv = [
        "run",
        "--target",
        "prod",
        "--title",
        "Repair checkout",
        "--graph",
        "graph.json",
        "--input",
        "input.json",
        "--runtime-config",
        "runtime.json",
        "--branch",
        "release.lock",
    ];
    assert!(parse_native_v2_args(args(&argv)).is_err());
}

#[test]
fn parser_keeps_capsules_private_and_attach_read_only() {
    let attach = parse_native_v2_args(args(&["attach", "run-7", "exec-2", "--target", "prod"]))
        .assert_value();
    assert!(matches!(attach, NativeV2CliCommand::Attach { .. }));
    assert!(parse_native_v2_args(args(&["capsule", "create"])).is_err());
    assert!(
        parse_native_v2_args(args(&[
            "attach", "run-7", "exec-2", "--target", "prod", "--input", "text",
        ]))
        .is_err()
    );
}

#[test]
fn parser_exposes_named_run_source_overrides() {
    let command = parse_native_v2_args(args(&[
        "run",
        "--target",
        "prod",
        "--title",
        "Repair checkout",
        "--graph",
        "graph.json",
        "--input",
        "input.json",
        "--runtime-config",
        "runtime.json",
        "--repository",
        "open/engine",
        "--branch",
        "main",
        "--revision",
        "0123456789abcdef0123456789abcdef01234567",
    ]))
    .assert_value();
    let run = run_command(command);
    assert_eq!(
        run.repository
            .as_ref()
            .map(crate::native_v2_cli::RunRepository::as_str),
        Some("open/engine")
    );
    assert_eq!(
        run.branch.as_ref().map(SourceBranchId::as_str),
        Some("main")
    );
    assert_eq!(
        run.revision.as_ref().map(SourceRevisionId::as_str),
        Some("0123456789abcdef0123456789abcdef01234567")
    );
}

#[tokio::test]
async fn named_target_commands_delegate_without_interpreting_runtime_configuration() {
    let backend = FakeBackend::default();
    for argv in [
        args(&["target", "add", "prod", "--url", "https://target.example"]),
        args(&["target", "login", "prod"]),
    ] {
        let command = parse_native_v2_args(argv).assert_value();
        execute_native_v2_cli(command, &backend, &mut NeverDetach, &mut Vec::new())
            .await
            .assert_value();
    }
    assert_eq!(
        backend.calls(),
        [
            Call::TargetAdd {
                name: "prod".to_owned(),
                url: "https://target.example".to_owned(),
                direct: false,
            },
            Call::TargetLogin {
                name: "prod".to_owned(),
            },
        ]
    );
}

#[tokio::test]
async fn target_sizes_renders_advertised_table_and_explicit_json() {
    for json in [false, true] {
        let backend = FakeBackend::default();
        let mut argv = args(&["target", "sizes", "prod"]);
        if json {
            argv.push("--json".into());
        }
        let mut output = Vec::new();
        execute_native_v2_cli(
            parse_native_v2_args(argv).assert_value(),
            &backend,
            &mut NeverDetach,
            &mut output,
        )
        .await
        .assert_value();
        assert_eq!(
            backend.calls(),
            [Call::TargetSizes {
                name: "prod".to_owned()
            }]
        );
        if json {
            let result: serde_json::Value = serde_json::from_slice(&output).assert_value();
            assert_eq!(result["default"], "lab-custom-48");
            assert_eq!(result["sizes"][0]["id"], "lab-custom-48");
            assert_eq!(result["sizes"][0]["description"], "48 vCPU, 192 GiB RAM");
        } else {
            let output = String::from_utf8(output).assert_value();
            assert!(output.starts_with("Identifier"));
            assert!(output.contains("lab-custom-48"));
            assert!(output.contains("48 vCPU, 192 GiB RAM"));
        }
    }
}

#[tokio::test]
async fn target_serve_stops_at_the_process_execution_boundary() {
    let command = parse_native_v2_args(args(&[
        "target",
        "serve",
        "--listen",
        "127.0.0.1:8080",
        "--public-origin",
        "http://127.0.0.1:8080",
        "--storage",
        "/tmp/zeroshot-target",
    ]))
    .assert_value();
    let error = execute_native_v2_cli(
        command,
        &FakeBackend::default(),
        &mut NeverDetach,
        &mut Vec::new(),
    )
    .await
    .assert_error();
    assert!(matches!(error, NativeV2CliError::ProcessCommand));
}

#[test]
fn target_serve_accepts_hidden_private_bootstrap_file() {
    let command = parse_native_v2_args(args(&[
        "target",
        "serve",
        "--listen",
        "127.0.0.1:8080",
        "--public-origin",
        "http://127.0.0.1:8080",
        "--storage",
        "/tmp/zeroshot-target",
        "--bootstrap-key-file",
        "/tmp/zeroshot-bootstrap-key",
    ]))
    .assert_value();
    let target = match command {
        NativeV2CliCommand::TargetServe(target) => Some(target),
        _ => None,
    }
    .assert_value_with("target serve command");
    assert_eq!(
        target.bootstrap_key_file,
        Some(PathBuf::from("/tmp/zeroshot-bootstrap-key"))
    );
}

#[test]
fn target_add_requires_an_explicit_direct_flag() {
    let direct = parse_native_v2_args(args(&[
        "target",
        "add",
        "vm",
        "--url",
        "http://127.0.0.1:8080",
        "--direct",
    ]))
    .assert_value();
    assert!(matches!(
        direct,
        NativeV2CliCommand::TargetAdd(TargetAdd { direct: true, .. })
    ));

    let hosted = parse_native_v2_args(args(&[
        "target",
        "add",
        "platform",
        "--url",
        "https://target.example",
    ]))
    .assert_value();
    assert!(matches!(
        hosted,
        NativeV2CliCommand::TargetAdd(TargetAdd { direct: false, .. })
    ));
}

#[tokio::test]
async fn invalid_graph_and_input_fail_before_target_contact() {
    let backend = FakeBackend::default();
    let invalid_graph = FixtureFiles::new(json!({"not":"a graph"}), json!({"task":"ok"}));
    let command = parse_native_v2_args(run_args(
        &invalid_graph.graph,
        &invalid_graph.input,
        &invalid_graph.runtime,
        &["-d"],
    ))
    .assert_value();
    let error = execute_native_v2_cli(command, &backend, &mut NeverDetach, &mut Vec::new())
        .await
        .assert_error();
    assert!(matches!(error, NativeV2CliError::Definition(_)));
    assert!(backend.calls().is_empty());

    let invalid_input = FixtureFiles::new(graph(), json!({"task":7}));
    let command = parse_native_v2_args(run_args(
        &invalid_input.graph,
        &invalid_input.input,
        &invalid_input.runtime,
        &["-d"],
    ))
    .assert_value();
    let error = execute_native_v2_cli(command, &backend, &mut NeverDetach, &mut Vec::new())
        .await
        .assert_error();
    assert!(matches!(error, NativeV2CliError::InitialInput(_)));
    assert!(backend.calls().is_empty());
}

#[tokio::test]
async fn unsupported_graph_profile_fails_before_target_contact() {
    let mut unsupported = graph();
    *unsupported.get_mut("profile").assert_value() = json!("openengine.graph.single-worker/v1");
    let files = FixtureFiles::new(unsupported, json!({"task":"unsupported profile"}));
    let command = parse_native_v2_args(run_args(
        &files.graph,
        &files.input,
        &files.runtime,
        &["-d"],
    ))
    .assert_value();
    let backend = FakeBackend::default();
    let error = rejected_without_backend_contact(command, &backend).await;
    assert!(matches!(error, NativeV2CliError::Usage(_)));
}

#[test]
fn target_serve_diagnostic_json_is_opt_in() {
    for enabled in [false, true] {
        let mut arguments = vec![
            "target",
            "serve",
            "--listen",
            "127.0.0.1:8080",
            "--public-origin",
            "http://127.0.0.1:8080",
            "--storage",
            "/tmp/zeroshot-target",
        ];
        if enabled {
            arguments.push("--operator-diagnostics-json");
        }
        let NativeV2CliCommand::TargetServe(target) =
            parse_native_v2_args(args(&arguments)).assert_value()
        else {
            panic!("target serve")
        };
        assert_eq!(target.operator_diagnostics_json, enabled);
    }
}

#[test]
fn repository_overrides_use_transport_bounds_and_reject_credential_bearing_locators() {
    let parse = |repository: &str| {
        parse_native_v2_args(args(&[
            "run",
            "--target",
            "prod",
            "--title",
            "Git URL bounds",
            "--graph",
            "graph.json",
            "--runtime-config",
            "runtime.json",
            "--input",
            "input.json",
            "--repository",
            repository,
        ]))
    };
    let prefix = "https://forge.example/";
    for length in [256, 2048] {
        let remote = format!("{prefix}{}", "r".repeat(length - prefix.len()));
        let run = run_command(parse(&remote).assert_value());
        assert!(matches!(
            run.repository,
            Some(crate::native_v2_cli::RunRepository::Git(_))
        ));
        assert_eq!(
            run.repository
                .as_ref()
                .map(crate::native_v2_cli::RunRepository::as_str),
            Some(remote.as_str())
        );
    }
    for remote in [
        "https://user:canary@forge.example/repo",
        "https://forge.example/repo?access_token=canary",
        "ext::helper",
        "/local/path",
    ] {
        let error = parse(remote).assert_error().to_string();
        assert!(!error.contains("canary"));
    }
    assert!(parse(&format!("{prefix}{}", "r".repeat(2049 - prefix.len()))).is_err());
}

#[test]
fn source_instance_flags_preserve_opaque_provider_and_require_a_canonical_pair() {
    let parse = |flags: &[&str]| {
        let mut arguments = vec![
            "run",
            "--title",
            "Instance selection",
            "--input",
            "input.json",
            "--profile",
            "local:worker",
        ];
        arguments.extend_from_slice(flags);
        parse_native_v2_args(args(&arguments))
    };
    let run = run_command(
        parse(&[
            "--source-provider",
            "source.future",
            "--source-base-url",
            "https://forge.example.test/git",
        ])
        .assert_value(),
    );
    let selected = run.source_forge.assert_value();
    assert_eq!(selected.provider.as_str(), "source.future");
    assert_eq!(selected.base_url.as_str(), "https://forge.example.test/git");
    for flags in [
        &["--source-provider", "source.github"][..],
        &["--source-base-url", "https://forge.example.test"][..],
        &[
            "--source-provider",
            "source.gitlab",
            "--source-base-url",
            "http://forge.example.test",
        ][..],
        &[
            "--source-provider",
            "source.gitlab",
            "--source-base-url",
            "https://forge.example.test/",
        ][..],
    ] {
        assert!(parse(flags).is_err());
    }
}

#[test]
fn worktrees_are_opt_in_and_local_only() {
    let basic = [
        "run",
        "--title",
        "change",
        "--input",
        "task.json",
        "--profile",
        "local:change",
    ];
    for (extra, expected) in [
        (vec![], None),
        (vec!["--worktree"], Some(LocalWorktreeBase::Local)),
        (
            vec!["--worktree", "--worktree-base", "remote"],
            Some(LocalWorktreeBase::Remote),
        ),
        (
            vec!["--worktree", "--worktree-base", "local"],
            Some(LocalWorktreeBase::Local),
        ),
    ] {
        let command =
            parse_native_v2_args(args(&[basic.as_slice(), &extra].concat())).assert_value();
        let NativeV2CliCommand::Run(run) = command else {
            panic!("run expected");
        };
        assert_eq!(run.worktree, expected);
    }
    for extra in [
        vec!["--worktree-base", "remote"],
        vec!["--worktree", "--target", "platform"],
        vec!["--worktree", "--worktree-base", "other"],
    ] {
        assert!(parse_native_v2_args(args(&[basic.as_slice(), &extra].concat())).is_err());
    }
}

#[test]
fn suspension_and_vector_commands_parse() {
    for args in [
        vec!["suspend", "run-1"],
        vec!["vectors", "run-1", "--limit", "2"],
        vec!["vectors", "show", "run-1", "vector-1"],
    ] {
        assert!(
            parse_native_v2_args(args.iter().map(std::ffi::OsString::from)).is_ok(),
            "{args:?}"
        );
    }
    for limit in ["0", "101"] {
        assert!(
            parse_native_v2_args(
                ["vectors", "run-1", "--limit", limit].map(std::ffi::OsString::from)
            )
            .is_err()
        );
    }
}

#[test]
fn steer_parser_requires_exactly_one_text_source() {
    for (source, expected) in [
        (vec!["direction"], SteerText::Text("direction".into())),
        (
            vec!["--text-file", "direction.txt"],
            SteerText::File("direction.txt".into()),
        ),
        (vec!["--text-stdin"], SteerText::Stdin),
    ] {
        let mut argv = vec!["steer", "run-1", "--target", "prod"];
        argv.extend(source);
        assert_eq!(
            parse_native_v2_args(args(&argv)).assert_value(),
            NativeV2CliCommand::Steer {
                node: None,
                run: RunSelector {
                    part_id: None,
                    controller: Default::default(),
                    run_id: RunId::new("run-1"),
                    target: Some("prod".into())
                },
                text: expected,
                networks: vec![],
                mode: openengine_cluster_protocol::SteeringMode::Standing,
            }
        );
    }
    for argv in [
        vec!["steer", "run-1"],
        vec!["steer", "run-1", "text", "--text-stdin"],
        vec!["steer", "run-1", "--text-file", "a", "--text-stdin"],
    ] {
        assert!(parse_native_v2_args(args(&argv)).is_err());
    }
}

#[test]
fn steer_parser_targets_one_agent_node() {
    let command = parse_native_v2_args(args(&[
        "steer",
        "run-1",
        "--node",
        "e2e_tester",
        "direction",
    ]))
    .assert_value();
    assert!(
        matches!(command, NativeV2CliCommand::Steer { node: Some(node),
        mode: openengine_cluster_protocol::SteeringMode::Standing, .. }
        if node.as_str() == "e2e_tester")
    );
    let command = parse_native_v2_args(args(&[
        "steer",
        "run-1",
        "--node",
        "worker",
        "--mode",
        "once",
        "--text-stdin",
        "--target",
        "prod",
    ]))
    .assert_value();
    assert!(
        matches!(command, NativeV2CliCommand::Steer { node: Some(node),
        mode: openengine_cluster_protocol::SteeringMode::Once, text: SteerText::Stdin, .. }
        if node.as_str() == "worker")
    );
    for options in [
        vec!["--node", "worker", "--network", "team"],
        vec!["--network", "team", "--node", "worker"],
        vec!["--node", "bad/name"],
        vec!["--node", ""],
        vec!["--node", "worker", "--node", "other"],
    ] {
        let mut argv = vec!["steer", "run-1", "direction"];
        argv.extend(options);
        assert!(parse_native_v2_args(args(&argv)).is_err());
    }
}

#[test]
fn steer_usage_names_the_run_id_before_the_text_source() {
    use clap::CommandFactory;
    let mut command = Cli::command();
    let usage = command
        .find_subcommand_mut("steer")
        .assert_value()
        .render_usage()
        .to_string();
    assert_eq!(
        usage,
        "Usage: zeroshot steer [OPTIONS] <RUN_ID> <TEXT|--text-file <FILE>|--text-stdin>"
    );
}

#[test]
fn resume_runtime_file_forms_are_optional_and_mutually_exclusive() {
    for flag in ["--runtime-config", "--uniform-runtime-config"] {
        let command = parse_native_v2_args(args(&[
            "resume",
            "prior",
            flag,
            "replacement.json",
            "--controller",
            "contained",
        ]))
        .assert_value();
        let NativeV2CliCommand::Resume(command) = command else {
            panic!("expected resume");
        };
        assert_eq!(
            command.run.controller,
            crate::native_v2_cli::local::LocalControllerMode::Contained
        );
        assert!(matches!((&command.runtime,flag),
            (Some(RunRuntime::Exact(path)),"--runtime-config") |
            (Some(RunRuntime::Uniform(path)),"--uniform-runtime-config") if path == std::path::Path::new("replacement.json")));
    }
    assert!(
        parse_native_v2_args(args(&[
            "resume",
            "prior",
            "--runtime-config",
            "exact.json",
            "--uniform-runtime-config",
            "uniform.json"
        ]))
        .is_err()
    );
}

#[test]
fn controller_policy_is_local_and_applies_to_every_launch_path() {
    use crate::native_v2_cli::local::LocalControllerMode::{Contained, Detached};

    for mut argv in [
        vec![
            "run",
            "--title",
            "contained",
            "--template",
            "single-worker",
            "--input",
            "input.json",
            "--uniform-runtime-config",
            "runtime.json",
        ],
        vec!["resume", "run-1"],
        vec!["answer", "run-1", "--input", "answer.json"],
    ] {
        assert_eq!(
            parse_native_v2_args(args(&argv))
                .assert_value()
                .local_controller_mode(),
            Detached
        );
        argv.extend(["--controller", "contained"]);
        assert_eq!(
            parse_native_v2_args(args(&argv))
                .assert_value()
                .local_controller_mode(),
            Contained
        );
        *argv.last_mut().unwrap() = "detached";
        assert_eq!(
            parse_native_v2_args(args(&argv))
                .assert_value()
                .local_controller_mode(),
            Detached
        );
        *argv.last_mut().unwrap() = "automatic";
        assert!(parse_native_v2_args(args(&argv)).is_err());
        *argv.last_mut().unwrap() = "contained";
        argv.extend(["--target", "remote"]);
        assert!(parse_native_v2_args(args(&argv)).is_err());
    }
}

#[test]
fn inbox_opaque_request_ids_round_trip_through_show_and_answer() {
    for request_id in ["question", "-opaque-request"] {
        let show = parse_native_v2_args(args(&[
            "inbox",
            "show",
            "run-1",
            "--request-id",
            request_id,
        ]))
        .assert_value();
        assert!(
            matches!(show, NativeV2CliCommand::InboxShow(_, Some(id)) if id.as_str() == request_id)
        );
        let answer = parse_native_v2_args(args(&[
            "answer",
            "run-1",
            "--request-id",
            request_id,
            "--input",
            "answer.json",
        ]))
        .assert_value();
        assert!(
            matches!(answer, NativeV2CliCommand::Answer { request_id: Some(id), .. } if id.as_str() == request_id)
        );
    }
    assert!(matches!(
        parse_native_v2_args(args(&["inbox", "show", "run-1"])).assert_value(),
        NativeV2CliCommand::InboxShow(_, None)
    ));
}
