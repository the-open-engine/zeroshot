//! Atomic replay, capacity and admission for one execution target.
use super::*;

/// Hold the controller turn from replay and capacity checks through file pinning and
/// durable acceptance. No successor can claim the same slot while credentials are resolved.
pub(crate) struct AdmissionTurn<'a> {
    controller: &'a NativeV2PlatformController,
    _turn: tokio::sync::MutexGuard<'a, ()>,
}

impl AdmissionTurn<'_> {
    pub(crate) async fn resolve(
        &self,
        key: &openengine_cluster_protocol::IdempotencyKey,
        digest: &Sha256Digest,
    ) -> Result<Option<PlatformRunReceipt>, NativeV2PlatformError> {
        let receipt = self
            .controller
            .existing_submission(key, digest, None)
            .await?;
        if receipt.is_none() {
            self.controller.require_capacity().await?;
        }
        Ok(receipt)
    }

    pub(crate) async fn submit_hosted(
        &self,
        request: (RunSubmitParams, Sha256Digest, RunAdmissionOrigin),
        environment: RunEnvironment,
        credentials: RunSourceCredentials,
    ) -> Result<PlatformRunReceipt, NativeV2PlatformError> {
        self.commit(
            (request.0, request.1, Some(request.2)),
            RunSecretEnvelope {
                environment: Arc::new(environment),
                source_credentials: credentials,
            },
            None,
        )
        .await
    }

    pub(super) async fn commit(
        &self,
        request: (RunSubmitParams, Sha256Digest, Option<RunAdmissionOrigin>),
        secrets: RunSecretEnvelope,
        preparation_deadline: Option<tokio::time::Instant>,
    ) -> Result<PlatformRunReceipt, NativeV2PlatformError> {
        let controller = self.controller;
        let RunSecretEnvelope {
            environment,
            source_credentials,
        } = secrets;
        let (RunSubmitParams { run_id, submission }, digest, origin) = request;
        if !controller.allocator.supports_environment_teardown() {
            crate::native_v2_admission::validate_teardown_support(submission.environment.as_ref())?;
        }
        let submission_key = submission.submission_key.clone();
        if !controller.allocator.supports_request_ask() {
            if let Some(node) = find_request_node(&submission.graph.root) {
                return Err(NativeV2AdmissionError::InvalidRuntimeBinding {
                    node: node.clone(),
                    detail: "host does not enable openengine.request-ask/v1".to_owned(),
                }
                .into());
            }
        }
        controller.validate_harnesses(&submission.runtime)?;
        // File-store adapters resolve selectors before crossing the durable admission boundary.
        submission
            .graph
            .initial_input
            .validate_value(&submission.initial_input)
            .map_err(NativeV2AdmissionError::InitialInput)?;
        let mut admitted = NativeV2Admission
            .admit_with_context(submission, controller.admission_context())
            .await?;
        // Portable bootstrap already proved the original admission independently of this
        // private worker. Revalidation must preserve that identity and author-facing input.
        let origin = origin.unwrap_or_else(|| RunAdmissionOrigin {
            run_id: run_id.clone(),
            original_input: None,
        });
        admitted.public_run_id = Some(origin.run_id);
        admitted.original_input = origin.original_input;
        let environment = environment.for_admitted(&admitted)?;
        if preparation_deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline) {
            return Err(NativeV2PlatformError::PreparationTimeout);
        }
        // Admission has begun: let the durable write settle rather than drop its future.
        let created = controller
            .ledger
            .create_or_get(CreateRun {
                run_id,
                submission_key,
                submission_digest: digest,
                admitted: admitted.clone(),
            })
            .await?;

        match created {
            CreateRunOutcome::Existing(stored) => {
                controller.fail_orphaned_runtime(&stored).await?;
                Ok(PlatformRunReceipt {
                    run_id: stored.snapshot.run_id,
                    deduped: true,
                })
            }
            CreateRunOutcome::Created(stored) => {
                controller
                    .start_created(
                        stored,
                        RunSecretEnvelope {
                            environment: Arc::new(environment),
                            source_credentials,
                        },
                    )
                    .await
            }
        }
    }
}

impl NativeV2PlatformController {
    pub(crate) async fn admission_turn(&self) -> AdmissionTurn<'_> {
        AdmissionTurn {
            controller: self,
            _turn: self.submission_turn.lock().await,
        }
    }

    // The same turn protects fresh submissions and every successor. A durable admission holds
    // its slot through preparation, activation, execution and cleanup. Failed cleanup leaves
    // the ledger active even when there is no longer an engine in the in-memory runtime table.
    pub(super) async fn require_capacity(&self) -> Result<(), NativeV2PlatformError> {
        if let Some(limit) = self.max_concurrent_runs
            && self.ledger.occupied_slots().await? >= usize::from(limit)
        {
            return Err(NativeV2PlatformError::Busy);
        }
        Ok(())
    }
}
