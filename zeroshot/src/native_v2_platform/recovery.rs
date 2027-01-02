//! Retained-workspace recovery eligibility and successor preparation.

use super::*;
use crate::native_v2_observability::lineage::UnrecordedCut;

/// A task host durably accepts a pending question under its own authority and clock.
/// A repeated call for the same admitted command must return the original instant.
#[async_trait]
pub trait HostedLiveAnswerAdmission: Send + Sync {
    async fn accept(
        &self,
        pending: &openengine_cluster_protocol::RunSuspension,
    ) -> Result<openengine_cluster_protocol::UnixTimestampMillis, NativeV2PlatformError>;
}

struct LiveAnswer<'a> {
    selection: &'a openengine_cluster_protocol::RunResumeFrom,
    actor: Option<&'a openengine_cluster_protocol::VerifiedAnswerActor>,
    public_answer: Option<&'a openengine_cluster_protocol::RequestAnswer>,
    answer_vector_id: Option<openengine_cluster_protocol::VectorId>,
    admission: Option<&'a dyn HostedLiveAnswerAdmission>,
    admitted: &'a mut crate::native_v2_supervisor::AdmittedAnswers,
}

impl NativeV2PlatformController {
    pub async fn resume(
        &self,
        params: RunResumeParams,
    ) -> Result<RunResumeResult, NativeV2PlatformError> {
        self.resume_selected(params, false).await
    }

    pub(crate) async fn resume_public(
        &self,
        params: RunResumeParams,
    ) -> Result<RunResumeResult, NativeV2PlatformError> {
        self.resume_selected(params, true).await
    }

    async fn resume_selected(
        &self,
        params: RunResumeParams,
        select_failed_checkpoint: bool,
    ) -> Result<RunResumeResult, NativeV2PlatformError> {
        if params.answer_vector_id.is_some()
            && !(params.is_live_answer()
                && matches!(
                    params.from,
                    Some(openengine_cluster_protocol::RunResumeFrom::Answer { .. })
                ))
        {
            return Err(NativeV2PlatformError::InvalidRequest(
                "answerVectorId requires a live answer".into(),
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
        let result = self
            .resume_successor(&params, select_failed_checkpoint)
            .await;
        if !matches!(
            result,
            Err(NativeV2PlatformError::StalePart(_) | NativeV2PlatformError::Busy)
        ) {
            self.release_answer_uploads(&params.run_id, params.from.as_ref())
                .await;
        }
        result
    }

    async fn resume_successor(
        &self,
        params: &RunResumeParams,
        select_failed_checkpoint: bool,
    ) -> Result<RunResumeResult, NativeV2PlatformError> {
        let _turn = self.submission_turn.lock().await;
        if let Some(receipt) = self.replay_committed_answer(params, false).await? {
            return Ok(receipt);
        }
        self.require_capacity().await?;
        self.resume_in_turn(params, select_failed_checkpoint).await
    }

    /// The caller has resolved replays and reserved capacity under the submission turn.
    pub(super) async fn resume_in_turn(
        &self,
        params: &RunResumeParams,
        select_failed_checkpoint: bool,
    ) -> Result<RunResumeResult, NativeV2PlatformError> {
        let mut input_claim = None;
        let result = self
            .resume_with_files(params.clone(), &mut input_claim, select_failed_checkpoint)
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

    fn validate_resume_source(
        &self,
        params: &RunResumeParams,
    ) -> Result<(), NativeV2PlatformError> {
        if params.part_id != params.run_id {
            return Err(NativeV2PlatformError::InvalidRequest(
                "Recovery source no longer matches the observed run state".into(),
            ));
        }
        if matches!(
            params.from,
            Some(
                openengine_cluster_protocol::RunResumeFrom::Answer { .. }
                    | openengine_cluster_protocol::RunResumeFrom::Expiry { .. }
            )
        ) && !self.allocator.supports_request_ask()
        {
            return Err(NativeV2PlatformError::InvalidRequest(
                "host does not enable openengine.request-ask/v1".into(),
            ));
        }
        Ok(())
    }

    fn validate_resume_policy(&self, admitted: &AdmittedRun) -> Result<(), NativeV2PlatformError> {
        if let Some(policy) = &self.target_policy {
            if admitted.workspace.is_some()
                && !policy.offers(crate::native_v2_cli::OptionalCapability::RunWorkspaces)
            {
                return Err(NativeV2PlatformError::InvalidRequest(
                    "target workspaces are disabled".into(),
                ));
            }
            policy
                .validate_runtime(&admitted.runtime, false)
                .map_err(|error| NativeV2PlatformError::InvalidRequest(error.to_string()))?;
        }
        Ok(())
    }

    async fn resume_with_files(
        &self,
        params: RunResumeParams,
        input_claim: &mut Option<crate::native_v2_files::inputs::FileInputClaim>,
        select_failed_checkpoint: bool,
    ) -> Result<RunResumeResult, NativeV2PlatformError> {
        self.validate_resume_source(&params)?;
        let RunResumeParams {
            if_revision,
            public_answer,
            answer_actor,
            discard_workspace_changes,
            runtime,
            mut from,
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
        let _ = part_id;
        // Refuse a live source before taking its control turn: cancellation must not wait for
        // a resume's ledger reads. Recheck eligibility once ownership is serialized with force.
        self.recoverable_resume_source(&run_id).await?;
        let _control = self.lock_run_control(&run_id).await;
        let source = self.recoverable_resume_source(&run_id).await?;
        let family = self.run_lineage(&run_id).await?;
        check_resume_revision(
            if_revision.as_ref(),
            family.root(),
            &run_id,
            &source.snapshot.cursor,
        )?;
        if default_failed_checkpoint(&source, select_failed_checkpoint, from.as_ref()) {
            from = Some(self.newest_surviving_checkpoint(&family).await?);
        }
        let mut request_resolution = self
            .resolve_file_request(
                &source,
                (from.as_ref(), public_answer.as_ref(), answer_actor.as_ref()),
                &successor_run_id,
            )
            .map_err(|error| resume_request_error(error, family.root()))?;
        let expired = matches!(
            request_resolution,
            Some(openengine_cluster_protocol::RequestResolution::Expiry { .. })
        );
        self.check_suspended_selection(
            &source,
            from.as_ref(),
            self.registered.is_wake(&successor_run_id) || request_resolution.is_some(),
        )
        .await?;
        let (submission_key, submission_digest) =
            retained_submission_identity(&run_id, &successor_run_id)?;
        let mut admitted = self
            .admit_resume_runtime(&source.admitted, runtime, submission_key.clone())
            .await?;
        admitted.public_run_id = Some(
            source
                .admitted
                .public_run_id
                .clone()
                .unwrap_or_else(|| family.root().clone()),
        );
        admitted.original_input = source.admitted.original_input.clone();
        self.validate_resume_policy(&admitted)?;
        self.allocator
            .preflight_resume_mcp(&successor_run_id, &admitted)
            .map_err(NativeV2PlatformError::InvalidRequest)?;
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
        check_workspace_discard(&source.snapshot, from.as_ref(), discard_workspace_changes)?;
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
            return Err(NativeV2PlatformError::InvalidRequest(
                "request expired; inspect the named request".into(),
            ));
        }
        Ok(RunResumeResult {
            current_part_id: successor_run_id.clone(),
            run_id: successor_run_id,
            resumed_from: run_id,
        })
    }

    /// Resolve the public default while the failed source and its control turn are held.
    /// The selected boundary is revalidated before any successor is admitted.
    async fn newest_surviving_checkpoint(
        &self,
        family: &crate::native_v2_observability::lineage::RunLineage,
    ) -> Result<openengine_cluster_protocol::RunResumeFrom, NativeV2PlatformError> {
        let timeline = self
            .observability
            .history_timeline(family, UnrecordedCut::Refuse)
            .await
            .map_err(|_| RunLedgerError::Corrupt)?;
        let mut after = None;
        let mut previous_sequence = None;
        let mut latest: Option<openengine_cluster_protocol::RunCheckpoint> = None;
        loop {
            let page = self
                .allocator
                .surviving_checkpoints(
                    &timeline,
                    openengine_cluster_protocol::RunCheckpointsParams {
                        run_id: family.root().clone(),
                        part_id: None,
                        after,
                        limit: Some(openengine_cluster_protocol::MAX_CHECKPOINT_PAGE_SIZE),
                    },
                )
                .await?;
            if page.next_after.is_some()
                && page.checkpoints.last().map(|item| &item.checkpoint_id)
                    != page.next_after.as_ref()
            {
                return Err(RunLedgerError::Corrupt.into());
            }
            for checkpoint in page.checkpoints {
                if previous_sequence.is_some_and(|prior| checkpoint.sequence <= prior) {
                    return Err(RunLedgerError::Corrupt.into());
                }
                previous_sequence = Some(checkpoint.sequence);
                let through = self
                    .allocator
                    .checkpoint_history_through(family.current(), &checkpoint.checkpoint_id)
                    .await;
                if through
                    .as_ref()
                    .is_ok_and(|position| timeline.stored_position(position).is_some())
                {
                    latest = Some(checkpoint);
                }
            }
            after = page.next_after;
            if after.is_none() {
                break;
            }
        }
        let checkpoint = latest.ok_or_else(|| NativeV2PlatformError::InvalidRequest(format!(
            "run has no eligible surviving entry checkpoints; to restart at the original graph entry and keep the current files, run `zeroshot resume {} --restart`", family.root().as_str()
        )))?;
        Ok(openengine_cluster_protocol::RunResumeFrom::Checkpoint {
            checkpoint_id: checkpoint.checkpoint_id,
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
                .stored_position(&through)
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

    /// The OS-authenticated local bridge supplies a directory, never a public answer field.
    pub(crate) async fn normalize_local_answer(
        &self,
        params: &mut RunResumeParams,
        root: &std::path::Path,
    ) -> Result<(), NativeV2PlatformError> {
        let Some(openengine_cluster_protocol::RunResumeFrom::Answer {
            request_id: Some(id),
            ..
        }) = &params.from
        else {
            return Ok(());
        };
        let family = self.run_lineage(&params.run_id).await?;
        let detail = crate::native_v2_observability::lineage::vectors::retained_request::<
            NativeV2PlatformError,
            _,
        >(&family, id, self.inbox_time()?, |_| Ok(self.ledger.clone()))
        .await?;
        if detail.state == openengine_cluster_protocol::RequestState::Answered {
            return Ok(());
        }
        if let Some(openengine_cluster_protocol::RunResumeFrom::Answer {
            signals, output, ..
        }) = &mut params.from
        {
            params.public_answer = Some(openengine_cluster_protocol::RequestAnswer {
                signals: signals.clone(),
                output: output.clone(),
            });
            crate::native_v2_files::inputs::visit(
                &detail.request.output,
                output,
                "",
                &mut |_, value| {
                    if let Some(path) = value.as_str() {
                        *value = serde_json::Value::String(
                            root.join(path)
                                .to_str()
                                .ok_or("invalid local path")?
                                .to_owned(),
                        );
                    }
                    Ok(())
                },
            )
            .map_err(NativeV2PlatformError::InvalidRequest)?;
        }
        Ok(())
    }

    pub(crate) async fn try_live_answer(
        &self,
        params: &RunResumeParams,
    ) -> Result<Option<RunResumeResult>, NativeV2PlatformError> {
        self.try_live_answer_with(params, None).await
    }

    /// Deliver an already authenticated host command to this capsule's exact task.
    pub async fn apply_hosted_live_answer(
        &self,
        params: &RunResumeParams,
        admission: Arc<dyn HostedLiveAnswerAdmission>,
    ) -> Result<RunResumeResult, NativeV2PlatformError> {
        if !params.is_live_answer()
            || params.run_id != params.part_id
            || params.if_revision.is_some()
        {
            return Err(NativeV2PlatformError::InvalidRequest(
                "expected an exact-task live answer".into(),
            ));
        }
        self.try_live_answer_with(params, Some(admission))
            .await?
            .ok_or(NativeV2PlatformError::NeedsContinuation)
    }

    async fn try_live_answer_with(
        &self,
        params: &RunResumeParams,
        admission: Option<Arc<dyn HostedLiveAnswerAdmission>>,
    ) -> Result<Option<RunResumeResult>, NativeV2PlatformError> {
        let Some((selection, id)) = params
            .from
            .as_ref()
            .and_then(|from| from.request_id().map(|id| (from, id)))
        else {
            return Ok(None);
        };
        let Some(engine) = self.answer_engine(&params.run_id, id).await? else {
            return match self
                .replay_committed_answer(params, admission.is_some())
                .await
            {
                Err(NativeV2PlatformError::Ledger(RunLedgerError::VectorNotFound)) => Ok(None),
                result => result,
            };
        };
        let mut turn = engine.branch_answer_turn().await;
        if let Some(receipt) = self
            .replay_committed_answer(params, admission.is_some())
            .await?
        {
            return Ok(Some(receipt));
        }
        let source = self
            .ledger
            .get(&params.run_id)
            .await?
            .ok_or(RunLedgerError::RunNotFound)?;
        if source.snapshot.phase != crate::v2_run_ledger::RunPhase::Running {
            return Ok(None);
        }
        if params.if_revision.is_some() {
            let family = self.run_lineage(&params.run_id).await?;
            check_resume_revision(
                params.if_revision.as_ref(),
                family.root(),
                &params.run_id,
                &source.snapshot.cursor,
            )?;
        }
        let controller = self.clone();
        let selection = selection.clone();
        let answer_actor = params.answer_actor.clone();
        let public_answer = params.public_answer.clone();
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
                    .settle_live_answer(
                        &engine,
                        &source,
                        LiveAnswer {
                            admitted: &mut turn,
                            selection: &selection,
                            actor: answer_actor.as_ref(),
                            public_answer: public_answer.as_ref(),
                            answer_vector_id,
                            admission: admission.as_deref(),
                        },
                    )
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

    async fn replay_committed_answer(
        &self,
        params: &RunResumeParams,
        exact_task: bool,
    ) -> Result<Option<RunResumeResult>, NativeV2PlatformError> {
        let Some(
            from @ openengine_cluster_protocol::RunResumeFrom::Answer {
                request_id: Some(id),
                ..
            },
        ) = params.from.as_ref()
        else {
            return Ok(None);
        };
        let (detail, root, current) = if exact_task {
            let detail = self.hosted_request_detail(&params.run_id, id).await?;
            (detail, params.run_id.clone(), params.run_id.clone())
        } else {
            let family = self.run_lineage(&params.run_id).await?;
            let detail =
                crate::native_v2_observability::lineage::vectors::retained_request::<
                    NativeV2PlatformError,
                    _,
                >(&family, id, self.inbox_time()?, |_| Ok(self.ledger.clone()))
                .await?;
            (detail, family.root().clone(), family.current().clone())
        };
        let original = params.public_answer.as_ref().map(|answer| {
            openengine_cluster_protocol::RunResumeFrom::Answer {
                request_id: Some(id.clone()),
                signals: answer.signals.clone(),
                output: answer.output.clone(),
            }
        });
        if !crate::native_v2_request::replay_answer_as(
            &detail,
            original.as_ref().unwrap_or(from),
            params.answer_actor.as_ref(),
        )
        .map_err(NativeV2PlatformError::InvalidRequest)?
        {
            return Ok(None);
        }
        Ok(Some(RunResumeResult {
            run_id: root,
            current_part_id: current.clone(),
            resumed_from: current,
        }))
    }

    async fn settle_live_answer(
        &self,
        engine: &PortableRunEngine,
        source: &StoredRun,
        answer: LiveAnswer<'_>,
    ) -> Result<Option<RunResumeResult>, NativeV2PlatformError> {
        let LiveAnswer {
            selection,
            actor,
            public_answer,
            answer_vector_id,
            admission,
            admitted,
        } = answer;
        let run_id = &source.snapshot.run_id;
        let hold = crate::native_v2_request::selected(&source.snapshot, selection.request_id())
            .map_err(NativeV2PlatformError::InvalidRequest)?;
        if let Some(id) = &answer_vector_id {
            super::wake_answers::ensure_answer_vector_id_available(
                self.ledger.as_ref(),
                run_id,
                id,
            )
            .await?;
        }
        let accepted_at = match admission {
            Some(host) => host.accept(hold).await?,
            None => self.inbox_time()?,
        };
        let mut resolution = crate::native_v2_request::resolve_attested(
            hold,
            Some(selection),
            accepted_at,
            (public_answer, actor),
        )
        .map_err(NativeV2PlatformError::InvalidRequest)?
        .with_answer_vector_id(answer_vector_id);
        crate::native_v2_request::validate_resolution(&source.snapshot, run_id, &resolution)
            .map_err(NativeV2PlatformError::InvalidRequest)?;
        if let Some(id) = selection.request_id() {
            if admission.is_some()
                && matches!(
                    &resolution,
                    openengine_cluster_protocol::RequestResolution::Answer { .. }
                )
            {
                // Acceptance is durable at the host before the local ledger or file store.
                admitted.insert(id.clone());
            } else if admitted.contains(id) {
                return Err(NativeV2PlatformError::InvalidRequest(
                    "request already settled".into(),
                ));
            }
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
        if let Some(id) = selection.request_id() {
            admitted.remove(id);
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
        (from, public_answer, actor): (
            Option<&openengine_cluster_protocol::RunResumeFrom>,
            Option<&openengine_cluster_protocol::RequestAnswer>,
            Option<&openengine_cluster_protocol::VerifiedAnswerActor>,
        ),
        successor_run_id: &RunId,
    ) -> Result<Option<openengine_cluster_protocol::RequestResolution>, NativeV2PlatformError> {
        if self.registered.is_wake(successor_run_id) {
            return Ok(None);
        }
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
                    crate::native_v2_request::resolve_attested(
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
                        (public_answer, actor),
                    )
                    .map_err(NativeV2PlatformError::InvalidRequest)?,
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

    pub(super) async fn accept_request_files(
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

fn check_resume_revision(
    observed: Option<&openengine_cluster_protocol::Cursor>,
    root: &RunId,
    run_id: &RunId,
    cursor: &openengine_cluster_protocol::Cursor,
) -> Result<(), NativeV2PlatformError> {
    if let Some(observed) = observed {
        if observed != &crate::native_v2_observability::lineage::run_position(root, run_id, cursor)
        {
            return Err(NativeV2PlatformError::StalePart(run_id.clone()));
        }
    }
    Ok(())
}

fn check_workspace_discard(
    source: &crate::v2_run_ledger::RunSnapshot,
    from: Option<&openengine_cluster_protocol::RunResumeFrom>,
    discard_workspace_changes: Option<bool>,
) -> Result<(), NativeV2PlatformError> {
    if discard_workspace_changes == Some(true)
        && source.phase == crate::v2_run_ledger::RunPhase::Suspended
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
    Ok(())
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

fn resume_request_error(error: NativeV2PlatformError, root: &RunId) -> NativeV2PlatformError {
    match error {
        NativeV2PlatformError::InvalidRequest(message) => {
            let prefix = "request suspension requires zeroshot answer RUN_ID ";
            NativeV2PlatformError::InvalidRequest(match message.strip_prefix(prefix) {
                Some(hint) => format!(
                    "request suspension requires zeroshot answer {} {hint}",
                    root.as_str()
                ),
                None => message,
            })
        }
        other => other,
    }
}

fn default_failed_checkpoint(
    source: &StoredRun,
    requested: bool,
    from: Option<&openengine_cluster_protocol::RunResumeFrom>,
) -> bool {
    requested
        && from.is_none()
        && matches!(
            source.snapshot.terminal,
            Some(TerminalResult::Failed { .. })
        )
}
