use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use openengine_cluster_client::{
    JsonRpcTransport, PumpedSubscription, SubscriptionTransport, TransportError,
};
use openengine_cluster_testkit::assertions::AssertValue;
use openengine_cluster_protocol::{
    RequestId, RunConnectionRequirements, RunForceParams, RunId, HostedRunListPageParams,
    RunLogEventNotification, RunLogsParams, ResolvedSource, RunStatusParams, RunSubmitResult,
    RunWatchParams, SourceBranchId, SourceRepositoryId, SourceRevisionId, SubscriptionId,
    TargetOecpSessionRequest,
};
use serde_json::{Value, json};
use zeroshot_engine::native_v2_cli::{PreparedRunRequest, TargetRunIntent};

use super::super::controller_authority::credentials::test_support::{
    MemoryCredentialStore, MemoryDeviceCodeNotifier,
};
use super::super::*;

pub(super) type TempRoot = openengine_cluster_testkit::TemporaryDirectory;

pub(super) fn temp_root() -> TempRoot {
    TempRoot::for_test("zeroshot-native-v2-target")
}

pub(super) fn test_http_authority(refresh_lock_directory: PathBuf) -> TargetHttpControlAuthority {
    TargetHttpControlAuthority::with_dependencies(
        Arc::new(MemoryCredentialStore::default()),
        Arc::new(MemoryDeviceCodeNotifier::default()),
        refresh_lock_directory,
    )
}

#[derive(Clone, Default)]
pub(super) struct MemoryRegistry {
    targets: Arc<Mutex<BTreeMap<String, TargetRecord>>>,
    recovery_authorizations: Arc<Mutex<BTreeMap<(String, String), RunConnectionRequirements>>>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum AuthorityCall {
    Discover(TargetRecord),
    Login(TargetRecord),
    Submit(TargetRecord, Box<TargetRunRequest>),
    Session(TargetRecord, TargetOecpSessionRequest),
}

#[derive(Clone)]
pub(super) struct FakeAuthority {
    calls: Arc<Mutex<Vec<AuthorityCall>>>,
    endpoint: String,
    receipt_run_id: Option<RunId>,
    workspace_recovery: bool,
    resume_runtime: bool,
}

pub(super) struct StubTransport {
    requests: Arc<Mutex<Vec<Value>>>,
    resume_requirements: Arc<Mutex<Option<RunConnectionRequirements>>>,
}

#[derive(Clone, Default)]
pub(super) struct FakeDialer {
    pub(super) sessions: Arc<Mutex<Vec<(TargetRecord, String)>>>,
    pub(super) requests: Arc<Mutex<Vec<Value>>>,
    pub(super) resume_requirements: Arc<Mutex<Option<RunConnectionRequirements>>>,
}

#[async_trait::async_trait]
impl TargetRegistry for MemoryRegistry {
    fn list(&self) -> Result<Vec<TargetRecord>, TargetConnectorError> {
        Ok(self
            .targets
            .lock()
            .assert_value()
            .values()
            .cloned()
            .collect())
    }

    async fn login(
        &self,
        target: &TargetRecord,
        authority: &dyn TargetControlAuthority,
    ) -> Result<(), TargetConnectorError> {
        if self.get(&target.name)? != *target {
            return Err(TargetConnectorError::RegistrationChanged);
        }
        authority.login(target).await?;
        Ok(())
    }

    async fn remove(
        &self,
        name: &str,
        authority: &dyn TargetControlAuthority,
    ) -> Result<(), TargetConnectorError> {
        if name == "platform" {
            return Err(TargetConnectorError::BuiltinTarget);
        }
        let target = self.get(name)?;
        authority.forget(&target).await?;
        self.recovery_authorizations
            .lock()
            .assert_value()
            .retain(|(id, _), _| id != &target.id);
        self.targets.lock().assert_value().remove(name);
        Ok(())
    }

    fn insert(&self, target: TargetRecord) -> Result<(), TargetConnectorError> {
        let mut targets = self.targets.lock().assert_value();
        if targets.contains_key(&target.name) {
            return Err(TargetConnectorError::AlreadyExists(target.name));
        }
        targets.insert(target.name.clone(), target);
        Ok(())
    }

    fn get(&self, name: &str) -> Result<TargetRecord, TargetConnectorError> {
        self.targets
            .lock()
            .assert_value()
            .get(name)
            .cloned()
            .ok_or_else(|| TargetConnectorError::NotFound(name.to_owned()))
    }

    fn record_recovery_authorization(
        &self,
        target_id: &str,
        run_id: &RunId,
        requirements: &RunConnectionRequirements,
    ) -> Result<(), TargetConnectorError> {
        let targets = self.targets.lock().assert_value();
        if !targets.values().any(|target| target.id == target_id) {
            return Err(TargetConnectorError::RegistrationChanged);
        }
        let key = (target_id.to_owned(), run_id.as_str().to_owned());
        let mut authorizations = self.recovery_authorizations.lock().assert_value();
        if let Some(stored) = authorizations.get(&key) {
            return if stored == requirements {
                Ok(())
            } else {
                Err(TargetConnectorError::RecoveryAuthorizationMismatch)
            };
        }
        authorizations.insert(key, requirements.clone());
        Ok(())
    }

    fn recovery_authorization(
        &self,
        target_id: &str,
        run_id: &RunId,
    ) -> Result<RunConnectionRequirements, TargetConnectorError> {
        self.recovery_authorizations
            .lock()
            .assert_value()
            .get(&(target_id.to_owned(), run_id.as_str().to_owned()))
            .cloned()
            .ok_or(TargetConnectorError::RecoveryAuthorizationUnavailable)
    }

    fn replace_recovery_connections(
        &self,
        target_id: &str,
        run_id: &RunId,
        (previous, replacement): (&RunConnectionRequirements, &RunConnectionRequirements),
    ) -> Result<(), TargetConnectorError> {
        let targets = self.targets.lock().assert_value();
        if !targets.values().any(|target| target.id == target_id) {
            return Err(TargetConnectorError::RegistrationChanged);
        }
        let mut authorizations = self.recovery_authorizations.lock().assert_value();
        let stored = authorizations
            .get_mut(&(target_id.to_owned(), run_id.as_str().to_owned()))
            .ok_or(TargetConnectorError::RecoveryAuthorizationUnavailable)?;
        if stored != previous && stored != replacement {
            return Err(TargetConnectorError::RecoveryAuthorizationMismatch);
        }
        *stored = replacement.clone();
        Ok(())
    }

    fn stage_recovery_connections(
        &self,
        target_id: &str,
        run_id: &RunId,
        (previous, _): (&RunConnectionRequirements, &RunConnectionRequirements),
    ) -> Result<(), TargetConnectorError> {
        if self.recovery_authorization(target_id, run_id)? != *previous {
            return Err(TargetConnectorError::RecoveryAuthorizationMismatch);
        }
        Ok(())
    }

    fn remove_recovery_authorization(
        &self,
        target_id: &str,
        run_id: &RunId,
    ) -> Result<(), TargetConnectorError> {
        self.recovery_authorizations
            .lock()
            .assert_value()
            .remove(&(target_id.to_owned(), run_id.as_str().to_owned()));
        Ok(())
    }
}

impl FakeAuthority {
    pub(super) fn new(endpoint: impl Into<String>) -> Self {
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
            endpoint: endpoint.into(),
            receipt_run_id: None,
            workspace_recovery: false,
            resume_runtime: false,
        }
    }

    pub(super) fn with_receipt(endpoint: impl Into<String>, receipt_run_id: RunId) -> Self {
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
            endpoint: endpoint.into(),
            receipt_run_id: Some(receipt_run_id),
            workspace_recovery: false,
            resume_runtime: false,
        }
    }

    pub(super) fn with_workspace_recovery(mut self) -> Self {
        self.workspace_recovery = true;
        self
    }

    pub(super) fn with_resume_runtime(mut self) -> Self {
        self.resume_runtime = true;
        self
    }

    pub(super) fn calls(&self) -> Vec<AuthorityCall> {
        self.calls.lock().assert_value().clone()
    }
}

#[async_trait]
impl TargetControlAuthority for FakeAuthority {
    async fn validate_resume_runtime(
        &self,
        _target: &TargetRecord,
        _runtime: &openengine_cluster_protocol::RunResumeRuntime,
    ) -> Result<(), TargetAuthorityError> {
        if self.resume_runtime {
            Ok(())
        } else {
            Err(TargetAuthorityError::new(
                "target does not advertise runtime replacement",
            ))
        }
    }

    async fn workspace_recovery_session(
        &self,
        target: &TargetRecord,
        request: &TargetOecpSessionRequest,
    ) -> Result<TargetOecpAccess, TargetAuthorityError> {
        if self.workspace_recovery {
            self.oecp_session(target, request).await
        } else {
            Err(TargetAuthorityError::new(
                "target does not advertise workspace recovery",
            ))
        }
    }

    async fn discover(
        &self,
        target: &TargetRecord,
    ) -> Result<
        Option<openengine_cluster_protocol::TargetExecutionCapabilities>,
        TargetAuthorityError,
    > {
        self.calls
            .lock()
            .assert_value()
            .push(AuthorityCall::Discover(target.clone()));
        Ok(None)
    }

    async fn login(&self, target: &TargetRecord) -> Result<(), TargetAuthorityError> {
        self.calls
            .lock()
            .assert_value()
            .push(AuthorityCall::Login(target.clone()));
        Ok(())
    }

    async fn submit_planned(
        &self,
        target: &TargetRecord,
        request: &TargetRunRequest,
        credentials: Option<&crate::native_v2_cli::DirectCredentials>,
    ) -> Result<RunSubmitResult, TargetAuthorityError> {
        let mut request = request.clone();
        if let Some(credentials) = credentials {
            credentials
                .materialize(&mut request, &Default::default())
                .map_err(|error| TargetAuthorityError::new(error.to_string()))?;
        }
        self.submit(target, &request).await
    }

    async fn submit(
        &self,
        target: &TargetRecord,
        request: &TargetRunRequest,
    ) -> Result<RunSubmitResult, TargetAuthorityError> {
        self.calls.lock().assert_value().push(AuthorityCall::Submit(
            target.clone(),
            Box::new(request.clone()),
        ));
        Ok(RunSubmitResult {
            current_part_id: self
                .receipt_run_id
                .clone()
                .unwrap_or_else(|| request.run_id.clone())
                .clone(),
            run_id: self
                .receipt_run_id
                .clone()
                .unwrap_or_else(|| request.run_id.clone()),
        })
    }

    async fn oecp_session(
        &self,
        target: &TargetRecord,
        request: &TargetOecpSessionRequest,
    ) -> Result<TargetOecpAccess, TargetAuthorityError> {
        self.calls
            .lock()
            .assert_value()
            .push(AuthorityCall::Session(target.clone(), request.clone()));
        TargetOecpAccess::new(
            self.endpoint.clone(),
            matches!(target.access, TargetAccess::Hosted { .. }).then(|| "access-token".to_owned()),
            &target.access,
        )
        .map_err(|error| TargetAuthorityError::new(error.to_string()))
    }

    async fn connection_list(
        &self,
        _target: &TargetRecord,
        _request: ConnectionListRequest,
    ) -> Result<ConnectionListResult, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "fake connection management is unavailable",
        ))
    }

    async fn connection_set(
        &self,
        _target: &TargetRecord,
        _request: ConnectionSetRequest,
    ) -> Result<ConnectionMutationResult, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "fake connection management is unavailable",
        ))
    }

    async fn connection_delete(
        &self,
        _target: &TargetRecord,
        _request: ConnectionDeleteRequest,
    ) -> Result<ConnectionDeleteResult, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "fake connection management is unavailable",
        ))
    }

    async fn hosted_run_list(
        &self,
        _target: &TargetRecord,
        _params: HostedRunListPageParams,
    ) -> Result<CliRunListResult, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "fake hosted lifecycle is unavailable",
        ))
    }

    async fn hosted_run_status(
        &self,
        _target: &TargetRecord,
        _params: RunStatusParams,
    ) -> Result<CliRunStatusResult, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "fake hosted lifecycle is unavailable",
        ))
    }

    async fn hosted_run_watch(
        &self,
        _target: &TargetRecord,
        _params: RunWatchParams,
    ) -> Result<BoxedSubscription<CliRunWatchEventNotification>, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "fake hosted lifecycle is unavailable",
        ))
    }

    async fn hosted_run_logs(
        &self,
        _target: &TargetRecord,
        _params: RunLogsParams,
    ) -> Result<BoxedSubscription<RunLogEventNotification>, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "fake hosted lifecycle is unavailable",
        ))
    }

    async fn hosted_run_force(
        &self,
        _target: &TargetRecord,
        _params: RunForceParams,
    ) -> Result<CliRunForceResult, TargetAuthorityError> {
        Err(TargetAuthorityError::new(
            "fake hosted lifecycle is unavailable",
        ))
    }
}

#[async_trait]
impl JsonRpcTransport for StubTransport {
    async fn request(&self, request: String) -> Result<String, TransportError> {
        let request: Value = serde_json::from_str(&request).assert_value();
        if request["method"] == "initialize" {
            assert_eq!(
                request["params"]["protocolVersion"],
                openengine_cluster_protocol::PROTOCOL_VERSION
            );
            let result = openengine_cluster_protocol::InitializeResult::new(
                Default::default(),
                openengine_cluster_protocol::ClusterStatus::empty(),
            );
            return Ok(
                serde_json::json!({"jsonrpc":"2.0","id":request["id"],"result":result}).to_string(),
            );
        }
        self.requests.lock().assert_value().push(request.clone());
        if request["method"] == openengine_cluster_protocol::RUN_RESUME_REQUIREMENTS_METHOD {
            let connections = self
                .resume_requirements
                .lock()
                .assert_value()
                .clone()
                .unwrap_or_else(|| {
                    zeroshot_engine::native_v2_cli::merge_resume_requirements(
                        &BTreeMap::new(),
                        &serde_json::from_value(request["params"]["runtime"].clone())
                            .assert_value(),
                    )
                });
            return Ok(
                serde_json::json!({"jsonrpc":"2.0","id":request["id"],"result":{"connections":connections}})
                    .to_string(),
            );
        }
        Err(TransportError::Protocol("unused test transport".to_owned()))
    }
}

#[async_trait]
impl SubscriptionTransport for StubTransport {
    async fn open_subscription(
        &self,
        _request: String,
        _id: RequestId,
    ) -> Result<(String, Option<PumpedSubscription>), TransportError> {
        Err(TransportError::Protocol("unused test transport".to_owned()))
    }

    async fn cancel_subscription(&self, _id: SubscriptionId) -> Result<(), TransportError> {
        Ok(())
    }

    async fn cancel_request(&self, _id: RequestId) -> Result<(), TransportError> {
        Ok(())
    }

    fn next_watch_request_id(&self) -> RequestId {
        RequestId::String("test-watch".to_owned())
    }
}

#[async_trait]
impl TargetOecpDialer for FakeDialer {
    type Transport = StubTransport;

    async fn dial(
        &self,
        target: &TargetRecord,
        session: TargetOecpAccess,
    ) -> Result<Arc<Self::Transport>, TargetConnectorError> {
        self.sessions
            .lock()
            .assert_value()
            .push((target.clone(), session.endpoint().to_owned()));
        Ok(Arc::new(StubTransport {
            requests: self.requests.clone(),
            resume_requirements: self.resume_requirements.clone(),
        }))
    }
}

pub(super) fn target() -> TargetRecord {
    hosted_target("prod", "https://target.example")
}

pub(super) fn hosted_target(name: &str, origin: impl Into<String>) -> TargetRecord {
    TargetRecord {
        allow_offline: false,
        id: "11111111-1111-4111-8111-111111111111".to_owned(),
        name: name.to_owned(),
        origin: origin.into(),
        access: TargetAccess::Hosted {
            device_token: "22222222-2222-4222-8222-222222222222".to_owned(),
        },
    }
}

pub(in super::super) fn direct_target(origin: impl Into<String>) -> TargetRecord {
    TargetRecord {
        allow_offline: false,
        id: "11111111-1111-4111-8111-111111111111".to_owned(),
        name: "vm".to_owned(),
        origin: origin.into(),
        access: TargetAccess::Direct,
    }
}

pub(super) fn run_intent() -> TargetRunIntent {
    serde_json::from_value(json!({
        "title":"Repair checkout",
        "graph":{
            "profile":"openengine.graph.full/v1",
            "initialInput":{"kind":"null"},
            "policy":{"policy":"policy.native-v2@1","default":"deny"},
            "root":{"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}
        },
        "initialInput":null,
        "runtime":{
            "harness":"codex",
            "provider":"openai",
            "size":"medium",
            "nodes":{}
        },
        "branch":"feature",
        "submissionKey":"target-test"
    }))
    .assert_value()
}

pub(super) fn run_request() -> PreparedRunRequest {
    PreparedRunRequest {
        direct_credentials: None,
        environment_ref: None,
        requests: None,
        context_sources: Vec::new(),
        cwd: None,
        worktree: None,
        source_connection: None,
        git_credentials: None,
        run_id: RunId::new("018f5e78-7f95-7c22-8d98-3f15af20c991"),
        intent: run_intent(),
        connections: BTreeMap::new(),
        github_token: None,
        source: Some(zeroshot_engine::native_v2_cli::NamedRunSource {
            resolved: ResolvedSource {
                comparison: None,
                remote: None,
                repository: SourceRepositoryId::new("open-engine/zeroshot").assert_value(),
                branch: SourceBranchId::new("feature").assert_value(),
                revision: SourceRevisionId::new("0123456789abcdef0123456789abcdef01234567")
                    .assert_value(),
            },
            dirty: false,
        }),
        profile: None,
    }
}

pub(in super::super) fn exact_run_request() -> TargetRunRequest {
    let request = run_request();
    TargetRunRequest {
        checkout_connection: None,
        upstream_proxy: None,
        github_token_checkout_only: false,
        requests: None,
        run_id: request.run_id,
        submission: openengine_cluster_protocol::RunSubmission {
            profile_name: None,
            environment_name: None,
            workspace: None,
            context_sources: Vec::new(),
            environment: None,
            title: request.intent.title,
            graph: request.intent.graph,
            initial_input: request.intent.initial_input,
            runtime: request.intent.runtime,
            source: Some(ResolvedSource {
                comparison: None,
                repository: SourceRepositoryId::new("open-engine/zeroshot").assert_value(),
                branch: SourceBranchId::new("feature").assert_value(),
                revision: SourceRevisionId::new("0123456789abcdef0123456789abcdef01234567")
                    .assert_value(),
                remote: None,
            }),
            submission_key: request.intent.submission_key,
        },
        connections: request.connections,
        connection_resolver: None,
        github_token: request.github_token,
        commit_identity: None,
        commit_co_author: None,
        git_credentials: request.git_credentials,
    }
}
