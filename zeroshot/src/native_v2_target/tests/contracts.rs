use openengine_cluster_protocol::{
    ConnectionDeleteRequest, ConnectionKey, ConnectionListRequest, ConnectionScope,
    ConnectionSetRequest, EnvironmentVariableName, StackId, RunForceParams, RunId,
    HostedRunListPageParams, RunLogsParams, RunProfileDefaultRequest, RunProfileListRequest,
    RunProfileName, RunProfileRunRequest, RunProfileScope, RunProfileSelector,
    RunProfileSetRequest, RunStatusParams, RunWatchParams, StaticConnectionValues,
};
use openengine_cluster_testkit::assertions::{AssertError, AssertValue};

use super::super::*;
use super::fixtures::{
    direct_target, hosted_target, run_request, AuthorityCall, FakeAuthority, FakeDialer,
    MemoryRegistry,
};

fn profile_operations() -> (
    TargetRecord,
    RunProfileSelector,
    RunProfileSetRequest,
    RunProfileRunRequest,
) {
    let target = direct_target("http://127.0.0.1:8080");
    let prepared = run_request();
    let selector = RunProfileSelector {
        scope: RunProfileScope::User,
        name: RunProfileName::new("contract").assert_value(),
    };
    let set = RunProfileSetRequest {
        name: selector.name.clone(),
        scope: selector.scope,
        graph: prepared.intent.graph.clone(),
        runtime: prepared.intent.runtime.clone(),
        set_default: true,
    };
    let run = RunProfileRunRequest {
        requests: None,
        profile_name: None,
        environment_name: None,
        workspace: None,
        context_sources: Vec::new(),
        environment: prepared.intent.environment.clone(),
        run_id: prepared.run_id,
        profile: selector.clone(),
        title: prepared.intent.title,
        initial_input: prepared.intent.initial_input,
        source: Some(prepared.source.assert_value().resolved),
        submission_key: prepared.intent.submission_key,
        connections: prepared.connections,
        github_token: prepared.github_token,
        git_credentials: prepared.git_credentials,
    };
    (target, selector, set, run)
}

#[tokio::test]
async fn optional_control_authority_defaults_are_explicitly_unavailable() {
    let authority = FakeAuthority::new("ws://127.0.0.1:8080/native-v2/oecp");
    let target = direct_target("http://127.0.0.1:8080");
    assert_eq!(
        authority
            .review_cache_namespace(&target, None)
            .await
            .assert_value(),
        None
    );
    assert_eq!(
        authority
            .default_resource_scope(&target)
            .await
            .assert_value(),
        ConnectionScope::User
    );
    let prepared = run_request();
    let request = zeroshot_engine::native_v2_review::ReviewResolutionRequest {
        url: "https://github.com/open-engine/zeroshot/issues/1".to_owned(),
        branch: None,
        revision: None,
    };
    assert!(
        authority
            .resolve_review(
                &target,
                request,
                zeroshot_engine::native_v2_review::ReviewResolutionAccess {
                    runtime: &prepared.intent.runtime,
                    github_token: None
                }
            )
            .await
            .assert_error()
            .to_string()
            .contains("does not advertise task resolution")
    );
    assert!(
        authority
            .delegation(
                &target,
                zeroshot_engine::native_v2_cli::DelegationAction::List {
                    owner: openengine_cluster_protocol::DelegationOwner::User,
                    organization_id: None,
                },
            )
            .await
            .assert_error()
            .to_string()
            .contains("does not advertise delegation management")
    );
    let (_, _, _, run) = profile_operations();
    assert!(
        authority
            .profile_run(&target, &run)
            .await
            .assert_error()
            .to_string()
            .contains("profile runs are unavailable")
    );
}

#[test]
fn profile_run_debug_exposes_routing_identity_and_redacts_every_secret_value() {
    let (_, _, _, mut run) = profile_operations();
    run.connections.insert(
        ConnectionKey::new("provider").assert_value(),
        StaticConnectionValues::new(std::collections::BTreeMap::from([(
            EnvironmentVariableName::new("API_KEY").assert_value(),
            "connection-secret".to_owned(),
        )]))
        .assert_value(),
    );
    run.github_token = Some("github-secret".to_owned());

    let diagnostic = format!("{run:?}");
    for public in [
        "RunProfileRunRequest",
        run.run_id.as_str(),
        run.profile.name.as_str(),
        "provider",
        "[REDACTED]",
    ] {
        assert!(
            diagnostic.contains(public),
            "missing {public:?}: {diagnostic}"
        );
    }
    for secret in ["connection-secret", "github-secret", "API_KEY"] {
        assert!(
            !diagnostic.contains(secret),
            "debug output exposed {secret:?}: {diagnostic}"
        );
    }
}

fn hosted_connector(
    authority: FakeAuthority,
) -> NativeV2TargetConnector<MemoryRegistry, FakeAuthority, FakeDialer> {
    let registry = MemoryRegistry::default();
    registry
        .insert(hosted_target("platform", "https://target.example"))
        .assert_value();
    NativeV2TargetConnector::new(registry, authority, FakeDialer::default())
}

#[tokio::test]
async fn inbox_in_resolved_profile_requires_support_before_submission() {
    let authority = FakeAuthority::new("ws://127.0.0.1:1/native-v2/oecp");
    let connector = hosted_connector(authority.clone());
    let mut request = run_request();
    request.profile = Some(RunProfileSelector {
        scope: RunProfileScope::User,
        name: RunProfileName::new("campaign").assert_value(),
    });
    request.intent.graph = serde_json::from_str(include_str!(
        "../../../../docs/assets/request-inbox/campaign.graph.json"
    ))
    .assert_value();
    assert!(
        connector
            .submit("platform", request)
            .await
            .assert_error()
            .to_string()
            .contains("openengine.request-inbox/v1")
    );
    assert!(authority.calls().is_empty());
}

#[test]
fn target_origins_match_the_existing_hosted_cli_contract() {
    assert_eq!(
        normalize_origin("https://target.example").assert_value(),
        "https://target.example"
    );
    assert_eq!(
        normalize_origin("http://127.0.0.1:8080").assert_value(),
        "http://127.0.0.1:8080"
    );
    for invalid in [
        "http://target.example",
        "https://user@target.example",
        "https://target.example/path",
        "https://target.example?query=1",
        "https://target.example/#fragment",
    ] {
        assert!(normalize_origin(invalid).is_err(), "accepted {invalid}");
    }
}

#[test]
fn target_access_is_explicit_and_hosted_remains_the_default() {
    let hosted = prepare_target(TargetAdd {
        allow_offline: false,
        name: "platform".to_owned(),
        url: "https://target.example".to_owned(),
        direct: false,
    })
    .assert_value();
    assert!(matches!(hosted.access, TargetAccess::Hosted { .. }));

    let direct = prepare_target(TargetAdd {
        allow_offline: false,
        name: "vm".to_owned(),
        url: "http://127.0.0.1:8080".to_owned(),
        direct: true,
    })
    .assert_value();
    assert_eq!(direct.access, TargetAccess::Direct);
}

#[tokio::test]
async fn authorities_without_profile_support_fail_closed_for_every_profile_operation() {
    let authority = FakeAuthority::new("ws://127.0.0.1:1/native-v2/oecp");
    let (target, selector, set, run) = profile_operations();

    let messages = [
        authority
            .profile_list(
                &target,
                RunProfileListRequest {
                    scope: RunProfileScope::User,
                },
            )
            .await
            .assert_error()
            .to_string(),
        authority
            .profile_show(&target, selector.clone())
            .await
            .assert_error()
            .to_string(),
        authority
            .profile_set(&target, set.clone())
            .await
            .assert_error()
            .to_string(),
        authority
            .profile_delete(&target, selector.clone())
            .await
            .assert_error()
            .to_string(),
        authority
            .profile_default(
                &target,
                RunProfileDefaultRequest {
                    scope: RunProfileScope::User,
                    name: Some(selector.name.clone()),
                },
            )
            .await
            .assert_error()
            .to_string(),
    ];
    assert!(
        messages
            .iter()
            .all(|message| message == "profile management is unavailable")
    );
    assert_eq!(
        authority
            .profile_run(&target, &run)
            .await
            .assert_error()
            .to_string(),
        "profile runs are unavailable"
    );

    assert!(authority.calls().is_empty());
}

#[tokio::test]
async fn connector_preserves_fail_closed_profile_and_stack_errors() {
    let authority = FakeAuthority::new("ws://127.0.0.1:1/native-v2/oecp");
    let (target, selector, set, _) = profile_operations();
    let registry = MemoryRegistry::default();
    registry.insert(target.clone()).assert_value();
    let connector =
        NativeV2TargetConnector::new(registry, authority.clone(), FakeDialer::default());
    let connector_messages = [
        connector
            .profile_list(
                "vm",
                RunProfileListRequest {
                    scope: RunProfileScope::User,
                },
            )
            .await
            .assert_error()
            .to_string(),
        connector
            .profile_show("vm", selector.clone())
            .await
            .assert_error()
            .to_string(),
        connector
            .profile_set("vm", set)
            .await
            .assert_error()
            .to_string(),
        connector
            .profile_delete("vm", selector.clone())
            .await
            .assert_error()
            .to_string(),
        connector
            .profile_default(
                "vm",
                RunProfileDefaultRequest {
                    scope: RunProfileScope::User,
                    name: Some(selector.name),
                },
            )
            .await
            .assert_error()
            .to_string(),
    ];
    assert!(
        connector_messages
            .iter()
            .all(|message| message.contains("profile management is unavailable"))
    );
    for error in [
        connector
            .stack_status("vm", StackId::new("stack-1"))
            .await
            .assert_error(),
        connector
            .stack_force("vm", StackId::new("stack-1"))
            .await
            .assert_error(),
    ] {
        assert!(error.to_string().contains("hosted stacks are unavailable"));
    }
    assert!(authority.calls().is_empty());
}

#[tokio::test]
async fn connector_preserves_connection_and_checkpoint_authority_failures() {
    let authority = FakeAuthority::new("ws://127.0.0.1:1/native-v2/oecp");
    let connector = hosted_connector(authority.clone());
    let key = ConnectionKey::new("github").assert_value();
    let values = StaticConnectionValues::new(std::collections::BTreeMap::from([(
        EnvironmentVariableName::new("GH_TOKEN").assert_value(),
        "private".to_owned(),
    )]))
    .assert_value();
    let errors = [
        connector
            .connection_list(
                "platform",
                ConnectionListRequest {
                    scope: ConnectionScope::User,
                },
            )
            .await
            .assert_error(),
        connector
            .connection_set(
                "platform",
                ConnectionSetRequest {
                    key: key.clone(),
                    scope: ConnectionScope::User,
                    values,
                },
            )
            .await
            .assert_error(),
        connector
            .connection_delete(
                "platform",
                ConnectionDeleteRequest {
                    key,
                    scope: ConnectionScope::User,
                },
            )
            .await
            .assert_error(),
    ];
    assert!(errors.iter().all(|error| {
        error
            .to_string()
            .contains("fake connection management is unavailable")
    }));
    let checkpoint_error = connector
        .connect_workspace_checkpoints("platform", RunId::new("checkpoint-run"))
        .await
        .assert_error()
        .to_string();
    assert!(
        checkpoint_error.contains("does not advertise workspace checkpoints"),
        "{checkpoint_error}"
    );
    assert!(authority.calls().is_empty());
}

#[tokio::test]
async fn request_and_vector_refusals_preserve_the_marker_without_opening_a_session() {
    let authority = FakeAuthority::new("ws://127.0.0.1:1/native-v2/oecp");
    let connector = hosted_connector(authority.clone());
    let run = RunId::new("pending-request");
    let errors = [
        (
            connector
                .validate_request_ask("platform")
                .await
                .assert_error(),
            "openengine.request-ask/v1",
        ),
        (
            connector
                .connect_request_ask("platform", None)
                .await
                .assert_error(),
            "openengine.request-ask/v1",
        ),
        (
            connector
                .validate_run_suspension("platform")
                .await
                .assert_error(),
            "openengine.run-suspension/v1",
        ),
        (
            connector
                .connect_run_suspension("platform", run.clone())
                .await
                .assert_error(),
            "openengine.run-suspension/v1",
        ),
        (
            connector
                .connect_run_vectors("platform", run.clone())
                .await
                .assert_error(),
            "openengine.run-vectors/v1",
        ),
        (
            connector
                .hosted_inbox_list("platform", Default::default())
                .await
                .assert_error(),
            "does not advertise",
        ),
        (
            connector
                .hosted_inbox_show(
                    "platform",
                    openengine_cluster_protocol::InboxShowParams::new(run),
                )
                .await
                .assert_error(),
            "does not advertise",
        ),
    ];
    for (error, marker) in errors {
        assert!(error.to_string().contains(marker), "{error}");
    }
    assert!(authority.calls().is_empty());
    assert!(connector.dialer.sessions.lock().assert_value().is_empty());
    assert!(connector.dialer.requests.lock().assert_value().is_empty());
}

#[tokio::test]
async fn direct_request_reads_decline_hosted_routes_without_contacting_the_authority() {
    let registry = MemoryRegistry::default();
    registry
        .insert(direct_target("http://127.0.0.1:8080"))
        .assert_value();
    let authority = FakeAuthority::new("ws://127.0.0.1:1/native-v2/oecp");
    let connector =
        NativeV2TargetConnector::new(registry, authority.clone(), FakeDialer::default());
    assert!(
        connector
            .hosted_inbox_list("vm", Default::default())
            .await
            .assert_value()
            .is_none()
    );
    assert!(
        connector
            .hosted_inbox_show(
                "vm",
                openengine_cluster_protocol::InboxShowParams::new(RunId::new("pending-request"))
            )
            .await
            .assert_value()
            .is_none()
    );
    assert!(authority.calls().is_empty());
    assert!(connector.dialer.sessions.lock().assert_value().is_empty());
}

#[tokio::test]
async fn connector_preserves_hosted_lifecycle_failures_without_fallback() {
    let authority = FakeAuthority::new("ws://127.0.0.1:1/native-v2/oecp");
    let connector = hosted_connector(authority.clone());
    let run_id = RunId::new("run-hosted");
    let errors = [
        connector
            .hosted_run_list("platform", HostedRunListPageParams::default())
            .await
            .assert_error(),
        connector
            .hosted_run_status("platform", RunStatusParams::new(run_id.clone()))
            .await
            .assert_error(),
        connector
            .hosted_run_watch(
                "platform",
                RunWatchParams {
                    part_id: None,
                    run_id: run_id.clone(),
                    from_cursor: None,
                },
            )
            .await
            .assert_error(),
        connector
            .hosted_run_logs(
                "platform",
                RunLogsParams {
                    no_follow: false,
                    tail: None,
                    through_cursor: None,
                    part_id: None,
                    run_id: run_id.clone(),
                    from_cursor: None,
                    execution: None,
                },
            )
            .await
            .assert_error(),
        connector
            .hosted_run_force("platform", RunForceParams::new(run_id))
            .await
            .assert_error(),
    ];
    assert!(errors.iter().all(|error| {
        error
            .to_string()
            .contains("fake hosted lifecycle is unavailable")
    }));
    assert!(authority.calls().is_empty());
}

#[tokio::test]
async fn connector_delegates_login_and_rejects_an_unresolved_source_before_submission() {
    let authority = FakeAuthority::new("ws://127.0.0.1:1/native-v2/oecp");
    let connector = hosted_connector(authority.clone());

    connector.login("platform").await.assert_value();
    let mut request = run_request();
    request.source = None;
    let error = connector
        .submit("platform", request)
        .await
        .assert_error()
        .to_string();
    assert!(error.contains("requires a resolved worktree source"));
    assert!(matches!(
        authority.calls().as_slice(),
        [AuthorityCall::Login(_)]
    ));
}

mod wire_contract {
    use super::*;

    #[tokio::test]
    async fn inline_direct_workspace_needs_no_source_or_source_connection() {
        use zeroshot_engine::native_v2_cli::{execute_native_v2_cli, parse_native_v2_args, NeverDetach};
        use zeroshot_engine::native_v2_cli::oecp::NamedTargetCliBackend;
        let root = super::super::fixtures::temp_root();
        let request = run_request();
        std::fs::write(
            root.path("graph.json"),
            serde_json::to_vec(&request.intent.graph).assert_value(),
        )
        .assert_value();
        std::fs::write(
            root.path("runtime.json"),
            serde_json::to_vec(&request.intent.runtime).assert_value(),
        )
        .assert_value();
        std::fs::write(root.path("input.json"), b"null").assert_value();
        assert!(!root.path(".git").exists());
        let registry = MemoryRegistry::default();
        registry
            .insert(direct_target("http://127.0.0.1:8080"))
            .assert_value();
        let authority = FakeAuthority::new("ws://127.0.0.1:8080/native-v2/oecp");
        let backend = NamedTargetCliBackend::new(NativeV2TargetConnector::new(
            registry,
            authority.clone(),
            FakeDialer::default(),
        ));
        let args = [
            "run",
            "--target",
            "vm",
            "--title",
            "File workspace",
            "--graph",
            root.path("graph.json").to_str().unwrap(),
            "--runtime-config",
            root.path("runtime.json").to_str().unwrap(),
            "--input",
            root.path("input.json").to_str().unwrap(),
            "--workspace",
            "--no-environment",
            "--detach",
        ]
        .map(std::ffi::OsString::from);
        execute_native_v2_cli(
            parse_native_v2_args(args).assert_value(),
            &backend,
            &mut NeverDetach,
            &mut Vec::new(),
        )
        .await
        .assert_value();
        let calls = authority.calls();
        let AuthorityCall::Submit(_, request) = calls.last().assert_value() else {
            panic!("no submission");
        };
        assert!(request.submission.source.is_none());
        assert!(request.git_credentials.is_none());
        assert!(request.connection_resolver.is_none());
        assert!(request.submission.context_sources.is_empty());
        assert_eq!(
            request.submission.workspace.as_ref().unwrap().placement,
            openengine_cluster_protocol::WorkspacePlacement::Managed
        );
    }
}

#[test]
fn connector_errors_hide_transport_details_but_preserve_typed_failures() {
    let target = hosted_target("platform", "https://target.example");
    let disconnected = cli_connector_error(
        &target,
        TargetConnectorError::OecpConnection("private endpoint detail".to_owned()),
    )
    .to_string();
    assert!(!disconnected.contains("private endpoint detail"));
    assert!(disconnected.contains("WebSocket connection failed"));

    let invalid_token = cli_connector_error(&target, TargetConnectorError::InvalidBearerToken);
    assert_eq!(
        invalid_token.to_string(),
        "target operation failed: target OECP bearer token is invalid"
    );
    assert!(matches!(
        invalid_token,
        NativeV2CliError::Target(message)
            if message == TargetConnectorError::InvalidBearerToken.to_string()
    ));
}

fn source_authorization() -> RecoveryConnectionAuthorization {
    let key = ConnectionKey::new("source-access").assert_value();
    let fields: Vec<_> = ["GIT_PASSWORD", "GIT_USERNAME"]
        .into_iter()
        .map(|name| EnvironmentVariableName::new(name).assert_value())
        .collect();
    let requirements = std::collections::BTreeMap::from([(key, fields)]);
    RecoveryConnectionAuthorization {
        direct_credentials: None,
        connections: requirements.clone(),
        source_connections: requirements,
    }
}

#[test]
fn typed_resume_git_authority_requires_the_original_source_role_and_exact_values() {
    let credentials = openengine_cluster_protocol::GitTransportCredentials::Https {
        username: "private-user".to_owned(),
        password: "private-password".to_owned(),
    };
    let values = std::collections::BTreeMap::from([(
        ConnectionKey::new("source-access").assert_value(),
        credentials.connection_values().assert_value(),
    )]);
    let mut authorization = source_authorization();
    assert!(git_credentials_match_source_authority(
        Some(&credentials),
        &values,
        &authorization
    ));
    authorization.source_connections.clear();
    assert!(!git_credentials_match_source_authority(
        Some(&credentials),
        &values,
        &authorization
    ));
    assert!(!git_credentials_match_source_authority(
        Some(&credentials),
        &Default::default(),
        &source_authorization()
    ));
    let changed = openengine_cluster_protocol::GitTransportCredentials::Https {
        username: "private-user".to_owned(),
        password: "different-password".to_owned(),
    };
    assert!(!git_credentials_match_source_authority(
        Some(&changed),
        &values,
        &source_authorization()
    ));
}

#[test]
fn recovery_source_metadata_is_atomic_immutable_and_legacy_records_remain_readable() {
    let root = super::fixtures::temp_root();
    let registry = FileTargetRegistry::new(root.path("targets.json"));
    let target = direct_target("http://127.0.0.1:8080");
    let run = RunId::new("018f5e78-7f95-7c22-8d98-3f15af20c991");
    let authorization = source_authorization();
    registry.insert(target.clone()).assert_value();
    registry
        .record_recovery_authorization_with_source(&target.id, &run, &authorization)
        .assert_value();
    assert_eq!(
        registry
            .recovery_authorization_with_source(&target.id, &run)
            .assert_value(),
        authorization
    );
    let legacy = RecoveryConnectionAuthorization {
        direct_credentials: None,
        connections: authorization.connections.clone(),
        source_connections: Default::default(),
    };
    assert!(
        registry
            .record_recovery_authorization_with_source(&target.id, &run, &legacy)
            .is_err()
    );
    let legacy_run = RunId::new("018f5e78-7f95-7c22-8d98-3f15af20c992");
    registry
        .record_recovery_authorization(&target.id, &legacy_run, &authorization.connections)
        .assert_value();
    assert_eq!(
        registry
            .recovery_authorization_with_source(&target.id, &legacy_run)
            .assert_value(),
        legacy
    );
    assert!(
        registry
            .record_recovery_authorization_with_source(&target.id, &legacy_run, &authorization)
            .is_err()
    );
    let stored = std::fs::read_to_string(
        root.path("targets.recovery")
            .join(&target.id)
            .join(format!("{}.json", run.as_str())),
    )
    .assert_value();
    assert!(stored.contains("sourceConnections"));
    assert!(!stored.contains("private-password"));
    assert!(!stored.contains("private-user"));
}

#[test]
fn runtime_recovery_updates_original_run_authority_atomically_without_losing_source_fields() {
    let root = super::fixtures::temp_root();
    let registry = FileTargetRegistry::new(root.path("targets.json"));
    let target = direct_target("http://127.0.0.1:8080");
    let run = run_request().run_id;
    registry.insert(target.clone()).assert_value();
    let original = source_authorization();
    registry
        .record_recovery_authorization_with_source(&target.id, &run, &original)
        .assert_value();
    let mut replacement = original.connections.clone();
    replacement.insert(
        ConnectionKey::new("replacement-provider").assert_value(),
        vec![EnvironmentVariableName::new("ANTHROPIC_API_KEY").assert_value()],
    );
    for _ in 0..2 {
        registry
            .replace_recovery_connections(&target.id, &run, (&original.connections, &replacement))
            .assert_value();
    }
    let updated = registry
        .recovery_authorization_with_source(&target.id, &run)
        .assert_value();
    assert_eq!(updated.connections, replacement);
    assert_eq!(updated.source_connections, original.source_connections);
    assert!(matches!(
        registry.replace_recovery_connections(
            &target.id,
            &run,
            (&original.connections, &Default::default())
        ),
        Err(TargetConnectorError::RecoveryAuthorizationMismatch)
    ));
    assert!(matches!(
        registry.replace_recovery_connections(
            &target.id,
            &run,
            (&replacement, &Default::default())
        ),
        Err(TargetConnectorError::RecoveryAuthorizationInvalid)
    ));
    assert_eq!(
        registry
            .recovery_authorization_with_source(&target.id, &run)
            .assert_value(),
        updated
    );
    assert!(matches!(
        registry.replace_recovery_connections(
            &target.id,
            &RunId::new(uuid::Uuid::now_v7().to_string()),
            (&replacement, &replacement)
        ),
        Err(TargetConnectorError::RecoveryAuthorizationUnavailable)
    ));
    assert!(matches!(
        registry.replace_recovery_connections(
            &uuid::Uuid::now_v7().to_string(),
            &run,
            (&replacement, &replacement)
        ),
        Err(TargetConnectorError::RegistrationChanged)
    ));
}

#[test]
fn runtime_recovery_reconciles_only_durable_authorized_transitions_after_restart() {
    let root = super::fixtures::temp_root();
    let path = root.path("targets.json");
    let registry = FileTargetRegistry::new(path.clone());
    let target = direct_target("http://127.0.0.1:8080");
    let run = run_request().run_id;
    let original = source_authorization();
    registry.insert(target.clone()).assert_value();
    registry
        .record_recovery_authorization_with_source(&target.id, &run, &original)
        .assert_value();
    let mut replacement = original.connections.clone();
    replacement.insert(
        ConnectionKey::new("new-provider").assert_value(),
        vec![EnvironmentVariableName::new("ANTHROPIC_API_KEY").assert_value()],
    );
    // Neither a status response nor a prospective grant may invent or discard source authority.
    assert!(
        registry
            .reconcile_recovery_connections(&target.id, &run, &replacement)
            .is_err()
    );
    assert!(
        registry
            .stage_recovery_connections(
                &target.id,
                &run,
                (&original.connections, &Default::default())
            )
            .is_err()
    );
    for _ in 0..2 {
        registry
            .stage_recovery_connections(&target.id, &run, (&original.connections, &replacement))
            .assert_value();
    }
    let restarted = FileTargetRegistry::new(path);
    // A crash before dispatch or a refused operation does not promote its prospective grant.
    assert_eq!(
        restarted
            .reconcile_recovery_connections(&target.id, &run, &original.connections)
            .assert_value(),
        original.connections
    );
    assert_eq!(
        restarted
            .recovery_authorization_with_source(&target.id, &run)
            .assert_value(),
        original
    );
    let mut unapproved = replacement.clone();
    unapproved.insert(
        ConnectionKey::new("unapproved").assert_value(),
        vec![EnvironmentVariableName::new("AWS_SECRET_ACCESS_KEY").assert_value()],
    );
    assert!(
        restarted
            .reconcile_recovery_connections(&target.id, &run, &unapproved)
            .is_err()
    );
    // Preserve another unresolved dispatch when one transition is acknowledged/reconciled.
    restarted
        .stage_recovery_connections(&target.id, &run, (&original.connections, &unapproved))
        .assert_value();
    restarted
        .replace_recovery_connections(&target.id, &run, (&original.connections, &unapproved))
        .assert_value();
    assert_eq!(
        restarted
            .reconcile_recovery_connections(&target.id, &run, &replacement)
            .assert_value(),
        replacement
    );
    let updated = restarted
        .recovery_authorization_with_source(&target.id, &run)
        .assert_value();
    assert_eq!(updated.connections, replacement);
    assert_eq!(updated.source_connections, original.source_connections);
    // A consumed candidate is no longer a general alias for a former grant.
    assert!(
        restarted
            .reconcile_recovery_connections(&target.id, &run, &unapproved)
            .is_err()
    );
    assert!(
        restarted
            .reconcile_recovery_connections(&target.id, &run, &original.connections)
            .is_err()
    );
}

#[tokio::test]
async fn standalone_profile_retry_namespace_tracks_the_complete_target_record() {
    let target = direct_target("http://127.0.0.1:8080");
    let namespace = |target: TargetRecord| async move {
        let registry = MemoryRegistry::default();
        registry.insert(target.clone()).assert_value();
        NativeV2TargetConnector::new(
            registry,
            FakeAuthority::new("ws://127.0.0.1:8080/native-v2/oecp"),
            FakeDialer::default(),
        )
        .profile_retry_namespace(&target.name)
        .await
        .assert_value()
    };
    let original = namespace(target.clone()).await.assert_value();
    assert_eq!(namespace(target.clone()).await.as_ref(), Some(&original));
    for changed in [
        TargetRecord {
            origin: "http://127.0.0.1:8081".into(),
            ..target.clone()
        },
        TargetRecord {
            allow_offline: false,
            id: uuid::Uuid::now_v7().to_string(),
            ..target.clone()
        },
        TargetRecord {
            name: "different".into(),
            ..target
        },
    ] {
        assert_ne!(namespace(changed).await.as_ref(), Some(&original));
    }
    assert!(
        namespace(hosted_target("hosted", "https://target.example"))
            .await
            .is_none()
    );
}
