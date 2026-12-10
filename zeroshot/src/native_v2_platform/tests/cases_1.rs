use openengine_cluster_testkit::fixture::run_size;
use super::*;

struct RetainedCleanupFailureAllocator {
    claims: FakeClaimAuthority,
    cleanup_calls: StdMutex<Vec<(RunId, RunRuntimeExit)>>,
    reservation_failure: StdMutex<Option<CapsuleAllocationUnavailable>>,
}

async fn assert_reconstructed_discard_contracts(
    controller: &NativeV2PlatformController,
    successor_run_id: RunId,
) {
    assert!(matches!(
        controller
            .discard_workspace(RunDiscardWorkspaceParams {
                part_id: None,
                run_id: RunId::new("missing-run"),
            })
            .await,
        Err(NativeV2PlatformError::Ledger(RunLedgerError::RunNotFound))
    ));
    assert!(matches!(
        controller
            .checkpoints(openengine_cluster_protocol::RunCheckpointsParams {
                part_id: None,
                run_id: RunId::new("missing-run"),
                after: None,
                limit: None,
            })
            .await,
        Err(NativeV2PlatformError::Ledger(RunLedgerError::RunNotFound))
    ));
    let discarded = controller
        .discard_workspace(RunDiscardWorkspaceParams {
            part_id: None,
            run_id: successor_run_id,
        })
        .await
        .assert_value_with("workspace discard");
    assert!(!discarded.discarded);
}

impl RetainedCleanupFailureAllocator {
    fn new() -> Self {
        Self {
            claims: FakeClaimAuthority::default(),
            cleanup_calls: StdMutex::new(Vec::new()),
            reservation_failure: StdMutex::new(None),
        }
    }

    fn cleanup_calls(&self) -> Vec<(RunId, RunRuntimeExit)> {
        self.cleanup_calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl CapsuleAllocator for RetainedCleanupFailureAllocator {
    async fn reserve_retained_workspace(
        &self,
        _request: RetainedWorkspaceReservation<'_>,
    ) -> Result<(), RetainedAllocationUnavailable> {
        self.reservation_failure
            .lock()
            .assert_value()
            .take()
            .map_or(Ok(()), |error| Err(error.into()))
    }
    async fn claim_controller(
        &self,
        run_id: &RunId,
    ) -> Result<Arc<dyn ExclusiveControllerClaim>, ControllerClaimUnavailable> {
        self.claims.acquire(run_id)
    }

    async fn allocate(
        &self,
        _request: CapsuleAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, CapsuleAllocationUnavailable> {
        Err(CapsuleAllocationUnavailable::Runtime)
    }

    async fn allocate_from_retained(
        &self,
        _request: RetainedAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, RetainedAllocationUnavailable> {
        Err(RetainedAllocationUnavailable::CleanupUnconfirmed(
            CapsuleCleanupUnavailable,
        ))
    }

    async fn destroy_or_confirm_absent(
        &self,
        run_id: &RunId,
        exit: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        self.cleanup_calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((run_id.clone(), exit));
        Ok(CapsuleDestroyed::confirmed())
    }

    async fn workspace_recovery(
        &self,
        _run_id: &RunId,
    ) -> openengine_cluster_protocol::WorkspaceRecovery {
        recoverable_workspace()
    }
}

#[tokio::test]
async fn allocator_defaults_are_explicit_fail_closed_and_side_effect_free() {
    assert_eq!(
        CapsuleAllocationUnavailable::Runtime.failure_code(),
        "runtime_unavailable"
    );
    assert_eq!(
        CapsuleAllocationUnavailable::SourceCheckout.failure_code(),
        "source_checkout_unavailable"
    );
    assert_eq!(
        CapsuleAllocationUnavailable::EnvironmentSetup.failure_code(),
        "environment_setup_failed"
    );
    assert_eq!(
        CapsuleAllocationUnavailable::EnvironmentStartup.failure_code(),
        "environment_startup_failed"
    );
    let quiet_runtime = crate::native_v2_candidate::test_support::codex_runtime(
        run_size("small"),
        BTreeMap::from([(
            NodeName::new("quiet").assert_value(),
            NodeRuntimeBinding::Agent {
                lane: None,
                model: crate::worker_catalog::ModelId::new("quiet-model").assert_value(),
                effort: None,
                harness_config: None,
                context_window: None,
                max_tokens: None,
                session_scope: SessionScope::Execution,
                connections: DeclaredConnections::empty(),
            },
        )]),
    );
    let quiet = CapsulePreparation::quiet(&quiet_runtime).assert_value();
    quiet
        .progress
        .log("ignored quiet progress")
        .await
        .assert_value();
    let credentials = RunSourceCredentials {
        github_token: Some("private-github-token".to_owned()),
        git_credentials: None,
        commit_identity: None,
        commit_co_author: None,
    };
    let diagnostic = format!("{credentials:?}");
    assert!(diagnostic.contains("RunSourceCredentials"));
    assert!(diagnostic.contains("[REDACTED]"));
    assert!(!diagnostic.contains("private-github-token"));
    let empty = format!("{:?}", RunSourceCredentials::default());
    assert!(empty.contains("github_token: None"), "{empty}");
    let submission = request(Value::Null).submission;
    let admitted = NativeV2Admission
        .admit(submission)
        .await
        .assert_value_with("default allocator fixture admission");
    let ledger = Arc::new(FakeRunLedger::new());
    let cleanup = Arc::new(FakeCleanup::new(ledger));
    let driver = Arc::new(FakeDriver::new(Behavior::Complete));
    let allocator = TestAllocator::<ImmediateAllocation>::new(driver.clone(), cleanup.clone());
    let source_run_id = RunId::new("default-source");
    let run_id = RunId::new("default-successor");

    assert!(
        allocator
            .reserve_retained_workspace(RetainedWorkspaceReservation {
                source_run_id: &source_run_id,
                run_id: &run_id,
                selection:
                    &crate::native_v2_supervisor::checkpoints::CheckpointRestoreSelection::Continue,
                restore_workspace: false,
            })
            .await
            .is_err()
    );

    assert!(matches!(
        allocator
            .allocate_from_retained(RetainedAllocationRequest {
                restore_workspace: false,
                preparation: test_preparation(),
                selection:
                    crate::native_v2_supervisor::checkpoints::CheckpointRestoreSelection::Latest,
                source_run_id: &source_run_id,
                run_id: &run_id,
                admitted: &admitted,
                github_token: None,
                git_credentials: None,
                commit_identity: None,
                commit_co_author: None,
            })
            .await,
        Err(RetainedAllocationUnavailable::Settled(
            CapsuleAllocationUnavailable::Runtime
        ))
    ));
    assert_eq!(
        allocator.workspace_recovery(&run_id).await,
        openengine_cluster_protocol::WorkspaceRecovery::default()
    );
    let checkpoint_error = allocator
        .checkpoints(openengine_cluster_protocol::RunCheckpointsParams {
            part_id: None,
            run_id: run_id.clone(),
            after: None,
            limit: None,
        })
        .await
        .expect_err("default allocator must reject workspace checkpoints");
    assert_eq!(
        checkpoint_error.to_string(),
        "workspace checkpoint is unavailable: workspace checkpoints are unavailable"
    );
    assert!(!allocator.discard_workspace(&run_id).await.assert_value());

    let runner = Arc::new(
        NativeNodeRunner::new(&admitted, driver, Arc::new(FakeSessionFactory::default()))
            .assert_value_with("default allocated capsule runner"),
    );
    let (_loss_sender, loss) = watch::channel(false);
    let allocated = AllocatedCapsule::new(runner, loss, cleanup);
    assert!(allocated.checkpoints.is_none());
    assert!(allocated.execution_seed.is_empty());
    assert!(!*allocated.loss.borrow());
}

#[tokio::test]
async fn wave8_cli_contract_submission_rejects_missing_secrets_and_invalid_graphs_before_effects() {
    let harness = harness(Behavior::Complete).await;
    assert!(matches!(
        harness.controller.submit(request(Value::Null)).await,
        Err(NativeV2PlatformError::Environment(_))
    ));
    assert!(matches!(
        submit_test_request(&harness.controller, request(json!({}))).await,
        Err(NativeV2PlatformError::Admission(_))
    ));
    assert_eq!(harness.allocator.allocation_count(), 0);
    assert!(
        harness
            .controller
            .list()
            .await
            .assert_value_with("list")
            .is_empty()
    );

    let submission = request(Value::Null).submission;
    let admitted = NativeV2Admission
        .admit(submission)
        .await
        .assert_value_with("admitted resolver fixture");
    let error = resume_secret_envelope(ResumeSecretRequest {
        admitted: &admitted,
        successor_run_id: &RunId::new("resolver-successor"),
        connections: BTreeMap::new(),
        connection_resolver: Some(openengine_cluster_protocol::TargetConnectionResolver {
            endpoint: "http://resolver.example".to_owned(),
            bearer_token: "private-token".to_owned(),
            keys: vec![ConnectionKey::new("test").assert_value_with("resolver key")],
            source_connection: None,
        }),
        github_token: None,
        git_credentials: None,
        commit_identity: None,
        commit_co_author: None,
    })
    .err()
    .expect("insecure resolver authority must fail closed");
    assert!(matches!(error, NativeV2PlatformError::ResumeCredentials));
}

#[tokio::test]
async fn startup_reconciles_every_persisted_nonterminal_before_status_is_visible() {
    let ledger = Arc::new(FakeRunLedger::new());
    let run_id = seed_controller_reconstructed_run(&ledger, "run-restart").await;
    let driver = Arc::new(FakeDriver::new(Behavior::Complete));
    let cleanup = Arc::new(FakeCleanup::new(ledger.clone()));
    let allocator = Arc::new(FakeAllocator::new(driver, cleanup.clone()));
    let controller = NativeV2PlatformController::new(ledger, allocator.clone())
        .await
        .assert_value_with("reconciled startup");

    let status = controller
        .status(RunStatusParams::new(run_id.clone()))
        .await
        .assert_value_with("status after startup");
    assert_eq!(
        status.status,
        RunStatus::Finished {
            terminal_result: TerminalResult::Failed {
                context: None,
                reason: EnumLabel::new("runtime_lost").assert_value_with("label")
            },
            metadata: Default::default(),
        }
    );
    assert_eq!(controller.list().await.assert_value_with("list").len(), 1);
    assert_eq!(allocator.allocation_count(), 0);
    assert_eq!(cleanup.exits(), vec![RunRuntimeExit::RuntimeLost]);
    assert_eq!(cleanup.terminal_seen(), vec![false]);
}

#[tokio::test]
async fn failed_reservation_returns_no_resume_receipt_and_settles_preparation() {
    let ledger = Arc::new(FakeRunLedger::new());
    let source_id = seed_controller_reconstructed_run(&ledger, "reservation-failure-source").await;
    let source = ledger.get(&source_id).await.assert_value().assert_value();
    append_terminal_failure(
        ledger.as_ref(),
        &source,
        "worker_failed",
        WorkerOutcome::declared_failure(WorkerErrorCode::Crash),
    )
    .await
    .assert_value();
    let allocator = Arc::new(RetainedCleanupFailureAllocator::new());
    *allocator.reservation_failure.lock().assert_value() =
        Some(CapsuleAllocationUnavailable::Runtime);
    let controller = NativeV2PlatformController::new(ledger, allocator.clone())
        .await
        .assert_value();
    let successor = RunId::new("reservation-failure-successor");
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        controller.resume(RunResumeParams {
            if_revision: None,
            public_answer: None,
            answer_actor: None,
            discard_workspace_changes: None,
            runtime: None,
            from: None,
            part_id: source_id.clone(),
            run_id: source_id,
            successor_run_id: successor.clone(),
            connections: BTreeMap::from([(
                ConnectionKey::new("test").assert_value(),
                test_connection_values("fresh-secret"),
            )]),
            connection_resolver: None,
            github_token: None,
            git_credentials: None,
            commit_identity: None,
            commit_co_author: None,
        }),
    )
    .await
    .assert_value();
    assert!(
        result.is_err(),
        "an unreserved successor must not be acknowledged"
    );
    assert!(matches!(terminal(&controller, &successor).await,
        TerminalResult::Failed {reason,..} if reason.as_str() == "runtime_unavailable"));
    controller.wait_runtime_settled(&successor).await;
    assert_eq!(
        allocator.cleanup_calls(),
        vec![(successor.clone(), RunRuntimeExit::RuntimeLost)]
    );
    assert!(allocator.claim_controller(&successor).await.is_ok());
}

#[tokio::test]
async fn wave8_cli_contract_retained_cleanup_and_discard_fail_closed_across_reconstruction() {
    let ledger = Arc::new(FakeRunLedger::new());
    let source_run_id = seed_controller_reconstructed_run(&ledger, "resume-source").await;
    let source = ledger
        .get(&source_run_id)
        .await
        .assert_value_with("source lookup")
        .assert_value_with("source run");
    append_terminal_failure(
        ledger.as_ref(),
        &source,
        "worker_failed",
        WorkerOutcome::declared_failure(WorkerErrorCode::Crash),
    )
    .await
    .assert_value_with("source failure");
    let allocator = Arc::new(RetainedCleanupFailureAllocator::new());
    let controller = NativeV2PlatformController::new(ledger.clone(), allocator.clone())
        .await
        .assert_value_with("initial controller");
    let successor_run_id = RunId::new("resume-successor");

    controller
        .resume(RunResumeParams {
            if_revision: None,
            public_answer: None,
            answer_actor: None,
            discard_workspace_changes: None,
            runtime: None,
            from: None,
            part_id: source_run_id.clone(),
            run_id: source_run_id,
            successor_run_id: successor_run_id.clone(),
            connections: BTreeMap::from([(
                ConnectionKey::new("test").assert_value_with("connection key"),
                test_connection_values("replacement-secret"),
            )]),
            connection_resolver: None,
            github_token: None,
            git_credentials: None,
            commit_identity: None,
            commit_co_author: None,
        })
        .await
        .assert_value_with("accepted resume");
    let terminal = terminal(&controller, &successor_run_id).await;
    assert!(
        matches!(terminal, TerminalResult::Failed { reason, .. } if reason.as_str() == "runtime_unavailable")
    );
    assert_eq!(
        allocator.cleanup_calls(),
        vec![(successor_run_id.clone(), RunRuntimeExit::RuntimeLost)]
    );
    drop(controller);
    let replacement = NativeV2PlatformController::new(ledger, allocator.clone())
        .await
        .assert_value();
    assert_reconstructed_discard_contracts(&replacement, successor_run_id).await;
}

#[tokio::test]
async fn allocator_claims_are_exclusive_per_run_not_per_target() {
    let driver = Arc::new(FakeDriver::new(Behavior::Complete));
    let cleanup = Arc::new(FakeCleanup::new(Arc::new(FakeRunLedger::new())));
    let allocator = Arc::new(FakeAllocator::new(driver, cleanup));
    let first_id = RunId::new("run-first");
    let second_id = RunId::new("run-second");
    let first = allocator
        .claim_controller(&first_id)
        .await
        .assert_value_with("first run claim");
    allocator
        .claim_controller(&second_id)
        .await
        .assert_value_with("different run claim");
    assert!(allocator.claim_controller(&first_id).await.is_err());
    drop(first);
    allocator
        .claim_controller(&first_id)
        .await
        .assert_value_with("released run claim");
}

use openengine_cluster_testkit::assertions::{AssertValue};

fn recoverable_workspace() -> openengine_cluster_protocol::WorkspaceRecovery {
    openengine_cluster_protocol::WorkspaceRecovery {
        recoverable: true,
        ..Default::default()
    }
}

struct SourceRecoveryAllocator {
    runtime: FakeAllocator,
    resumed_credentials:
        StdMutex<Vec<Option<openengine_cluster_protocol::GitTransportCredentials>>>,
    resumed_commit_attributions: StdMutex<Vec<CommitAttribution>>,
}

type CommitAttribution = (
    Option<openengine_cluster_protocol::CommitIdentity>,
    Option<openengine_cluster_protocol::CommitIdentity>,
);

#[async_trait]
impl CapsuleAllocator for SourceRecoveryAllocator {
    async fn reserve_retained_workspace(
        &self,
        _request: RetainedWorkspaceReservation<'_>,
    ) -> Result<(), RetainedAllocationUnavailable> {
        Ok(())
    }
    async fn claim_controller(
        &self,
        run_id: &RunId,
    ) -> Result<Arc<dyn ExclusiveControllerClaim>, ControllerClaimUnavailable> {
        self.runtime.claim_controller(run_id).await
    }

    async fn allocate(
        &self,
        request: CapsuleAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, CapsuleAllocationUnavailable> {
        self.runtime.allocate(request).await
    }

    async fn allocate_from_retained(
        &self,
        request: RetainedAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, RetainedAllocationUnavailable> {
        self.resumed_credentials
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(request.git_credentials.cloned());
        self.resumed_commit_attributions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((
                request.commit_identity.cloned(),
                request.commit_co_author.cloned(),
            ));
        self.runtime
            .allocate(CapsuleAllocationRequest {
                run_id: request.run_id,
                admitted: request.admitted,
                github_token: request.github_token,
                git_credentials: request.git_credentials,
                commit_identity: request.commit_identity,
                commit_co_author: request.commit_co_author,
                preparation: request.preparation,
            })
            .await
            .map_err(Into::into)
    }

    async fn destroy_or_confirm_absent(
        &self,
        run_id: &RunId,
        exit: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        self.runtime.destroy_or_confirm_absent(run_id, exit).await
    }

    async fn workspace_recovery(
        &self,
        _run_id: &RunId,
    ) -> openengine_cluster_protocol::WorkspaceRecovery {
        recoverable_workspace()
    }
}

#[tokio::test]
async fn recoverable_status_preserves_source_authorization_and_fresh_resume_isolates_node_values() {
    use openengine_cluster_protocol::GitTransportCredentials;

    for (remote, credentials) in [
        (
            "https://github.com/owner/repo.git",
            GitTransportCredentials::Https {
                username: "fresh-source-user".to_owned(),
                password: "fresh-source-password".to_owned(),
            },
        ),
        (
            "git@github.com:owner/repo.git",
            GitTransportCredentials::Ssh {
                private_key: "fresh-source-private-key".to_owned(),
                known_hosts: "fresh-source-known-hosts".to_owned(),
            },
        ),
    ] {
        assert_recoverable_source_resume(remote, credentials).await;
    }
}

async fn seed_failed_source_run(submitted: &RunSubmitParams, ledger: &Arc<FakeRunLedger>) {
    let admitted = NativeV2Admission
        .admit(submitted.submission.clone())
        .await
        .assert_value();
    ledger
        .create_or_get(CreateRun {
            run_id: submitted.run_id.clone(),
            submission_key: submitted.submission.submission_key.clone(),
            submission_digest: submission_digest(&submitted.submission).assert_value(),
            admitted,
        })
        .await
        .assert_value();
    let failed = ledger
        .get(&submitted.run_id)
        .await
        .assert_value()
        .assert_value();
    append_terminal_failure(
        ledger.as_ref(),
        &failed,
        "worker_failed",
        WorkerOutcome::declared_failure(WorkerErrorCode::Crash),
    )
    .await
    .assert_value();
}

fn source_recovery_request(remote: &str) -> RunSubmitParams {
    let mut submitted = request(Value::Null);
    submitted.submission.source = Some(
        serde_json::from_value(json!({
            "repository": "owner/repo",
            "branch": "main",
            "revision": "1111111111111111111111111111111111111111",
            "remote": {
                "url": remote,
                "connection": "test",
                "forge": {"provider": "source.github", "repository": "owner/repo"}
            }
        }))
        .assert_value(),
    );
    submitted
}

async fn assert_recoverable_source_resume(
    remote: &str,
    credentials: openengine_cluster_protocol::GitTransportCredentials,
) {
    let harness = harness(Behavior::Complete).await;
    let ledger = &harness.ledger;
    let submitted = source_recovery_request(remote);
    let authorized = submitted
        .submission
        .connection_requirements()
        .into_iter()
        .map(|(key, fields)| (key, fields.into_iter().collect::<Vec<_>>()))
        .collect::<openengine_cluster_protocol::RunConnectionRequirements>();
    let source_key = ConnectionKey::new("test").assert_value();
    let mut expected_fields = credentials.connection_values().assert_value().field_names();
    expected_fields.push(EnvironmentVariableName::new("NODE_TOKEN").assert_value());
    expected_fields.sort();
    assert_eq!(
        authorized,
        BTreeMap::from([(source_key.clone(), expected_fields)])
    );

    seed_failed_source_run(&submitted, ledger).await;

    let allocator = Arc::new(SourceRecoveryAllocator {
        runtime: FakeAllocator::new(harness.driver.clone(), harness.cleanup.clone()),
        resumed_credentials: StdMutex::new(Vec::new()),
        resumed_commit_attributions: StdMutex::new(Vec::new()),
    });
    let controller = NativeV2PlatformController::new(ledger.clone(), allocator.clone())
        .await
        .assert_value();
    let status = controller
        .status(RunStatusParams::new(submitted.run_id.clone()))
        .await
        .assert_value();
    assert!(status.workspace_recovery.recoverable);
    assert_eq!(
        status.workspace_recovery.connection_requirements,
        authorized
    );

    let mut fresh = credentials
        .connection_values()
        .assert_value()
        .as_map()
        .clone();
    fresh.insert(
        EnvironmentVariableName::new("NODE_TOKEN").assert_value(),
        "fresh-node-token".to_owned(),
    );
    let successor_run_id = RunId::new("source-authorized-successor");
    controller
        .resume(RunResumeParams {
            if_revision: None,
            public_answer: None,
            answer_actor: None,
            discard_workspace_changes: None,
            runtime: None,
            part_id: submitted.run_id.clone(),
            run_id: submitted.run_id,
            successor_run_id: successor_run_id.clone(),
            from: None,
            connections: BTreeMap::from([(
                source_key,
                StaticConnectionValues::new(fresh).assert_value(),
            )]),
            connection_resolver: None,
            github_token: None,
            git_credentials: None,
            commit_identity: Some(crate::native_v2_candidate::test_support::bot_commit_identity()),
            commit_co_author: Some(crate::native_v2_candidate::test_support::co_author_identity()),
        })
        .await
        .assert_value();
    assert!(matches!(
        terminal(&controller, &successor_run_id).await,
        TerminalResult::Succeeded { .. }
    ));
    assert_eq!(
        allocator
            .resumed_credentials
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_slice(),
        &[Some(credentials)]
    );
    assert_eq!(
        allocator
            .resumed_commit_attributions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_slice(),
        &[(
            Some(crate::native_v2_candidate::test_support::bot_commit_identity()),
            Some(crate::native_v2_candidate::test_support::co_author_identity()),
        )]
    );
    assert_eq!(
        harness.driver.environments().as_slice(),
        &[
            BTreeMap::from([("NODE_TOKEN".to_owned(), "fresh-node-token".to_owned())]),
            BTreeMap::new(),
        ]
    );
    let successor = ledger
        .get(&successor_run_id)
        .await
        .assert_value()
        .assert_value();
    assert_public_resume_admission(&successor.admitted, submitted.submission.source);
}

fn assert_public_resume_admission(admitted: &AdmittedRun, source: Option<ResolvedSource>) {
    assert_eq!(admitted.source, source);
    let durable = serde_json::to_string(admitted).assert_value();
    for secret in [
        "fresh-source-user",
        "fresh-source-password",
        "fresh-source-private-key",
        "fresh-source-known-hosts",
        "fresh-node-token",
    ] {
        assert!(!durable.contains(secret));
    }
}

struct CommitIdentityAllocator {
    runtime: Arc<FakeAllocator>,
    attributions: StdMutex<Vec<CommitAttribution>>,
}

#[async_trait]
impl CapsuleAllocator for CommitIdentityAllocator {
    async fn claim_controller(
        &self,
        run_id: &RunId,
    ) -> Result<Arc<dyn ExclusiveControllerClaim>, ControllerClaimUnavailable> {
        self.runtime.claim_controller(run_id).await
    }

    async fn allocate(
        &self,
        request: CapsuleAllocationRequest<'_>,
    ) -> Result<AllocatedCapsule, CapsuleAllocationUnavailable> {
        self.attributions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((
                request.commit_identity.cloned(),
                request.commit_co_author.cloned(),
            ));
        self.runtime.allocate(request).await
    }

    async fn destroy_or_confirm_absent(
        &self,
        run_id: &RunId,
        exit: RunRuntimeExit,
    ) -> Result<CapsuleDestroyed, CapsuleCleanupUnavailable> {
        self.runtime.destroy_or_confirm_absent(run_id, exit).await
    }
}

#[tokio::test]
async fn submitted_commit_attribution_reaches_allocation_but_not_node_environments() {
    let driver = Arc::new(FakeDriver::new(Behavior::Complete));
    let (ledger, _cleanup, runtime) = runtime_parts(driver.clone());
    let allocator = Arc::new(CommitIdentityAllocator {
        runtime: runtime.clone(),
        attributions: StdMutex::new(Vec::new()),
    });
    let controller = NativeV2PlatformController::new(ledger, allocator.clone())
        .await
        .assert_value();
    let identity = crate::native_v2_candidate::test_support::bot_commit_identity();
    let co_author = crate::native_v2_candidate::test_support::co_author_identity();
    let submitted = request(Value::Null);
    let environment = exact_test_environment(&submitted).assert_value();
    controller
        .submit_with_exact_environment_and_source_credentials(
            submitted,
            environment,
            RunSourceCredentials {
                commit_identity: Some(identity.clone()),
                commit_co_author: Some(co_author.clone()),
                ..RunSourceCredentials::default()
            },
        )
        .await
        .assert_value();
    wait_for_allocations(&runtime, 1).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while driver.environments().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .assert_value();

    assert_eq!(
        *allocator
            .attributions
            .lock()
            .unwrap_or_else(PoisonError::into_inner),
        vec![(Some(identity.clone()), Some(co_author.clone()))]
    );
    for environment in driver.environments().iter() {
        for credited in [&identity, &co_author] {
            assert!(
                environment.values().all(|value| {
                    !value.contains(credited.name()) && !value.contains(credited.email())
                }),
                "{environment:?}"
            );
        }
    }
}

#[tokio::test]
async fn resume_runtime_readmits_replacement_before_allocation_and_preserves_definition() {
    for uniform in [false, true] {
        let harness = harness(Behavior::Complete).await;
        let mut submitted = request(Value::Null);
        submitted.submission.source = Some(serde_json::from_value(json!({
            "repository":"owner/repo","branch":"main","revision":"1111111111111111111111111111111111111111",
            "remote":{"url":"https://gitlab.com/owner/repo.git","connection":"source","forge":{"provider":"source.gitlab","repository":"owner/repo"}}
        })).assert_value());
        crate::native_v2_admission::materialize_delivery_access(&mut submitted.submission)
            .assert_value();
        submitted.submission.environment = Some(
            serde_json::from_value(json!({
                "connections":{"setup":["SETUP_TOKEN"]}
            }))
            .assert_value(),
        );
        seed_failed_source_run(&submitted, &harness.ledger).await;
        let predecessor = harness
            .ledger
            .get(&submitted.run_id)
            .await
            .assert_value()
            .assert_value();
        let allocator = Arc::new(SourceRecoveryAllocator {
            runtime: FakeAllocator::new(harness.driver.clone(), harness.cleanup.clone()),
            resumed_credentials: StdMutex::new(Vec::new()),
            resumed_commit_attributions: StdMutex::new(Vec::new()),
        });
        let controller = NativeV2PlatformController::new(harness.ledger.clone(), allocator.clone())
            .await
            .assert_value();
        let controller = if uniform {
            controller.with_hosted_workspace_checkpoint_opt_out(true)
        } else {
            controller
        };
        let mut replacement = serde_json::to_value(&predecessor.admitted.runtime).assert_value();
        replacement["nodes"]["worker"]["model"] = json!("replacement-model");
        replacement["nodes"]["worker"]["effort"] = json!("high");
        replacement["nodes"]["worker"]["connections"] = json!({"replacement":["NODE_TOKEN"]});
        replacement["nodes"]
            .as_object_mut()
            .assert_value()
            .remove("worker");
        let mut params = RunResumeParams {
            if_revision: None,
            public_answer: None,
            answer_actor: None,
            discard_workspace_changes: None,
            runtime: Some(
                serde_json::from_value(json!({"kind":"exact","runtime":replacement}))
                    .assert_value(),
            ),
            part_id: submitted.run_id.clone(),
            run_id: submitted.run_id.clone(),
            successor_run_id: RunId::new("runtime-successor"),
            from: None,
            connections: BTreeMap::from([
                (
                    ConnectionKey::new("gitlab").assert_value(),
                    StaticConnectionValues::new(BTreeMap::from([(
                        EnvironmentVariableName::new("GITLAB_TOKEN").assert_value(),
                        "fresh-delivery-token".to_owned(),
                    )]))
                    .assert_value(),
                ),
                (
                    ConnectionKey::new("source").assert_value(),
                    StaticConnectionValues::new(BTreeMap::from([
                        (
                            EnvironmentVariableName::new("GIT_USERNAME").assert_value(),
                            "fresh-source-user".to_owned(),
                        ),
                        (
                            EnvironmentVariableName::new("GIT_PASSWORD").assert_value(),
                            "fresh-source-password".to_owned(),
                        ),
                    ]))
                    .assert_value(),
                ),
                (
                    ConnectionKey::new("replacement").assert_value(),
                    test_connection_values("fresh-runtime-token"),
                ),
                (
                    ConnectionKey::new("setup").assert_value(),
                    StaticConnectionValues::new(BTreeMap::from([(
                        EnvironmentVariableName::new("SETUP_TOKEN").assert_value(),
                        "fresh-setup-token".to_owned(),
                    )]))
                    .assert_value(),
                ),
            ]),
            connection_resolver: None,
            github_token: None,
            git_credentials: None,
            commit_identity: None,
            commit_co_author: None,
        };
        assert!(controller.resume(params.clone()).await.is_err());
        assert!(
            harness
                .ledger
                .get(&params.successor_run_id)
                .await
                .assert_value()
                .is_none()
        );
        assert!(
            allocator
                .resumed_credentials
                .lock()
                .assert_value()
                .is_empty()
        );
        params.runtime = Some(if uniform {
            serde_json::from_value(json!({"kind":"uniform","runtime":{
                "harness":"claude","provider":"anthropic","size":"small","model":"replacement-model","effort":"high","workspaceCheckpoints":false,
                "connections":{"replacement":["NODE_TOKEN"]},"activeMemory":{"repository":false,"graph":false},"globalAgents":{"postmortem":{"enabled":false}}
            }})).assert_value()
        } else {
            let mut runtime = predecessor.admitted.runtime.clone();
            if let NodeRuntimeBinding::GitDelivery { connections, .. } = runtime
                .nodes
                .get_mut(&NodeName::new("deliver").assert_value())
                .assert_value()
            {
                *connections = DeclaredConnections::empty();
            }
            runtime.harness = openengine_cluster_protocol::HarnessId::new("claude").assert_value();
            runtime.provider =
                openengine_cluster_protocol::ProviderId::new("anthropic").assert_value();
            let binding = runtime
                .nodes
                .get_mut(&NodeName::new("worker").assert_value())
                .assert_value();
            *binding = serde_json::from_value(json!({"kind":"agent","model":"replacement-model","effort":"high","connections":{"replacement":["NODE_TOKEN"]}})).assert_value();
            openengine_cluster_protocol::RunResumeRuntime::Exact { runtime }
        });
        let fixed = ClusterBackend::run_resume_requirements(
            &controller,
            &ConnectionContext::default(),
            openengine_cluster_protocol::RunResumeRequirementsParams {
                part_id: None,
                run_id: submitted.run_id.clone(),
                runtime: params.runtime.clone().assert_value(),
            },
        )
        .await
        .assert_value();
        let requirements = serde_json::to_value(fixed).assert_value();
        assert_eq!(requirements["connections"]["setup"], json!(["SETUP_TOKEN"]));
        assert_eq!(
            requirements["connections"]["gitlab"],
            json!(["GITLAB_TOKEN"])
        );
        assert_eq!(
            requirements["connections"]["source"],
            json!(["GIT_PASSWORD", "GIT_USERNAME"])
        );
        controller.resume(params.clone()).await.assert_value();
        assert!(matches!(
            terminal(&controller, &params.successor_run_id).await,
            TerminalResult::Succeeded { .. }
        ));
        let successor = harness
            .ledger
            .get(&params.successor_run_id)
            .await
            .assert_value()
            .assert_value();
        assert_eq!(successor.admitted.graph, predecessor.admitted.graph);
        assert_eq!(
            successor.admitted.initial_input,
            predecessor.admitted.initial_input
        );
        assert_eq!(
            successor.admitted.environment,
            predecessor.admitted.environment
        );
        assert_eq!(successor.admitted.source, predecessor.admitted.source);
        let effective = serde_json::to_value(&successor.admitted.runtime).assert_value();
        assert_eq!(effective["harness"], "claude");
        assert_eq!(effective["provider"], "anthropic");
        assert_eq!(
            effective["workspaceCheckpoints"],
            if uniform { json!(false) } else { json!(null) }
        );
        assert_eq!(effective["nodes"]["worker"]["model"], "replacement-model");
        assert_eq!(effective["nodes"]["worker"]["effort"], "high");
        assert_eq!(
            effective["nodes"]["deliver"]["connections"],
            json!({"gitlab":["GITLAB_TOKEN"]})
        );
        assert_eq!(
            harness
                .ledger
                .get(&submitted.run_id)
                .await
                .assert_value()
                .assert_value()
                .admitted,
            predecessor.admitted
        );
        assert_eq!(
            harness.driver.environments()[0],
            BTreeMap::from([("NODE_TOKEN".to_owned(), "fresh-runtime-token".to_owned())])
        );
        assert_eq!(
            harness.driver.environments()[1],
            BTreeMap::from([("GITLAB_TOKEN".to_owned(), "fresh-delivery-token".to_owned())])
        );
    }
}
