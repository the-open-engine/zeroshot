use super::*;
use crate::native_v2_observability::lineage::UnrecordedCut;

mod lineage;

impl NativeV2PlatformController {
    /// Private single-ledger controller reads. Public target routes use verified run lineage.
    pub(crate) async fn watch_private(
        &self,
        params: RunWatchParams,
    ) -> Result<(RunWatchResult, RunWatchEventStream), BackendError> {
        let (result, source) = self
            .observability
            .watch_part(params, None, None)
            .await
            .map_err(|error| platform_backend_error(error.into()))?;
        Ok((result, RunSubscriptionStream::new(WatchSource(source))))
    }

    pub(crate) async fn logs_private(
        &self,
        params: RunLogsParams,
    ) -> Result<(RunLogsResult, RunLogEventStream), BackendError> {
        let (result, source) = self
            .observability
            .logs_part(params, None)
            .await
            .map_err(|error| platform_backend_error(error.into()))?;
        Ok((result, RunSubscriptionStream::new(LogsSource(source))))
    }

    pub(crate) async fn attach_private(
        &self,
        params: RunAttachParams,
    ) -> Result<(RunAttachResult, RunAttachEventStream), BackendError> {
        let run_id = params.run_id.clone();
        let (result, source) = self.attach(params).await.map_err(platform_backend_error)?;
        Ok((
            result,
            RunSubscriptionStream::new(AttachSource { source, run_id }),
        ))
    }

    // These operations are selected by the authenticated private target listener. They must not
    // resolve a task capability through public lineage or turn the original public ID into an alias.
    pub(crate) async fn list_private(&self) -> Result<RunListResult, BackendError> {
        let mut runs = Vec::new();
        for run in self
            .ledger
            .list()
            .await
            .map_err(|error| platform_backend_error(error.into()))?
        {
            let mut result = self
                .status(RunStatusParams::new(run.run_id))
                .await
                .map_err(platform_backend_error)?;
            result.steering = Default::default();
            runs.push(result);
        }
        Ok(RunListResult { runs })
    }

    pub(crate) async fn inbox_show_private(
        &self,
        params: openengine_cluster_protocol::InboxShowParams,
    ) -> Result<openengine_cluster_protocol::InboxShowResult, BackendError> {
        self.inbox_part(&params.run_id, None, params.request_id.as_ref())
            .await
            .map_err(platform_backend_error)
    }

    pub(crate) async fn inbox_list_private(
        &self,
        params: openengine_cluster_protocol::InboxListParams,
    ) -> Result<openengine_cluster_protocol::InboxListResult, BackendError> {
        let now = self.inbox_time().map_err(platform_backend_error)?;
        params.validate().map_err(|error| {
            platform_backend_error(NativeV2PlatformError::InvalidRequest(error.to_string()))
        })?;
        let mut runs = self
            .ledger
            .list()
            .await
            .map_err(|error| platform_backend_error(error.into()))?;
        runs.sort_by(|a, b| a.run_id.cmp(&b.run_id));
        let mut requests = Vec::new();
        for run in runs {
            if !crate::v2_run_ledger::inbox::includes_run(&params, &run.run_id) {
                continue;
            }
            let stored = self
                .ledger
                .get(&run.run_id)
                .await
                .map_err(|error| platform_backend_error(error.into()))?
                .ok_or_else(|| platform_backend_error(RunLedgerError::RunNotFound.into()))?;
            let rows =
                crate::v2_run_ledger::inbox::unsettled_entries(&stored.snapshot, &run.run_id, now)
                    .collect();
            if crate::v2_run_ledger::inbox::append_page(&mut requests, rows, &params) {
                break;
            }
        }
        crate::v2_run_ledger::inbox::page(requests, params)
            .map_err(|error| platform_backend_error(error.into()))
    }

    pub(crate) async fn resume_requirements_private(
        &self,
        params: openengine_cluster_protocol::RunResumeRequirementsParams,
    ) -> Result<openengine_cluster_protocol::RunResumeRequirementsResult, BackendError> {
        let source = self
            .recoverable_resume_source(&params.run_id)
            .await
            .map_err(platform_backend_error)?;
        let submission = crate::native_v2_runtime_config::replacement_submission(
            &source.admitted,
            params.runtime,
            source.submission_key,
        )
        .map_err(|error| platform_backend_error(error.into()))?;
        let connections = submission
            .connection_requirements()
            .into_iter()
            .map(|(key, fields)| (key, fields.into_iter().collect()))
            .collect();
        Ok(openengine_cluster_protocol::RunResumeRequirementsResult { connections })
    }

    pub(super) async fn admit_resume_runtime(
        &self,
        saved: &AdmittedRun,
        runtime: Option<openengine_cluster_protocol::RunResumeRuntime>,
        submission_key: openengine_cluster_protocol::IdempotencyKey,
    ) -> Result<AdmittedRun, NativeV2PlatformError> {
        let mut admitted = saved.clone();
        if let Some(runtime) = runtime {
            let submission = crate::native_v2_runtime_config::replacement_submission(
                &admitted,
                runtime,
                submission_key,
            )?;
            self.validate_harnesses(&submission.runtime)?;
            let mut admission = crate::native_v2_admission::NativeV2AdmissionContext::new(
                &self.harnesses,
                self.delivery_policy,
            );
            admission.checkpointless_requests = self.checkpointless_requests;
            admission.hosted_workspace_checkpoint_opt_out =
                self.hosted_workspace_checkpoint_opt_out;
            if let Some(catalog) = self.run_sizes.as_deref() {
                admission = admission.with_run_sizes(catalog);
            }
            admitted = NativeV2Admission
                .admit_with_context(submission, admission)
                .await?;
            crate::v2_run_ledger::validate_admitted_run(&admitted)?;
        }
        if let Some(catalog) = self.run_sizes.as_deref() {
            crate::native_v2_admission::resolve_runtime_size(&mut admitted.runtime, catalog)?;
        }
        self.validate_harnesses(&admitted.runtime)?;
        Ok(admitted)
    }
}

#[async_trait]
impl ClusterBackend for NativeV2PlatformController {
    async fn initialize(
        &self,
        _context: &ConnectionContext,
        _params: InitializeParams,
    ) -> Result<InitializeResult, BackendError> {
        let graph_profiles = GraphProfileSet::new(vec![GraphProfile::Full])
            .map_err(|_| BackendError::new(INTERNAL_ERROR_CODE, "invalid capability set"))?;
        Ok(InitializeResult::new(
            ServerCapabilities {
                graph_profiles,
                logs: true,
                agent_attach: true,
            },
            ClusterStatus::empty(),
        ))
    }

    async fn get(
        &self,
        _context: &ConnectionContext,
        _params: GetParams,
    ) -> Result<GetResult, BackendError> {
        Ok(GetResult::empty())
    }

    async fn run_submit(
        &self,
        _context: &ConnectionContext,
        params: RunSubmitParams,
    ) -> Result<RunSubmitResult, BackendError> {
        let receipt = self.submit(params).await.map_err(platform_backend_error)?;
        let family = self
            .run_lineage(&receipt.run_id)
            .await
            .map_err(platform_backend_error)?;
        Ok(RunSubmitResult {
            run_id: family.root().clone(),
            current_part_id: family.current().clone(),
        })
    }

    async fn run_list(
        &self,
        _context: &ConnectionContext,
        _params: RunListParams,
    ) -> Result<RunListResult, BackendError> {
        let families = self.run_families().await.map_err(platform_backend_error)?;
        let mut runs = Vec::with_capacity(families.len());
        for family in families {
            let mut result = self
                .projected_status(&family, None)
                .await
                .map_err(platform_backend_error)?;
            result.steering = Default::default();
            runs.push(result);
        }
        Ok(RunListResult { runs })
    }

    async fn run_status(
        &self,
        _context: &ConnectionContext,
        params: RunStatusParams,
    ) -> Result<RunStatusResult, BackendError> {
        if params.part_id.is_none()
            && let Some(failure) = self
                .cached_public_failure(&params.run_id)
                .await
                .map_err(platform_backend_error)?
        {
            return Ok(failure);
        }
        let (family, _) = self
            .read_target(&params.run_id, params.part_id.as_ref())
            .await?;
        self.projected_status(&family, None)
            .await
            .map_err(platform_backend_error)
    }

    async fn run_watch(
        &self,
        _context: &ConnectionContext,
        params: RunWatchParams,
    ) -> Result<(RunWatchResult, RunWatchEventStream), BackendError> {
        self.read_target(&params.run_id, params.part_id.as_ref())
            .await?;
        let (result, source) = self.watch(params).await.map_err(platform_backend_error)?;
        Ok((result, RunSubscriptionStream::new(WatchSource(source))))
    }

    async fn run_logs(
        &self,
        _context: &ConnectionContext,
        params: RunLogsParams,
    ) -> Result<(RunLogsResult, RunLogEventStream), BackendError> {
        self.read_target(&params.run_id, params.part_id.as_ref())
            .await?;
        let (result, source) = self.logs(params).await.map_err(platform_backend_error)?;
        Ok((result, RunSubscriptionStream::new(LogsSource(source))))
    }

    async fn run_attach(
        &self,
        _context: &ConnectionContext,
        params: RunAttachParams,
    ) -> Result<(RunAttachResult, RunAttachEventStream), BackendError> {
        let (family, part) = self
            .read_target(&params.run_id, params.part_id.as_ref())
            .await?;
        let (mut result, source) = self
            .attach(RunAttachParams {
                run_id: part,
                ..params
            })
            .await
            .map_err(platform_backend_error)?;
        result.run_id = family.root().clone();
        Ok((
            result,
            RunSubscriptionStream::new(AttachSource {
                source,
                run_id: family.root().clone(),
            }),
        ))
    }

    async fn run_force(
        &self,
        _context: &ConnectionContext,
        params: RunForceParams,
    ) -> Result<RunForceResult, BackendError> {
        let (family, run_id) = self
            .current_target(&params.run_id, params.part_id.as_ref())
            .await?;
        let mut result = self
            .force(RunForceParams {
                part_id: Some(run_id.clone()),
                run_id,
            })
            .await
            .map_err(platform_backend_error)?;
        result.run_id = family.root().clone();
        result.current_part_id = family.current().clone();
        family.project_recovery(family.current(), &mut result.workspace_recovery);
        self.aggregate_status(&family, &mut result.status, &mut result.at_cursor)
            .await
            .map_err(platform_backend_error)?;
        crate::native_v2_observability::lineage::scope_publications(
            family.root(),
            &mut result.status,
        );
        result
            .fit_published_steering()
            .map_err(|_| platform_backend_error(RunLedgerError::Corrupt.into()))?;
        Ok(result)
    }

    async fn run_steer(
        &self,
        _context: &ConnectionContext,
        params: openengine_cluster_protocol::RunSteerParams,
    ) -> Result<openengine_cluster_protocol::RunSteerResult, BackendError> {
        let (family, run_id) = self
            .current_target(&params.run_id, params.part_id.as_ref())
            .await?;
        let mut result = self
            .steer(openengine_cluster_protocol::RunSteerParams { run_id, ..params })
            .await
            .map_err(platform_backend_error)?;
        result.run_id = family.root().clone();
        Ok(result)
    }

    async fn run_suspend(
        &self,
        _context: &ConnectionContext,
        params: openengine_cluster_protocol::RunSuspendParams,
    ) -> Result<openengine_cluster_protocol::RunSuspendResult, BackendError> {
        let (family, run_id) = self
            .current_target(&params.run_id, params.part_id.as_ref())
            .await?;
        let result = self
            .suspend(RunStatusParams { run_id, ..params })
            .await
            .map_err(platform_backend_error)?;
        self.project_status_result(&family, result, true)
            .await
            .map_err(platform_backend_error)
    }

    async fn inbox_list(
        &self,
        _context: &ConnectionContext,
        params: openengine_cluster_protocol::InboxListParams,
    ) -> Result<openengine_cluster_protocol::InboxListResult, BackendError> {
        self.inbox_list(params)
            .await
            .map_err(platform_backend_error)
    }
    async fn inbox_show(
        &self,
        _context: &ConnectionContext,
        mut params: openengine_cluster_protocol::InboxShowParams,
    ) -> Result<openengine_cluster_protocol::InboxShowResult, BackendError> {
        if let Some(id) = params.request_id.as_ref() {
            let (family, _) = self
                .read_target(&params.run_id, params.part_id.as_ref())
                .await?;
            return crate::native_v2_observability::lineage::vectors::retained_request::<
                RunLedgerError,
                _,
            >(&family, id, self.request_time(), |_| {
                Ok(self.ledger.clone())
            })
            .await
            .map_err(|error| platform_backend_error(error.into()));
        }
        let (family, mut selected, timeline) = self
            .read_history_target(
                &params.run_id,
                params.part_id.as_ref(),
                UnrecordedCut::Refuse,
            )
            .await?;

        if let Some(timeline) = timeline {
            let (owner, id) = crate::native_v2_observability::lineage::vectors::select_request::<
                RunLedgerError,
                _,
            >(&timeline, params.request_id, |_| {
                Ok(self.ledger.clone())
            })
            .await
            .map_err(|error| platform_backend_error(error.into()))?;
            selected = owner;
            params.request_id = Some(id);
        }
        let mut request = self
            .inbox_part(
                &selected,
                family
                    .successor(&selected)
                    .map(|next| (next, family.current())),
                params.request_id.as_ref(),
            )
            .await
            .map_err(platform_backend_error)?;
        request.run_id = family.root().clone();
        Ok(request)
    }

    async fn run_vectors(
        &self,
        _context: &ConnectionContext,
        params: openengine_cluster_protocol::RunVectorsParams,
    ) -> Result<openengine_cluster_protocol::RunVectorsResult, BackendError> {
        let (family, run_id, timeline) = self
            .read_history_target(
                &params.run_id,
                params.part_id.as_ref(),
                UnrecordedCut::Refuse,
            )
            .await?;
        if let Some(timeline) = timeline {
            return crate::native_v2_observability::lineage::vectors::list::<RunLedgerError, _>(
                &timeline,
                openengine_cluster_protocol::RunVectorsParams {
                    run_id: family.root().clone(),
                    ..params
                },
                |_| Ok(self.ledger.clone()),
            )
            .await
            .map_err(|error| platform_backend_error(error.into()));
        }
        let mut result = self
            .vectors(openengine_cluster_protocol::RunVectorsParams { run_id, ..params })
            .await
            .map_err(platform_backend_error)?;
        result.run_id = family.root().clone();
        for vector in &mut result.vectors {
            vector.run_id = family.root().clone();
        }
        Ok(result)
    }

    async fn run_vector(
        &self,
        _context: &ConnectionContext,
        params: openengine_cluster_protocol::RunVectorParams,
    ) -> Result<openengine_cluster_protocol::RunVectorResult, BackendError> {
        let (family, run_id, timeline) = self
            .read_history_target(
                &params.run_id,
                params.part_id.as_ref(),
                UnrecordedCut::Refuse,
            )
            .await?;
        if let Some(timeline) = timeline {
            let vector =
                crate::native_v2_observability::lineage::vectors::show::<RunLedgerError, _>(
                    &timeline,
                    params,
                    |_| Ok(self.ledger.clone()),
                )
                .await
                .map_err(|error| platform_backend_error(error.into()))?;
            let mut result = openengine_cluster_protocol::RunVectorResult::from(vector);
            result.run_id = family.root().clone();
            return Ok(result);
        }
        let mut result = self
            .vector(openengine_cluster_protocol::RunVectorParams { run_id, ..params })
            .await
            .map_err(platform_backend_error)?;
        result.run_id = family.root().clone();
        Ok(result)
    }

    async fn run_checkpoints(
        &self,
        _context: &ConnectionContext,
        mut params: openengine_cluster_protocol::RunCheckpointsParams,
    ) -> Result<openengine_cluster_protocol::RunCheckpointsResult, BackendError> {
        let (family, run_id, timeline) = self
            .read_history_target(
                &params.run_id,
                params.part_id.as_ref(),
                UnrecordedCut::Refuse,
            )
            .await?;
        if let Some(timeline) = timeline {
            params.run_id = family.root().clone();
            return self
                .allocator
                .surviving_checkpoints(&timeline, params)
                .await
                .map_err(|error| platform_backend_error(error.into()));
        }
        let mut result = self
            .checkpoints(openengine_cluster_protocol::RunCheckpointsParams { run_id, ..params })
            .await
            .map_err(platform_backend_error)?;
        result.run_id = family.root().clone();
        Ok(result)
    }

    async fn run_resume_requirements(
        &self,
        _context: &ConnectionContext,
        params: openengine_cluster_protocol::RunResumeRequirementsParams,
    ) -> Result<openengine_cluster_protocol::RunResumeRequirementsResult, BackendError> {
        let (_, run_id) = self
            .current_target(&params.run_id, params.part_id.as_ref())
            .await?;
        self.resume_requirements_private(openengine_cluster_protocol::RunResumeRequirementsParams {
            run_id,
            ..params
        })
        .await
    }

    async fn run_resume(
        &self,
        context: &ConnectionContext,
        mut params: RunResumeParams,
    ) -> Result<RunResumeResult, BackendError> {
        params.answer_actor = crate::native_v2_request::actor(context);
        if let Some(
            from @ openengine_cluster_protocol::RunResumeFrom::Answer {
                request_id: Some(id),
                output,
                ..
            },
        ) = params.from.as_ref()
        {
            let detail = ClusterBackend::inbox_show(
                self,
                context,
                openengine_cluster_protocol::InboxShowParams {
                    run_id: params.run_id.clone(),
                    part_id: None,
                    request_id: Some(id.clone()),
                },
            )
            .await?;
            match crate::native_v2_request::replay_answer_as(
                &detail,
                from,
                params.answer_actor.as_ref(),
            ) {
                Ok(true) => {
                    return Ok(RunResumeResult {
                        run_id: params.run_id.clone(),
                        current_part_id: detail.part_id.clone(),
                        resumed_from: detail.part_id,
                    });
                }
                Ok(false) => {}
                Err(message) => {
                    self.allocator
                        .release_answer_uploads(&detail.request.output, output)
                        .await;
                    return Err(platform_backend_error(
                        NativeV2PlatformError::InvalidRequest(message),
                    ));
                }
            }
        }
        let (family, run_id) = match self.current_target(&params.run_id, None).await {
            Ok(target) => target,
            Err(error) => {
                if error.code != openengine_cluster_protocol::RUN_CONFLICT {
                    self.release_answer_uploads(&params.part_id, params.from.as_ref())
                        .await;
                }
                return Err(error);
            }
        };
        params.part_id = run_id.clone();
        params.successor_run_id = RunId::new(uuid::Uuid::now_v7().to_string());
        let mut result = self
            .resume_public(RunResumeParams { run_id, ..params })
            .await
            .map_err(platform_backend_error)?;
        result.run_id = family.root().clone();
        Ok(result)
    }

    async fn run_discard_workspace(
        &self,
        _context: &ConnectionContext,
        params: RunDiscardWorkspaceParams,
    ) -> Result<RunDiscardWorkspaceResult, BackendError> {
        let (family, run_id) = self
            .current_target(&params.run_id, params.part_id.as_ref())
            .await?;
        let mut result = self
            .discard_workspace(RunDiscardWorkspaceParams { run_id, ..params })
            .await
            .map_err(platform_backend_error)?;
        result.run_id = family.root().clone();
        Ok(result)
    }
}

struct WatchSource(RunWatchSubscription);

#[async_trait]
impl RunSubscriptionSource<RunWatchEventNotification> for WatchSource {
    async fn next(&mut self) -> Option<RunSubscriptionItem<RunWatchEventNotification>> {
        Some(durable_item(self.0.recv().await))
    }
}

struct LogsSource(RunLogsSubscription);

#[async_trait]
impl RunSubscriptionSource<RunLogEventNotification> for LogsSource {
    async fn next(&mut self) -> Option<RunSubscriptionItem<RunLogEventNotification>> {
        Some(durable_item(self.0.recv().await))
    }
}

fn durable_item<E>(result: Result<Option<E>, NativeV2ObservationError>) -> RunSubscriptionItem<E> {
    match result {
        Ok(Some(event)) => RunSubscriptionItem::Event(event),
        Ok(None) => RunSubscriptionItem::Closed {
            reason: SubscriptionCloseReason::Done,
        },
        Err(NativeV2ObservationError::HistoryReset) => RunSubscriptionItem::Closed {
            reason: SubscriptionCloseReason::HistoryReset,
        },
        Err(_) => RunSubscriptionItem::Closed {
            reason: SubscriptionCloseReason::SourceUnavailable,
        },
    }
}

struct AttachSource {
    source: RunAttachSubscription,
    run_id: RunId,
}

#[async_trait]
impl RunSubscriptionSource<RunAttachEventNotification> for AttachSource {
    async fn next(&mut self) -> Option<RunSubscriptionItem<RunAttachEventNotification>> {
        match self.source.recv().await {
            Ok(mut event) => {
                event.run_id = self.run_id.clone();
                Some(RunSubscriptionItem::Event(event))
            }
            Err(NativeV2ObservationError::AttachLagged) => Some(RunSubscriptionItem::Closed {
                reason: SubscriptionCloseReason::SlowConsumer,
            }),
            Err(_) => Some(RunSubscriptionItem::Closed {
                reason: SubscriptionCloseReason::Done,
            }),
        }
    }
}

pub(crate) fn platform_backend_error(error: NativeV2PlatformError) -> BackendError {
    match error {
        NativeV2PlatformError::Ledger(
            error @ RunLedgerError::AdmittedRunTooLarge {
                submission_bytes,
                input_bytes,
            },
        ) => BackendError::invalid_params(
            "submission.too_large",
            error.to_string(),
            Some(
                serde_json::json!({"submissionBytes":submission_bytes,"inputBytes":input_bytes,"limitBytes":crate::v2_run_ledger::MAX_ADMITTED_RUN_BYTES}),
            ),
        ),
        NativeV2PlatformError::Admission(error) => {
            BackendError::invalid_params(GRAPH_INVALID, error.to_string(), None)
        }
        NativeV2PlatformError::Allocation(CapsuleAllocationUnavailable::SourceCheckout) => {
            BackendError::application(
                "source_checkout_unavailable",
                "source checkout failed: repository access, branch, or revision is unavailable",
                None,
            )
        }
        NativeV2PlatformError::Allocation(CapsuleAllocationUnavailable::ContextCheckout) => {
            BackendError::application(
                "context_checkout_unavailable",
                "context repository checkout failed; inspect the operator diagnostic",
                None,
            )
        }
        NativeV2PlatformError::Environment(error) => match &error {
            RunEnvironmentError::MissingConnection(key)
            | RunEnvironmentError::MissingField(key, _) => BackendError::application(
                "connection_unavailable",
                error.to_string(),
                Some(serde_json::json!({ "connection": key.as_str() })),
            ),
            _ => BackendError::application(SCHEMA_VIOLATION, error.to_string(), None),
        },
        NativeV2PlatformError::Ledger(RunLedgerError::SubmissionConflict { existing_run_id }) => {
            BackendError::application(
                IDEMPOTENCY_REUSE,
                "submission key identifies another run",
                Some(serde_json::json!({ "runId": existing_run_id })),
            )
        }
        NativeV2PlatformError::NeedsContinuation => BackendError::application(
            openengine_cluster_protocol::RUN_CONFLICT,
            error.to_string(),
            Some(
                serde_json::json!({"reason": openengine_cluster_protocol::SUSPENDED_CONTINUATION_REQUIRED}),
            ),
        ),
        NativeV2PlatformError::StalePart(_) => BackendError::application(
            openengine_cluster_protocol::RUN_CONFLICT,
            "Run state changed; refresh the run before acting",
            Some(serde_json::json!({"reason":"run_state_changed"})),
        ),
        NativeV2PlatformError::InvalidRequest(message) => {
            BackendError::application("invalid_request", message, None)
        }
        NativeV2PlatformError::Supervisor(NativeV2SupervisorError::Ledger(
            RunLedgerError::InvalidEvent(message),
        )) => BackendError::application("invalid_request", message, None),
        NativeV2PlatformError::Ledger(RunLedgerError::VectorNotFound) => {
            BackendError::application(NOT_FOUND, "vector was not found", None)
        }
        NativeV2PlatformError::Ledger(RunLedgerError::RunNotFound)
        | NativeV2PlatformError::Observation(NativeV2ObservationError::RunNotFound) => {
            BackendError::application(NOT_FOUND, "run was not found", None)
        }
        NativeV2PlatformError::Observation(NativeV2ObservationError::ExecutionNotFound) => {
            BackendError::application(NOT_FOUND, "execution was not found", None)
        }
        NativeV2PlatformError::Observation(
            NativeV2ObservationError::ExecutionNotActive
            | NativeV2ObservationError::ExecutionNotLive,
        ) => BackendError::application(GONE, "execution is no longer active", None),
        NativeV2PlatformError::Observation(NativeV2ObservationError::Ledger(
            RunLedgerError::Storage | RunLedgerError::SqliteStorage(_) | RunLedgerError::Corrupt,
        ))
        | NativeV2PlatformError::Ledger(
            RunLedgerError::Storage | RunLedgerError::SqliteStorage(_) | RunLedgerError::Corrupt,
        ) => BackendError::application(
            "SOURCE_UNAVAILABLE",
            "durable run history is unavailable",
            None,
        ),
        _ => BackendError::new(INTERNAL_ERROR_CODE, "native-v2 operation failed"),
    }
}

pub(crate) fn submission_digest(
    submission: &RunSubmission,
) -> Result<Sha256Digest, NativeV2PlatformError> {
    let bytes = serde_json::to_vec(&submission.without_launch_names())
        .map_err(|_| NativeV2PlatformError::SubmissionIdentity)?;
    Sha256Digest::new(format!("{:x}", Sha256::digest(bytes)))
        .map_err(|_| NativeV2PlatformError::SubmissionIdentity)
}

pub(super) async fn append_interrupted(
    ledger: &dyn RunLedger,
    stored: &StoredRun,
    reason: &str,
    outcome: WorkerOutcome,
) -> Result<(), RunLedgerError> {
    let Some(primary) = &stored.snapshot.primary_graph else {
        return append_terminal_failure(ledger, stored, reason, outcome).await;
    };
    if stored.snapshot.terminal.is_some() {
        return Ok(());
    }
    let mut events = Vec::new();
    if primary.auxiliary_pending {
        // Preserve observed counts, but a lost controller cannot account for every billed turn.
        events.push(RunEvent::RunTokenUsageObserved { usage: None });
        events.push(RunEvent::SafeLog {
            execution: None,
            timestamp: crate::native_v2_runner::current_timestamp(),
            stream: crate::v2_run_ledger::SafeLogStream::System,
            line: crate::v2_run_ledger::SafeLogLine::new(
                "Active Memory postmortem interrupted before finalization; primary graph result preserved; auxiliary token usage is incomplete",
            )?,
            diagnostic: None,
        });
    }
    events.push(RunEvent::Terminal {
        result: primary.result.clone(),
    });
    ledger.append(&stored.snapshot.run_id, events).await?;
    Ok(())
}

pub(super) async fn append_terminal_failure(
    ledger: &dyn RunLedger,
    stored: &StoredRun,
    reason: &str,
    outcome: WorkerOutcome,
) -> Result<(), RunLedgerError> {
    if stored.snapshot.terminal.is_some() {
        return Ok(());
    }
    let events = crate::native_v2_supervisor::logging::terminal_failure_events(
        &stored.snapshot,
        reason,
        outcome,
    )?;
    ledger.append(&stored.snapshot.run_id, events).await?;
    Ok(())
}

#[cfg(test)]
#[path = "backend/backend_error_tests.rs"]
mod backend_error_tests;
