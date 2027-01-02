use openengine_cluster_testkit::fixture::run_size;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use openengine_cluster_client::{ClientError, ClusterClient};
use openengine_cluster_client::websocket::{DialedWebSocketTransport, WebSocketTransport};
use openengine_cluster_protocol::{
    CheckpointId, IdempotencyKey, ResolvedSource, RunCheckpointsParams, RunDiscardWorkspaceParams,
    RunId, RunListParams, RunResumeFrom, NOT_FOUND, WORKSPACE_CHECKPOINTS_KIND, RunResumeParams,
    RunSubmission, RunTitle, SourceBranchId, INVALID_PARAMS, SCHEMA_VIOLATION, SourceRepositoryId,
    SourceRevisionId, TargetPrivateBootstrapRequest, WORKSPACE_RECOVERY_KIND,
    NODE_RUNTIME_LANES_KIND,
};
use openengine_cluster_server::identity::{
    BindingAttributes, ConnectionIdentity, ConnectionIdentityConfig, PrincipalId, TenantId,
};
use openengine_cluster_testkit::admission::graph_fixture;
use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{AUTHORIZATION, HeaderValue};

use super::*;
use super::private_access::encode_lower;
use crate::native_v2_platform::{
    AllocatedCapsule, CapsuleAllocationUnavailable, CapsuleAllocator, CapsuleCleanupUnavailable,
    CapsuleDestroyed, ControllerClaimUnavailable, ExclusiveControllerClaim,
};
use crate::native_v2_supervisor::RunRuntimeExit;
use crate::v2_run_ledger::fake::FakeRunLedger;

#[path = "tests/http.rs"]
mod http_fixture;
use http_fixture::{TestHttpRequest, http};

#[path = "tests/lifecycle.rs"]
mod lifecycle;

#[path = "tests/history.rs"]
mod history;

#[path = "tests/tasks.rs"]
mod tasks;

#[path = "tests/resume_refusals.rs"]
mod resume_refusals;

#[path = "tests/checkpoint_opt_out.rs"]
mod checkpoint_opt_out;

struct Claim;
impl ExclusiveControllerClaim for Claim {}

struct NoAllocation;

#[async_trait]
impl CapsuleAllocator for NoAllocation {
    fn retains_suspended_ledger(&self) -> bool {
        true
    }

    async fn claim_controller(
        &self,
        _run_id: &RunId,
    ) -> Result<Arc<dyn ExclusiveControllerClaim>, ControllerClaimUnavailable> {
        Ok(Arc::new(Claim))
    }

    async fn allocate(
        &self,
        request: crate::native_v2_platform::CapsuleAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, CapsuleAllocationUnavailable> {
        let crate::native_v2_platform::CapsuleAllocationRequest {
            run_id: _run_id,
            admitted: _admitted,
            github_token: _github_token,
            ..
        } = request;
        Err(CapsuleAllocationUnavailable::Runtime)
    }

    async fn destroy_or_confirm_absent(
        &self,
        _run_id: &RunId,
        _exit: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        Ok(CapsuleDestroyed::confirmed())
    }
}

async fn test_controller() -> Result<Arc<NativeV2PlatformController>, TargetAuthorityError> {
    NativeV2PlatformController::new(Arc::new(FakeRunLedger::new()), Arc::new(NoAllocation))
        .await
        .map(Arc::new)
        .map_err(|error| TargetAuthorityError::unavailable(error.to_string()))
}

fn fixture_run_sizes() -> openengine_cluster_protocol::TargetRunSizesDiscovery {
    let id = openengine_cluster_testkit::fixture::run_size("small");
    openengine_cluster_protocol::TargetRunSizesDiscovery::new(
        Some(id.clone()),
        vec![
            openengine_cluster_protocol::RunSizeDescriptor::new(id, "Test fixture resources")
                .assert_value(),
        ],
    )
    .assert_value()
}

#[derive(Default)]
struct FakeFactory {
    diagnostics: OperatorDiagnosticStore,
    suspension: bool,
    workspace_checkpoints: bool,
    controllers: AtomicUsize,
    submissions: AtomicUsize,
    active_submissions: AtomicUsize,
    max_active_submissions: AtomicUsize,
    commit_attributions: std::sync::Mutex<Vec<CommitAttribution>>,
}

type CommitAttribution = (
    Option<openengine_cluster_protocol::CommitIdentity>,
    Option<openengine_cluster_protocol::CommitIdentity>,
);

#[async_trait]
impl TargetControllerFactory for FakeFactory {
    fn operator_diagnostics(&self, run_id: &RunId) -> TargetOperatorDiagnostics {
        self.diagnostics.snapshot(run_id)
    }

    fn supports_run_suspension(&self) -> bool {
        self.suspension
    }
    fn run_sizes(&self) -> Option<openengine_cluster_protocol::TargetRunSizesDiscovery> {
        Some(fixture_run_sizes())
    }

    fn supports_workspace_recovery(&self) -> bool {
        true
    }

    fn supports_workspace_checkpoints(&self) -> bool {
        self.workspace_checkpoints
    }

    async fn create(&self) -> Result<Arc<NativeV2PlatformController>, TargetAuthorityError> {
        self.controllers.fetch_add(1, Ordering::SeqCst);
        test_controller().await
    }

    async fn resume_handoff(
        &self,
        _controller: &NativeV2PlatformController,
        params: RunResumeParams,
        scope: Option<openengine_cluster_protocol::UpstreamProxy>,
    ) -> Result<openengine_cluster_protocol::RunResumeResult, TargetAuthorityError> {
        assert_eq!(params.run_id, run_id());
        assert_eq!(params.if_revision.assert_value().as_str(), "suspended");
        assert!(params.github_token.is_none());
        assert_eq!(scope.assert_value().grant, "fresh-grant");
        Ok(openengine_cluster_protocol::RunResumeResult {
            run_id: params.run_id.clone(),
            resumed_from: params.run_id,
            current_part_id: other_run_id(),
        })
    }

    async fn submit(
        &self,
        _controller: &NativeV2PlatformController,
        request: TargetRunRequest,
    ) -> Result<TargetRunReceipt, TargetAuthorityError> {
        let active = self.active_submissions.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active_submissions
            .fetch_max(active, Ordering::SeqCst);
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        self.active_submissions.fetch_sub(1, Ordering::SeqCst);
        self.submissions.fetch_add(1, Ordering::SeqCst);
        self.commit_attributions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((request.commit_identity, request.commit_co_author));
        Ok(TargetRunReceipt {
            current_part_id: request.run_id.clone(),
            run_id: request.run_id,
        })
    }
}

#[tokio::test]
async fn direct_target_advertises_suspension_and_routes_vector_reads() {
    use openengine_cluster_protocol::{RunVectorParams, RunVectorsParams, VectorId};
    let (address, endpoint, task) = direct_test_server(Arc::new(FakeFactory {
        suspension: true,
        ..FakeFactory::default()
    }))
    .await;
    let document = target_discovery(address).await;
    assert_eq!(
        document.extensions.run_suspension.assert_value().kind,
        "openengine.run-suspension/v1"
    );
    assert_eq!(
        document.extensions.request_wait.assert_value().kind,
        "openengine.request-wait/v1"
    );
    assert_eq!(
        document.extensions.run_vectors.assert_value().kind,
        "openengine.run-vectors/v1"
    );
    let client = connect_client(&endpoint, None).await;
    for error in [
        client
            .run_vectors(RunVectorsParams {
                part_id: None,
                run_id: run_id(),
                after: None,
                limit: Some(1),
            })
            .await
            .unwrap_err(),
        client
            .run_vector(RunVectorParams {
                part_id: None,
                run_id: run_id(),
                id: VectorId::new("entry").assert_value(),
            })
            .await
            .unwrap_err(),
    ] {
        let ClientError::Rpc(error) = error else {
            panic!("controller response expected")
        };
        assert_eq!(error.data.assert_value().code, NOT_FOUND);
    }
    let error = client
        .run_suspend(openengine_cluster_protocol::RunSuspendParams::new(run_id()))
        .await
        .unwrap_err();
    let ClientError::Rpc(error) = error else {
        panic!("controller response expected")
    };
    assert_eq!(error.data.assert_value().code, NOT_FOUND);
    task.abort();
}

struct FakeSessions;

struct RejectingFactory;

#[async_trait]
impl TargetControllerFactory for RejectingFactory {
    fn run_sizes(&self) -> Option<openengine_cluster_protocol::TargetRunSizesDiscovery> {
        Some(fixture_run_sizes())
    }

    async fn create(&self) -> Result<Arc<NativeV2PlatformController>, TargetAuthorityError> {
        test_controller().await
    }

    async fn submit(
        &self,
        _controller: &NativeV2PlatformController,
        _request: TargetRunRequest,
    ) -> Result<TargetRunReceipt, TargetAuthorityError> {
        Err(TargetAuthorityError::invalid(
            "graph verification rejected the graph: required payload target issueNumber is not defined by a binding",
        ))
    }
}

#[async_trait]
impl TargetSessionAuthority for FakeSessions {
    async fn authenticate_control(
        &self,
        bearer_token: &str,
    ) -> Result<ConnectionIdentity, TargetAuthorityError> {
        (bearer_token == "control-token")
            .then(identity)
            .ok_or_else(TargetAuthorityError::unauthorized)
    }

    async fn issue_oecp(
        &self,
        _identity: &ConnectionIdentity,
        request: &TargetOecpSessionRequest,
    ) -> Result<String, TargetAuthorityError> {
        request
            .run_id
            .as_ref()
            .is_some_and(|candidate| candidate == &run_id())
            .then(|| "oecp-token".to_owned())
            .ok_or_else(|| TargetAuthorityError::invalid("run-scoped session required"))
    }

    async fn authenticate_oecp(
        &self,
        bearer_token: &str,
    ) -> Result<ConnectionIdentity, TargetAuthorityError> {
        (bearer_token == "oecp-token")
            .then(identity)
            .ok_or_else(TargetAuthorityError::unauthorized)
    }
}

fn identity() -> ConnectionIdentity {
    ConnectionIdentity::new(ConnectionIdentityConfig {
        principal: PrincipalId::new("test-user"),
        tenant: TenantId::new("test-target"),
        issued_at_ms: None,
        expires_at_ms: u64::MAX,
        binding_attributes: BindingAttributes::default(),
    })
}

fn run_id() -> RunId {
    RunId::new("018f5e78-7f95-7c22-8d98-3f15af20c991")
}

fn other_run_id() -> RunId {
    RunId::new("018f5e78-7f95-7c22-8d98-3f15af20c992")
}

async fn direct_test_server(
    factory: Arc<dyn TargetControllerFactory>,
) -> (
    std::net::SocketAddr,
    String,
    tokio::task::JoinHandle<Result<(), std::io::Error>>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.assert_value();
    let address = listener.local_addr().assert_value();
    let endpoint = format!("ws://{address}{OECP_PATH}");
    let server = Arc::new(
        NativeV2TargetServer::new_direct(
            Arc::new(NativeV2TargetAuthority::new(factory)),
            identity(),
            endpoint.clone(),
        )
        .assert_value(),
    );
    (address, endpoint, tokio::spawn(server.serve(listener)))
}

fn request() -> TargetRunRequest {
    TargetRunRequest {
        checkout_connection: None,
        upstream_proxy: None,
        github_token_checkout_only: false,
        requests: None,
        run_id: run_id(),
        submission: RunSubmission {
            profile_name: None,
            environment_name: None,
            workspace: None,
            context_sources: Vec::new(),
            environment: None,
            title: RunTitle::new("Target authority test").assert_value(),
            graph: graph_fixture("worker", json!({"kind": "null"})),
            initial_input: Value::Null,
            runtime: crate::native_v2_candidate::test_support::codex_runtime(
                run_size("small"),
                BTreeMap::new(),
            ),
            source: Some(ResolvedSource {
                comparison: None,
                repository: SourceRepositoryId::new("owner/repo").assert_value(),
                branch: SourceBranchId::new("main").assert_value(),
                revision: SourceRevisionId::new("0123456789abcdef0123456789abcdef01234567")
                    .assert_value(),
                remote: None,
            }),
            submission_key: IdempotencyKey::new("target-authority-test").assert_value(),
        },
        connections: BTreeMap::new(),
        connection_resolver: None,
        github_token: None,
        commit_identity: None,
        commit_co_author: None,
        git_credentials: None,
    }
}

#[tokio::test]
async fn target_refuses_unsupported_bindings_before_allocating_a_controller() {
    let factory = Arc::new(FakeFactory::default());
    let authority = NativeV2TargetAuthority::new(factory.clone());
    for (binding, expected) in [
        (
            json!({"kind":"issue_delivery"}),
            "cannot retain issue delivery records",
        ),
        (
            json!({"kind":"script","command":["true"]}),
            openengine_cluster_protocol::SCRIPT_BINDINGS_KIND,
        ),
        (
            json!({"kind":"script","command":["true"],"effect":{"namespace":"orders","keyField":"id"}}),
            openengine_cluster_protocol::SCRIPT_EFFECTS_LOCAL_ONLY,
        ),
    ] {
        let mut request = request();
        request.submission.runtime.nodes_mut().insert(
            openengine_cluster_protocol::NodeName::new("publish").assert_value(),
            serde_json::from_value(binding).assert_value(),
        );
        let error = authority.submit(request).await.unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
    }
    let mut request = request();
    request
        .submission
        .runtime
        .global_agents_mut()
        .postmortem
        .runtime =
        Some(serde_json::from_value(json!({"kind":"agent","model":"independent"})).assert_value());
    let error = authority.submit(request).await.unwrap_err();
    assert!(
        error
            .to_string()
            .contains(openengine_cluster_protocol::POSTMORTEM_RUNTIME_KIND),
        "{error}"
    );
    assert_eq!(factory.controllers.load(Ordering::SeqCst), 0);
    assert_eq!(factory.submissions.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn concurrent_target_submissions_share_one_host_turn() {
    let factory = Arc::new(FakeFactory::default());
    let authority = Arc::new(NativeV2TargetAuthority::new(factory.clone()));
    let left = {
        let authority = authority.clone();
        tokio::spawn(async move { authority.submit(request()).await })
    };
    let right = {
        let authority = authority.clone();
        tokio::spawn(async move { authority.submit(request()).await })
    };
    let (left, right) = tokio::join!(left, right);
    assert_eq!(
        left.assert_value().assert_value(),
        right.assert_value().assert_value()
    );
    assert_eq!(factory.controllers.load(Ordering::SeqCst), 1);
    assert_eq!(factory.submissions.load(Ordering::SeqCst), 2);
    assert_eq!(factory.max_active_submissions.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn hosted_sessions_are_authenticated_and_run_scoped() {
    let listener = TcpListener::bind("127.0.0.1:0").await.assert_value();
    let address = listener.local_addr().assert_value();
    let factory = Arc::new(FakeFactory::default());
    let endpoint = format!("ws://{address}{OECP_PATH}");
    let server = Arc::new(
        NativeV2TargetServer::new_hosted(
            Arc::new(NativeV2TargetAuthority::new(factory.clone())),
            Arc::new(FakeSessions),
            endpoint.clone(),
        )
        .assert_value(),
    );
    let task = tokio::spawn(server.serve(listener));

    let document = target_discovery(address).await;
    assert_eq!(document.authentication, TargetAuthentication::HostedOauth);
    assert_eq!(document.kind, DISCOVERY_KIND);
    assert_workspace_recovery_capability(&document, false);
    assert_node_runtime_lanes_capability(&document);
    assert_eq!(
        http(
            address,
            TestHttpRequest::empty(
                "GET",
                &format!("{OPERATOR_DIAGNOSTICS_PATH_PREFIX}{}", run_id().as_str()),
                Some("control-token"),
            ),
        )
        .await
        .status,
        404
    );

    let encoded = serde_json::to_vec(&request()).assert_value();
    http(
        address,
        TestHttpRequest::body("POST", RUN_PATH, None, &encoded),
    )
    .await
    .assert_problem(401, "request.unauthorized", "unauthorized");
    let accepted = http(
        address,
        TestHttpRequest::body("POST", RUN_PATH, Some("control-token"), &encoded),
    )
    .await;
    assert_eq!(accepted.status, 200);
    let receipt: TargetRunReceipt = serde_json::from_slice(&accepted.body).assert_value();
    assert_eq!(
        serde_json::to_value(receipt).assert_value(),
        json!({"runId":run_id()})
    );

    let session_body = serde_json::to_vec(&TargetOecpSessionRequest {
        run_id: Some(run_id()),
    })
    .assert_value();
    let session = http(
        address,
        TestHttpRequest::body("POST", SESSION_PATH, Some("control-token"), &session_body),
    )
    .await;
    assert_eq!(session.status, 200);
    let session: TargetOecpSession = serde_json::from_slice(&session.body).assert_value();
    assert_eq!(session.endpoint, endpoint);
    connect_and_list(&session.endpoint, Some("oecp-token")).await;
    assert_workspace_recovery(&session.endpoint, Some("oecp-token"), false).await;

    task.abort();
}

#[tokio::test]
async fn malformed_and_unknown_http_requests_return_structured_problems() {
    let (address, _, task) = direct_test_server(Arc::new(FakeFactory::default())).await;

    http(address, TestHttpRequest::body("POST", RUN_PATH, None, b"{"))
        .await
        .assert_problem(400, "request.invalid", "target run request is malformed");
    http(
        address,
        TestHttpRequest::empty("GET", "/native-v2/missing", None),
    )
    .await
    .assert_problem(404, "request.not_found", "target route was not found");

    task.abort();
}

#[tokio::test]
async fn run_admission_rejects_unsafe_commit_identities_before_submission() {
    let factory = Arc::new(FakeFactory::default());
    let (address, _, task) = direct_test_server(factory.clone()).await;
    let bot = crate::native_v2_candidate::test_support::bot_commit_identity();
    let co_author = crate::native_v2_candidate::test_support::co_author_identity();
    let submit = |fields: Value| {
        let mut body = serde_json::to_value(request()).assert_value();
        for (field, identity) in fields.as_object().assert_value() {
            body[field] = identity.clone();
        }
        let encoded = serde_json::to_vec(&body).assert_value();
        async move {
            http(
                address,
                TestHttpRequest::body("POST", RUN_PATH, None, &encoded),
            )
            .await
        }
    };
    let oversized = "x".repeat(257);
    for field in ["commitIdentity", "commitCoAuthor"] {
        for value in [
            "",
            " ",
            ",;",
            "bell\u{7}",
            "line\nbreak",
            "open<",
            "close>",
            oversized.as_str(),
        ] {
            for identity in [
                json!({"name": value, "email": bot.email()}),
                json!({"name": bot.name(), "email": value}),
            ] {
                submit(json!({ field: identity })).await.assert_problem(
                    400,
                    "request.invalid",
                    "target run request is malformed",
                );
            }
        }
    }
    assert_eq!(factory.submissions.load(Ordering::SeqCst), 0);

    let accepted = submit(json!({
        "commitIdentity": {"name": bot.name(), "email": bot.email()},
        "commitCoAuthor": {"name": co_author.name(), "email": co_author.email()},
    }))
    .await;
    assert_eq!(accepted.status, 200);
    assert_eq!(
        *factory
            .commit_attributions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        vec![(Some(bot), Some(co_author))]
    );
    task.abort();
}

#[tokio::test]
async fn run_rejection_returns_a_bounded_public_diagnostic() {
    let (address, _, task) = direct_test_server(Arc::new(RejectingFactory)).await;
    let encoded = serde_json::to_vec(&request()).assert_value();
    let rejected = http(
        address,
        TestHttpRequest::body("POST", RUN_PATH, None, &encoded),
    )
    .await;

    assert_eq!(rejected.status, 400);
    let detail = serde_json::from_slice::<TargetHttpProblem>(&rejected.body).assert_value();
    assert_eq!(detail.code(), TARGET_RUN_REJECTED_CODE);
    assert_eq!(
        detail.message(),
        "graph verification rejected the graph: required payload target issueNumber is not defined by a binding"
    );
    task.abort();
}

#[tokio::test]
async fn direct_target_remains_auth_free_without_private_bootstrap() {
    let (address, endpoint, task) = direct_test_server(Arc::new(FakeFactory::default())).await;
    assert_eq!(
        http(
            address,
            TestHttpRequest::empty(
                "GET",
                &format!("{OPERATOR_DIAGNOSTICS_PATH_PREFIX}{}", run_id().as_str()),
                None,
            ),
        )
        .await
        .status,
        404
    );
    let session = http(
        address,
        TestHttpRequest::body("POST", SESSION_PATH, None, b"{}"),
    )
    .await;
    assert_eq!(session.status, 200);
    let session: TargetOecpSession = serde_json::from_slice(&session.body).assert_value();
    assert_eq!(session.bearer_token, None);
    connect_and_list(&endpoint, None).await;
    task.abort();
}

#[tokio::test]
async fn target_oecp_checkpoint_capability_enables_bounded_query_routing() {
    let factory = FakeFactory {
        workspace_checkpoints: true,
        ..FakeFactory::default()
    };
    let (address, endpoint, task) = direct_test_server(Arc::new(factory)).await;
    let document = target_discovery(address).await;
    assert_eq!(
        document
            .extensions
            .workspace_checkpoints
            .as_ref()
            .map(|capability| capability.kind.as_str()),
        Some(WORKSPACE_CHECKPOINTS_KIND)
    );
    let client = connect_client(&endpoint, None).await;
    let error = client
        .run_checkpoints(RunCheckpointsParams {
            part_id: None,
            run_id: run_id(),
            after: None,
            limit: Some(1),
        })
        .await
        .expect_err("unknown run must reach the controller");
    let ClientError::Rpc(error) = error else {
        panic!("expected a controller response");
    };
    assert_eq!(
        error.data.as_ref().map(|data| data.code.as_str()),
        Some(NOT_FOUND)
    );
    let error = client
        .run_checkpoints(RunCheckpointsParams {
            part_id: None,
            run_id: RunId::new("not-a-run-id"),
            after: None,
            limit: Some(1),
        })
        .await
        .expect_err("noncanonical checkpoint run IDs must be rejected");
    assert_recovery_run_id_rejected(error);
    task.abort();
}

#[tokio::test]
async fn target_oecp_routes_workspace_recovery_methods_to_the_controller() {
    let (address, endpoint, task) = direct_test_server(Arc::new(FakeFactory::default())).await;
    let document = target_discovery(address).await;
    assert_workspace_recovery_capability(&document, true);
    assert_node_runtime_lanes_capability(&document);
    let client = connect_client(&endpoint, None).await;
    assert!(document.extensions.workspace_checkpoints.is_none());
    let errors = [
        client
            .run_checkpoints(RunCheckpointsParams {
                part_id: None,
                run_id: run_id(),
                after: None,
                limit: None,
            })
            .await
            .expect_err("unsupported checkpoint query must be rejected"),
        client
            .run_resume(RunResumeParams {
                if_revision: None,
                public_answer: None,
                answer_actor: None,
                discard_workspace_changes: None,
                runtime: None,
                part_id: run_id(),
                run_id: run_id(),
                successor_run_id: other_run_id(),
                from: Some(RunResumeFrom::Checkpoint {
                    checkpoint_id: CheckpointId::new("entry-1").assert_value(),
                }),
                connections: BTreeMap::new(),
                connection_resolver: None,
                github_token: None,
                git_credentials: None,
                commit_identity: None,
                answer_vector_id: None,
                commit_co_author: None,
            })
            .await
            .expect_err("unsupported checkpoint resume must be rejected"),
    ];
    for error in errors {
        assert!(
            error
                .to_string()
                .contains("does not support native-v2 workspace checkpoints")
        );
    }

    for from in [None, Some(RunResumeFrom::Restart {})] {
        let error = client
            .run_resume(RunResumeParams {
                if_revision: None,
                public_answer: None,
                answer_actor: None,
                discard_workspace_changes: None,
                runtime: None,
                part_id: run_id(),
                run_id: run_id(),
                successor_run_id: RunId::new("018f5e78-7f95-7c22-8d98-3f15af20c992"),
                from,
                connections: BTreeMap::new(),
                connection_resolver: None,
                github_token: None,
                git_credentials: None,
                commit_identity: None,
                answer_vector_id: None,
                commit_co_author: None,
            })
            .await
            .expect_err("missing run must be rejected by controller");
        assert!(!error.to_string().contains("does not support"));
    }
    let error = client
        .run_discard_workspace(RunDiscardWorkspaceParams {
            part_id: None,
            run_id: run_id(),
        })
        .await
        .expect_err("missing run must be rejected by controller");
    assert!(!error.to_string().contains("does not support"));

    for params in [
        RunResumeParams {
            if_revision: None,
            public_answer: None,
            answer_actor: None,
            discard_workspace_changes: None,
            runtime: None,
            part_id: RunId::new("not-a-run-id"),
            run_id: RunId::new("not-a-run-id"),
            successor_run_id: RunId::new("018f5e78-7f95-7c22-8d98-3f15af20c992"),
            from: None,
            connections: BTreeMap::new(),
            connection_resolver: None,
            github_token: None,
            git_credentials: None,
            commit_identity: None,
            answer_vector_id: None,
            commit_co_author: None,
        },
        RunResumeParams {
            if_revision: None,
            public_answer: None,
            answer_actor: None,
            discard_workspace_changes: None,
            runtime: None,
            part_id: run_id(),
            run_id: RunId::new("not-a-run-id"),
            successor_run_id: RunId::new("private"),
            from: None,
            connections: BTreeMap::new(),
            connection_resolver: None,
            github_token: None,
            git_credentials: None,
            commit_identity: None,
            answer_vector_id: None,
            commit_co_author: None,
        },
    ] {
        let error = client
            .run_resume(params)
            .await
            .expect_err("noncanonical recovery run IDs must be rejected");
        assert_recovery_run_id_rejected(error);
    }
    let error = client
        .run_discard_workspace(RunDiscardWorkspaceParams {
            part_id: None,
            run_id: RunId::new("not-a-run-id"),
        })
        .await
        .expect_err("noncanonical discard run ID must be rejected");
    assert_recovery_run_id_rejected(error);

    task.abort();
}

fn assert_recovery_run_id_rejected(error: ClientError) {
    let ClientError::Rpc(error) = error else {
        panic!("expected JSON-RPC invalid params response, received {error:?}");
    };
    assert_eq!(error.code, INVALID_PARAMS);
    assert_eq!(
        error.data.as_ref().map(|data| data.code.as_str()),
        Some(SCHEMA_VIOLATION)
    );
}

#[tokio::test]
async fn target_without_workspace_recovery_support_omits_and_rejects_the_capability() {
    let (address, endpoint, task) = direct_test_server(Arc::new(RejectingFactory)).await;
    let document = target_discovery(address).await;
    assert_workspace_recovery_capability(&document, false);
    assert_node_runtime_lanes_capability(&document);
    assert_workspace_recovery(&endpoint, None, false).await;
    task.abort();
}

#[tokio::test]
async fn private_target_closes_bootstrap_and_rejects_unprivileged_children() {
    let (root, address, endpoint, task) = private_test_server().await;
    let document = target_discovery(address).await;
    assert_workspace_recovery_capability(&document, true);
    assert_node_runtime_lanes_capability(&document);
    assert_private_routes_require_capability(address, &endpoint).await;
    let token = bootstrap_private_target(address).await;
    assert_private_session(address, &endpoint, &token).await;
    assert_private_operator_diagnostics(address, &token).await;

    task.abort();
    let _ = std::fs::remove_dir(&root);
}

async fn bootstrap_private_target(address: std::net::SocketAddr) -> String {
    let token = "a".repeat(64);
    let bootstrap = private_bootstrap_payload(&token);
    assert_eq!(
        http(
            address,
            TestHttpRequest::body("POST", TARGET_PRIVATE_BOOTSTRAP_PATH, None, &bootstrap)
        )
        .await
        .status,
        204
    );
    assert_eq!(
        http(
            address,
            TestHttpRequest::body("POST", TARGET_PRIVATE_BOOTSTRAP_PATH, None, &bootstrap)
        )
        .await
        .status,
        404
    );
    token
}

async fn assert_private_session(address: std::net::SocketAddr, endpoint: &str, token: &str) {
    let session = http(
        address,
        TestHttpRequest::body("POST", SESSION_PATH, Some(token), b"{}"),
    )
    .await;
    assert_eq!(session.status, 200);
    connect_and_list(endpoint, Some(token)).await;
    assert_workspace_recovery(endpoint, Some(token), true).await;
}

async fn assert_private_operator_diagnostics(address: std::net::SocketAddr, token: &str) {
    assert_eq!(
        http(
            address,
            TestHttpRequest::empty(
                "GET",
                &format!("{OPERATOR_DIAGNOSTICS_PATH_PREFIX}{}", run_id().as_str()),
                Some("wrong-token"),
            ),
        )
        .await
        .status,
        401
    );

    http(
        address,
        TestHttpRequest::empty("GET", OPERATOR_DIAGNOSTICS_PATH_PREFIX, Some(token)),
    )
    .await
    .assert_problem(
        400,
        "request.invalid",
        "operator diagnostic request is malformed",
    );
    http(
        address,
        TestHttpRequest::empty(
            "GET",
            &format!("{OPERATOR_DIAGNOSTICS_PATH_PREFIX}not-a-run"),
            Some(token),
        ),
    )
    .await
    .assert_problem(
        400,
        "request.invalid",
        "operator diagnostic request is malformed",
    );
    let response = http(
        address,
        TestHttpRequest::empty(
            "GET",
            &format!("{OPERATOR_DIAGNOSTICS_PATH_PREFIX}{}", run_id().as_str()),
            Some(token),
        ),
    )
    .await;
    assert_eq!(response.status, 200);
    let diagnostics: TargetOperatorDiagnostics =
        serde_json::from_slice(&response.body).assert_value();
    assert_eq!(diagnostics.diagnostics.len(), 1);
    let diagnostic = diagnostics.diagnostics.first().assert_value();
    assert_eq!(diagnostic.id, "2");
    assert_eq!(diagnostic.run_id, run_id());
    assert_eq!(diagnostic.code, "git_push_failed");
    assert_eq!(diagnostic.operation, "delivery.git_push");
    assert_eq!(diagnostic.exit_status, Some(128));
    assert_eq!(diagnostic.stderr, "remote rejected the update");
    assert!(
        !String::from_utf8(response.body)
            .assert_value()
            .contains("other run")
    );
}

async fn private_test_server() -> (
    std::path::PathBuf,
    std::net::SocketAddr,
    String,
    tokio::task::JoinHandle<Result<(), std::io::Error>>,
) {
    let root = std::env::temp_dir().join(format!("zeroshot-target-key-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir(&root).assert_value();
    let key_path = root.join("key");
    std::fs::write(&key_path, "07".repeat(32)).assert_value();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).assert_value();
    }
    let bootstrap_key = TargetBootstrapKey::load_and_unlink(&key_path).assert_value();
    let listener = TcpListener::bind("127.0.0.1:0").await.assert_value();
    let address = listener.local_addr().assert_value();
    let endpoint = format!("ws://{address}{OECP_PATH}");
    let factory = FakeFactory::default();
    factory.diagnostics.record(NewOperatorDiagnostic {
        run_id: other_run_id(),
        code: "git_push_failed",
        operation: "delivery.git_push",
        exit_status: Some(1),
        stdout: String::new(),
        stderr: "other run".to_owned(),
        stdout_truncated: false,
        stderr_truncated: false,
    });
    factory.diagnostics.record(NewOperatorDiagnostic {
        run_id: run_id(),
        code: "git_push_failed",
        operation: "delivery.git_push",
        exit_status: Some(128),
        stdout: "error refs/heads/zeroshot/run rejected".to_owned(),
        stderr: "remote rejected the update".to_owned(),
        stdout_truncated: false,
        stderr_truncated: false,
    });
    let server = Arc::new(
        NativeV2TargetServer::new_private(
            Arc::new(NativeV2TargetAuthority::new(Arc::new(factory))),
            identity(),
            endpoint.clone(),
            bootstrap_key,
        )
        .assert_value(),
    );
    let task = tokio::spawn(server.serve(listener));
    (root, address, endpoint, task)
}

async fn assert_private_routes_require_capability(address: std::net::SocketAddr, endpoint: &str) {
    let encoded = serde_json::to_vec(&request()).assert_value();
    assert_eq!(
        http(
            address,
            TestHttpRequest::body("POST", RUN_PATH, None, &encoded)
        )
        .await
        .status,
        401
    );
    assert_eq!(
        http(
            address,
            TestHttpRequest::empty(
                "GET",
                &format!("{OPERATOR_DIAGNOSTICS_PATH_PREFIX}{}", run_id().as_str()),
                None,
            )
        )
        .await
        .status,
        401
    );
    assert_eq!(
        http(
            address,
            TestHttpRequest::body("POST", SESSION_PATH, None, b"{}")
        )
        .await
        .status,
        401
    );
    assert!(tokio_tungstenite::connect_async(endpoint).await.is_err());
}

fn private_bootstrap_payload(token: &str) -> Vec<u8> {
    use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};

    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &[7; 32]).assert_value());
    let mut ciphertext = token.as_bytes().to_vec();
    let nonce = [11; 12];
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(b"zeroshot-capsule-bootstrap-v1"),
        &mut ciphertext,
    )
    .assert_value();
    serde_json::to_vec(&TargetPrivateBootstrapRequest {
        nonce: encode_lower(&nonce),
        ciphertext: encode_lower(&ciphertext),
    })
    .assert_value()
}

async fn target_discovery(address: std::net::SocketAddr) -> TargetDiscoveryDocument {
    let response = http(address, TestHttpRequest::empty("GET", DISCOVERY_PATH, None)).await;
    serde_json::from_slice(&response.body).assert_value()
}

fn assert_node_runtime_lanes_capability(document: &TargetDiscoveryDocument) {
    assert_eq!(
        document
            .extensions
            .node_runtime_lanes
            .as_ref()
            .map(|capability| capability.kind.as_str()),
        Some(NODE_RUNTIME_LANES_KIND)
    );
}

fn assert_workspace_recovery_capability(document: &TargetDiscoveryDocument, advertised: bool) {
    assert_eq!(
        document
            .extensions
            .workspace_recovery
            .as_ref()
            .map(|capability| capability.kind.as_str()),
        advertised.then_some(WORKSPACE_RECOVERY_KIND)
    );
}

async fn connect_client(
    endpoint: &str,
    bearer: Option<&str>,
) -> ClusterClient<DialedWebSocketTransport> {
    let client = ClusterClient::new(connect_transport(endpoint, bearer).await);
    client.initialize().await.assert_value();
    client
}

async fn connect_transport(endpoint: &str, bearer: Option<&str>) -> DialedWebSocketTransport {
    let mut request = endpoint.into_client_request().assert_value();
    if let Some(bearer) = bearer {
        request.headers_mut().insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {bearer}")).assert_value(),
        );
    }
    let (websocket, _) = tokio_tungstenite::connect_async(request)
        .await
        .assert_value();
    WebSocketTransport::new(websocket)
}

async fn connect_and_list(endpoint: &str, bearer: Option<&str>) {
    assert!(
        connect_client(endpoint, bearer)
            .await
            .run_list(RunListParams {})
            .await
            .assert_value()
            .runs
            .is_empty()
    );
}

async fn assert_workspace_recovery(endpoint: &str, bearer: Option<&str>, advertised: bool) {
    let client = connect_client(endpoint, bearer).await;
    let errors = [
        client
            .run_resume(RunResumeParams {
                if_revision: None,
                public_answer: None,
                answer_actor: None,
                discard_workspace_changes: None,
                runtime: None,
                part_id: run_id(),
                run_id: run_id(),
                successor_run_id: other_run_id(),
                from: None,
                connections: BTreeMap::new(),
                connection_resolver: None,
                github_token: None,
                git_credentials: None,
                commit_identity: None,
                answer_vector_id: None,
                commit_co_author: None,
            })
            .await
            .expect_err("missing run must be rejected"),
        client
            .run_discard_workspace(RunDiscardWorkspaceParams {
                part_id: None,
                run_id: run_id(),
            })
            .await
            .expect_err("missing run must be rejected"),
    ];
    for error in errors {
        assert_eq!(!error.to_string().contains("does not support"), advertised);
    }
}

#[test]
fn public_servers_reject_factories_without_a_size_catalog() {
    struct NoCatalog;
    #[async_trait]
    impl TargetControllerFactory for NoCatalog {
        async fn create(&self) -> Result<Arc<NativeV2PlatformController>, TargetAuthorityError> {
            Err(TargetAuthorityError::unavailable(
                "must not create a controller",
            ))
        }
        async fn submit(
            &self,
            _controller: &NativeV2PlatformController,
            _request: TargetRunRequest,
        ) -> Result<TargetRunReceipt, TargetAuthorityError> {
            Err(TargetAuthorityError::unavailable("must not submit a run"))
        }
    }
    let authority = Arc::new(NativeV2TargetAuthority::new(Arc::new(NoCatalog)));
    for hosted in [false, true] {
        let endpoint = "ws://127.0.0.1:8080/native-v2/oecp";
        let server = if hosted {
            NativeV2TargetServer::new_hosted(authority.clone(), Arc::new(FakeSessions), endpoint)
        } else {
            NativeV2TargetServer::new_direct(authority.clone(), identity(), endpoint)
        };
        let error = server.err().assert_value();
        assert_eq!(error.kind(), TargetAuthorityErrorKind::Invalid);
        assert!(
            error
                .message()
                .contains("must advertise its run size catalog")
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let root =
            openengine_cluster_testkit::TemporaryDirectory::for_test("private-no-size-catalog");
        let path = root.path("bootstrap-key");
        std::fs::write(&path, "07".repeat(32)).assert_value();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).assert_value();
        let key = TargetBootstrapKey::load_and_unlink(&path).assert_value();
        assert!(
            NativeV2TargetServer::new_private(
                authority,
                identity(),
                "ws://127.0.0.1:8080/native-v2/oecp",
                key,
            )
            .is_ok()
        );
    }
}

#[path = "tests/requests.rs"]
mod requests;

#[tokio::test]
async fn steer_direct_target_routes_running_suspended_and_finished_records() {
    use crate::v2_run_ledger::{CreateRun, RunEvent, RunLedger};
    use openengine_cluster_protocol::{
        RunSteerParams, RunStatusParams, RunVectorParams, RunVectorContent, Sha256Digest,
        UnixTimestampMillis, NodeName,
    };
    struct SteerFactory(Arc<NativeV2PlatformController>);
    #[async_trait]
    impl TargetControllerFactory for SteerFactory {
        fn supports_run_suspension(&self) -> bool {
            true
        }
        fn run_sizes(&self) -> Option<openengine_cluster_protocol::TargetRunSizesDiscovery> {
            Some(fixture_run_sizes())
        }
        async fn create(&self) -> Result<Arc<NativeV2PlatformController>, TargetAuthorityError> {
            Ok(self.0.clone())
        }
        async fn submit(
            &self,
            _: &NativeV2PlatformController,
            _: TargetRunRequest,
        ) -> Result<TargetRunReceipt, TargetAuthorityError> {
            Err(TargetAuthorityError::invalid("steer fixture"))
        }
    }
    let ledger = Arc::new(FakeRunLedger::new());
    let controller = Arc::new(
        NativeV2PlatformController::new(ledger.clone(), Arc::new(NoAllocation))
            .await
            .assert_value(),
    );
    let admitted = crate::native_v2_contract::AdmittedRun {
        original_input: None,
        public_run_id: None,
        profile_name: None,
        environment_name: None,
        workspace: None,
        context_sources: Vec::new(),
        title: RunTitle::new("Steering target").assert_value(),
        graph: serde_json::from_str(include_str!(
            "../../../protocol/openengine-cluster/v1/fixtures/graph/canonical/base.json"
        ))
        .assert_value(),
        initial_input: Value::Null,
        environment: None,
        source: None,
        runtime: crate::native_v2_candidate::test_support::codex_runtime(
            run_size("small"),
            BTreeMap::new(),
        ),
    };
    for state in ["running", "suspended", "finished"] {
        let id = RunId::new(state);
        ledger
            .create_or_get(CreateRun {
                run_id: id.clone(),
                submission_key: IdempotencyKey::new(state).assert_value(),
                submission_digest: Sha256Digest::new("a".repeat(64)).assert_value(),
                admitted: admitted.clone(),
            })
            .await
            .assert_value();
        ledger
            .append(&id, vec![RunEvent::RunStarted])
            .await
            .assert_value();
        if state == "suspended" {
            ledger
                .append(
                    &id,
                    vec![RunEvent::Suspended {
                        suspension: openengine_cluster_protocol::RunSuspension::Command {
                            node: NodeName::new("next").assert_value(),
                            created_at: UnixTimestampMillis::new(1).assert_value(),
                        },
                    }],
                )
                .await
                .assert_value();
        }
        if state == "finished" {
            ledger
                .append(
                    &id,
                    vec![RunEvent::Terminal {
                        result: openengine_cluster_protocol::TerminalResult::Failed {
                            reason: openengine_cluster_protocol::EnumLabel::new("fixture")
                                .assert_value(),
                            context: None,
                        },
                    }],
                )
                .await
                .assert_value();
        }
    }
    let (address, endpoint, server) = direct_test_server(Arc::new(SteerFactory(controller))).await;
    assert_eq!(
        target_discovery(address)
            .await
            .extensions
            .steering
            .assert_value()
            .kind,
        "openengine.steering/v1"
    );
    let client = connect_client(&endpoint, None).await;
    let text = "x".repeat(openengine_cluster_protocol::MAX_NODE_INSTRUCTIONS_BYTES);
    for state in ["running", "suspended"] {
        let id = RunId::new(state);
        let recorded = client
            .run_steer(RunSteerParams {
                node: None,
                mode: Default::default(),
                part_id: None,
                run_id: id.clone(),
                text: text.clone(),
            })
            .await
            .assert_value();
        assert_eq!(recorded.steer.received_executions, 0);
        let status = client
            .run_status(RunStatusParams::new(id.clone()))
            .await
            .assert_value();
        assert_eq!(status.steering.steers, vec![recorded.steer.clone()]);
        if state == "suspended" {
            assert!(matches!(
                status.status,
                openengine_cluster_protocol::RunStatus::Suspended { .. }
            ));
        }
        assert_eq!(
            client
                .run_vector(RunVectorParams {
                    part_id: None,
                    run_id: id,
                    id: recorded.steer.id
                })
                .await
                .assert_value()
                .content,
            RunVectorContent::Steer {
                node: None,
                text: text.clone(),
                mode: Default::default(),
                network: None
            }
        );
    }
    assert!(
        client
            .run_steer(RunSteerParams {
                part_id: None,
                node: None,
                mode: Default::default(),
                run_id: RunId::new("finished"),
                text
            })
            .await
            .is_err()
    );
    server.abort();
}

#[path = "tests/files.rs"]
mod files;

#[tokio::test]
async fn obsolete_http_write_refuses_a_stalled_body_before_controller_or_submission() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let factory = Arc::new(FakeFactory::default());
    let (address, _, task) = direct_test_server(factory.clone()).await;
    let discovery = http(address, TestHttpRequest::empty("GET", DISCOVERY_PATH, None)).await;
    assert_eq!(discovery.status, 200);
    let discovery: Value = serde_json::from_slice(&discovery.body).assert_value();
    assert_eq!(discovery["kind"], "zeroshot.native-v2-target/v7");
    assert_ne!(discovery["kind"], "zeroshot.native-v2-target/v6");
    assert_eq!(
        discovery["runPath"],
        openengine_cluster_protocol::TARGET_RUN_PATH
    );
    for (path, buffered_body) in [
        ("/native-v2/run", false),
        ("/native-v2/run", true),
        ("/native-v2/v5/run", false),
        ("/native-v2/v5/run", true),
    ] {
        let mut stream = tokio::net::TcpStream::connect(address).await.assert_value();
        let mut request = format!("POST {path} HTTP/1.1\r\nHost: {address}\r\nContent-Length: 1048576\r\nConnection: close\r\n\r\n").into_bytes();
        if buffered_body {
            request.extend_from_slice(b"body stays unconsumed");
        }
        stream.write_all(&request).await.assert_value();
        // Keep the write side open: no body completion or EOF can unblock this refusal.
        let response = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            let mut response = Vec::new();
            loop {
                let mut byte = [0];
                assert_eq!(
                    stream.read(&mut byte).await.assert_value(),
                    1,
                    "truncated upgrade response"
                );
                response.push(byte[0]);
                if let Some(split) = response.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = std::str::from_utf8(&response[..split]).assert_value();
                    let length: usize = head
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse().assert_value())
                        })
                        .assert_value();
                    if response.len() == split + 4 + length {
                        break response;
                    }
                }
            }
        })
        .await
        .assert_value();
        let split = response
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .assert_value();
        assert!(
            std::str::from_utf8(&response[..split])
                .assert_value()
                .starts_with("HTTP/1.1 426")
        );
        let problem: Value = serde_json::from_slice(&response[split + 4..]).assert_value();
        assert_eq!(problem["code"], "protocol.upgrade_required");
        assert!(problem["message"].as_str().assert_value().contains("v6"));
    }
    assert_eq!(factory.controllers.load(Ordering::SeqCst), 0);
    assert_eq!(factory.submissions.load(Ordering::SeqCst), 0);
    task.abort();
}

#[path = "tests/memory_export.rs"]
mod memory_export;
