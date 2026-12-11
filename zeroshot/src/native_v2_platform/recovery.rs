//! Retained-workspace recovery eligibility and successor preparation.

use super::*;
use crate::native_v2_observability::lineage::UnrecordedCut;

impl NativeV2PlatformController {
    pub async fn resume(
        &self,
        params: RunResumeParams,
    ) -> Result<RunResumeResult, NativeV2PlatformError> {
        if params.answer_vector_id.is_some()
            && !(params.is_live_answer()
                && matches!(
                    params.from,
                    Some(openengine_cluster_protocol::RunResumeFrom::Answer { .. })
                ))
        {
            return Err(NativeV2PlatformError::InvalidRequest(
                "answerVectorId requires a same-part answer".into(),
            ));
        }
        if self.allocator.supports_request_ask() && params.run_id == params.part_id {
            if let Some(receipt) = self.try_live_answer(&params).await? {
                return Ok(receipt);
            }
            if params.is_live_answer() {
                return Err(NativeV2PlatformError::NeedsContinuation);
            }
        }
        let result = self.resume_successor(&params).await;
        if !matches!(result, Err(NativeV2PlatformError::StalePart(_))) {
            self.release_answer_uploads(&params.run_id, params.from.as_ref())
                .await;
        }
        result
    }

    async fn resume_successor(
        &self,
        params: &RunResumeParams,
    ) -> Result<RunResumeResult, NativeV2PlatformError> {
        let _turn = self.submission_turn.lock().await;
        let mut input_claim = None;
        let result = self
            .resume_with_files(params.clone(), &mut input_claim)
            .await;
        if result.is_err()
            && let Some(claim) = input_claim
            && self
                .ledger
                .get(&params.successor_run_id)
                .await
                .is_ok_and(|run| run.is_none())
        {
            self.allocator.release_unadmitted_answer(&claim).await;
        }
        result
    }

    /// An inherited question can be answered as soon as the successor is published.
    /// Wait on the preparation and engine signals without replaying run history.
    async fn answer_engine(
        &self,
        run_id: &RunId,
        request_id: &openengine_cluster_protocol::VectorId,
    ) -> Result<Option<Arc<PortableRunEngine>>, NativeV2PlatformError> {
        let mut slot = self.runtimes.lock().await.get(run_id).cloned();
        if let Some(RuntimeSlot::Preparing(task)) = slot {
            let stored = self
                .ledger
                .get(run_id)
                .await?
                .ok_or(RunLedgerError::RunNotFound)?;
            if crate::native_v2_request::selected(&stored.snapshot, Some(request_id)).is_err() {
                return Ok(None);
            }
            task.wait().await;
            slot = self.runtimes.lock().await.get(run_id).cloned();
        }
        if let Some(RuntimeSlot::Running(engine)) = slot {
            engine.wait_started().await;
            Ok(Some(engine))
        } else {
            Ok(None)
        }
    }

    pub(super) async fn release_answer_uploads(
        &self,
        run_id: &RunId,
        from: Option<&openengine_cluster_protocol::RunResumeFrom>,
    ) {
        if let Some(openengine_cluster_protocol::RunResumeFrom::Answer {
            output, request_id, ..
        }) = from
            && output.as_object().is_some_and(|fields| {
                fields.values().any(|value| {
                    value.get("kind").and_then(serde_json::Value::as_str) == Some("staged")
                })
            })
            && let Some(schema) = crate::v2_run_ledger::inbox::answer_schema(
                self.ledger.as_ref(),
                run_id,
                request_id.as_ref(),
            )
            .await
        {
            self.allocator.release_answer_uploads(&schema, output).await;
        }
    }

    async fn resume_with_files(
        &self,
        params: RunResumeParams,
        input_claim: &mut Option<crate::native_v2_files::inputs::FileInputClaim>,
    ) -> Result<RunResumeResult, NativeV2PlatformError> {
        let RunResumeParams {
            discard_workspace_changes,
            runtime,
            from,
            run_id,
            successor_run_id,
            part_id,
            answer_vector_id: _,
            connections,
            connection_resolver,
            github_token,
            git_credentials,
            commit_identity,
            commit_co_author,
        } = params;
        if part_id != run_id {
            return Err(NativeV2PlatformError::InvalidRequest(
                "partId does not match the physical resume source".into(),
            ));
        }
        if matches!(
            from,
            Some(
                openengine_cluster_protocol::RunResumeFrom::Answer { .. }
                    | openengine_cluster_protocol::RunResumeFrom::Expiry { .. }
            )
        ) && !self.allocator.supports_request_ask()
        {
            return Err(NativeV2PlatformError::InvalidRequest(
                "host does not enable openengine.request-ask/v1".to_owned(),
            ));
        }
        // Refuse a live source before taking its control turn: cancellation must not wait for
        // a resume's ledger reads. Recheck eligibility once ownership is serialized with force.
        self.recoverable_resume_source(&run_id).await?;
        let _control = self.lock_run_control(&run_id).await;
        let source = self.recoverable_resume_source(&run_id).await?;
        let mut request_resolution =
            self.resolve_file_request(&source, from.as_ref(), &successor_run_id)?;
        let expired = matches!(
            request_resolution,
            Some(openengine_cluster_protocol::RequestResolution::Expiry { .. })
        );
        self.check_suspended_selection(&source, from.as_ref(), request_resolution.is_some())
            .await?;
        let (submission_key, submission_digest) =
            retained_submission_identity(&run_id, &successor_run_id)?;
        let admitted = self
            .admit_resume_runtime(&source.admitted, runtime, submission_key.clone())
            .await?;
        let secrets = resume_secret_envelope(ResumeSecretRequest {
            admitted: &admitted,
            successor_run_id: &successor_run_id,
            connections,
            connection_resolver,
            github_token,
            git_credentials,
            commit_identity,
            commit_co_author,
        })?;
        if discard_workspace_changes == Some(true)
            && source.snapshot.phase == crate::v2_run_ledger::RunPhase::Suspended
            && !matches!(
                from,
                Some(
                    openengine_cluster_protocol::RunResumeFrom::Restart {}
                        | openengine_cluster_protocol::RunResumeFrom::Checkpoint { .. }
                )
            )
        {
            return Err(NativeV2PlatformError::InvalidRequest(
                "file discard requires a checkpoint or root selection".into(),
            ));
        }
        // Reconcile before claiming/moving the workspace or creating a successor. A hard exit
        // may leave acknowledged ledger receipts newer than the last workspace boundary.
        if let Some(state) = source.snapshot.delivery_checkpoint()? {
            self.allocator
                .retain_delivery_state(&run_id, &state)
                .await?;
        }
        if let Some(resolution) = &mut request_resolution {
            *input_claim = self
                .accept_request_files(&source, &successor_run_id, resolution)
                .await?;
            crate::native_v2_request::validate_resolution(
                &source.snapshot,
                &successor_run_id,
                resolution,
            )
            .map_err(NativeV2PlatformError::InvalidRequest)?;
        }
        let rewinding = matches!(
            from,
            Some(
                openengine_cluster_protocol::RunResumeFrom::Restart {}
                    | openengine_cluster_protocol::RunResumeFrom::Checkpoint { .. }
            )
        );
        let history_through = self
            .recovery_history_through(&source, from.as_ref(), rewinding)
            .await?;
        let controller_claim = self.allocator.claim_controller(&successor_run_id).await?;
        let stored = self
            .create_resume_successor(CreateRun {
                run_id: successor_run_id.clone(),
                submission_key,
                submission_digest,
                admitted: admitted.clone(),
            })
            .await?;
        self.start_preparation(PreparationStart {
            stored,
            secrets,
            controller_claim,
            resume: Some(ResumePreparation {
                restore_workspace: discard_workspace_changes.unwrap_or(false),
                history_through,
                source_run_id: run_id.clone(),
                request_resolution,
                selection: if source.snapshot.phase == crate::v2_run_ledger::RunPhase::Suspended
                    && !rewinding
                {
                    crate::native_v2_supervisor::checkpoints::CheckpointRestoreSelection::Continue
                } else {
                    crate::native_v2_supervisor::checkpoints::restore_selection(from.as_ref())
                },
            }),
        })
        .await?;
        if expired {
            return Err(NativeV2PlatformError::InvalidRequest(format!(
                "request expired; successor {}",
                successor_run_id.as_str()
            )));
        }
        Ok(RunResumeResult {
            current_part_id: successor_run_id.clone(),
            run_id: successor_run_id,
            resumed_from: run_id,
        })
    }

    async fn recovery_history_through(
        &self,
        source: &StoredRun,
        from: Option<&openengine_cluster_protocol::RunResumeFrom>,
        rewinding: bool,
    ) -> Result<Option<openengine_cluster_protocol::Cursor>, NativeV2PlatformError> {
        let history_through = if source.snapshot.phase == crate::v2_run_ledger::RunPhase::Suspended
            && !rewinding
        {
            None
        } else {
            let family = self.run_lineage(&source.snapshot.run_id).await?;
            let through = match from {
                Some(openengine_cluster_protocol::RunResumeFrom::Checkpoint { checkpoint_id }) => {
                    self.allocator
                        .checkpoint_history_through(&source.snapshot.run_id, checkpoint_id)
                        .await
                        .map_err(history_boundary_refusal)?
                }
                _ => crate::native_v2_observability::lineage::part_cursor(
                    family.root(),
                    &crate::v2_run_ledger::initial_cursor(),
                ),
            };
            let timeline = self
                .observability
                .history_timeline(&family, UnrecordedCut::Refuse)
                .await
                .map_err(|_| RunLedgerError::Corrupt)?;
            timeline
                .position(family.root(), Some(through.clone()))
                .ok_or(RunLedgerError::InvalidCursor)?;
            Some(through)
        };
        Ok(history_through)
    }

    async fn check_suspended_selection(
        &self,
        source: &StoredRun,
        from: Option<&openengine_cluster_protocol::RunResumeFrom>,
        answered: bool,
    ) -> Result<(), NativeV2PlatformError> {
        if let Some(suspension) = &source.snapshot.suspension {
            // A settled attempt must release its owner before the successor can claim storage.
            self.wait_runtime_settled(&source.snapshot.run_id).await;
            self.runtimes.lock().await.remove(&source.snapshot.run_id);
            if matches!(
                from,
                Some(
                    openengine_cluster_protocol::RunResumeFrom::Restart {}
                        | openengine_cluster_protocol::RunResumeFrom::Checkpoint { .. }
                )
            ) {
                return Ok(());
            }
            if from.is_some() && !answered {
                return Err(NativeV2PlatformError::InvalidRequest(
                    "suspended runs accept default resume, restart or a checkpoint selection"
                        .to_owned(),
                ));
            }
            if !answered
                && let Some(due) = suspension.due_at()
                && (self
                    .allocator
                    .suspension_policy()
                    .unwrap_or_default()
                    .wall_clock)()
                    < due
            {
                return Err(NativeV2PlatformError::InvalidRequest(format!(
                    "wait is due at {}",
                    due.get()
                )));
            }
        }
        Ok(())
    }

    pub(crate) async fn try_live_answer(
        &self,
        params: &RunResumeParams,
    ) -> Result<Option<RunResumeResult>, NativeV2PlatformError> {
        let Some((selection, id)) = params
            .from
            .as_ref()
            .and_then(|from| from.request_id().map(|id| (from, id)))
        else {
            return Ok(None);
        };
        let Some(engine) = self.answer_engine(&params.run_id, id).await? else {
            return Ok(None);
        };
        let turn = engine.branch_answer_turn().await;
        let source = self
            .ledger
            .get(&params.run_id)
            .await?
            .ok_or(RunLedgerError::RunNotFound)?;
        if source.snapshot.phase != crate::v2_run_ledger::RunPhase::Running {
            return Ok(None);
        }
        let controller = self.clone();
        let selection = selection.clone();
        let answer_vector_id = params.answer_vector_id.clone();
        let invalid_configuration = params.has_successor_configuration();
        // A client disconnect cannot abandon an in-progress pin or ledger transaction.
        tokio::spawn(async move {
            let result = if invalid_configuration {
                Err(NativeV2PlatformError::InvalidRequest(
                    "a live answer cannot replace runtime or credentials".into(),
                ))
            } else {
                controller
                    .settle_live_answer(&engine, &source, (&selection, answer_vector_id))
                    .await
            };
            drop(turn);
            if !matches!(result, Ok(None)) {
                controller
                    .release_answer_uploads(&source.snapshot.run_id, Some(&selection))
                    .await;
            }
            result
        })
        .await
        .map_err(|_| NativeV2PlatformError::InvalidRequest("live answer task interrupted".into()))?
    }

    async fn settle_live_answer(
        &self,
        engine: &PortableRunEngine,
        source: &StoredRun,
        (selection, answer_vector_id): (
            &openengine_cluster_protocol::RunResumeFrom,
            Option<openengine_cluster_protocol::VectorId>,
        ),
    ) -> Result<Option<RunResumeResult>, NativeV2PlatformError> {
        let run_id = &source.snapshot.run_id;
        let hold = crate::native_v2_request::selected(&source.snapshot, selection.request_id())
            .map_err(NativeV2PlatformError::InvalidRequest)?;
        let mut resolution =
            crate::native_v2_request::resolve(hold, Some(selection), self.inbox_time()?)
                .map_err(NativeV2PlatformError::InvalidRequest)?
                .with_answer_vector_id(answer_vector_id);
        crate::native_v2_request::validate_resolution(&source.snapshot, run_id, &resolution)
            .map_err(NativeV2PlatformError::InvalidRequest)?;
        if let Some(id) = resolution.answer_vector_id() {
            super::wake_answers::ensure_answer_vector_id_available(
                self.ledger.as_ref(),
                run_id,
                id,
            )
            .await?;
        }
        let has_files = matches!((hold, &resolution),
            (openengine_cluster_protocol::RunSuspension::Request { request, .. },
             openengine_cluster_protocol::RequestResolution::Answer { answer, .. })
             if crate::native_v2_files::inputs::has_file_inputs(&request.output, &answer.output));
        if has_files {
            self.commit_live_file_answer(engine, source, &mut resolution)
                .await?;
        } else {
            engine
                .answer_branch(&source.snapshot, &resolution)
                .await
                .map_err(NativeV2PlatformError::InvalidRequest)?;
        }
        if matches!(
            resolution,
            openengine_cluster_protocol::RequestResolution::Expiry { .. }
        ) {
            return Err(NativeV2PlatformError::InvalidRequest(
                "request expired".into(),
            ));
        }
        Ok(Some(RunResumeResult {
            run_id: run_id.clone(),
            current_part_id: run_id.clone(),
            resumed_from: run_id.clone(),
        }))
    }

    async fn commit_live_file_answer(
        &self,
        engine: &PortableRunEngine,
        source: &StoredRun,
        resolution: &mut openengine_cluster_protocol::RequestResolution,
    ) -> Result<(), NativeV2PlatformError> {
        let run_id = &source.snapshot.run_id;
        // Rejected admissions have permanent tombstones. A retry can freeze new bytes.
        let admission_id = RunId::new(format!("answer-{}", uuid::Uuid::now_v7()));
        let claim = self
            .accept_request_files(source, &admission_id, resolution)
            .await?;
        let result = async {
            crate::native_v2_request::validate_resolution(&source.snapshot, run_id, resolution)?;
            let roots = self.allocator.materialize_answer_files(run_id).await?;
            engine.answer_branch(&source.snapshot, resolution).await?;
            engine.replace_file_inputs(roots);
            Ok::<_, String>(())
        }
        .await;
        if result.is_err()
            && let Some(claim) = claim
        {
            self.allocator.release_live_answer(run_id, &claim).await;
        }
        result.map_err(NativeV2PlatformError::InvalidRequest)
    }

    fn resolve_file_request(
        &self,
        source: &StoredRun,
        from: Option<&openengine_cluster_protocol::RunResumeFrom>,
        successor_run_id: &RunId,
    ) -> Result<Option<openengine_cluster_protocol::RequestResolution>, NativeV2PlatformError> {
        if matches!(
            from,
            Some(
                openengine_cluster_protocol::RunResumeFrom::Restart {}
                    | openengine_cluster_protocol::RunResumeFrom::Checkpoint { .. }
            )
        ) {
            return Ok(None);
        }
        let request_resolution = if let Some(suspension) = &source.snapshot.suspension {
            if matches!(
                suspension,
                openengine_cluster_protocol::RunSuspension::Request { .. }
            ) || matches!(
                from,
                Some(
                    openengine_cluster_protocol::RunResumeFrom::Answer { .. }
                        | openengine_cluster_protocol::RunResumeFrom::Expiry { .. }
                )
            ) {
                Some(
                    crate::native_v2_request::resolve(
                        crate::native_v2_request::selected(
                            &source.snapshot,
                            from.and_then(|f| f.request_id()),
                        )
                        .map_err(NativeV2PlatformError::InvalidRequest)?,
                        from,
                        (self
                            .allocator
                            .suspension_policy()
                            .unwrap_or_default()
                            .wall_clock)(),
                    )
                    .map_err(|message| {
                        NativeV2PlatformError::InvalidRequest(
                            message.replace("RUN_ID", source.snapshot.run_id.as_str()),
                        )
                    })?,
                )
            } else {
                None
            }
        } else if matches!(
            from,
            Some(
                openengine_cluster_protocol::RunResumeFrom::Answer { .. }
                    | openengine_cluster_protocol::RunResumeFrom::Expiry { .. }
            )
        ) {
            return Err(NativeV2PlatformError::InvalidRequest(
                "answer requires a suspended run".to_owned(),
            ));
        } else {
            None
        };
        if let Some(resolution) = &request_resolution {
            crate::native_v2_request::validate_resolution(
                &source.snapshot,
                successor_run_id,
                resolution,
            )
            .map_err(NativeV2PlatformError::InvalidRequest)?;
        }
        Ok(request_resolution)
    }

    async fn accept_request_files(
        &self,
        source: &StoredRun,
        successor_run_id: &RunId,
        resolution: &mut openengine_cluster_protocol::RequestResolution,
    ) -> Result<Option<crate::native_v2_files::inputs::FileInputClaim>, NativeV2PlatformError> {
        let (submission_key, _) =
            retained_submission_identity(&source.snapshot.run_id, successor_run_id)?;
        if let openengine_cluster_protocol::RequestResolution::Answer {
            answer, request_id, ..
        } = resolution
        {
            let openengine_cluster_protocol::RunSuspension::Request { request, .. } =
                crate::native_v2_request::selected(&source.snapshot, request_id.as_ref())
                    .map_err(NativeV2PlatformError::InvalidRequest)?
            else {
                return Err(NativeV2PlatformError::InvalidRequest(
                    "run has no request".into(),
                ));
            };
            let frozen = self
                .allocator
                .accept_answer_files(crate::native_v2_files::inputs::InputAdmission {
                    run_id: successor_run_id,
                    owner: &source.snapshot.run_id,
                    key: &submission_key,
                    schema: &request.output,
                    value: &answer.output,
                    local_root: None,
                })
                .await
                .map_err(NativeV2PlatformError::InvalidRequest)?;
            answer.output = frozen.value;
            return Ok(frozen.claim);
        }
        Ok(None)
    }

    pub(super) async fn recoverable_resume_source(
        &self,
        run_id: &RunId,
    ) -> Result<StoredRun, NativeV2PlatformError> {
        let source = self
            .ledger
            .get(run_id)
            .await?
            .ok_or(RunLedgerError::RunNotFound)?;
        let failed = matches!(
            source.snapshot.terminal,
            Some(TerminalResult::Failed { .. })
        );
        let recovery = self.allocator.workspace_recovery(run_id).await;
        if let Some(successor) = &recovery.successor_run_id {
            self.ensure_current_part(Some(run_id)).await?;
            return Err(NativeV2PlatformError::InvalidRequest(format!(
                "retained workspace was already claimed by {}",
                successor.as_str()
            )));
        }
        if (failed && source.snapshot.suspension.is_some())
            || !(failed || source.snapshot.phase == crate::v2_run_ledger::RunPhase::Suspended)
            || !recovery.recoverable
        {
            return Err(CapsuleAllocationUnavailable::Runtime.into());
        }
        if self.hosted_workspace_checkpoint_opt_out.is_some()
            && !source.admitted.runtime.workspace_checkpoints
        {
            return Err(NativeV2PlatformError::InvalidRequest(
                "workspace recovery is unavailable because workspaceCheckpoints is false"
                    .to_owned(),
            ));
        }
        Ok(source)
    }

    async fn create_resume_successor(
        &self,
        request: CreateRun,
    ) -> Result<StoredRun, NativeV2PlatformError> {
        let created = self.ledger.create_or_get(request).await?;
        match created {
            CreateRunOutcome::Created(stored) => Ok(stored),
            CreateRunOutcome::Existing(_) => Err(RunLedgerError::RunIdConflict.into()),
        }
    }
}

/// A point without an exact history boundary cannot be continued from. The caller can act on
/// that refusal by restarting at the graph entry, so it is not reported as an internal failure.
fn history_boundary_refusal(
    error: crate::native_v2_supervisor::checkpoints::CheckpointError,
) -> NativeV2PlatformError {
    if error.lacks_history_boundary() {
        NativeV2PlatformError::InvalidRequest(error.0.to_string())
    } else {
        error.into()
    }
}
