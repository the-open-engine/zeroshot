use super::*;

/// The limit for real Git commands, which no assertion here depends on. Under the cleared
/// environment of `local_git_command` the first Git launch of a test process has taken more than
/// five seconds on the hosted macOS runners.
const GIT_FIXTURE_DEADLINE: Duration = Duration::from_secs(60);

#[cfg(target_os = "linux")]
#[tokio::test]
async fn supervised_git_preserves_nonzero_status_output_and_redaction() {
    use crate::native_v2_portable_controller::ControllerLease;
    let temporary = tempfile::tempdir().unwrap();
    let workspace = temporary.path().canonicalize().unwrap();
    let _lease =
        ControllerLease::acquire_workspace(&workspace.join("git.lock"), &workspace).unwrap();
    let mut command = Command::new("/bin/sh");
    command.args([
        "-c",
        "printf revision; printf private-test-value >&2; exit 37",
    ]);
    let output = capture_workspace_git(
        (command, Some(&workspace)),
        GIT_FIXTURE_DEADLINE,
        &["private-test-value".to_owned()],
        None,
    )
    .await
    .unwrap();
    assert_eq!(output.stdout(), "revision");
    assert_eq!(output.diagnostic().exit_status, Some(37));
    assert_eq!(output.diagnostic().stderr, "[REDACTED]");
    assert!(!output.diagnostic().cleanup_unconfirmed);
}

#[cfg(unix)]
#[tokio::test]
async fn private_input_and_early_output_drain_concurrently() {
    let mut command = Command::new("python3");
    command.args(["-c", "import sys; sys.stdout.write('x'*262144); sys.stdout.flush(); data=sys.stdin.buffer.read(); print(len(data))"]);
    let input = vec![b'p'; 262144];
    let output = capture_sensitive_with_input(&mut command, Duration::from_secs(5), &[], &input)
        .await
        .unwrap()
        .require_success()
        .unwrap();
    assert!(!output.stdout_truncated());
    assert!(output.stdout().starts_with(&"x".repeat(262144)));
    assert!(output.stdout().ends_with("262144\n"));
    assert!(output.diagnostic().stdout_truncated);
}

fn failure(stderr: impl Into<String>) -> GitCommandFailure {
    GitCommandFailure {
        command: "git fetch".into(),
        working_directory: "/workspace".into(),
        exit_status: Some(1),
        stdout: String::new(),
        stderr: stderr.into(),
        stdout_truncated: false,
        stderr_truncated: false,
        context: Box::<str>::default(),
        timed_out: false,
        cleanup_unconfirmed: false,
        classification: None,
    }
}

fn http_failure(status: u16) -> GitCommandFailure {
    failure(format!(
        "fatal: unable to access 'https://github.com/acme/project': The requested URL returned error: {status}"
    ))
}

#[test]
fn push_rejection_requires_complete_status_for_the_exact_ref() {
    let revision = "a".repeat(40);
    let branch = "zeroshot/run";
    let rejected = format!("!\t{revision}:refs/heads/{branch}\t[remote rejected] (content rule)\n");
    let mut diagnostic = failure("");
    diagnostic.stdout.clone_from(&rejected);
    diagnostic.classify_stdout(&rejected, true, str::to_owned);
    assert!(diagnostic.push_rejection(branch, &revision).is_some());
    assert!(diagnostic.push_rejection("other", &revision).is_none());
    assert!(diagnostic.push_rejection(branch, &"b".repeat(40)).is_none());
    diagnostic.classify_stdout(&rejected, false, str::to_owned);
    assert!(diagnostic.push_rejection(branch, &revision).is_none());
    for stdout in [
        format!("remote: {rejected}"),
        rejected.replace("!\t", " \t"),
        format!("!\t{revision}:refs/heads/{branch}\t\n"),
        format!("{rejected}{rejected}"),
        "fatal: transport failed\n".to_owned(),
    ] {
        diagnostic.classify_stdout(&stdout, true, str::to_owned);
        assert!(
            diagnostic.push_rejection(branch, &revision).is_none(),
            "{stdout}"
        );
    }
}

#[test]
fn push_rejection_ignores_other_refs_but_requires_one_matching_status() {
    let revision = "a".repeat(40);
    let branch = "zeroshot/run";
    let rejected = format!("!\t{revision}:refs/heads/{branch}\t[remote rejected] (branch rule)\n");
    let tag = "!\trefs/tags/other:refs/tags/other\t[remote rejected] (tag rule)\n";
    let mut diagnostic = failure("");
    for stdout in [
        format!("{tag}{rejected}"),
        format!("{rejected}{tag}"),
        format!("{tag}{tag}{rejected}"),
    ] {
        diagnostic.classify_stdout(&stdout, true, str::to_owned);
        assert_eq!(
            diagnostic.push_rejection(branch, &revision).unwrap().1,
            "[remote rejected] (branch rule)"
        );
    }
    for stdout in [tag.to_owned(), format!("{tag}{rejected}{rejected}")] {
        diagnostic.classify_stdout(&stdout, true, str::to_owned);
        assert!(diagnostic.push_rejection(branch, &revision).is_none());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn push_rejection_matches_raw_ref_and_reason_before_credential_redaction() {
    let revision = "a".repeat(40);
    let branch = "zeroshot/private-branch";
    let secrets = [
        revision.clone(),
        branch.to_owned(),
        "secret-one".to_owned(),
        "secret-two".to_owned(),
    ];
    let mut fingerprints = Vec::new();
    for reason in ["secret-one", "secret-two"] {
        let stdout = format!(
            "!\trefs/tags/other:refs/tags/other\t[remote rejected] (other rule)\n\
             !\t{revision}:refs/heads/{branch}\t[remote rejected] ({reason})"
        );
        let mut command = Command::new("/bin/sh");
        command.args([
            "-c",
            "printf '%s\\n' \"$1\"; exit 1",
            "push-fixture",
            &stdout,
        ]);
        let diagnostic = capture_with_secrets(&mut command, Duration::from_secs(5), &secrets)
            .await
            .unwrap()
            .require_success()
            .unwrap_err();
        let (fingerprint, summary) = diagnostic.push_rejection(branch, &revision).unwrap();
        assert_eq!(summary, "[remote rejected] ([REDACTED])");
        fingerprints.push(fingerprint);
        let printable = format!("{diagnostic:?}\n{diagnostic}");
        for secret in &secrets {
            assert!(!printable.contains(secret), "{printable}");
        }
    }
    assert_ne!(fingerprints[0], fingerprints[1]);
}

#[test]
fn truncated_output_cannot_retain_a_partial_secret() {
    let captured = CapturedBytes {
        bytes: b"safe credential-val".to_vec(),
        truncated: true,
    };
    let (text, truncated) = sanitize(captured, &["credential-value".to_owned()]);
    assert_eq!(text, "safe ");
    assert!(truncated);
}

#[test]
fn overlapping_secret_values_are_redacted_as_complete_values() {
    let username = "git-user";
    let password = "git-user-secret-canary";
    let output = format!("username={username} password={password}");
    for secrets in [
        [username.to_owned(), password.to_owned()],
        [password.to_owned(), username.to_owned()],
    ] {
        let sanitized = sanitize(
            CapturedBytes {
                bytes: output.as_bytes().to_vec(),
                truncated: false,
            },
            &secrets,
        );
        assert_eq!(
            sanitized,
            ("username=[REDACTED] password=[REDACTED]".to_owned(), false),
            "secret insertion order must not expose part of a longer value"
        );
    }
}

#[test]
fn authentication_classification_accepts_only_http_credentials_failures() {
    assert!(http_failure(401).authentication_failed());
    for credential in ["Username", "Password"] {
        assert!(
            failure(format!(
                "fatal: could not read {credential} for 'https://github.com': terminal prompts disabled"
            ))
            .authentication_failed()
        );
    }
    for stderr in [
        "fatal: Authentication failed for 'https://github.com/acme/project'",
        "fatal: could not read Username for 'ssh://github.com': terminal prompts disabled",
        "fatal: could not read Username for 'https://github.com': another reason",
        "remote: Permission to acme/project denied",
    ] {
        assert_eq!(
            failure(stderr).authentication_failed(),
            stderr.starts_with("fatal: Authentication failed"),
            "{stderr}"
        );
    }
}

#[test]
fn policy_classification_accepts_only_definitive_forge_refusals() {
    for refusal in [
        "remote: error: GH006: Protected branch update failed for refs/heads/zeroshot/v2-run.",
        "remote: - Cannot create ref due to creations being restricted.",
        "remote: - Cannot update this protected ref.",
        "remote: Write access to repository not granted.",
        "remote: Permission to acme/project.git denied to delivery-bot.",
        "remote: GitLab: You are not allowed to push code to protected branches on this project.",
        "remote: GitLab: You are not allowed to create protected branches on this project.",
        "remote: GitLab: You can only use an existing protected branch ref as the basis of a new \
         protected branch.",
        "remote: GitLab: You can only create protected branches using the web interface and API.",
        "remote: You are not allowed to push code to this project.",
        "remote: GitLab: You are not allowed to push code to this project.",
        "remote: You are not allowed to upload code.",
        "remote: You are not allowed to upload code for this project.",
        "remote: This deploy key does not have write access to this project.",
        "ERROR: Permission to acme/project.git denied to delivery-bot.",
        "ERROR: Permission to acme/project.git denied to acme/other-project.",
        "ERROR: The key you are authenticating with has been marked as read only.",
    ] {
        let failure = failure(format!(
            "{refusal}        \nfatal: Could not read from remote repository."
        ));
        assert!(failure.policy_rejected(), "{refusal}");
        assert!(!failure.authentication_failed(), "{refusal}");
        assert!(!failure.retryable_transport(), "{refusal}");
    }
    for stderr in [
        "remote: pre-receive hook declined: refs/heads/zeroshot/v2-run is protected",
        "remote: Permission to modify protected files denied to delivery-bot.",
        "ERROR: Repository not found.",
        "remote: GitLab: The repository is temporarily read-only. Please try again later.",
        " ! [remote rejected] zeroshot/v2-run (protected branch hook declined)",
        "remote: error: GH013: Repository rule violations found for refs/heads/zeroshot/v2-run.",
        "remote: - Push cannot contain secrets",
        "fatal: unable to access 'https://github.com/acme/project': The requested URL returned error: 403",
    ] {
        assert!(!failure(stderr).policy_rejected(), "{stderr}");
    }
}

#[test]
fn retryable_transport_classification_is_narrow_and_complete() {
    for status in [429, 500, 503, 599] {
        assert!(http_failure(status).retryable_transport(), "HTTP {status}");
    }
    for status in [400, 401, 422, 600] {
        assert!(!http_failure(status).retryable_transport(), "HTTP {status}");
    }
    for message in [
        "Could not resolve host: github.com",
        "Failed to connect to github.com port 443",
        "Connection timed out",
        "Recv failure: Connection reset by peer",
        "Empty reply from server",
    ] {
        assert!(
            failure(format!(
                "fatal: unable to access 'https://github.com/acme/project': {message}"
            ))
            .retryable_transport(),
            "{message}"
        );
    }
    assert!(!failure("fatal: repository not found").retryable_transport());
    assert!(!failure("Could not resolve host: github.com").retryable_transport());

    let mut timed_out = failure("");
    timed_out.timed_out = true;
    assert!(timed_out.retryable_transport());
}

#[test]
fn success_and_operator_diagnostics_preserve_bounded_command_context() {
    let mut succeeded = failure("warning");
    succeeded.exit_status = Some(0);
    succeeded.stderr_truncated = true;
    succeeded.context = "trusted delivery".into();
    let diagnostic = succeeded.operator_stderr();
    assert!(diagnostic.contains("stderr (truncated):\nwarning"));
    assert!(diagnostic.contains("command: git fetch"));
    assert!(diagnostic.contains("workingDirectory: /workspace"));
    assert!(diagnostic.contains("trusted delivery"));
    assert!(succeeded.require_success().is_ok());

    let contextual = super::super::SourceDeliveryError::from(failure("repository refused"))
        .with_context("pushing managed branch");
    assert!(matches!(
        &contextual,
        super::super::SourceDeliveryError::Command(_)
    ));
    assert!(contextual.to_string().contains("repository refused"));
    assert!(contextual.to_string().contains("pushing managed branch"));
    assert!(!contextual.retryable_operation());
}

#[cfg(unix)]
#[tokio::test]
async fn raw_failure_is_bounded_and_credentials_are_redacted() {
    let mut command = Command::new("/bin/sh");
    command
        .env_clear()
        .env("GH_TOKEN", "credential-value")
        .args([
            "-c",
            "printf 'unfamiliar error: %s' \"$GH_TOKEN\" >&2; printf 'output'; exit 17",
        ]);
    let output = capture(&mut command, Duration::from_secs(1))
        .await
        .expect("command exited");
    assert_eq!(output.exit_status, Some(17));
    assert_eq!(output.stdout, "output");
    assert_eq!(output.stderr, "unfamiliar error: [REDACTED]");
    assert!(output.require_success().is_err());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn cancellation_stops_the_owned_git_helper_process() {
    use crate::native_v2_candidate::test_support::TestGitRepository;
    let repository = TestGitRepository::delivery();
    let marker = repository.root.path().join("helper-pid");
    let mut command = Command::new("/bin/sh");
    command
        .args([
            "-c",
            "/usr/bin/sleep 30 & printf '%s' $! > \"$1\"; wait",
            "git-helper",
        ])
        .arg(&marker);
    let task = tokio::spawn(async move { capture(&mut command, Duration::from_secs(30)).await });
    tokio::time::timeout(Duration::from_secs(2), async {
        while !marker.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("helper started");
    let pid = std::fs::read_to_string(marker).expect("helper PID");
    task.abort();
    assert!(task.await.expect_err("capture cancelled").is_cancelled());
    assert_helper_stopped(&pid).await;
}

#[cfg(target_os = "linux")]
async fn assert_helper_stopped(pid: &str) {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let status = std::fs::read_to_string(format!("/proc/{pid}/stat"));
            if status
                .as_ref()
                .map_or(true, |text| text.split_whitespace().nth(2) == Some("Z"))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("helper stopped after capture cancellation");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn completed_commands_cannot_leave_background_helpers_mutating_the_workspace() {
    for status in [0, 17] {
        let mut command = Command::new("/bin/sh");
        command.args([
            "-c",
            &format!("/usr/bin/sleep 30 >/dev/null 2>&1 & printf '%s' $!; exit {status}"),
        ]);
        let output = capture(&mut command, Duration::from_secs(2))
            .await
            .expect("command exited");
        assert_eq!(output.exit_status, Some(status));
        assert_helper_stopped(&output.stdout).await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn helper_pipe_inheritance_preserves_the_main_exit_status() {
    let mut command = Command::new("/bin/sh");
    // The search path finds `sleep` on every Unix. macOS has none in `/usr/bin`, and a helper
    // that never starts holds no pipe.
    command.args(["-c", "(sleep 30) & exit 17"]);
    let started = std::time::Instant::now();
    let outcome = capture(&mut command, Duration::from_secs(10))
        .await
        .expect("confirmed descendant cleanup must close inherited pipes");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(outcome.exit_status, Some(17));
    assert!(!outcome.timed_out);
    assert!(!outcome.cleanup_unconfirmed);
}

/// A command that has exited and is not reaped yet leaves its process group with nothing to
/// signal. macOS refuses the kill for such a group, and that refusal once failed the command.
#[cfg(unix)]
#[tokio::test]
async fn cleanup_accepts_a_process_group_whose_only_member_has_exited() {
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", "exit 17"])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let (mut child, group) = spawn_contained(&mut command, None).expect("contained command starts");
    let pid = child.id().expect("unreaped child has a PID");
    // Wait for the exit without reaping the child: its group then holds one exited member.
    let mut exited = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
    while unsafe {
        libc::waitid(
            libc::P_PID,
            pid,
            exited.as_mut_ptr(),
            libc::WEXITED | libc::WNOWAIT,
        )
    } != 0
    {
        let error = std::io::Error::last_os_error();
        assert_eq!(error.raw_os_error(), Some(libc::EINTR), "{error}");
    }
    let cleanup = terminate_process_tree(&group.tree, &mut child).await;
    assert_eq!(cleanup.error, None);
    assert!(cleanup.cleanup.proves_tree_empty());
    assert_eq!(
        cleanup.exit_status.and_then(|status| status.code()),
        Some(17)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn cleanup_confirms_empty_group_across_rapid_dying_helpers_without_path() {
    for _ in 0..32 {
        let mut command = Command::new("/bin/sh");
        command.env_clear().args(["-c", "(exit 0) & exit 0"]);
        let outcome = capture(&mut command, Duration::from_secs(10))
            .await
            .expect("rapid dying helper must not trigger unconfirmed cleanup");
        assert_eq!(outcome.exit_status, Some(0));
        assert!(!outcome.timed_out);
        assert!(!outcome.cleanup_unconfirmed);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn sensitive_capture_keeps_protocol_streams_private_and_errors_sanitized() {
    let stdout = "private-protocol-output-marker";
    let stderr = "private-protocol-error-marker";
    let secrets = [stdout.to_owned(), stderr.to_owned()];
    for status in [0, 17] {
        let mut command = Command::new("/bin/sh");
        command.env_clear().args([
            "-c",
            &format!("printf '{stdout}'; printf '{stderr}' >&2; exit {status}"),
        ]);
        let output = capture_sensitive(&mut command, Duration::from_secs(1), &secrets)
            .await
            .expect("fixture exits with confirmed cleanup");
        for diagnostic in [format!("{output}"), format!("{output:?}")] {
            assert!(!diagnostic.contains(stdout));
            assert!(!diagnostic.contains(stderr));
        }
        assert_eq!(output.stderr(), Some(stderr));
        assert_eq!(output.diagnostic().stdout, "[REDACTED]");
        assert_eq!(output.diagnostic().stderr, "[REDACTED]");
        assert!(!output.stdout_truncated());
        if status == 0 {
            assert_eq!(
                output
                    .require_success()
                    .expect("successful protocol output")
                    .stdout(),
                stdout
            );
        } else {
            let error = output
                .require_success()
                .expect_err("failed command is diagnostic-only");
            assert_eq!(error.stdout, "[REDACTED]");
            assert_eq!(error.stderr, "[REDACTED]");
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn redaction_cannot_change_authentication_http_or_retry_evidence() {
    for (stderr, secret, status, authentication, retryable) in [
        (
            "fatal: Authentication failed for 'https://forge.invalid/project'",
            "a",
            None,
            true,
            false,
        ),
        (
            "fatal: could not read Username for 'https://forge.invalid': terminal prompts disabled",
            "a",
            None,
            true,
            false,
        ),
        (
            "fatal: unable to access 'https://forge.invalid/project': The requested URL returned error: 401",
            "401",
            Some(401),
            true,
            false,
        ),
        (
            "fatal: unable to access 'https://forge.invalid/project': The requested URL returned error: 503",
            "503",
            Some(503),
            false,
            true,
        ),
        (
            "fatal: unable to access 'https://forge.invalid/project': Could not resolve host: forge.invalid",
            "a",
            None,
            false,
            true,
        ),
    ] {
        let mut command = Command::new("/bin/sh");
        command.env_clear().args([
            "-c",
            "printf '%s' \"$1\" >&2; exit 17",
            "classification-fixture",
            stderr,
        ]);
        let failure =
            capture_with_secrets(&mut command, Duration::from_secs(1), &[secret.to_owned()])
                .await
                .expect("fixture exits with confirmed cleanup")
                .require_success()
                .expect_err("fixture emits a Git failure");
        assert_eq!(failure.http_status(), status);
        assert_eq!(failure.authentication_failed(), authentication);
        assert_eq!(failure.retryable_transport(), retryable);
        assert!(failure.stderr.contains("[REDACTED]"));
        assert!(!failure.stderr.contains(secret));
        let mut unconfirmed = failure;
        unconfirmed.cleanup_unconfirmed = true;
        assert!(!unconfirmed.retryable_transport());
    }
}

#[test]
fn redaction_never_rescans_markers_or_duplicate_native_secret_aliases() {
    let aliases = vec!["E".to_owned(); 20];
    assert_eq!(redact("E", &aliases), "[REDACTED]");
    assert_eq!(
        redact(
            "value=E E",
            &["E".to_owned(), "REDACTED".to_owned(), "E".to_owned()],
        ),
        "value=[REDACTED] [REDACTED]"
    );
    assert_eq!(
        redact("value=é界 é", &["é".to_owned(), "é界".to_owned()]),
        "value=[REDACTED] [REDACTED]"
    );
    let (text, truncated) = sanitize(
        CapturedBytes {
            bytes: vec![b'E'; MAX_DIAGNOSTIC_BYTES],
            truncated: false,
        },
        &aliases,
    );
    assert!(truncated);
    assert_eq!(text.len(), MAX_DIAGNOSTIC_BYTES);
    assert!("[REDACTED]".repeat(MAX_DIAGNOSTIC_BYTES).starts_with(&text));
}

#[test]
fn native_credential_names_follow_the_operating_system_case_rules() {
    for name in [
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "FORGE_PASSWORD",
        "FORGE_API_KEY",
        "GIT_USERNAME",
    ] {
        assert!(native_credential_name(name), "{name}");
        assert_eq!(
            native_credential_name(&name.to_ascii_lowercase()),
            cfg!(windows),
            "{name}"
        );
    }
    for name in [
        "PATH",
        "GIT_CONFIG_COUNT",
        "TOKENIZER",
        "FORGE_TOKEN_EXPIRES_AT",
    ] {
        assert!(!native_credential_name(name), "{name}");
    }
}

#[tokio::test]
async fn native_credentials_are_private_protocol_bytes_but_never_printable_diagnostics() {
    let root = tempfile::tempdir().unwrap();
    for name in [
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "FORGE_PASSWORD",
        "FORGE_API_KEY",
        "GIT_USERNAME",
    ]
    .into_iter()
    .chain(cfg!(windows).then_some("gItHuB_tOkEn"))
    {
        let value = format!("native-{name}-canary");
        let mut command = local_git_command(Path::new("git"), root.path());
        command.env(name, &value).args([
            "-c",
            &format!("probe.value={value}"),
            "config",
            "--get",
            "probe.value",
        ]);
        let output = capture_sensitive(&mut command, GIT_FIXTURE_DEADLINE, &[])
            .await
            .unwrap()
            .require_success()
            .unwrap();
        assert_eq!(output.stdout().trim(), value);
        assert!(output.diagnostic().stdout.contains("[REDACTED]"));
        for printable in [
            format!("{output}"),
            format!("{output:?}"),
            output.diagnostic().operator_stderr(),
        ] {
            assert!(!printable.contains(&value), "{name}: {printable}");
        }
    }
}

#[tokio::test]
async fn failing_git_filter_redacts_all_native_credential_fields() {
    let repository = crate::native_v2_candidate::test_support::TestGitRepository::candidate();
    std::fs::write(
        repository.workspace.join(".gitattributes"),
        "filtered.txt filter=canary\n",
    )
    .unwrap();
    std::fs::write(repository.workspace.join("filtered.txt"), "input\n").unwrap();
    let fields = [
        ("GITHUB_TOKEN", "caller-github-token-canary"),
        ("FORGE_PASSWORD", "caller-password-canary"),
        ("FORGE_API_KEY", "caller-api-key-canary"),
    ];
    let mut command = local_git_command(Path::new("git"), &repository.workspace);
    command.envs(fields).args([
        "-c", "filter.canary.clean=printf '%s\\n' \"$GITHUB_TOKEN\" \"$FORGE_PASSWORD\" \"$FORGE_API_KEY\" >&2; exit 1",
        "-c", "filter.canary.required=true", "add", "filtered.txt",
    ]);
    let output = capture(&mut command, GIT_FIXTURE_DEADLINE).await.unwrap();
    assert_ne!(output.exit_status, Some(0));
    assert!(output.stderr.contains("[REDACTED]"));
    for (_, secret) in fields {
        assert!(!format!("{output} {output:?}").contains(secret));
    }
}

#[tokio::test]
async fn fixed_identity_wins_over_global_and_environment_git_configuration() {
    for environment_config in [false, true] {
        let repository = crate::native_v2_candidate::test_support::TestGitRepository::candidate();
        let mut command = local_git_command(Path::new("git"), &repository.workspace);
        if environment_config {
            let entries = [
                ("author.name", "Caller Author"),
                ("author.email", "author@example.invalid"),
                ("committer.name", "Caller Committer"),
                ("committer.email", "committer@example.invalid"),
            ];
            command.env("GIT_CONFIG_COUNT", entries.len().to_string());
            for (index, (key, value)) in entries.into_iter().enumerate() {
                command
                    .env(format!("GIT_CONFIG_KEY_{index}"), key)
                    .env(format!("GIT_CONFIG_VALUE_{index}"), value);
            }
        } else {
            let config = repository.root.child("caller.gitconfig");
            std::fs::write(&config, "[author]\nname=Caller Author\nemail=author@example.invalid\n[committer]\nname=Caller Committer\nemail=committer@example.invalid\n").unwrap();
            command.env("GIT_CONFIG_GLOBAL", config);
        }
        command.args(["commit", "--allow-empty", "--message", "fixed identity"]);
        capture(&mut command, GIT_FIXTURE_DEADLINE)
            .await
            .unwrap()
            .require_success()
            .unwrap();
        assert_eq!(
            crate::native_v2_candidate::test_support::git_output(
                &repository.workspace,
                &["show", "-s", "--format=%an <%ae>|%cn <%ce>"]
            ),
            "Zeroshot <delivery@zeroshot.invalid>|Zeroshot <delivery@zeroshot.invalid>"
        );
    }
}

#[test]
fn azure_push_policy_matches_only_the_intended_ref_before_redaction() {
    let mut failure = failure("");
    failure.classify_stdout("!\t123:refs/heads/main\t[remote rejected] (TF402455: Pushes to this branch are not permitted; you must use a pull request to update this branch.)",true,|_| "redacted".into());
    failure.classify_branch_policy("other", "123");
    assert!(!failure.policy_rejected());
    failure.classify_branch_policy("main", "123");
    assert!(failure.policy_rejected());
}
