use openengine_cluster_testkit::fixture::run_size;
use std::sync::{Arc, Mutex};

use openengine_cluster_protocol::{
    NODE_RUNTIME_LANES_KIND, NodeName, RunProfileName, RunProfileScope, RunProfileSetRequest,
    TargetAuthentication, TargetDiscoveryDocument, TargetRunRequest,
};
use openengine_cluster_testkit::admission::graph_fixture;
use openengine_cluster_testkit::assertions::{AssertError, AssertValue};
use serde_json::{Value, json};

use super::super::fixtures::{
    direct_target, exact_run_request, hosted_target, temp_root, test_http_authority,
};
use super::super::super::TargetControlAuthority;
use super::super::super::controller_authority::TargetCredentialStore;
use super::{
    CapturedHttpRequest, bind_target_authority, hosted_discovery, oauth_metadata,
    read_http_request, spawn_direct_target_authority, test_authority, token_response,
    write_http_response_with_status,
};

const REFUSAL: &str =
    "target does not support per-node runtime lanes (openengine.node-runtime-lanes/v1)";
const DISCOVERY: (&str, &str) = ("GET", "/.well-known/zeroshot-native-v2");
const OAUTH_METADATA: (&str, &str) = ("GET", "/oauth/metadata");
const TOKEN: (&str, &str) = ("POST", "/oauth/token");
const SESSION: (&str, &str) = ("GET", "/session");
const RUN: (&str, &str) = ("POST", "/native-v2/v6/run");
const PROFILE_SET: (&str, &str) = ("POST", "/native-v2/profiles/set");
const RUN_RECEIPT: &str = r#"{"runId":"018f5e78-7f95-7c22-8d98-3f15af20c991"}"#;

pub(super) struct RecordingTarget {
    pub(super) origin: String,
    requests: Arc<Mutex<Vec<CapturedHttpRequest>>>,
    server: tokio::task::JoinHandle<()>,
}

impl RecordingTarget {
    pub(super) async fn spawn<F>(respond: F) -> Self
    where
        F: Fn(&CapturedHttpRequest, &str, &mut u8) -> (&'static str, String) + Send + 'static,
    {
        let (listener, _, origin) = bind_target_authority().await;
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let served_origin = origin.clone();
        let server = tokio::spawn(async move {
            let mut token_index = 0_u8;
            loop {
                let (mut stream, _) = listener.accept().await.assert_value();
                let request = read_http_request(&mut stream).await;
                let (status, body) = respond(&request, &served_origin, &mut token_index);
                recorded.lock().assert_value().push(request);
                if !status.is_empty() {
                    write_http_response_with_status(&mut stream, status, &body).await;
                }
            }
        });
        Self {
            origin,
            requests,
            server,
        }
    }

    pub(super) fn stop(self) -> Vec<CapturedHttpRequest> {
        self.server.abort();
        std::mem::take(&mut *self.requests.lock().assert_value())
    }
}

fn routes(requests: &[CapturedHttpRequest]) -> Vec<(&str, &str)> {
    requests
        .iter()
        .map(|request| (request.method.as_str(), request.path.as_str()))
        .collect()
}

fn unexpected() -> (&'static str, String) {
    (
        "404 Not Found",
        json!({"code": "not_found", "message": "unexpected request"}).to_string(),
    )
}

fn direct_without_marker(
    request: &CapturedHttpRequest,
    _origin: &str,
    _token_index: &mut u8,
) -> (&'static str, String) {
    match (request.method.as_str(), request.path.as_str()) {
        DISCOVERY => (
            "200 OK",
            serde_json::to_string(&TargetDiscoveryDocument::direct(TargetAuthentication::None))
                .assert_value(),
        ),
        RUN => ("200 OK", RUN_RECEIPT.to_owned()),
        _ => unexpected(),
    }
}

#[cfg(feature = "ui")]
#[tokio::test]
async fn launch_names_history_requests_opt_in_only_after_exact_discovery() {
    use openengine_cluster_protocol::{Cursor, RunId, RUN_HISTORY_TIMELINE_KIND, RUN_LAUNCH_NAMES_KIND};
    use zeroshot_engine::profile_ui::{RunHistoryRequest, RunHistoryTransport};
    for hosted in [false, true] {
        for marker in [
            None,
            Some("openengine.run-launch-names/v2"),
            Some(RUN_LAUNCH_NAMES_KIND),
        ] {
            let root = temp_root();
            let server = RecordingTarget::spawn(move |request, origin, tokens| {
                if (request.method.as_str(), request.path.as_str()) == DISCOVERY {
                    let mut document = if hosted {
                        hosted_document(origin)
                    } else {
                        serde_json::to_value(TargetDiscoveryDocument::direct(
                            TargetAuthentication::None,
                        ))
                        .assert_value()
                    };
                    document["extensions"]["run_history_timeline"] = json!({
                        "kind": RUN_HISTORY_TIMELINE_KIND, "baseUrl": origin,
                        "routeTemplates": {"list":"/launch-history{?after}",
                            "detail":"/launch-history/{run_id}",
                            "page":"/launch-history/{run_id}/page{?after}"}
                    });
                    if let Some(kind) = marker {
                        document["extensions"]["run_launch_names"] = json!({"kind":kind});
                    }
                    return ("200 OK", document.to_string());
                }
                if request.path.starts_with("/launch-history") {
                    return ("200 OK", "{}".to_owned());
                }
                hosted_response(request, origin, tokens, false)
            })
            .await;
            let (record, authority) = if hosted {
                authenticated_authority(&root, &server.origin).await
            } else {
                (
                    direct_target(server.origin.clone()),
                    test_http_authority(root.path("locks")),
                )
            };
            let transport =
                crate::native_v2_target::TargetRunHistoryTransport::new(authority, record)
                    .assert_value();
            let id = RunId::new("018f5e78-7f95-7c22-8d98-3f15af20c991");
            for request in [
                RunHistoryRequest::detail(id.clone()),
                RunHistoryRequest::list(None),
                RunHistoryRequest::TimelinePage {
                    id: id.clone(),
                    after: Some(zeroshot_engine::native_v2_observability::run_position(
                        &id,
                        &id,
                        &Cursor::new("v2:0"),
                    )),
                },
            ] {
                transport.get(request).await.assert_value();
            }
            let requests = server.stop();
            let history: Vec<_> = requests
                .iter()
                .filter(|request| request.path.starts_with("/launch-history"))
                .collect();
            assert_eq!(history.len(), 3);
            assert_eq!(
                history[0].launch_names.as_deref(),
                marker.filter(|kind| *kind == RUN_LAUNCH_NAMES_KIND)
            );
            assert!(history[1].launch_names.is_none());
            assert!(history[2].launch_names.is_none());
        }
    }
}

fn hosted_response(
    request: &CapturedHttpRequest,
    origin: &str,
    token_index: &mut u8,
    advertises_lanes: bool,
) -> (&'static str, String) {
    match (request.method.as_str(), request.path.as_str()) {
        DISCOVERY => ("200 OK", hosted_lane_discovery(origin, advertises_lanes)),
        OAUTH_METADATA => ("200 OK", oauth_metadata(origin)),
        TOKEN => ("200 OK", token_response(token_index)),
        SESSION => (
            "200 OK",
            json!({
                "kind": "openengine.target-session/v1",
                "organization_id": "organization-1",
            })
            .to_string(),
        ),
        RUN => ("200 OK", RUN_RECEIPT.to_owned()),
        PROFILE_SET => ("200 OK", stored_profile(&request.body)),
        _ => unexpected(),
    }
}

fn hosted_lane_discovery(origin: &str, advertises_lanes: bool) -> String {
    let mut document: Value = hosted_document(origin);
    if advertises_lanes {
        document["extensions"]["node_runtime_lanes"] = json!({"kind": NODE_RUNTIME_LANES_KIND});
    }
    document.to_string()
}

fn stored_profile(body: &str) -> String {
    let request: Value = serde_json::from_str(body).assert_value();
    json!({
        "profile": {
            "id": "profile-lanes",
            "name": request["name"],
            "scope": request["scope"],
            "graph": request["graph"],
            "runtime": request["runtime"],
            "isDefault": false
        }
    })
    .to_string()
}

#[derive(Clone, Copy)]
enum HostedCapability {
    Lanes(bool),
    Git(Option<&'static str>),
}

async fn hosted_authority_with(
    capability: HostedCapability,
) -> (
    super::super::fixtures::TempRoot,
    RecordingTarget,
    crate::native_v2_target::TargetRecord,
    crate::native_v2_target::TargetHttpControlAuthority,
) {
    let root = temp_root();
    let target = RecordingTarget::spawn(move |request, origin, tokens| match capability {
        HostedCapability::Lanes(advertised) => hosted_response(request, origin, tokens, advertised),
        HostedCapability::Git(marker) => git_hosted_response(request, origin, tokens, marker),
    })
    .await;
    let (record, authority) = authenticated_authority(&root, &target.origin).await;
    (root, target, record, authority)
}

async fn authenticated_authority(
    root: &super::super::fixtures::TempRoot,
    origin: &str,
) -> (
    crate::native_v2_target::TargetRecord,
    crate::native_v2_target::TargetHttpControlAuthority,
) {
    let (credentials, authority) = test_authority(root);
    let record = hosted_target("prod", origin.to_owned());
    credentials
        .set(&record.id, "refresh-0")
        .await
        .assert_value();
    (record, authority)
}

fn lane_binding() -> Value {
    json!({
        "kind": "agent",
        "lane": {"harness": "claude", "provider": "anthropic"},
        "model": "opaque-model"
    })
}

fn lane_free_binding() -> Value {
    json!({"kind": "agent", "model": "opaque-model"})
}

fn decision_binding() -> Value {
    json!({
        "kind":"decision", "api":"systemone", "model":"caller/model",
        "minProbability":0.85, "uncertainLabel":"uncertain",
        "connections":{"decisions":["DECISION_ENDPOINT","DECISION_API_KEY"]}
    })
}

#[tokio::test]
async fn decision_submission_checks_the_exact_marker_after_only_direct_discovery() {
    for marker in [
        None,
        Some("openengine.decision-models/v2"),
        Some("openengine.decision-models/v1"),
    ] {
        let root = temp_root();
        let target = RecordingTarget::spawn(move |request, origin, token| {
            if (request.method.as_str(), request.path.as_str()) != DISCOVERY {
                return direct_without_marker(request, origin, token);
            }
            let mut document = TargetDiscoveryDocument::direct(TargetAuthentication::None);
            if let Some(kind) = marker {
                document = document.with_decision_models();
                document
                    .extensions
                    .decision_models
                    .as_mut()
                    .assert_value()
                    .kind = kind.to_owned();
            }
            ("200 OK", serde_json::to_string(&document).assert_value())
        })
        .await;
        let authority = test_http_authority(root.path("refresh-locks"));
        let result = authority
            .submit(
                &direct_target(target.origin.clone()),
                &run_request(decision_binding()),
            )
            .await;
        if marker == Some("openengine.decision-models/v1") {
            result.assert_value();
            assert_eq!(routes(&target.stop()), [DISCOVERY, RUN]);
        } else {
            assert!(
                result
                    .assert_error()
                    .to_string()
                    .contains("openengine.decision-models/v1")
            );
            assert_eq!(routes(&target.stop()), [DISCOVERY]);
        }
    }
}

#[tokio::test]
async fn unsupported_decisions_send_neither_hosted_tokens_nor_profile_or_run_bodies() {
    for profile in [false, true] {
        let (_root, target, record, authority) =
            hosted_authority_with(HostedCapability::Lanes(false)).await;
        let error = if profile {
            authority
                .profile_set(&record, profile_request(decision_binding()))
                .await
                .assert_error()
        } else {
            authority
                .submit(&record, &run_request(decision_binding()))
                .await
                .assert_error()
        };
        assert!(error.to_string().contains("openengine.decision-models/v1"));
        assert_eq!(routes(&target.stop()), [DISCOVERY, OAUTH_METADATA]);
    }
}

fn run_request(worker: Value) -> TargetRunRequest {
    let mut request = exact_run_request();
    request.submission.runtime.nodes_mut().insert(
        NodeName::new("worker").assert_value(),
        serde_json::from_value(worker).assert_value(),
    );
    request
}

#[tokio::test]
async fn checkpoint_opt_out_gates_real_run_and_profile_requests_before_tokens_or_bodies() {
    use openengine_cluster_protocol::WORKSPACE_CHECKPOINT_OPT_OUT_KIND;
    for hosted in [false, true] {
        for marker in [
            None,
            Some("openengine.workspace-checkpoint-opt-out/v2"),
            Some(WORKSPACE_CHECKPOINT_OPT_OUT_KIND),
        ] {
            for profile in [false, true] {
                if profile && !hosted {
                    continue; // Direct targets do not provide profile management.
                }
                let root = temp_root();
                let server = RecordingTarget::spawn(move |request, origin, tokens| {
                    if (request.method.as_str(), request.path.as_str()) == DISCOVERY {
                        let mut document = if hosted {
                            hosted_document(origin)
                        } else {
                            serde_json::to_value(
                                TargetDiscoveryDocument::direct(TargetAuthentication::None)
                                    .with_workspace_checkpoints()
                                    .with_workspace_recovery(),
                            )
                            .assert_value()
                        };
                        if let Some(kind) = marker {
                            document["extensions"]["workspace_checkpoint_opt_out"] =
                                json!({"kind": kind});
                        }
                        return ("200 OK", document.to_string());
                    }
                    hosted_response(request, origin, tokens, false)
                })
                .await;
                let (record, authority) = if hosted {
                    authenticated_authority(&root, &server.origin).await
                } else {
                    (
                        direct_target(server.origin.clone()),
                        test_http_authority(root.path("locks")),
                    )
                };
                let result = if profile {
                    let mut request = profile_request(lane_free_binding());
                    request.runtime.workspace_checkpoints = false;
                    authority.profile_set(&record, request).await.map(|stored| {
                        assert!(!stored.profile.runtime.workspace_checkpoints);
                    })
                } else {
                    let mut request = run_request(lane_free_binding());
                    request.submission.runtime.workspace_checkpoints = false;
                    authority.submit(&record, &request).await.map(|_| ())
                };
                let requests = server.stop();
                if marker == Some(WORKSPACE_CHECKPOINT_OPT_OUT_KIND) {
                    result.assert_value();
                    let sent = requests.last().assert_value();
                    let body: Value = serde_json::from_str(&sent.body).assert_value();
                    assert_eq!(
                        body.pointer(if profile {
                            "/runtime/workspaceCheckpoints"
                        } else {
                            "/submission/runtime/workspaceCheckpoints"
                        }),
                        Some(&json!(false))
                    );
                    assert_eq!(
                        (sent.method.as_str(), sent.path.as_str()),
                        if profile { PROFILE_SET } else { RUN }
                    );
                } else {
                    assert!(
                        result
                            .assert_error()
                            .to_string()
                            .contains("does not support disabling workspace checkpoints")
                    );
                    assert_eq!(
                        routes(&requests),
                        if hosted {
                            vec![DISCOVERY, OAUTH_METADATA]
                        } else {
                            vec![DISCOVERY]
                        }
                    );
                }
            }
        }
    }
}

fn profile_request(worker: Value) -> RunProfileSetRequest {
    RunProfileSetRequest {
        name: RunProfileName::new("lanes").assert_value(),
        scope: RunProfileScope::User,
        graph: graph_fixture("worker", json!({"kind": "null"})),
        runtime: run_request(worker).submission.runtime,
        set_default: false,
    }
}

fn sent_lane(body: &str, pointer: &str) -> Value {
    let body: Value = serde_json::from_str(body).assert_value();
    body.pointer(pointer).cloned().assert_value()
}

#[tokio::test]
async fn direct_target_without_the_marker_refuses_a_lane_after_only_discovery() {
    let root = temp_root();
    let target = RecordingTarget::spawn(direct_without_marker).await;
    let authority = test_http_authority(root.path("refresh-locks"));
    let authority: &dyn TargetControlAuthority = &authority;

    let error = authority
        .submit(
            &direct_target(target.origin.clone()),
            &run_request(lane_binding()),
        )
        .await
        .assert_error();

    assert_eq!(error.to_string(), REFUSAL);
    assert_eq!(routes(&target.stop()), [DISCOVERY]);
}

#[tokio::test]
async fn direct_target_with_the_marker_accepts_a_lane() {
    let root = temp_root();
    let (origin, server) = spawn_direct_target_authority(2).await;
    let authority = test_http_authority(root.path("refresh-locks"));
    let authority: &dyn TargetControlAuthority = &authority;
    let request = run_request(lane_binding());

    let receipt = authority
        .submit(&direct_target(origin), &request)
        .await
        .assert_value();

    assert_eq!(receipt.run_id, request.run_id);
    let requests = server.await.assert_value();
    assert_eq!(routes(&requests), [DISCOVERY, RUN]);
    let run = requests.last().assert_value();
    assert_eq!(
        sent_lane(&run.body, "/submission/runtime/nodes/worker/lane"),
        json!({"harness": "claude", "provider": "anthropic"})
    );
}

#[tokio::test]
async fn direct_target_without_the_marker_accepts_a_plan_without_lanes() {
    let root = temp_root();
    let target = RecordingTarget::spawn(direct_without_marker).await;
    let authority = test_http_authority(root.path("refresh-locks"));
    let authority: &dyn TargetControlAuthority = &authority;

    authority
        .submit(
            &direct_target(target.origin.clone()),
            &run_request(lane_free_binding()),
        )
        .await
        .assert_value();

    assert_eq!(routes(&target.stop()), [DISCOVERY, RUN]);
}

#[tokio::test]
async fn hosted_target_without_the_marker_refuses_a_lane_submission_before_the_token() {
    let (_root, target, record, authority) =
        hosted_authority_with(HostedCapability::Lanes(false)).await;
    let authority: &dyn TargetControlAuthority = &authority;

    let error = authority
        .submit(&record, &run_request(lane_binding()))
        .await
        .assert_error();

    assert_eq!(error.to_string(), REFUSAL);
    assert_eq!(routes(&target.stop()), [DISCOVERY, OAUTH_METADATA]);
}

#[tokio::test]
async fn hosted_target_without_the_marker_refuses_a_lane_profile_before_the_token() {
    let (_root, target, record, authority) =
        hosted_authority_with(HostedCapability::Lanes(false)).await;
    let authority: &dyn TargetControlAuthority = &authority;

    let error = authority
        .profile_set(&record, profile_request(lane_binding()))
        .await
        .assert_error();

    assert_eq!(error.to_string(), REFUSAL);
    assert_eq!(routes(&target.stop()), [DISCOVERY, OAUTH_METADATA]);
}

#[tokio::test]
async fn hosted_target_with_the_marker_accepts_a_lane_submission_and_profile() {
    let (_root, target, record, authority) =
        hosted_authority_with(HostedCapability::Lanes(true)).await;
    let authority: &dyn TargetControlAuthority = &authority;

    authority
        .submit(&record, &run_request(lane_binding()))
        .await
        .assert_value();
    let stored = authority
        .profile_set(&record, profile_request(lane_binding()))
        .await
        .assert_value();

    assert!(stored.profile.runtime.has_lane_overrides());
    let requests = target.stop();
    assert_eq!(
        routes(&requests),
        [
            DISCOVERY,
            OAUTH_METADATA,
            TOKEN,
            SESSION,
            RUN,
            DISCOVERY,
            OAUTH_METADATA,
            PROFILE_SET
        ]
    );
    let lane = json!({"harness": "claude", "provider": "anthropic"});
    let run = requests.get(4).assert_value();
    assert_eq!(
        sent_lane(&run.body, "/submission/runtime/nodes/worker/lane"),
        lane
    );
    let profile = requests.last().assert_value();
    assert_eq!(sent_lane(&profile.body, "/runtime/nodes/worker/lane"), lane);
}

fn generic_git_request(remote: bool, credentials: bool) -> TargetRunRequest {
    let mut request = run_request(lane_free_binding());
    if remote {
        request.submission.source = Some(
            serde_json::from_value(json!({
                "repository":"nested/team/project:42", "branch":"main", "revision":"a".repeat(64),
                "remote":{"url":"git@git.example:nested/team/project.git"}
            }))
            .assert_value(),
        );
    }
    if credentials {
        request.git_credentials = Some(
            openengine_cluster_protocol::GitTransportCredentials::Https {
                username: "private-user".to_owned(),
                password: "transport-secret".to_owned(),
            },
        );
    }
    request
}

fn git_hosted_response(
    request: &CapturedHttpRequest,
    origin: &str,
    tokens: &mut u8,
    marker: Option<&str>,
) -> (&'static str, String) {
    if (request.method.as_str(), request.path.as_str()) == DISCOVERY {
        let mut wire: Value =
            serde_json::from_str(&hosted_lane_discovery(origin, true)).assert_value();
        if let Some(kind) = marker {
            wire["extensions"]["git_transport"] = json!({"kind":kind});
        }
        return ("200 OK", wire.to_string());
    }
    hosted_response(request, origin, tokens, true)
}

#[tokio::test]
async fn old_direct_target_refuses_generic_source_or_credentials_after_only_discovery() {
    for (remote, credentials) in [(true, false), (false, true)] {
        let root = temp_root();
        let target = RecordingTarget::spawn(direct_without_marker).await;
        let authority = test_http_authority(root.path("refresh-locks"));
        let error = authority
            .submit(
                &direct_target(target.origin.clone()),
                &generic_git_request(remote, credentials),
            )
            .await
            .assert_error();
        assert_eq!(
            error.to_string(),
            "target does not support generic Git transport (openengine.git-transport/v1)"
        );
        let requests = target.stop();
        assert_eq!(routes(&requests), [DISCOVERY]);
        assert!(requests.iter().all(|request| request.body.is_empty()));
    }
}

#[tokio::test]
async fn new_direct_target_transmits_authored_ssh_remote_and_exact_sha256_source() {
    let root = temp_root();
    let target = RecordingTarget::spawn(|request, _, _| {
        match (request.method.as_str(), request.path.as_str()) {
            DISCOVERY => (
                "200 OK",
                serde_json::to_string(
                    &TargetDiscoveryDocument::direct(TargetAuthentication::None)
                        .with_git_transport(),
                )
                .assert_value(),
            ),
            RUN => ("200 OK", RUN_RECEIPT.to_owned()),
            _ => unexpected(),
        }
    })
    .await;
    let authority = test_http_authority(root.path("refresh-locks"));
    let request = generic_git_request(true, false);
    authority
        .submit(&direct_target(target.origin.clone()), &request)
        .await
        .assert_value();
    let requests = target.stop();
    assert_eq!(routes(&requests), [DISCOVERY, RUN]);
    let body: Value = serde_json::from_str(&requests.last().assert_value().body).assert_value();
    assert_eq!(
        body["submission"]["source"]["remote"]["url"],
        "git@git.example:nested/team/project.git"
    );
    assert_eq!(body["submission"]["source"]["revision"], "a".repeat(64));
    assert!(body.get("gitCredentials").is_none());
}

#[tokio::test]
async fn old_hosted_target_rejects_new_git_forms_before_access_token_or_body() {
    for (remote, credentials) in [(true, false), (false, true)] {
        let (_root, target, record, authority) =
            hosted_authority_with(HostedCapability::Git(None)).await;
        let error = authority
            .submit(&record, &generic_git_request(remote, credentials))
            .await
            .assert_error();
        assert_eq!(
            error.to_string(),
            "target does not support generic Git transport (openengine.git-transport/v1)"
        );
        assert_eq!(routes(&target.stop()), [DISCOVERY, OAUTH_METADATA]);
    }
}

mod wire_contract {
    use super::*;

    #[tokio::test]
    async fn workspace_routes_require_capability_before_credentials_or_submission() {
        let (_root, target, record, authority) =
            hosted_authority_with(HostedCapability::Git(None)).await;
        let mut request = generic_git_request(false, false);
        request.submission.source = None;
        request.submission.workspace = Some(openengine_cluster_protocol::RunWorkspace {
            placement: openengine_cluster_protocol::WorkspacePlacement::Managed,
            local_directory: None,
            seeds: vec![],
            copy_root: false,
        });
        let error = authority.submit(&record, &request).await.assert_error();
        assert!(
            error
                .to_string()
                .contains(openengine_cluster_protocol::RUN_WORKSPACES_KIND),
            "{error}"
        );
        let profile = openengine_cluster_protocol::RunProfileRunRequest {
            requests: None,
            profile_name: None,
            environment_name: None,
            run_id: request.run_id,
            profile: openengine_cluster_protocol::RunProfileSelector {
                scope: RunProfileScope::User,
                name: RunProfileName::new("files").assert_value(),
            },
            title: request.submission.title,
            initial_input: request.submission.initial_input,
            workspace: request.submission.workspace,
            source: None,
            context_sources: vec![],
            submission_key: request.submission.submission_key,
            environment: None,
            connections: request.connections,
            github_token: None,
            git_credentials: None,
        };
        let error = authority
            .profile_run(&record, &profile)
            .await
            .assert_error();
        assert!(
            error
                .to_string()
                .contains(openengine_cluster_protocol::RUN_WORKSPACES_KIND),
            "{error}"
        );
        assert_eq!(
            routes(&target.stop()),
            [DISCOVERY, OAUTH_METADATA, DISCOVERY, OAUTH_METADATA]
        );
    }
}

#[tokio::test]
async fn another_git_marker_kind_does_not_authorize_the_new_wire_shape() {
    let (_root, target, record, authority) =
        hosted_authority_with(HostedCapability::Git(Some("openengine.git-transport/v2"))).await;
    authority
        .submit(&record, &generic_git_request(true, false))
        .await
        .assert_error();
    assert_eq!(routes(&target.stop()), [DISCOVERY, OAUTH_METADATA]);
}

#[tokio::test]
async fn old_hosted_target_refuses_profile_git_source_and_resume_credentials_before_auth() {
    let (_root, target, record, authority) =
        hosted_authority_with(HostedCapability::Git(None)).await;
    let request = generic_git_request(true, false);
    let profile = openengine_cluster_protocol::RunProfileRunRequest {
        requests: None,
        profile_name: None,
        environment_name: None,
        workspace: None,
        context_sources: Vec::new(),
        run_id: request.run_id,
        profile: openengine_cluster_protocol::RunProfileSelector {
            scope: RunProfileScope::User,
            name: RunProfileName::new("generic").assert_value(),
        },
        title: request.submission.title,
        initial_input: request.submission.initial_input,
        source: request.submission.source,
        submission_key: request.submission.submission_key,
        environment: None,
        connections: request.connections,
        github_token: None,
        git_credentials: None,
    };
    authority
        .profile_run(&record, &profile)
        .await
        .assert_error();
    let resume: openengine_cluster_protocol::RunResumeParams = serde_json::from_value(json!({
        "runId":"018f5e78-7f95-7c22-8d98-3f15af20c991",
        "gitCredentials":{"kind":"ssh","privateKey":"private-key-secret","knownHosts":"known-host-secret"}
    })).assert_value();
    authority
        .hosted_run_resume(&record, resume)
        .await
        .assert_error();
    assert_eq!(
        routes(&target.stop()),
        [DISCOVERY, OAUTH_METADATA, DISCOVERY, OAUTH_METADATA]
    );
}

#[tokio::test]
async fn supported_hosted_target_transmits_private_credentials_only_in_the_envelope() {
    let (_root, target, record, authority) = hosted_authority_with(HostedCapability::Git(Some(
        openengine_cluster_protocol::GIT_TRANSPORT_KIND,
    )))
    .await;
    let mut request = generic_git_request(true, true);
    request
        .submission
        .source
        .as_mut()
        .assert_value()
        .remote
        .as_mut()
        .assert_value()
        .url = openengine_cluster_protocol::GitRemoteUrl::new(
        "https://git.example/nested/team/project.git",
    )
    .assert_value();
    authority.submit(&record, &request).await.assert_value();
    let requests = target.stop();
    assert_eq!(
        routes(&requests),
        [DISCOVERY, OAUTH_METADATA, TOKEN, SESSION, RUN]
    );
    let body: Value = serde_json::from_str(&requests.last().assert_value().body).assert_value();
    assert_eq!(body["gitCredentials"]["password"], "transport-secret");
    assert!(!body["submission"].to_string().contains("transport-secret"));
    assert!(!body["submission"].to_string().contains("private-user"));
}

#[path = "runtime_lanes/review.rs"]
mod review;

#[path = "runtime_lanes/recovery.rs"]
mod recovery;

fn core_catalog_response(
    request: &CapturedHttpRequest,
    origin: &str,
    tokens: &mut u8,
) -> (&'static str, String) {
    if (request.method.as_str(), request.path.as_str()) == DISCOVERY {
        let mut document: Value =
            serde_json::from_str(&hosted_lane_discovery(origin, true)).assert_value();
        document["extensions"]["runtime_harnesses"] = json!({
            "kind":openengine_cluster_protocol::RUNTIME_HARNESSES_KIND,
            "lanes":[{"harness":"codex","provider":"openai"}]
        });
        return ("200 OK", document.to_string());
    }
    hosted_response(request, origin, tokens, true)
}

#[tokio::test]
async fn unsupported_contribution_defaults_and_overrides_stop_before_oauth_or_request_bodies() {
    for override_lane in [false, true] {
        for store_profile in [false, true] {
            let root = temp_root();
            let target = RecordingTarget::spawn(core_catalog_response).await;
            let (record, authority) = authenticated_authority(&root, &target.origin).await;
            let mut request = run_request(if override_lane {
                json!({"kind":"agent","lane":{"harness":"opencode","provider":"openai"},"model":"opaque-model"})
            } else {
                lane_free_binding()
            });
            if !override_lane {
                request.submission.runtime.harness =
                    openengine_cluster_protocol::HarnessId::new("opencode").assert_value();
            }
            let authority: &dyn TargetControlAuthority = &authority;
            let error = if store_profile {
                let mut profile = profile_request(lane_free_binding());
                profile.runtime = request.submission.runtime;
                authority.profile_set(&record, profile).await.assert_error()
            } else {
                authority.submit(&record, &request).await.assert_error()
            };
            assert!(
                error
                    .to_string()
                    .contains("target does not advertise runtime lane opencode/openai")
            );
            assert_eq!(routes(&target.stop()), [DISCOVERY, OAUTH_METADATA]);
        }
    }
}

fn hosted_document(origin: &str) -> Value {
    serde_json::from_str(&hosted_discovery(origin)).assert_value()
}

async fn size_target(sizes: Option<Vec<openengine_cluster_protocol::RunSize>>) -> RecordingTarget {
    RecordingTarget::spawn(move |request, origin, tokens| {
        if (request.method.as_str(), request.path.as_str()) == DISCOVERY {
            let mut document: Value = hosted_document(origin);
            if let Some(sizes) = &sizes {
                document["extensions"]["run_size_catalog"] = json!({
                    "kind": openengine_cluster_protocol::RUN_SIZES_KIND,
                    "default": sizes.first(),
                    "sizes": sizes.iter().map(|id| json!({
                        "id":id, "description":"Target-owned hardware description"
                    })).collect::<Vec<_>>()
                });
            }
            return ("200 OK", document.to_string());
        }
        hosted_response(request, origin, tokens, false)
    })
    .await
}

#[tokio::test]
async fn arbitrary_run_sizes_reach_the_hosted_target_without_discovery_allowlisting() {
    for sizes in [
        None,
        Some(Vec::new()),
        Some(vec![run_size("custom-big-box")]),
    ] {
        for profile in [false, true] {
            let root = temp_root();
            let target = size_target(sizes.clone()).await;
            let (record, authority) = authenticated_authority(&root, &target.origin).await;
            let size = run_size("custom-big-box");
            if profile {
                let mut request = profile_request(lane_free_binding());
                request.runtime.size = Some(size.clone());
                authority.profile_set(&record, request).await.assert_value();
            } else {
                let mut request = run_request(lane_free_binding());
                request.submission.runtime.size = Some(size.clone());
                authority.submit(&record, &request).await.assert_value();
            }
            let requests = target.stop();
            let route = if profile { PROFILE_SET } else { RUN };
            assert_eq!(
                routes(&requests),
                [DISCOVERY, OAUTH_METADATA, TOKEN, SESSION, route]
            );
            let body: Value =
                serde_json::from_str(&requests.last().assert_value().body).assert_value();
            let runtime = if profile {
                &body["runtime"]
            } else {
                &body["submission"]["runtime"]
            };
            assert_eq!(runtime["size"], size.as_str());
        }
    }
}

#[tokio::test]
async fn target_size_rejection_reaches_the_caller_after_the_request_is_sent() {
    let target =
        RecordingTarget::spawn(|request, origin, tokens| {
            if (request.method.as_str(), request.path.as_str()) == RUN {
                return ("400 Bad Request", json!({
                "code":"unsupported_size", "message":"this target does not offer custom-big-box"
            }).to_string());
            }
            hosted_response(request, origin, tokens, false)
        })
        .await;
    let root = temp_root();
    let (record, authority) = authenticated_authority(&root, &target.origin).await;
    let mut request = run_request(lane_free_binding());
    request.submission.runtime.size = Some(run_size("custom-big-box"));
    let error = authority.submit(&record, &request).await.assert_error();
    assert!(
        error
            .to_string()
            .contains("this target does not offer custom-big-box")
    );
    assert_eq!(
        routes(&target.stop()),
        [DISCOVERY, OAUTH_METADATA, TOKEN, SESSION, RUN]
    );
}

#[tokio::test]
async fn size_listing_reads_authenticated_catalogs_with_maximum_unicode_descriptors() {
    let root = temp_root();
    for count in [1, 128] {
        let target = RecordingTarget::spawn(move |request, origin, tokens| {
            if (request.method.as_str(), request.path.as_str()) != DISCOVERY {
                return hosted_response(request, origin, tokens, false);
            }
            let prefix = if request.authorization.is_some() {
                "org-enabled"
            } else {
                "deployment"
            };
            let description = if count == 1 {
                "16 vCPU, 64 GiB RAM".to_owned()
            } else {
                "é".repeat(512)
            };
            let identifier = |index| {
                let mut id = format!("{prefix}-{index}");
                if count == 128 {
                    id.push_str(&"🚀".repeat(128 - id.chars().count()));
                }
                id
            };
            let mut document = hosted_document(origin);
            document["extensions"]["run_size_catalog"] = json!({
                "kind":openengine_cluster_protocol::RUN_SIZES_KIND,
                "default":identifier(0),
                "sizes":(0..count).map(|index| json!({
                    "id":identifier(index), "description":description,
                })).collect::<Vec<_>>()
            });
            // ASCII-escaping JSON encoders emit surrogate pairs for supplementary characters.
            let encoded = document
                .to_string()
                .replace('é', "\\u00e9")
                .replace('🚀', "\\ud83d\\ude80");
            if count == 128 {
                assert!(encoded.len() > 512 * 1024);
                assert!(encoded.len() < 1024 * 1024);
            }
            ("200 OK", encoded)
        })
        .await;
        let (record, authority) = authenticated_authority(&root, &target.origin).await;
        let catalog = authority.run_sizes(&record).await.assert_value();
        let default = catalog.default.as_ref().assert_value().as_str();
        assert!(default.starts_with("org-enabled-0"));
        assert_eq!(catalog.sizes.len(), count);
        if count == 1 {
            assert_eq!(default, "org-enabled-0");
            assert_eq!(catalog.sizes[0].description, "16 vCPU, 64 GiB RAM");
        } else {
            assert_eq!(default.chars().count(), 128);
            assert_eq!(catalog.sizes[127].id.as_str().chars().count(), 128);
            assert_eq!(catalog.sizes[127].description.len(), 1024);
        }
        let requests = target.stop();
        assert_eq!(
            routes(&requests),
            [DISCOVERY, OAUTH_METADATA, TOKEN, SESSION, DISCOVERY]
        );
        assert!(requests.first().assert_value().authorization.is_none());
        assert!(requests.last().assert_value().authorization.is_some());
    }
}

#[tokio::test]
async fn size_listing_rejects_public_and_authenticated_discovery_above_one_mebibyte() {
    for authenticated in [false, true] {
        let root = temp_root();
        let target = RecordingTarget::spawn(move |request, origin, tokens| {
            if (request.method.as_str(), request.path.as_str()) == DISCOVERY
                && request.authorization.is_some() == authenticated
            {
                let body = hosted_discovery(origin) + &" ".repeat(1024 * 1024);
                assert!(body.len() > 1024 * 1024);
                return ("200 OK", body);
            }
            hosted_response(request, origin, tokens, false)
        })
        .await;
        let (record, authority) = authenticated_authority(&root, &target.origin).await;
        let error = authority.run_sizes(&record).await.assert_error();
        let operation = if authenticated {
            "target run sizes"
        } else {
            "native-v2 target discovery"
        };
        assert_eq!(
            error.to_string(),
            format!("{operation} response is too large")
        );
        let requests = target.stop();
        assert_eq!(
            routes(&requests),
            if authenticated {
                vec![DISCOVERY, OAUTH_METADATA, TOKEN, SESSION, DISCOVERY]
            } else {
                vec![DISCOVERY]
            }
        );
    }
}

#[tokio::test]
async fn wait_suspend_and_vector_capabilities_refuse_before_tokens_or_request_bodies() {
    use openengine_cluster_protocol::{RunVectorParams, RunVectorsParams, VectorId};
    for operation in 0..4 {
        let root = temp_root();
        let target = RecordingTarget::spawn(|request, origin, _| {
            if (request.method.as_str(), request.path.as_str()) == DISCOVERY {
                let mut document = hosted_document(origin);
                document["extensions"]
                    .as_object_mut()
                    .assert_value()
                    .remove("run_vectors");
                ("200 OK", document.to_string())
            } else if (request.method.as_str(), request.path.as_str()) == OAUTH_METADATA {
                ("200 OK", oauth_metadata(origin))
            } else {
                unexpected()
            }
        })
        .await;
        let (record, authority) = authenticated_authority(&root, &target.origin).await;
        let authority: &dyn TargetControlAuthority = &authority;
        let run_id = openengine_cluster_protocol::RunId::new("run-wait");
        let error = match operation {
            0 => {
                let mut request = run_request(json!({"kind":"request"}));
                request.submission.graph.root = serde_json::from_value(json!({
                    "kind":"verifier", "name":"worker", "worker":zeroshot_engine::native_v2_wait::WAIT_WORKER_REF,
                    "input":zeroshot_engine::native_v2_wait::input_schema().assert_value(), "output":{"kind":"null"},
                    "signals":zeroshot_engine::native_v2_wait::signal_labels().assert_value(),
                    "diagnostic":zeroshot_engine::native_v2_wait::diagnostic_schema().assert_value(),
                    "inputBindings":[], "writeBindings":[], "attempts":1
                })).assert_value();
                authority.submit(&record, &request).await.assert_error()
            }
            1 => authority
                .validate_run_suspension(&record)
                .await
                .assert_error(),
            2 => authority
                .hosted_run_vectors(
                    &record,
                    RunVectorsParams {
                        part_id: None,
                        run_id,
                        after: None,
                        limit: None,
                    },
                )
                .await
                .assert_error(),
            _ => authority
                .hosted_run_vector(
                    &record,
                    RunVectorParams {
                        part_id: None,
                        run_id,
                        id: VectorId::new("entry").assert_value(),
                    },
                )
                .await
                .assert_error(),
        };
        let marker = match operation {
            0 => "openengine.request-wait/v1",
            1 => "openengine.run-suspension/v1",
            _ => "openengine.run-vectors/v1",
        };
        assert!(
            error.to_string().contains(marker),
            "operation {operation}: {error}"
        );
        assert_eq!(
            routes(&target.stop()),
            if operation == 0 {
                vec![DISCOVERY, OAUTH_METADATA]
            } else {
                vec![DISCOVERY]
            }
        );
    }
}

#[tokio::test]
async fn steer_instruction_limit_profile_set_and_show_read_large_replies() {
    let root = temp_root();
    let mut request = profile_request(
        json!({"kind":"agent", "model":"fixture", "sessionScope":"execution", "connections":{}}),
    );
    let mut graph = serde_json::to_value(&request.graph).assert_value();
    graph["root"]["instructions"] =
        json!("x".repeat(openengine_cluster_protocol::MAX_NODE_INSTRUCTIONS_BYTES));
    request.graph = serde_json::from_value(graph).assert_value();
    let response = stored_profile(&serde_json::to_string(&request).assert_value());
    let expected = request.graph.clone();
    let target = RecordingTarget::spawn(move |incoming, origin, index| {
        if (incoming.method.as_str(), incoming.path.as_str()) == PROFILE_SET {
            return ("200 OK", response.clone());
        }
        if incoming.path == "/native-v2/profiles/show" {
            let result: Value = serde_json::from_str(&response).assert_value();
            return ("200 OK", result["profile"].to_string());
        }
        hosted_response(incoming, origin, index, true)
    })
    .await;
    let (record, authority) = authenticated_authority(&root, &target.origin).await;
    let stored = authority
        .profile_set(&record, request.clone())
        .await
        .assert_value();
    assert_eq!(stored.profile.graph, expected);
    let shown = authority
        .profile_show(
            &record,
            openengine_cluster_protocol::RunProfileSelector {
                name: request.name,
                scope: request.scope,
            },
        )
        .await
        .assert_value();
    assert_eq!(shown.graph, expected);
    target.stop();
}

#[tokio::test]
async fn steer_target_without_marker_refuses_before_authentication_or_run_connection() {
    let root = temp_root();
    let target = RecordingTarget::spawn(direct_without_marker).await;
    let authority = test_http_authority(root.path("refresh-locks"));
    let error = authority
        .steering_session(
            &direct_target(target.origin.clone()),
            &openengine_cluster_protocol::TargetOecpSessionRequest {
                run_id: Some(openengine_cluster_protocol::RunId::new("steer-target")),
            },
        )
        .await
        .assert_error();
    assert_eq!(error.to_string(), "target does not advertise steering");
    assert_eq!(routes(&target.stop()), [DISCOVERY]);
}

#[tokio::test]
async fn steer_target_with_marker_uses_its_existing_run_connection() {
    let root = temp_root();
    let target = RecordingTarget::spawn(|request, origin, _| {
        match (request.method.as_str(), request.path.as_str()) {
            DISCOVERY => ("200 OK", serde_json::to_string(
                &TargetDiscoveryDocument::direct(TargetAuthentication::None).with_steering()
            ).assert_value()),
            ("POST", "/native-v2/oecp-session") => {
                assert_eq!(serde_json::from_str::<Value>(&request.body).assert_value(), json!({"runId":"steer-target"}));
                ("200 OK", json!({"endpoint":format!("{}/native-v2/oecp", origin.replacen("http:","ws:",1))}).to_string())
            }
            _ => unexpected(),
        }
    }).await;
    let authority = test_http_authority(root.path("refresh-locks"));
    let access = authority
        .steering_session(
            &direct_target(target.origin.clone()),
            &openengine_cluster_protocol::TargetOecpSessionRequest {
                run_id: Some(openengine_cluster_protocol::RunId::new("steer-target")),
            },
        )
        .await
        .assert_value();
    assert_eq!(
        access.endpoint(),
        format!(
            "{}/native-v2/oecp",
            target.origin.replacen("http:", "ws:", 1)
        )
    );
    assert_eq!(
        routes(&target.stop()),
        [DISCOVERY, ("POST", "/native-v2/oecp-session")]
    );
}

#[path = "runtime_lanes/answer_handoff.rs"]
mod answer_handoff;

#[tokio::test]
async fn launch_names_are_sent_only_to_targets_with_the_exact_capability() {
    use openengine_cluster_protocol::{
        RunLaunchName, TargetRunLaunchNamesDiscovery, RUN_LAUNCH_NAMES_KIND,
    };
    for marker in [None, Some("unknown/v1"), Some(RUN_LAUNCH_NAMES_KIND)] {
        let server = RecordingTarget::spawn(move |request, _, _| {
            match (request.method.as_str(), request.path.as_str()) {
                DISCOVERY => {
                    let mut discovery = TargetDiscoveryDocument::direct(TargetAuthentication::None);
                    discovery.extensions.run_launch_names =
                        marker.map(|kind| TargetRunLaunchNamesDiscovery { kind: kind.into() });
                    ("200 OK", serde_json::to_string(&discovery).assert_value())
                }
                RUN => ("200 OK", RUN_RECEIPT.into()),
                _ => unexpected(),
            }
        })
        .await;
        let root = temp_root();
        let authority = test_http_authority(root.path("locks"));
        let mut request = exact_run_request();
        request.submission.profile_name = Some(RunLaunchName::new("saved-profile").assert_value());
        request.submission.environment_name =
            Some(RunLaunchName::new("Saved environment").assert_value());
        authority
            .submit(&direct_target(&server.origin), &request)
            .await
            .assert_value();
        let requests = server.stop();
        let body: Value = serde_json::from_str(
            &requests
                .iter()
                .find(|request| request.path == RUN.1)
                .assert_value()
                .body,
        )
        .assert_value();
        let submission = &body["submission"];
        assert_eq!(
            submission.get("profileName").and_then(Value::as_str),
            (marker == Some(RUN_LAUNCH_NAMES_KIND)).then_some("saved-profile")
        );
        assert_eq!(
            submission.get("environmentName").and_then(Value::as_str),
            (marker == Some(RUN_LAUNCH_NAMES_KIND)).then_some("Saved environment")
        );
        assert_eq!(
            request
                .submission
                .profile_name
                .as_ref()
                .assert_value()
                .as_str(),
            "saved-profile"
        );
    }
}

async fn profile_target_with_extension(
    key: &'static str,
    marker: Option<&'static str>,
) -> RecordingTarget {
    RecordingTarget::spawn(move |request, origin, tokens| {
        match (request.method.as_str(), request.path.as_str()) {
            DISCOVERY => {
                let mut discovery = hosted_document(origin);
                if let Some(kind) = marker {
                    discovery["extensions"][key] = json!({"kind":kind});
                }
                ("200 OK", discovery.to_string())
            }
            ("POST", "/native-v2/profiles/run") => ("200 OK", RUN_RECEIPT.into()),
            _ => hosted_response(request, origin, tokens, false),
        }
    })
    .await
}

#[tokio::test]
async fn launch_names_profile_requests_keep_old_hosted_targets_compatible() {
    use openengine_cluster_protocol::{RunProfileRunRequest, RUN_LAUNCH_NAMES_KIND};
    for marker in [None, Some("unknown/v1"), Some(RUN_LAUNCH_NAMES_KIND)] {
        let server = profile_target_with_extension("run_launch_names", marker).await;
        let root = temp_root();
        let (record, authority) = authenticated_authority(&root, &server.origin).await;
        let request: RunProfileRunRequest = serde_json::from_value(json!({
            "runId":"018f5e78-7f95-7c22-8d98-3f15af20c991",
            "profile":{"scope":"user","name":"saved-profile"},
            "profileName":"saved-profile", "environmentName":"Saved environment",
            "title":"Launch names", "initialInput":null,
            "submissionKey":"launch-names", "connections":{}
        }))
        .assert_value();
        authority
            .profile_run(&record, &request)
            .await
            .assert_value();
        let requests = server.stop();
        let body: Value = serde_json::from_str(&requests.last().assert_value().body).assert_value();
        assert_eq!(body["profile"]["name"], "saved-profile");
        assert_eq!(
            body.get("profileName").and_then(Value::as_str),
            (marker == Some(RUN_LAUNCH_NAMES_KIND)).then_some("saved-profile")
        );
        assert_eq!(
            body.get("environmentName").and_then(Value::as_str),
            (marker == Some(RUN_LAUNCH_NAMES_KIND)).then_some("Saved environment")
        );
    }
}

#[path = "runtime_lanes/recovery_v2.rs"]
mod recovery_v2;

#[tokio::test]
async fn saved_environment_requires_discovery_and_reaches_both_submission_routes() {
    use openengine_cluster_protocol::RunProfileRunRequest;
    const ID: &str = "0192af4c-7b8c-744f-92d3-21cfaa1bc671";
    const KIND: &str = "openengine.run-environments/v1";
    for marker in [None, Some("unknown/v1"), Some(KIND)] {
        let server = profile_target_with_extension("run_environments", marker).await;
        let root = temp_root();
        let (record, authority) = authenticated_authority(&root, &server.origin).await;
        let scoped = authority
            .with_saved_environment(format!("org:{ID}").parse().assert_value())
            .assert_value();
        let request: RunProfileRunRequest = serde_json::from_value(json!({
            "runId":"018f5e78-7f95-7c22-8d98-3f15af20c991",
            "profile":{"scope":"user","name":"saved-profile"},
            "title":"Environment", "initialInput":null,
            "submissionKey":"saved-environment", "connections":{}
        }))
        .assert_value();
        let result = scoped
            .submit(&record, &run_request(lane_free_binding()))
            .await;
        let profile = scoped.profile_run(&record, &request).await;
        let requests = server.stop();
        if marker != Some(KIND) {
            assert!(result.is_err() && profile.is_err());
            assert_eq!(routes(&requests), [DISCOVERY, DISCOVERY]);
            continue;
        }
        result.assert_value();
        profile.assert_value();
        let mut sent = 0;
        for request in requests
            .iter()
            .filter(|r| r.path == RUN.1 || r.path == "/native-v2/profiles/run")
        {
            let body: Value = serde_json::from_str(&request.body).assert_value();
            assert_eq!(body["environmentRef"], json!({"scope":"org","id":ID}));
            sent += 1;
        }
        assert_eq!(sent, 2);
    }
}

#[tokio::test]
async fn log_selection_requires_exact_direct_capability_before_any_stream() {
    use openengine_cluster_protocol::{LOG_SELECTION_KIND, RunId, TargetOecpSessionRequest};
    for hosted in [false, true] {
        for marker in [None, Some("unknown/v1"), Some(LOG_SELECTION_KIND)] {
            let server = RecordingTarget::spawn(move |request, origin, _| {
                if (request.method.as_str(), request.path.as_str()) == ("POST", "/native-v2/oecp-session") {
                    assert!(!hosted && marker == Some(LOG_SELECTION_KIND));
                    assert_eq!(serde_json::from_str::<Value>(&request.body).assert_value(), json!({"runId":"run-1"}));
                    return ("200 OK", json!({"endpoint":format!("{}/native-v2/oecp", origin.replacen("http:", "ws:", 1))}).to_string());
                }
                assert_eq!((request.method.as_str(), request.path.as_str()), DISCOVERY);
                let mut document = if hosted {
                    serde_json::from_str::<Value>(&hosted_discovery(origin)).assert_value()
                } else {
                    serde_json::to_value(TargetDiscoveryDocument::direct(
                        TargetAuthentication::None,
                    ))
                    .assert_value()
                };
                if let Some(kind) = marker {
                    document["extensions"]["log_selection"] = json!({"kind":kind});
                }
                ("200 OK", document.to_string())
            })
            .await;
            let root = temp_root();
            let authority = test_http_authority(root.path("locks"));
            let target = if hosted {
                hosted_target("prod", &server.origin)
            } else {
                direct_target(&server.origin)
            };
            let result = authority
                .log_selection_session(
                    &target,
                    &TargetOecpSessionRequest {
                        run_id: Some(RunId::new("run-1")),
                    },
                )
                .await;
            if !hosted && marker == Some(LOG_SELECTION_KIND) {
                result.assert_value();
            } else {
                assert!(
                    result
                        .assert_error()
                        .to_string()
                        .contains("log-selection/v1")
                );
            }
            let expected = if !hosted && marker == Some(LOG_SELECTION_KIND) {
                vec![DISCOVERY, ("POST", "/native-v2/oecp-session")]
            } else {
                vec![DISCOVERY]
            };
            assert_eq!(routes(&server.stop()), expected);
        }
    }
}
