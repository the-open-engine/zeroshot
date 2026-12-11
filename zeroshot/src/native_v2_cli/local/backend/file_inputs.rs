//! Local request admission binds files under the existing successor claim.
use super::*;

pub(super) fn request_can_resume(
    status: &openengine_cluster_protocol::RunStatus,
    from: Option<&RunResumeFrom>,
) -> bool {
    let openengine_cluster_protocol::RunStatus::Suspended { suspension, .. } = status else {
        return false;
    };
    let Some(selection @ (RunResumeFrom::Answer { .. } | RunResumeFrom::Expiry { .. })) = from
    else {
        return false;
    };
    selection.request_id().is_some()
        || matches!(
            suspension,
            openengine_cluster_protocol::RunSuspension::Request { .. }
        )
}

impl LocalCliBackend {
    pub async fn protected_file_runs(
        &self,
    ) -> Result<std::collections::BTreeSet<RunId>, NativeV2CliError> {
        let mut protected = std::collections::BTreeSet::new();
        let mut superseded = crate::native_v2_observability::lineage::SupersededParts::default();
        for run in self.list_local().await?.runs {
            let retained = match run.status {
                openengine_cluster_protocol::RunStatus::Finished { .. } => false,
                openengine_cluster_protocol::RunStatus::Suspended { .. } => {
                    !superseded
                        .contains(&run.run_id, self.lineage(&run.run_id))
                        .await?
                }
                _ => true,
            };
            if retained {
                let stored = self.stored_request_part(&run.run_id, "unknown run").await?;
                crate::v2_run_ledger::inbox::protect_artifacts(&stored.snapshot, &mut protected);
                protected.insert(run.run_id);
            }
        }
        Ok(protected)
    }

    pub(super) async fn resume_or_answer_local(
        &self,
        physical: openengine_cluster_protocol::RunResumeParams,
        discard_workspace_changes: bool,
    ) -> Result<openengine_cluster_protocol::RunResumeResult, NativeV2CliError> {
        if !physical.is_live_answer() {
            return self.resume_local(physical, discard_workspace_changes).await;
        }
        let mut params = physical;
        let part = params.part_id.clone();
        let result = async {
            self.absolutize_live_answer(&mut params).await?;
            let transport = match self.connect_run(&part, false).await {
                Ok(transport) => transport,
                Err(error) => {
                    // Only an explicit control may reconcile a lost controller. Recovery commits
                    // a fully parked frontier before we retry with successor credentials.
                    self.confirm_loss_for_resume(&part).await?;
                    return Err(error);
                }
            };
            ClusterClient::new(transport.as_ref())
                .run_resume(params)
                .await
                .map_err(protocol_error)
        }
        .await;
        if result.is_err()
            && matches!(
                self.read_recorded_status(RunStatusParams::new(part))
                    .await?
                    .status,
                openengine_cluster_protocol::RunStatus::Suspended { .. }
            )
        {
            return Err(NativeV2CliError::Remote {
                code: openengine_cluster_protocol::RUN_CONFLICT.into(),
                message: "request needs a suspended continuation".into(),
                details: Some(
                    serde_json::json!({"reason": openengine_cluster_protocol::SUSPENDED_CONTINUATION_REQUIRED}),
                ),
            });
        }
        result
    }

    pub(super) async fn stored_request_part(
        &self,
        run: &RunId,
        missing: &'static str,
    ) -> Result<crate::v2_run_ledger::StoredRun, NativeV2CliError> {
        let (paths, _directory) = self.recorded_storage(run)?;
        SqliteRunLedger::open_read_only(paths.ledger())
            .map_err(local_error)?
            .get(run)
            .await
            .map_err(local_error)?
            .ok_or_else(|| invalid_request(missing))
    }

    pub(super) async fn absolutize_live_answer(
        &self,
        params: &mut openengine_cluster_protocol::RunResumeParams,
    ) -> Result<(), NativeV2CliError> {
        let Some(RunResumeFrom::Answer {
            output, request_id, ..
        }) = &mut params.from
        else {
            return Ok(());
        };
        let stored = self
            .stored_request_part(&params.run_id, "request is unavailable")
            .await?;
        let hold = crate::native_v2_request::selected(&stored.snapshot, request_id.as_ref())
            .map_err(invalid_request)?;
        if let openengine_cluster_protocol::RunSuspension::Request { request, .. } = hold {
            crate::native_v2_files::inputs::visit(&request.output, output, "", &mut |_, value| {
                if let Some(path) = value.as_str() {
                    *value = serde_json::Value::String(
                        self.current_directory
                            .join(path)
                            .to_str()
                            .ok_or("invalid local path")?
                            .to_owned(),
                    );
                }
                Ok(())
            })
            .map_err(invalid_request)?;
        }
        Ok(())
    }

    pub(super) async fn release_selected_answer_uploads(
        &self,
        run: &RunSelector,
        request_id: Option<&openengine_cluster_protocol::VectorId>,
        output: &serde_json::Value,
    ) -> Result<(), NativeV2CliError> {
        let schema = self.selected_request_schema(run, request_id).await?;
        crate::native_v2_cli::files::release_staged_uploads(&self.state_root, &schema, output)
    }

    pub(super) async fn release_answer_uploads(
        &self,
        run_id: &RunId,
        id: Option<&openengine_cluster_protocol::VectorId>,
        output: &serde_json::Value,
    ) -> Result<(), NativeV2CliError> {
        let (paths, _directory) = self.recorded_storage(run_id)?;
        let ledger = SqliteRunLedger::open_read_only(paths.ledger()).map_err(local_error)?;
        if let Some(schema) = crate::v2_run_ledger::inbox::answer_schema(&ledger, run_id, id).await
        {
            crate::native_v2_cli::files::release_staged_uploads(&self.state_root, &schema, output)?;
        }
        Ok(())
    }

    pub(super) async fn resolve_local_request(
        &self,
        params: &openengine_cluster_protocol::RunResumeParams,
    ) -> Result<Option<openengine_cluster_protocol::RequestResolution>, NativeV2CliError> {
        let resolution = if matches!(
            params.from,
            Some(RunResumeFrom::Answer { .. } | RunResumeFrom::Expiry { .. })
        ) {
            let stored = self
                .stored_request_part(&params.run_id, "run is not suspended")
                .await?;
            if stored.snapshot.phase != crate::v2_run_ledger::RunPhase::Suspended {
                return Err(invalid_request("answer requires a suspended run"));
            }
            let suspension = crate::native_v2_request::selected(
                &stored.snapshot,
                params.from.as_ref().and_then(|f| f.request_id()),
            )
            .map_err(invalid_request)?;
            let resolution = crate::native_v2_request::resolve(
                suspension,
                params.from.as_ref(),
                crate::native_v2_runner::current_timestamp(),
            )
            .map_err(invalid_request)?;
            crate::native_v2_request::validate_resolution(
                &stored.snapshot,
                &params.successor_run_id,
                &resolution,
            )
            .map_err(invalid_request)?;
            Some(resolution)
        } else {
            None
        };
        Ok(resolution)
    }

    pub(super) async fn accept_request_files(
        &self,
        params: &openengine_cluster_protocol::RunResumeParams,
        prepared: &PreparedLocalRun,
        resolution: &mut Option<openengine_cluster_protocol::RequestResolution>,
    ) -> Result<Option<crate::native_v2_files::inputs::FileInputClaim>, NativeV2CliError> {
        let mut input_claim = None;
        if let Some(openengine_cluster_protocol::RequestResolution::Answer {
            answer,
            request_id,
            ..
        }) = resolution
        {
            let stored = self
                .stored_request_part(&params.run_id, "request is unavailable")
                .await?;
            let openengine_cluster_protocol::RunSuspension::Request { request, .. } =
                crate::native_v2_request::selected(&stored.snapshot, request_id.as_ref())
                    .map_err(invalid_request)?
            else {
                return Err(invalid_request("run has no request"));
            };
            if crate::native_v2_files::inputs::has_file_inputs(&request.output, &answer.output) {
                let files = crate::native_v2_cli::files::workspace_files(&self.state_root)?;
                let key = IdempotencyKey::new(format!(
                    "answer-{:x}",
                    Sha256::digest(params.successor_run_id.as_str().as_bytes())
                ))
                .map_err(local_error)?;
                let frozen = files
                    .freeze_answer_inputs(crate::native_v2_files::inputs::InputAdmission {
                        run_id: &params.successor_run_id,
                        owner: &prepared.delivery_run_id,
                        key: &key,
                        schema: &request.output,
                        value: &answer.output,
                        local_root: Some(&self.current_directory),
                    })
                    .map_err(|error| invalid_request(format!("$.output: {error}")))?;
                input_claim = frozen.claim;
                answer.output = frozen.value;
            }
            if let Err(error) = crate::native_v2_request::validate_resolution(
                &stored.snapshot,
                &params.successor_run_id,
                resolution.as_ref().expect("answer resolution"),
            ) {
                if let Some(claim) = input_claim {
                    self.release_refused_input_claim(&params.successor_run_id, &claim)
                        .await?;
                }
                return Err(invalid_request(error));
            }
        }
        Ok(input_claim)
    }

    pub(super) async fn release_refused_input_claim(
        &self,
        run_id: &RunId,
        claim: &crate::native_v2_files::inputs::FileInputClaim,
    ) -> Result<(), NativeV2CliError> {
        let Some(files) = crate::native_v2_cli::files::input_files_if_present(&self.state_root)?
        else {
            return Ok(());
        };
        let successor_paths = self.paths(run_id)?;
        if !successor_paths
            .storage()
            .try_exists()
            .map_err(local_error)?
            || self
                .successor_claim_is_live_or_admitted(
                    run_id,
                    successor_paths.storage(),
                    Duration::ZERO,
                )
                .await
                .is_ok_and(|owned| !owned)
        {
            files.release_file_input_claim(claim).map_err(local_error)?;
        }
        Ok(())
    }
}
