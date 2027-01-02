use super::*;
use crate::execution::platform::{FileAccess, private_file};
use crate::native_v2_cli::{
    DirectCredentials, DirectTarget, NamedRunSource, tests::support::prepared_review_fixture,
};
use openengine_cluster_protocol::{
    GitRemoteUrl, ResolvedGitRemote, TargetExecutionCapabilities as Capabilities, TargetRunRequest,
};
use serde_json::{Value, json};

fn set_store(root: &Path, values: Value) {
    let file = private_file(&root.join("connections.json"), FileAccess::ReadWrite).assert_value();
    file.set_len(0).assert_value();
    serde_json::to_writer(file, &values).assert_value();
}

fn request(delivery: TemplateDelivery) -> PreparedRunRequest {
    let (_, mut request) = named_comment_request("https://github.com/acme/project/issues/42");
    let graph = BuiltinGraphTemplate::SoftwareChange
        .materialize(delivery)
        .assert_value();
    request.intent.runtime = uniform("codex", "openai")
        .materialize(
            &graph,
            PullRequestFeedback::Ignore,
            Some(BuiltinGraphTemplate::SoftwareChange),
        )
        .assert_value();
    request.intent.graph = graph;
    request.intent.initial_input = json!({"task":"Fix the bug"});
    request.source = Some(NamedRunSource {
        dirty: false,
        resolved: prepared_review_fixture().source,
    });
    request
}

fn prepare(
    mut request: PreparedRunRequest,
    target: &Capabilities,
    store: &Path,
    shell: impl Fn(&str) -> Option<OsString>,
) -> Result<(DirectCredentials, TargetRunRequest), NativeV2CliError> {
    let mut selection = direct::Selection::prepare(
        DirectTarget {
            registration_id: "original".into(),
            capabilities: target.clone(),
        },
        &mut request.intent.runtime,
        request.intent.environment.as_ref(),
    )?;
    selection.store = store.canonicalize().assert_value();
    selection.finish(&mut request, &shell)?;
    let submission = crate::native_v2_local::local_submission(
        &request.intent,
        request.source.map(|s| s.resolved),
    );
    let frame = serde_json::from_value(json!({
        "runId": request.run_id, "submission":submission, "connections":request.connections,
        "githubToken":request.github_token, "gitCredentials":request.git_credentials,
    }))
    .assert_value();
    Ok((request.direct_credentials.assert_value(), frame))
}

#[test]
fn saved_credentials_rotate_and_checkout_does_not_become_a_node_or_resume_credential() {
    let root = tempfile::tempdir().assert_value();
    let target = Capabilities::default();
    let write = |value| {
        set_store(
            root.path(),
            json!({
                "openai":{"OPENAI_API_KEY":value,"UNRELATED":"secret-extra"},
                "github":{"GH_TOKEN":value}
            }),
        )
    };
    write("secret-before");
    let (plan, frame) = prepare(
        request(TemplateDelivery::None),
        &target,
        root.path(),
        |_| None,
    )
    .assert_value();
    assert!(frame.connections.is_empty());
    assert!(frame.github_token.is_none());
    let encoded = serde_json::to_string(&(&plan, &frame)).assert_value();
    assert!(!encoded.contains("secret-"));
    let (plan, frame): (DirectCredentials, TargetRunRequest) =
        serde_json::from_str(&encoded).assert_value();
    for value in ["secret-before", "secret-rotated"] {
        write(value);
        let mut wire = frame.clone();
        plan.materialize(&mut wire, &target).assert_value();
        assert_eq!(
            json!(wire.connections),
            json!({"openai":{"OPENAI_API_KEY":value}})
        );
        assert_eq!(wire.github_token.as_deref(), Some(value));
        assert!(wire.github_token_checkout_only);
        let mut requirements =
            serde_json::from_value(json!({"openai":["OPENAI_API_KEY"]})).assert_value();
        assert_eq!(
            plan.resume(&mut requirements, false).assert_value(),
            wire.connections
        );
        assert!(requirements.is_empty());
    }
    let mut wider =
        serde_json::from_value(json!({"openai":["OPENAI_API_KEY","UNRELATED"]})).assert_value();
    assert!(plan.resume(&mut wider, false).is_err());
    let mut changed = frame.clone();
    changed.submission.initial_input = json!({"task":"Different"});
    assert!(plan.materialize(&mut changed, &target).is_err());
    set_store(
        root.path(),
        json!({"openai":{"OPENAI_API_KEY":"still-present"}}),
    );
    assert!(plan.materialize(&mut frame.clone(), &target).is_err());
    // A retained workspace requires no new primary checkout. Do not widen that credential
    // into a general-purpose GitHub token during recovery.
    let mut retained = serde_json::from_value(json!({"openai":["OPENAI_API_KEY"]})).assert_value();
    assert_eq!(
        json!(plan.resume(&mut retained, false).assert_value()),
        json!({"openai":{"OPENAI_API_KEY":"still-present"}})
    );
}

#[test]
fn implicit_login_and_target_key_win_over_ambient_values_and_block_on_loss() {
    let root = tempfile::tempdir().assert_value();
    let mut req = request(TemplateDelivery::None);
    req.intent.runtime = serde_json::from_value(json!({
        "harness":"codex","provider":"openai","size":"small",
        "nodes":{
            "worker":{"kind":"agent","model":"x"},
            "reviewer":{"kind":"agent","model":"y","lane":{"harness":"claude","provider":"anthropic"}}
        }
    })).assert_value();
    let target = Capabilities {
        native_login: true,
        native_providers: vec!["codex/openai".into()],
        connections: vec!["anthropic".into()],
        connection_fields: serde_json::from_value(json!({"anthropic":["ANTHROPIC_API_KEY"]}))
            .assert_value(),
        ..Default::default()
    };
    let (plan, mut frame) = prepare(req, &target, root.path(), |name| {
        panic!("unexpected shell read {name}")
    })
    .assert_value();
    assert_eq!(
        json!(frame.submission.runtime)["nodes"]["worker"]["harnessConfig"]["options"]["auth"],
        "chatgpt"
    );
    plan.materialize(&mut frame, &target).assert_value();
    assert!(frame.connections.is_empty());
    assert_eq!(plan.registration_id(), "original");
    let mut no_login = target.clone();
    no_login.native_providers.clear();
    let mut no_fields = target.clone();
    no_fields.connection_fields.clear();
    let different_backend = Capabilities {
        contained: false,
        ..target
    };
    for changed in [no_login, no_fields, different_backend] {
        assert!(plan.materialize(&mut frame, &changed).is_err());
    }
}

#[test]
fn explicit_shell_requires_the_entire_key_and_remains_in_the_ephemeral_frame() {
    let root = tempfile::tempdir().assert_value();
    let mut req = request(TemplateDelivery::None);
    req.intent.environment = Some(
        serde_json::from_value(json!({"connections":{"service":["KEY","TENANT"]}})).assert_value(),
    );
    let target = Capabilities {
        connections: vec!["service".into()],
        connection_fields: serde_json::from_value(json!({"service":["KEY","TENANT"]}))
            .assert_value(),
        ..Default::default()
    };
    assert!(
        prepare(req.clone(), &target, root.path(), |name| (name == "KEY")
            .then(|| "partial".into()))
        .is_err()
    );
    let (plan, frame) =
        prepare(req, &target, root.path(), |_| Some("shell-only".into())).assert_value();
    assert_eq!(json!(frame.connections)["service"]["KEY"], "shell-only");
    assert!(!json!(plan).to_string().contains("shell-only"));
}

#[test]
fn source_transport_projects_only_the_exact_git_pair_and_skips_github_fallback() {
    let root = tempfile::tempdir().assert_value();
    let target = Capabilities::default();
    for (url, fields) in [
        (
            "https://github.com/acme/project.git",
            json!({"GIT_USERNAME":"name","GIT_PASSWORD":"https-secret"}),
        ),
        (
            "ssh://git@example.org/acme/project.git",
            json!({"GIT_SSH_KNOWN_HOSTS":"hosts","GIT_SSH_PRIVATE_KEY":"ssh-secret"}),
        ),
    ] {
        set_store(
            root.path(),
            json!({"repo":fields,"github":{"GH_TOKEN":"unused"},"openai":{"OPENAI_API_KEY":"key"}}),
        );
        let remote = ResolvedGitRemote {
            url: GitRemoteUrl::new(url).assert_value(),
            forge: None,
            connection: Some(ConnectionKey::new("repo").assert_value()),
        };
        let local = super::super::super::credential_routing::lookup_git(root.path(), &remote)
            .assert_value();
        let mut req = request(TemplateDelivery::None);
        req.source.as_mut().assert_value().resolved.remote = Some(remote);
        req.git_credentials = local.clone();
        let (plan, mut frame) = prepare(req, &target, root.path(), |_| None).assert_value();
        assert!(frame.git_credentials.is_none());
        assert!(frame.connections.is_empty());
        plan.materialize(&mut frame, &target).assert_value();
        assert_eq!(frame.git_credentials, local);
        assert_eq!(json!(frame.connections)["repo"], fields);
        assert!(frame.github_token.is_none());
    }
}

#[test]
fn github_delivery_and_checkout_have_separate_grants_and_forwarding_stays_explicit() {
    let root = tempfile::tempdir().assert_value();
    let target = Capabilities::default();
    set_store(
        root.path(),
        json!({"github":{"GH_TOKEN":"saved"},"openai":{"OPENAI_API_KEY":"key"}}),
    );
    let shell = |name: &str| (name == "GH_TOKEN").then(|| OsString::from("forwarded"));
    for delivery in [TemplateDelivery::Push, TemplateDelivery::PullRequest] {
        for forward in [false, true] {
            let scope = GitHubTokenScope::new(true, forward);
            let mut req = request(delivery);
            req.github_token = scope.forwarded_token(&shell).assert_value();
            let (plan, mut frame) =
                prepare(req, &target, root.path(), scope.outbound(&shell)).assert_value();
            assert_eq!(frame.github_token.is_some(), forward);
            plan.materialize(&mut frame, &target).assert_value();
            let expected = if forward { "forwarded" } else { "saved" };
            assert_eq!(frame.github_token.as_deref(), Some(expected));
            assert_eq!(frame.github_token_checkout_only, !forward);
            if !forward {
                let mut retained =
                    serde_json::from_value(json!({"github":["GH_TOKEN"]})).assert_value();
                assert!(plan.resume(&mut retained, true).assert_value().is_empty());
                assert_eq!(json!(retained), json!({"github":["GH_TOKEN"]}));
            }
            if !forward || delivery == TemplateDelivery::PullRequest {
                assert_eq!(json!(frame.connections)["github"]["GH_TOKEN"], expected);
            }
        }
    }
}

#[test]
fn pinned_source_uses_saved_github_for_same_origin_context_only() {
    let root = tempfile::tempdir().assert_value();
    set_store(root.path(), json!({"github":{"GH_TOKEN":"saved"}}));
    let mut req = request(TemplateDelivery::None);
    req.intent.environment = Some(
        serde_json::from_value(json!({
            "contextRepositories": [{"repository":"acme/private"}]
        }))
        .assert_value(),
    );
    assert_eq!(
        context_credentials(&mut req, root.path(), None)
            .assert_value()
            .as_deref(),
        Some("saved")
    );
    assert_eq!(
        context_credentials(&mut req, root.path(), Some("shell".into()))
            .assert_value()
            .as_deref(),
        Some("shell")
    );
    assert!(req.github_token.is_none() && req.git_credentials.is_none());
    req.source.as_mut().assert_value().resolved.remote = Some(ResolvedGitRemote {
        url: GitRemoteUrl::new("https://git.example.org/acme/project.git").assert_value(),
        forge: None,
        connection: None,
    });
    for token in [None, Some("shell".into())] {
        assert_eq!(
            context_credentials(&mut req, root.path(), token).assert_value(),
            None
        );
    }
}
