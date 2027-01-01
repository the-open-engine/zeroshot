#[cfg(unix)]
use openengine_cluster_testkit::assertions::AssertError;
use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::{Value, json};
#[cfg(unix)]
use std::collections::BTreeSet;

use super::*;
use crate::harnesses::{HarnessBuildContext, HarnessHost, HarnessRegistry};
use crate::native_v2_admission::NativeV2Admission;
use crate::native_v2_candidate::test_support::{TestDirectory, full_graph, git, success_node};

#[path = "tests/git_environment.rs"]
mod git_environment;
#[path = "tests/worktrees.rs"]
mod worktrees;

fn local_request(run_id: RunId) -> PreparedRunRequest {
    let intent = serde_json::from_value(json!({
        "title": "Hermetic local preparation",
        "graph": full_graph(vec![success_node()]),
        "initialInput": null,
        "runtime": {
            "harness": "codex",
            "provider": "openai",
            "size": "small",
            "nodes": {}
        },
        "submissionKey": "hermetic-local-preparation"
    }))
    .assert_value();
    PreparedRunRequest {
        environment_ref: None,
        requests: None,
        context_sources: Vec::new(),
        run_id,
        intent,
        connections: BTreeMap::new(),
        github_token: Some("github-token".to_owned()),
        git_credentials: None,
        cwd: None,
        worktree: None,
        source_connection: None,
        source: None,
        profile: None,
    }
}

fn worker_step() -> Value {
    json!({
        "kind": "step",
        "name": "worker",
        "worker": "agent.worker@1",
        "instructions": "Implement the worker node.",
        "input": { "kind": "null" },
        "output": { "kind": "null" },
        "inputBindings": [],
        "writeBindings": [],
        "timeoutMs": 1000,
        "attempts": 1
    })
}

fn reviewer_step() -> Value {
    json!({
        "kind": "verifier",
        "name": "reviewer",
        "worker": "agent.reviewer@1",
        "instructions": "Review the worker node.",
        "input": { "kind": "null" },
        "output": { "kind": "null" },
        "inputBindings": [],
        "writeBindings": [],
        "timeoutMs": 1000,
        "attempts": 1,
        "signals": {},
        "diagnostic": { "kind": "null" }
    })
}

async fn admitted_with(runtime: Value, mut children: Vec<Value>) -> AdmittedRun {
    children.push(success_node());
    let submission = serde_json::from_value(json!({
        "title": "Local harness lanes",
        "graph": full_graph(children),
        "initialInput": null,
        "runtime": runtime,
        "source": {
            "repository": "open-engine/zeroshot",
            "branch": "main",
            "revision": "0123456789abcdef0123456789abcdef01234567"
        },
        "submissionKey": "local-harness-lanes"
    }))
    .assert_value();
    NativeV2Admission.admit(submission).await.assert_value()
}

async fn admitted_for(harness: &str, provider: &str) -> AdmittedRun {
    admitted_with(
        json!({
            "harness": harness,
            "provider": provider,
            "size": "small",
            "nodes": {
                "worker": { "kind": "agent", "model": "provider-owned-model" }
            }
        }),
        vec![worker_step()],
    )
    .await
}

fn local_environment(root: &TestDirectory) -> BTreeMap<String, String> {
    BTreeMap::from([
        (
            "HOME".to_owned(),
            root.child("home").to_string_lossy().into_owned(),
        ),
        ("PATH".to_owned(), "/custom/bin".to_owned()),
        (
            "CODEX_HOME".to_owned(),
            root.child("codex").to_string_lossy().into_owned(),
        ),
        (
            "COPILOT_HOME".to_owned(),
            root.child("copilot").to_string_lossy().into_owned(),
        ),
        ("LANG".to_owned(), "C.UTF-8".to_owned()),
    ])
}

fn single_lane(lanes: Vec<NativeV2HarnessConfig>) -> NativeV2HarnessConfig {
    let count = lanes.len();
    let Ok([lane]) = <[NativeV2HarnessConfig; 1]>::try_from(lanes) else {
        panic!("expected exactly one lane configuration, got {count}");
    };
    lane
}

fn assert_local_harness_paths(context: &HarnessBuildContext, expected: (&Path, &Path, &Path)) {
    let (workspace, runtime_home, home) = expected;
    assert_eq!(context.workspace, workspace);
    assert_eq!(context.runtime_home, runtime_home);
    assert_eq!(context.search_path, "/custom/bin");
    let HarnessHost::Local {
        home: local_home,
        environment,
    } = &context.host
    else {
        panic!("a local adapter must receive local native context");
    };
    assert_eq!(local_home.as_deref(), Some(home));
    assert_eq!(
        environment.get("PATH").map(String::as_str),
        Some("/custom/bin")
    );
}

#[test]
fn local_preparation_snapshots_optional_git_identity_and_accepts_generic_sources() {
    let root = TestDirectory::new("local-git-preparation");
    git(root.path(), &["init", "--initial-branch=main"]);
    git(root.path(), &["config", "user.name", "Zeroshot Test"]);
    git(
        root.path(),
        &["config", "user.email", "zeroshot@example.invalid"],
    );
    std::fs::write(root.child("README.md"), b"local fixture\n").assert_value();
    git(root.path(), &["add", "README.md"]);
    git(root.path(), &["commit", "-m", "fixture"]);
    git(
        root.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/open-engine/zeroshot.git",
        ],
    );
    let nested = root.child("nested");
    std::fs::create_dir(&nested).assert_value();
    let run_id = RunId::new("0199f33f-3b44-7d21-9000-000000000041");

    let prepared =
        prepare_local_run(local_request(run_id.clone()), &nested, Path::new("git")).assert_value();
    assert_eq!(prepared.run_id, run_id);
    assert_eq!(prepared.delivery_run_id, prepared.run_id);
    assert_eq!(
        prepared.workspace,
        std::fs::canonicalize(root.path()).assert_value()
    );
    assert_eq!(
        prepared
            .submission
            .source
            .as_ref()
            .unwrap()
            .repository
            .as_str(),
        "open-engine/zeroshot"
    );
    assert_eq!(
        prepared.submission.source.as_ref().unwrap().branch.as_str(),
        "main"
    );
    assert_eq!(prepared.github_token.as_deref(), Some("github-token"));

    git(root.path(), &["checkout", "--detach"]);
    assert!(
        local_resolved_source(&nested, Path::new("git"))
            .assert_value()
            .1
            .is_none()
    );
    assert!(matches!(
        resolved_git_source(root.path(), Path::new("git"), None),
        Err(LocalCompositionError::DetachedHead { branch }) if branch == "main"
    ));
    git(root.path(), &["checkout", "main"]);
    git(
        root.path(),
        &[
            "remote",
            "set-url",
            "origin",
            "https://example.invalid/open-engine/zeroshot.git",
        ],
    );
    let source = local_resolved_source(&nested, Path::new("git"))
        .assert_value()
        .1
        .unwrap();
    let remote = source.remote.unwrap();
    assert_eq!(
        remote.url.as_str(),
        "https://example.invalid/open-engine/zeroshot.git"
    );
    assert!(remote.forge.is_none());
}

#[tokio::test]
async fn local_harness_contract_materializes_each_native_lane_without_processes() {
    let root = TestDirectory::new("local-harness-contract");
    let workspace = root.child("workspace");
    let runtime_home = root.child("runtime");
    let home = root.child("home");
    let environment = local_environment(&root);
    let registry = HarnessRegistry::local();
    for descriptor in registry.descriptors() {
        for provider in descriptor.providers {
            let config = single_lane(
                local_lanes(
                    &admitted_for(descriptor.id, provider).await,
                    &workspace,
                    &runtime_home,
                    &environment,
                )
                .assert_value(),
            );
            let context = &config.context;
            assert_eq!(config.lane().harness_name(), descriptor.id);
            assert_eq!(config.lane().provider_name(), *provider);
            assert_eq!(context.executable, PathBuf::from(descriptor.executable));
            assert_local_harness_paths(context, (&workspace, &runtime_home, &home));
        }
    }
}

#[tokio::test]
async fn local_lanes_build_one_configuration_per_effective_lane_from_shared_inputs() {
    let root = TestDirectory::new("local-harness-lanes");
    let workspace = root.child("workspace");
    let runtime_home = root.child("runtime");
    let home = root.child("home");
    let environment = local_environment(&root);
    let admitted = admitted_with(
        json!({
            "harness": "codex",
            "provider": "openai",
            "size": "small",
            "nodes": {
                "worker": { "kind": "agent", "model": "provider-owned-model" },
                "reviewer": {
                    "kind": "agent",
                    "lane": { "harness": "claude", "provider": "anthropic" },
                    "model": "provider-owned-model"
                }
            }
        }),
        vec![worker_step(), reviewer_step()],
    )
    .await;

    let lanes = local_lanes(&admitted, &workspace, &runtime_home, &environment).assert_value();
    assert_eq!(lanes.len(), 2);
    for (harness, provider) in [("codex", "openai"), ("claude", "anthropic")] {
        let config = lanes
            .iter()
            .find(|config| config.lane().harness_name() == harness)
            .assert_value();
        let context = &config.context;
        assert_eq!(config.lane().provider_name(), provider);
        assert_eq!(context.executable, PathBuf::from(harness));
        assert_local_harness_paths(context, (&workspace, &runtime_home, &home));
    }
}

#[tokio::test]
async fn local_lanes_are_empty_for_a_plan_without_agent_nodes() {
    let root = TestDirectory::new("local-harness-no-agents");
    let admitted = admitted_with(
        json!({
            "harness": "codex",
            "provider": "openai",
            "size": "small",
            "nodes": {}
        }),
        Vec::new(),
    )
    .await;

    let lanes = local_lanes(
        &admitted,
        &root.child("workspace"),
        &root.child("runtime"),
        &local_environment(&root),
    )
    .assert_value();
    assert!(lanes.is_empty());
}

#[test]
fn local_search_path_prefers_the_captured_nonempty_path() {
    let captured = LocalHarnessEnvironment::new(BTreeMap::from([(
        "PATH".to_owned(),
        "/custom/bin".to_owned(),
    )]));
    assert_eq!(local_search_path(&captured), "/custom/bin");

    for environment in [
        BTreeMap::new(),
        BTreeMap::from([("PATH".to_owned(), String::new())]),
    ] {
        let environment = LocalHarnessEnvironment::new(environment);
        assert_eq!(
            local_search_path(&environment),
            default_search_path(&environment)
        );
    }
}

fn joined_search_path(entries: &[&Path]) -> BTreeMap<String, String> {
    let path = std::env::join_paths(entries).assert_value();
    BTreeMap::from([("PATH".to_owned(), path.to_string_lossy().into_owned())])
}

#[test]
fn an_absolute_search_path_does_not_depend_on_the_working_directory() {
    let root = TestDirectory::new("search-path-absolute");
    let absolute = joined_search_path(&[root.path(), &root.child("bin")]);
    assert!(!search_path_depends_on_working_directory(&absolute));

    for environment in [
        BTreeMap::new(),
        BTreeMap::from([("PATH".to_owned(), String::new())]),
    ] {
        assert!(!search_path_depends_on_working_directory(&environment));
    }
}

#[test]
fn an_empty_or_relative_search_path_entry_depends_on_the_working_directory() {
    let root = TestDirectory::new("search-path-relative");
    for entry in ["", "bin"] {
        let environment = joined_search_path(&[Path::new(entry), root.path()]);
        assert!(search_path_depends_on_working_directory(&environment));
    }
}

fn codex_plan(nodes: Value) -> RuntimePlan {
    serde_json::from_value(json!({
        "harness": "codex",
        "provider": "openai",
        "size": "small",
        "nodes": nodes
    }))
    .assert_value()
}

fn mixed_lane_plan() -> RuntimePlan {
    codex_plan(json!({
        "worker": { "kind": "agent", "model": "provider-owned-model" },
        "reviewer": {
            "kind": "agent",
            "lane": { "harness": "claude", "provider": "anthropic" },
            "model": "provider-owned-model"
        }
    }))
}

fn search_directory(root: &TestDirectory) -> (PathBuf, BTreeMap<String, String>) {
    let bin = root.child("bin");
    std::fs::create_dir(&bin).assert_value();
    let environment = BTreeMap::from([("PATH".to_owned(), bin.to_string_lossy().into_owned())]);
    (bin, environment)
}

fn install_executable(directory: &Path, name: &str) {
    #[cfg(unix)]
    openengine_cluster_testkit::fixture::write_executable(
        &directory.join(name),
        "#!/bin/sh\nexit 0\n",
        0o755,
    )
    .assert_value();
    #[cfg(windows)]
    std::fs::write(directory.join(format!("{name}.cmd")), "@exit /b 0\r\n").assert_value();
}

#[cfg(unix)]
#[test]
fn pi_executable_override_non_utf8_is_local_only() {
    use std::os::unix::ffi::OsStringExt as _;

    const CHILD: &str = "ZEROSHOT_TEST_PI_CAPTURE_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let directory = std::env::current_dir().assert_value();
        assert!(matches!(
            capture_local_native_environment(&directory),
            Err(LocalCompositionError::NativeEnvironment)
        ));
        let registered = capture_registered_native_environment(&directory).assert_value();
        assert!(!registered.contains_key(PI_BIN_ENV));
        return;
    }
    let module = module_path!().split_once("::").assert_value().1;
    let output = Command::new(std::env::current_exe().assert_value())
        .env_clear()
        .env(CHILD, "1")
        .env(PI_BIN_ENV, std::ffi::OsString::from_vec(vec![0xff]))
        .args([
            "--exact",
            &format!("{module}::pi_executable_override_non_utf8_is_local_only"),
        ])
        .output()
        .assert_value();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn pi_executable_override_selects_the_same_binary_for_probe_and_launch() {
    use openengine_cluster_testkit::fixture::write_executable;

    let root = TestDirectory::new("pi-executable");
    let (bin, mut environment) = search_directory(&root);
    let admitted = admitted_for("pi", "openai").await;
    let runtime = &admitted.runtime;
    let lane = |env: &BTreeMap<String, String>| {
        single_lane(local_lanes(&admitted, root.path(), &root.child("runtime"), env).assert_value())
    };
    install_executable(&bin, "pi");
    assert_eq!(lane(&environment).context.executable, Path::new("pi"));
    check_lane_versions(runtime, &environment, root.path(), None)
        .await
        .assert_error();

    let selected = root.child("my pi");
    write_executable(&selected, "#!/bin/sh\n[ \"$*\" = --version ] || exit 91\n[ -z \"${ZEROSHOT_PI_BIN+x}\" ] || exit 92\necho 1.12.0\n", 0o755).assert_value();
    environment.insert(PI_BIN_ENV.into(), selected.to_string_lossy().into_owned());
    check_lane_versions(runtime, &environment, root.path(), None)
        .await
        .assert_value();
    let context = lane(&environment).context;
    assert_eq!(context.executable, selected);
    let HarnessHost::Local {
        environment: child, ..
    } = &context.host
    else {
        panic!("expected local Pi");
    };
    assert!(child.get(PI_BIN_ENV).is_none());
    std::fs::remove_file(bin.join("pi")).assert_value();
    check_lane_executables(runtime, &environment, root.path()).assert_value();

    install_executable(root.path(), "other pi");
    let unsupported = root.child("other pi").to_string_lossy().into_owned();
    environment.insert(PI_BIN_ENV.into(), unsupported.clone());
    let error = check_lane_versions(runtime, &environment, root.path(), None)
        .await
        .assert_error();
    assert!(error.to_string().contains(PI_BIN_ENV));
    assert!(!error.to_string().contains(&unsupported));
}

#[cfg(unix)]
#[tokio::test]
async fn pi_executable_override_rejects_invalid_paths_without_fallback() {
    let root = TestDirectory::new("pi-invalid");
    let (bin, mut environment) = search_directory(&root);
    install_executable(&bin, "pi");
    let admitted = admitted_for("pi", "openai").await;
    let file = root.child("not-executable");
    std::fs::write(&file, b"").assert_value();
    for path in [
        PathBuf::new(),
        PathBuf::from("bin/pi"),
        root.child("missing"),
        bin.clone(),
        file,
        bin.join("pi --flag"),
    ] {
        environment.insert(PI_BIN_ENV.into(), path.to_string_lossy().into_owned());
        assert!(matches!(
            check_lane_executables(&admitted.runtime, &environment, root.path()),
            Err(LocalCompositionError::InvalidPiExecutable)
        ));
    }
    install_executable(&bin, "claude");
    install_executable(&bin, "codex");
    check_lane_executables(&mixed_lane_plan(), &environment, root.path()).assert_value();
}

#[test]
fn lane_executables_pass_when_every_lane_finds_its_executable() {
    let root = TestDirectory::new("lane-executables-present");
    let (bin, environment) = search_directory(&root);
    install_executable(&bin, "codex");
    install_executable(&bin, "claude");

    check_lane_executables(&mixed_lane_plan(), &environment, root.path()).assert_value();
}

// Only Unix restricts lookup to the captured PATH; Windows retains native fallback searches.
#[cfg(unix)]
#[test]
fn a_missing_lane_executable_names_the_first_such_lane_and_its_executable() {
    let root = TestDirectory::new("lane-executables-missing");
    let (bin, environment) = search_directory(&root);
    let mut missing = BTreeSet::new();
    for _ in 0..2 {
        let error =
            check_lane_executables(&mixed_lane_plan(), &environment, root.path()).assert_error();
        let LocalCompositionError::MissingLaneExecutable { lane, executable } = &error else {
            panic!("missing executables must return the lane and required program");
        };
        assert_eq!(lane.harness_name(), *executable);
        assert_eq!(
            error.to_string(),
            format!("lane {lane} needs the `{executable}` executable on PATH")
        );
        assert!(missing.insert(lane.harness_name().to_owned()));
        install_executable(&bin, executable);
    }
    assert_eq!(
        missing,
        BTreeSet::from(["claude".to_owned(), "codex".to_owned()])
    );
    check_lane_executables(&mixed_lane_plan(), &environment, root.path()).assert_value();
}

#[test]
fn a_plan_without_agent_nodes_needs_no_lane_executable() {
    let root = TestDirectory::new("lane-executables-none");
    let (_bin, environment) = search_directory(&root);

    check_lane_executables(&codex_plan(json!({})), &environment, root.path()).assert_value();
}

#[cfg(unix)]
#[test]
fn an_empty_path_entry_finds_lane_executables_in_the_directory_the_harness_starts_in() {
    let root = TestDirectory::new("lane-executables-empty-entry");
    let (bin, _) = search_directory(&root);
    let workspace = root.child("workspace");
    std::fs::create_dir(&workspace).assert_value();
    let environment = BTreeMap::from([("PATH".to_owned(), format!(":{}", bin.display()))]);

    let plan = mixed_lane_plan();
    assert!(matches!(
        check_lane_executables(&plan, &environment, &workspace).assert_error(),
        LocalCompositionError::MissingLaneExecutable { .. }
    ));

    let registry = HarnessRegistry::local();
    for lane in plan.lanes() {
        install_executable(
            &workspace,
            registry.descriptor(&lane).assert_value().executable,
        );
    }
    check_lane_executables(&plan, &environment, &workspace).assert_value();
    assert!(check_lane_executables(&plan, &environment, root.path()).is_err());
}

fn forge_source(url: &str, provider: &str) -> ResolvedSource {
    serde_json::from_value(json!({
        "repository": "open-engine/zeroshot",
        "branch": "main",
        "revision": "0123456789abcdef0123456789abcdef01234567",
        "remote": {
            "url": url,
            "forge": { "provider": provider, "repository": "open-engine/zeroshot" }
        }
    }))
    .assert_value()
}

fn github_source() -> ResolvedSource {
    forge_source(
        "https://github.com/open-engine/zeroshot.git",
        "source.github",
    )
}

#[cfg(unix)]
fn delivery_submission(source: &ResolvedSource) -> RunSubmission {
    serde_json::from_value(json!({
        "title": "Local delivery programs",
        "graph": full_graph(vec![
            crate::native_v2_candidate::test_support::git_delivery_node(),
            success_node(),
        ]),
        "initialInput": null,
        "runtime": {
            "harness": "codex",
            "provider": "openai",
            "size": "small",
            "nodes": { "deliver": { "kind": "git_delivery" } }
        },
        "source": source,
        "submissionKey": "local-delivery-programs"
    }))
    .assert_value()
}

#[cfg(unix)]
#[test]
fn delivery_pins_git_from_the_captured_search_path() {
    let root = TestDirectory::new("delivery-programs-pinned");
    let (bin, environment) = search_directory(&root);
    install_executable(&bin, "git");

    let program = local_delivery_git(&environment, root.path()).assert_value();
    assert_eq!(program, bin.join("git"));
}

// Only Unix restricts lookup to the captured PATH; Windows retains native fallback searches.
#[cfg(unix)]
#[test]
fn github_delivery_only_requires_git_on_the_captured_search_path() {
    let root = TestDirectory::new("delivery-programs-missing");
    let (bin, environment) = search_directory(&root);
    let submission = delivery_submission(&github_source());

    let error = check_delivery_executables(&submission, &environment, root.path()).assert_error();
    assert_eq!(
        error.to_string(),
        "Git delivery needs the `git` executable on PATH"
    );

    install_executable(&bin, "git");
    check_delivery_executables(&submission, &environment, root.path()).assert_value();

    let without_delivery = RunSubmission {
        graph: full_graph(vec![success_node()]),
        ..submission
    };
    check_delivery_executables(&without_delivery, &BTreeMap::new(), root.path()).assert_value();
}

#[test]
fn parses_canonical_github_remote_forms() {
    for remote in [
        "https://github.com/open-engine/zeroshot.git",
        "ssh://git@github.com/open-engine/zeroshot.git",
        "git@github.com:open-engine/zeroshot.git",
    ] {
        assert_eq!(
            crate::source_code_provider::adapters::core::github_repository_reference(remote)
                .as_deref(),
            Some("open-engine/zeroshot")
        );
    }
    assert!(
        crate::source_code_provider::adapters::core::github_repository_reference(
            "https://example.com/open-engine/zeroshot.git"
        )
        .is_none()
    );
    assert!(
        crate::source_code_provider::adapters::core::github_repository_reference(
            "https://github.com/extra/open-engine/zeroshot"
        )
        .is_none()
    );
}

#[test]
fn local_preparation_rejects_context_repositories_before_resolving_source() {
    let mut request = local_request(RunId::new("target-only-context"));
    request.intent.environment = Some(
        serde_json::from_value(json!({"contextRepositories": [{"repository":"acme/library"}]}))
            .assert_value(),
    );
    assert!(matches!(
        prepare_local_run(
            request,
            Path::new("/nonexistent"),
            Path::new("/nonexistent")
        ),
        Err(LocalCompositionError::ContextRequiresTarget)
    ));
}

#[test]
fn relative_harness_home_overrides_resolve_against_the_invoking_directory() {
    let invoking = Path::new("/invoking/dir");
    let mut environment = LocalHarnessEnvironment::new(BTreeMap::from([
        ("CODEX_HOME".to_owned(), "codex".to_owned()),
        ("CLAUDE_CONFIG_DIR".to_owned(), "claude".to_owned()),
        ("COPILOT_HOME".to_owned(), "copilot".to_owned()),
        (
            "COPILOT_PROVIDERS_CONFIG".to_owned(),
            "providers.json".to_owned(),
        ),
        ("PI_CODING_AGENT_DIR".to_owned(), "pi".to_owned()),
        ("GH_CONFIG_DIR".to_owned(), "gh".to_owned()),
        ("GLAB_CONFIG_DIR".to_owned(), "glab".to_owned()),
        ("PATH".to_owned(), "/usr/bin".to_owned()),
    ]));
    resolve_relative_home_overrides(&mut environment, invoking).assert_value();

    for (name, relative) in [
        ("CODEX_HOME", "codex"),
        ("CLAUDE_CONFIG_DIR", "claude"),
        ("COPILOT_HOME", "copilot"),
        ("COPILOT_PROVIDERS_CONFIG", "providers.json"),
        ("PI_CODING_AGENT_DIR", "pi"),
        ("GH_CONFIG_DIR", "gh"),
        ("GLAB_CONFIG_DIR", "glab"),
    ] {
        let expected = invoking.join(relative);
        assert_eq!(
            environment.get(name).map(String::as_str),
            expected.to_str(),
            "{name} must resolve against the invoking directory"
        );
    }
    // An unrelated name, and an already-absolute override, are left untouched.
    assert_eq!(
        environment.get("PATH").map(String::as_str),
        Some("/usr/bin")
    );

    let mut absolute = LocalHarnessEnvironment::new(BTreeMap::from([(
        "PI_CODING_AGENT_DIR".to_owned(),
        "/absolute/pi".to_owned(),
    )]));
    resolve_relative_home_overrides(&mut absolute, invoking).assert_value();
    assert_eq!(
        absolute.get("PI_CODING_AGENT_DIR").map(String::as_str),
        Some("/absolute/pi")
    );
}

#[test]
fn a_bare_repository_is_a_plain_folder_but_cannot_supply_git_delivery() {
    let root = TestDirectory::new("bare-local-source");
    git(root.path(), &["init", "--bare", "--initial-branch", "main"]);
    let (workspace, source) = local_resolved_source(root.path(), Path::new("git")).assert_value();
    assert_eq!(workspace, std::fs::canonicalize(root.path()).assert_value());
    assert!(source.is_none());
    assert!(matches!(
        resolved_git_source(root.path(), Path::new("git"), None),
        Err(LocalCompositionError::DeliverySourceRequired)
    ));
}

#[test]
fn selected_local_cwd_discovers_a_registered_contributed_forge() {
    use crate::source_code_provider::adapters::contributed::registration_tests::{
        HTTPS_REMOTE, SSH_REMOTE, assert_source,
    };
    let repo = crate::native_v2_candidate::test_support::TestGitRepository::delivery();
    let nested = repo.workspace.join("nested");
    std::fs::create_dir(&nested).assert_value();
    let invoking = TestDirectory::new("contribution-invoker");
    for remote in [HTTPS_REMOTE, SSH_REMOTE] {
        git(&repo.workspace, &["remote", "set-url", "origin", remote]);
        let mut request = local_request(RunId::new("contribution-discovery"));
        request.cwd = Some(nested.clone());
        let (workspace, source) =
            prepare_local_source(&request, invoking.path(), Path::new("git")).assert_value();
        assert_eq!(
            workspace,
            std::fs::canonicalize(&repo.workspace).assert_value()
        );
        let source = source.assert_value();
        assert_source(&source, remote);
        assert_eq!(source.revision.as_str(), repo.base);
        crate::source_code_provider::adapters::core::validate_delivery_source(
            &source,
            &[crate::source_code_provider::SourceCapability::PullRequest],
        )
        .assert_value();
    }
}

#[test]
fn local_git_source_uses_remote_upstream_and_rejects_ambiguous_or_stale_selection() {
    let repo = crate::native_v2_candidate::test_support::TestGitRepository::delivery();
    git(&repo.workspace, &["branch", "--unset-upstream"]);
    git(
        &repo.workspace,
        &[
            "remote",
            "set-url",
            "origin",
            "https://forge.example/team/primary.git",
        ],
    );
    let mirror = "ssh://git@forge.example/team/mirror.git";
    git(&repo.workspace, &["remote", "add", "mirror", mirror]);
    assert!(matches!(
        resolved_git_source(&repo.workspace, Path::new("git"), None),
        Err(LocalCompositionError::AmbiguousRemote)
    ));
    assert!(
        local_resolved_source(&repo.workspace, Path::new("git"))
            .assert_value()
            .1
            .is_none()
    );

    git(&repo.workspace, &["config", "branch.main.remote", "mirror"]);
    git(
        &repo.workspace,
        &["config", "branch.main.merge", "refs/heads/release"],
    );
    let connection = openengine_cluster_protocol::ConnectionKey::new("source-only").assert_value();
    let source = resolved_git_source(&repo.workspace, Path::new("git"), Some(connection.clone()))
        .assert_value();
    assert_eq!(source.repository.as_str(), mirror);
    assert_eq!(source.branch.as_str(), "release");
    assert_eq!(source.revision.as_str(), repo.base);
    let remote = source.remote.assert_value();
    assert_eq!(remote.url.as_str(), mirror);
    assert_eq!(remote.connection, Some(connection));
    assert!(remote.forge.is_none());

    git(&repo.workspace, &["config", "branch.main.remote", "gone"]);
    assert!(matches!(
        resolved_git_source(&repo.workspace, Path::new("git"), None),
        Err(LocalCompositionError::RepositoryIdentity)
    ));
    assert!(
        local_resolved_source(&repo.workspace, Path::new("git"))
            .assert_value()
            .1
            .is_none()
    );
    git(&repo.workspace, &["config", "branch.main.remote", "."]);
    assert!(matches!(
        resolved_git_source(&repo.workspace, Path::new("git"), None),
        Err(LocalCompositionError::AmbiguousRemote)
    ));
    git(&repo.workspace, &["remote", "remove", "origin"]);
    let source = resolved_git_source(&repo.workspace, Path::new("git"), None).assert_value();
    assert_eq!(source.branch.as_str(), "main");
    assert_eq!(source.remote.assert_value().url.as_str(), mirror);

    git(&repo.workspace, &["config", "branch.main.remote", "mirror"]);
    git(
        &repo.workspace,
        &["config", "branch.main.merge", "refs/tags/release"],
    );
    let source = resolved_git_source(&repo.workspace, Path::new("git"), None).assert_value();
    assert_eq!(source.branch.as_str(), "main");
}

#[test]
fn local_git_source_keeps_long_transport_identity_stable_without_losing_locator() {
    let repo = crate::native_v2_candidate::test_support::TestGitRepository::delivery();
    let remote = format!("https://forge.example/{}/project.git", "nested/".repeat(50));
    git(&repo.workspace, &["remote", "set-url", "origin", &remote]);
    let source = resolved_git_source(&repo.workspace, Path::new("git"), None).assert_value();
    assert!(source.repository.as_str().len() <= 255);
    assert_eq!(source.remote.as_ref().assert_value().url.as_str(), remote);
    let repeated = resolved_git_source(&repo.workspace, Path::new("git"), None).assert_value();
    assert_eq!(source.repository, repeated.repository);
    let other = format!("https://forge.example/{}/other.git", "nested/".repeat(50));
    git(&repo.workspace, &["remote", "set-url", "origin", &other]);
    let changed = resolved_git_source(&repo.workspace, Path::new("git"), None).assert_value();
    assert_ne!(source.repository, changed.repository);
    assert_eq!(changed.remote.assert_value().url.as_str(), other);
}

#[cfg(unix)]
#[test]
fn local_git_metadata_rejects_invalid_records_and_bounds_untrusted_output() {
    let root = TestDirectory::new("bounded-local-git-output");
    let program = root.child("git-metadata-fixture");
    for script in [
        "printf ignored; exit 1",
        "printf '\\377'",
        "head -c 16385 /dev/zero",
    ] {
        openengine_cluster_testkit::fixture::write_executable(
            &program,
            format!("#!/bin/sh\n{script}\n"),
            0o700,
        )
        .assert_value();
        assert!(git_output(&program, root.path(), &[]).is_err());
    }
    for script in [
        "printf ''",
        "printf 'first\\nsecond\\n'",
        "printf 'first\\000second'",
    ] {
        openengine_cluster_testkit::fixture::write_executable(
            &program,
            format!("#!/bin/sh\n{script}\n"),
            0o700,
        )
        .assert_value();
        assert!(git_line(&program, root.path(), &[]).is_err());
    }
    openengine_cluster_testkit::fixture::write_executable(
        &program,
        "#!/bin/sh\nprintf 'valid-metadata\\r\\n'\n",
        0o700,
    )
    .assert_value();
    assert_eq!(
        git_line(&program, root.path(), &[]).assert_value(),
        "valid-metadata"
    );
}

#[path = "tests/comments.rs"]
mod comments;

#[cfg(unix)]
#[tokio::test]
async fn steer_memory_off_local_composition_installs_both_lanes_without_added_prompt_or_store() {
    use crate::native_v2_candidate::test_support::NodeRequestFixture;
    let root = TestDirectory::new("local-steer-carriers");
    let bin = root.child("bin");
    let workspace = root.child("workspace");
    std::fs::create_dir(&bin).assert_value();
    std::fs::create_dir(&workspace).assert_value();
    let script = r#"#!/usr/bin/env python3
import json, os, pathlib, sys
if '--version' in sys.argv:
    print('2.1.318 (Claude Code)' if pathlib.Path(sys.argv[0]).name == 'claude' else 'codex-cli 0.225.0')
    sys.exit(0)
if 'app-server' in sys.argv:
    for line in sys.stdin:
        request = json.loads(line)
        method = request['method']
        if method == 'initialized': continue
        if method in ('config/read', 'configRequirements/read'): sys.exit(1)
        result = {}
        if method == 'account/login/start': result = {'type':'apiKey'}
        if method in ('thread/start', 'thread/resume'): result = {'thread':{'id':'memory-fixture'}}
        if method == 'turn/start':
            name = os.environ['ZEROSHOT_NODE_NAME']
            pathlib.Path(name + '.launch').write_text(json.dumps(sys.argv[1:]))
            with pathlib.Path(name + '.prompt').open('a') as capture:
                capture.write(request['params']['input'][0]['text'] + '\n')
            sys.exit(17)
        print(json.dumps({'id':request['id'],'result':result}), flush=True)
    sys.exit(0)
if '--help' in sys.argv or '--safe-mode' in sys.argv: sys.exit(1)
name = os.environ['ZEROSHOT_NODE_NAME']
pathlib.Path(name + '.launch').write_text(json.dumps(sys.argv[1:]))
# Claude Code reads its prompt as one stream-json line; its stdin stays open while the turn runs.
claude = pathlib.Path(sys.argv[0]).name == 'claude'
pathlib.Path(name + '.prompt').write_text(sys.stdin.readline() if claude else sys.stdin.read())
sys.exit(17)
"#;
    for program in ["codex", "claude"] {
        openengine_cluster_testkit::fixture::write_executable(
            &bin.join(program),
            openengine_cluster_testkit::fixture::python3_script(script),
            0o700,
        )
        .assert_value();
    }
    let admitted = admitted_with(json!({
        "harness":"codex","provider":"openai","size":"small",
        "activeMemory":{"repository":false,"graph":false},
        "nodes":{"worker":{"kind":"agent","model":"fixture"},"reviewer":{"kind":"agent","lane":{"harness":"claude","provider":"anthropic"},"model":"fixture"}}
    }),vec![worker_step(),reviewer_step()]).await;
    let environment = BTreeMap::from([
        ("PATH".into(), format!("{}:/usr/bin:/bin", bin.display())),
        (
            "HOME".into(),
            root.child("home").to_string_lossy().into_owned(),
        ),
    ]);
    let storage = root.child("storage");
    let memory = root.child("memory");
    let run = RunId::new("local-steer-carriers");
    let runner = build_local_process_candidate(LocalProcessCandidateRequest {
        delivery_receipt: None,
        admitted: &admitted,
        delivery_run_id: run.clone(),
        adopt_existing_delivery: false,
        workspace: &workspace,
        local_branch: None,
        storage: &storage,
        memory_storage: Some(&memory),
        github_token: None,
        github_token_file: None,
        delivery_validator: None,
        git_credentials: None,
        native_environment: &environment,
    })
    .assert_value();
    for (node, execution, instructions) in [
        ("worker", 1, "Implement the worker node."),
        ("reviewer", 2, "Review the worker node."),
    ] {
        let binding = admitted.runtime.nodes()
            [&openengine_cluster_protocol::NodeName::new(node).assert_value()]
            .clone();
        let mut handle = runner
            .start(
                NodeRequestFixture {
                    run_id: run.as_str(),
                    node,
                    node_instance: execution,
                    execution,
                    worker: &format!("agent.{node}@1"),
                    instructions,
                    input: Value::Null,
                    binding,
                    environment: BTreeMap::new(),
                }
                .into_request(),
            )
            .await
            .assert_value();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(10), handle.completion())
            .await
            .assert_value();
        let prompt =
            std::fs::read_to_string(workspace.join(format!("{node}.prompt"))).assert_value();
        assert!(
            prompt.contains(instructions),
            "{node} did not receive authored instructions"
        );
        assert!(!prompt.contains("<steer>") && !prompt.contains("<active_memory>"));
        let launch =
            std::fs::read_to_string(workspace.join(format!("{node}.launch"))).assert_value();
        assert!(launch.contains("PreToolUse"));
    }
    assert!(!memory.exists());
    runner.close_run(&run).await;
}
